# Fugue — Executor Semantics

**Status:** addendum to `LANGUAGE_SPEC.md` and `DESIGN.md`, resolved for the
local executor as built. **Scope:** the decisions those documents deliberately
leave open, plus the ones building the runtime turned out to require.

Everything here is implemented in `crates/fugue-runtime` and covered by tests in
`crates/fugue-runtime/tests/`. Where a decision is provisional, it says so and
says what would change it.

## 1. Tags

A logical occurrence is a `Tag { epoch, logical_ns, microstep }`, ordered
lexicographically.

* `epoch` — a deployment or explicit restart (§5, §11). Tags from different
  epochs are never compared for consistency; an epoch change invalidates
  pending state instead of merging with it. The executor starts at epoch 0.
* `logical_ns` — the logical instant, `i64` nanoseconds (1 ns resolution,
  ~292 years). Integer nanoseconds rather than a rational: it is exact for
  everything up to a sample clock and keeps comparisons total, which matters
  more to a scheduler than range does. Rationals would be needed for
  non-decimal frame rates; that is a video concern (§9), not a control one.
* `microstep` — the ordering index of independent causes on one instant (§5).

Logical time never moves backwards (§6: a clock correction must not silently
rewrite committed time). `ClockRegression` is returned when it would.

## 2. Causes and microsteps

A **cause** is anything that asks the graph to run at an instant: the initial
commit, a host input write, or a clock tick. Every cause on one instant gets its
own microstep, so simultaneous causes are ordered explicitly rather than by
whichever order the scheduler happened to produce.

Ordering follows §5 — priority, then stable origin, then sequence — with these
slice-1 defaults:

| Cause | Priority | Origin | Sequence |
|---|---|---|---|
| Initial commit | `i32::MAX` | `runtime` | 0 |
| Clock tick | 0 | `clock:<id>` | 0 |
| Host input | declared, default 0 | `host` | monotonic counter |
| Handler action | 0 | `handler:<id>` | monotonic handler counter |
| Scheduled action | 0 | `schedule` | monotonic host/schedule counter |
| Operator wakeup | source `priority` (default 0) | `wakeup` | operator index |

A **higher** priority runs first — the direction LANGUAGE_SPEC §5 now states, and
the reason the initial commit sits at `i32::MAX`: logical zero seeds the graph
before any other cause on that instant. Equal priorities fall through to origin
and then sequence.

So a tick and a host write on the same instant run in that order, in separate
microsteps.

A stateful operator may declare a deterministic logical-time wakeup via the
`ControlOperator::next_wakeup_ns` hook. The executor treats a due wakeup as a
cause: it marks that operator and its downstream dirty and evaluates them
through the ordinary staging and commit path at the deadline instant. Wakeups
are never consulted from wall time; `advance_by`/`advance_to` and the host's
next-deadline loop stop at the earliest wakeup just like a clock tick. The
presence detector uses this for its leave hold time, so a low sensor reading
does not need another sensor sample to produce `leave`.

A handler action cause is generated after the tag that committed its event. It
is ordered among other causes on the instant by its origin; in the local
implementation it runs immediately after that commit, before later simultaneous
causes. These origins and priorities are the *defaults* for causes the runtime
produces on its own. The language now declares priority explicitly — a
`priority` named argument on an event source, defaulting to 0 (LANGUAGE_SPEC
§5) — and a declared priority takes precedence over the origin tie-break; origin
and sequence remain the tie-break *within* one priority. An executor that cannot
see a declaration's priority (because it arrived as IR that omits it) falls back
to the table above, which is why the defaults are written down here rather than
left to the code.

Microsteps are numbered per instant, from zero, continuing if another cause
arrives at an instant already in progress. `max_microsteps_per_instant`
(default 32) bounds the worst case; exceeding it is a fault, not a slowdown.

## 3. Slots, staging, commit

Storage is one slot per output port, holding `Option<Value>`:

* `committed` — the last committed value. Operators and observers read this.
* `staged` / `staged_dirty` — this tag's in-flight writes.
* `changed` — did this tag's *commit* change the slot?
* `prev_changed` — did the previous tag's commit change the slot? Delayed edges
  read this.

Within a tag an operator reading a non-delayed input sees the writer's staged
value if the writer ran in this tag, otherwise the committed value. This is what
makes a diamond consistent: `c = a + b` sees `a` and `b` from the same tag
without any of it being externally visible yet.

A tag ends with one commit:

1. staged writes become committed values;
2. observed ports that changed are appended to the observation history;
3. effects requested during the tag enter the effect queue;
4. `changed` becomes `prev_changed`, and the per-tag state is cleared.

Steps 1–3 are atomic from the outside: an observer sees either all of a tag's
effect or none of it, and effects are never performed during step 2's tag.
§7's "commit the batch before exposing it" is exactly this.

## 4. Update markers, absence, and no-change

`Update<T> = Value(T) | NoChange` is what a consumer reads, not a bare value.
Three states must stay distinct, and §5 is emphatic about all three:

* **absent** — the port has never held a value (`Option<T>` with nothing in it).
  Reading it with `value()`/`required()` yields `None`/`Absent`, and a pure
  operator writes nothing rather than inventing a zero.
* **no change this tag** — `Update::NoChange`: the consumer keeps what it had.
* **value** — `Update::Value(v)`, including when `v` equals the previous value.

Locally `NoChange` is derived from `staged_dirty`; over a remote edge it is the
marker the sender puts on the wire. That is why the marker type lives in
`fugue-lang-core` rather than in the executor: a remote consumer has to be able to
receive "no change" as an explicit message, never as silence.

`Value::equals` is the equality contract `changes()` is defined against (§5):
IEEE semantics for `F64` (so `NaN` is unequal to itself), variant-sensitive
otherwise. A commit does **not** filter equal values — §5 calls a signal update
a replacement, not an event history; suppressing equal values is `changes()`'s
explicit job.

## 5. Initial state and the first commit

An operator declares its initial state through `initial_outputs()`, and a
host-driven input through its `initial` parameter. Ports left out are absent,
not zero.

`start()` seeds those values as the first tag's staged writes and then runs one
commit at `(epoch 0, 0 ns, microstep 0)`. That tag evaluates every operator
**except** clock-triggered ones, which report their declared initial outputs and
wait for a tick a clock actually declared. Consequence: logical zero is not a
phantom tick, and a counter triggered on a 1 s clock reports `0, 1, 2, 3` over
three seconds of virtual time rather than `1, 2, 3, 4`.

Seeding is not a special case in the executor: the initial values are just the
first tag's staged writes, so they are published by the same commit path as
everything else.

## 6. Execution classes and triggers

`Pure`, `Stateful { trigger }`, `Effect`, with `Trigger = OnDirty | OnClock(id)`.

* `Pure` and `Stateful { OnDirty }` run when at least one non-delayed input
  changed. A pure lift is pointwise: no input update, no output update.
* `Stateful { OnClock(id) }` runs once per tick of `id`, whether or not an input
  changed — §5's rule that a smoothing operator evaluated only on input changes
  does not keep evolving.
* `Effect` runs like a dirty-triggered operator but may request effects.

Dirty propagation is conservative: an operator's non-delayed consumers are
marked dirty even if it ends up writing nothing. Pruning on `NoChange` is a
later optimisation; the markers are already there for it. `Pure` is a trusted
contract, not a proof (§10), so nothing verifies it statically.

**Unresolved:** how a registry-provided clock-triggered operator names its
clock. Today the graph author names the clock in the descriptor
(`Trigger::OnClock(ClockId::new("beat"))`), which works for a hand-written
descriptor but not for a module shipping a clocked operator to an unknown graph.
A clock-binding step at elaboration (with `$default`-style placeholders) is the
obvious answer and is deliberately not invented yet.

## 7. Delayed edges and feedback

`delay: Some(d)` on an edge does two things:

1. **Topologically**, it removes the edge from the instantaneous order, which is
   what makes a feedback cycle legal (§5). Cycles are still found and reported
   over the remaining edges.
2. **Operationally**, the consumer reads the producer's last committed value and
   the previous tag's change marker, and is *not* triggered by that edge.

Locally that is exactly a one-tag delay. It matches the declared `d` when `d` is
at least the consumer's trigger interval, and is longer than declared when it is
not — which the validator reports as `W_DELAY_SHORTER_THAN_TRIGGER` rather than
letting a 1 ms delay silently become a 1 s one.

Two authoring mistakes have their own diagnostics because both produce a graph
that runs and does nothing:

* a delayed edge into a dirty-triggered consumer —
  `W_DELAYED_INTO_DIRTY_TRIGGER` (the consumer may never run at all);
* an `OnClock` trigger on a clock with no period — `E_CLOCK_NOT_PERIODIC`.

**Unresolved:** delivering a delayed value by *presentation* time (a 500 ms delay
on a 1 kHz automation stream) belongs with interpolation and late-update policy
(§6, §9). The edge's `delay` is recorded in the IR and ignored beyond the
one-tag rule until then.

## 8. Effects

`ControlOperator::evaluate` takes a fourth argument, `&mut EffectBatch`, which
§6's three-argument sketch does not have. Reasons:

* §7 requires effects to be queued after commit and executed later, so the queue
  has to be reachable from `evaluate`;
* putting it in `EvalContext` would hide a side channel inside a struct that
  otherwise describes only the occurrence being evaluated;
* keeping it explicit means a pure operator's signature shows that it cannot
  perform an effect.

Effects carry the tag whose commit made them legitimate, the operator id and a
label. Slice 1 queues them; a host drains them (`take_effects`) or a later
milestone's async loop does. Failed *execution* of an effect produces a
diagnostic and no rollback (§7) — that machinery arrives with the host layer.

## 9. Faults

An operator fault discards the whole tag: staged writes are dropped, nothing
commits, no effect is queued, and the diagnostic is recorded with the operator
id and tag (§11). The executor stays usable — per-tag state is cleared — which
is tested, because a fault path that leaves the executor mid-tag is worse than
the original fault.

Region-level faulting (a fault inside a distributed consistent region, with a
timeout policy from §7) needs regions, and regions arrive with placement.

## 10. Slice-1 shape and deliberate limits

* **Scalar slots only.** `Value` covers `Unit`, `Bool`, `I64`, `F64`, `String`,
  `Duration`. Ports must be `Signal<scalar>`; anything else is
  `E_UNSUPPORTED_PORT` at validation. Streams, assets and handles need a
  different container, and guessing at one now would be worse than refusing.
* **Input snapshots are copied per operator evaluation.** Input reads must not
  alias the operator's own output writes, and copying a handful of scalars is
  the cheapest way to be sure. A slot-region/split-borrow design is the
  follow-up if profiling asks for it.
* **One producer per input.** The validator enforces it; explicit merge
  operators are how you get more.
* **`Consistency::Latest` is carried but not yet differentiated** locally: the
  difference only appears when there is a remote admission to coalesce or a
  deadline to miss. What the compiler-side rule (no `latest` edge into a
  consistent region without a resampling boundary) needs is region analysis.
* No transport, no assets, no audio, no clock mapping, no sequences, no scenes.
* Storage is `Vec<Option<Value>>` with `Option<usize>` producer links;
  `petgraph` and friends are still unnecessary.

## 11. Findings for the specification documents

Implementation turned up seven contradictions in the 0.2 drafts. All seven are
**resolved in LANGUAGE_SPEC 0.3**, each in the section that now carries the rule:

| Finding | Resolution | Where |
|---|---|---|
| `<-` precedence undefined against `|>` | binds looser than every operator; a connection is never a subexpression | §3.3 |
| `connection = expr "<-" expr` puts the sink first | deliberate, and kept: the consumer is always on the left | §3.3 |
| `->` in §7's edge declaration versus `<-` in §3 | one arrow, target first, in statements and edge declarations alike | §3.3, §3.4 |
| `music.play()`, `audio.rms()` in the examples with no rule for `.` | one parse rule; name resolution decides module versus value, and a method call inserts its receiver as the first argument | §3.2 |
| `energy.clamp(0.0, 1.0)` passing unitless floats | units are part of the type, and dimensionless is itself a dimension, so the example is right once `Signal<F64>` is written out | §4.1, §9 |
| ordering by "declared priority" with no declaration site | a `priority` named argument on the event source, defaulting to 0 | §5 |
| "a signal has an initial value" without saying from where | the binding's `=` expression, or the operator's registered initial state; otherwise the signal is absent, and a value that may be absent is typed `Signal<Option<T>>` | §5 |

Resolving the priority finding needed one thing the 0.2 text had not stated: the
*direction*. "Ordered by declared priority" does not say whether 10 runs before
0. The language now says a higher value runs first, and the implementation
follows it — which also moved the initial commit to the top of the range, since
logical zero seeds the graph before any other cause on that instant. That is the
kind of gap that only surfaces when a resolution has to be executed: the sentence
was not wrong, it was incomplete.

Three smaller corrections came with them: `deploy` was missing from the
declaration list, which made §7's own example ungrammatical; a stray top-level
`object` was in it; and the EBNF had no productions at all for the operators §3.1
only described in prose. DESIGN.md §4's IR fragment also used `policy` where the
spec says `consistency` — it now matches, and names `delay_ns` and `queue`.

**How this was checked.** A throwaway parser for the 0.3 grammar
(`~/.hermes/cache/scratch/fugue-grammar-spike/`, 46 checks) extracts every example
from LANGUAGE_SPEC.md, parses it, and asserts the resolutions: the precedence of
`<-` against `|>`, the receiver rule for each of the four kinds of `.` receiver,
pipeline left-associativity, the precedence table's operator set equalling the
EBNF productions' operator set, and the §4.1 dimension rules accepting the
document's own examples while rejecting `3dB * 2dB`, `15deg + 2m`, `3kg` and a
dimensionless value in a level position. All 46 pass: the six DSL blocks parse and
§12.5's `test` block is rejected for the reason the document itself gives.

**Still open, and now recorded in the spec's §13:**

* an *unguarded command* — an action outside a handler or a sequence clause — has
  no production at all, so "do this once when armed" cannot be written;
* the deployment grammar is explicit but provisional (§3.4): the planner-facing
  fields are named, not enumerated;
* the `test` harness form of §12.5 is outside the core grammar and has no grammar
  of its own;
* the dimension algebra has rules but no closed unit set (§4.1).

**Two obligations the grammar leaves to later stages**, found while parsing the
examples and worth writing down before the parser exists: postfix call chaining
is grammatical (`f(g(x))(y)` parses), so *calling a non-operator is a
name-resolution error, not a syntax error*; and `.` cannot be classified by the
parser, so name resolution has to run with the module table in scope.

## 12. Trace recording and replay

A **trace** is the ordered list of causes a run applied, each stamped with the
tag it ran at, plus the graph artifact and the logical instant the run had
reached. Recording is opt-in (`start_recording`) and must begin before the
first host input; the initial commit is not stored because replay performs it by
calling `start` on the same graph. `ended_at` is stored even when time passed
without a cause, so a replay ends at the same instant and a later host write
cannot be admitted against an earlier one.

**Wakeup causes are recorded.** A deterministic operator deadline (for
example a presence hold timeout) is stored as `TraceCause::Wakeup { operator }`
at the tag where it fired. Replay reconstructs the same wakeup at the exact
recorded tag; the operator state is rebuilt from earlier causes, so the emitted
event and committed state match the original run.

**Why replay applied causes rather than re-scheduling inputs.** Scalar inputs
alone are not enough to reproduce a run. A write emitted after `advance_by`
reached an instant arrives too late to be sorted behind or ahead of a cause that
already committed, even if its declared priority is higher. Re-scheduling that
write with the other causes at the same instant would let priority reorder it
and change every subsequent microstep. The trace therefore stores the tag
`(epoch, logical_ns, microstep)` that actually ran. Replay executes causes in
recorded order at those exact tags; `advance_by` is not used, because the trace,
not the graph's clock declarations, is the source of time.

Handler causes are not written into the trace: they are deterministic
consequences of the event that was recorded, and replaying both would apply each
action twice. The replayed event re-derives them from the same graph state.

**What makes replay valid.** Replay compares the supplied graph with the
recorded artifact and refuses a difference in topology, parameters or operator
versions. The registry still supplies the operator implementations, so the
version strings must resolve to the same behaviour. A tag whose operator faulted
is replayed too: its diagnostic is recorded, the tag is discarded as in the
original run, and replay continues, because the executor remains usable after a
fault (§9).

**What a trace does not capture.** Clock reads, randomness, media, physical
device state and external effect results are outside it. LANGUAGE_SPEC §5 and
§12.5 make replay conditional on captured inputs and deterministic operator
versions, which is the same boundary. Nothing here claims that an effect
performed in the original run is re-performed or rolled back; only the request
and its tag are reproduced.

**Slice-2 limits.** A trace lives in memory as a Rust value tied to `Graph` and
`fugue-ir::Value`. There is no wire encoding, file format, compression or
retention policy yet; those arrive with the host and transport layers, where the
graph digest and operator-version record DESIGN §14 asks for can be pinned
against a deployed artifact rather than this process's in-memory copy.

## 13. Resumable tags

A distributed node cannot run a tag to completion in one call: a consistent
input may still be crossing the wire. The executor therefore exposes the tag
lifecycle as a small state machine, while keeping one tag in flight:

* `begin_initial()` seeds the declared initial state of tag zero and evaluates
  whatever is runnable, but does not commit.
* `begin(tag, writes)` validates a whole batch of local writes — host inputs
  and synthetic resampling sources — applies them together, marks dependants
  dirty and evaluates runnable operators.
* `mark_remote_input(endpoint)` declares an externally driven source as fed by
  the network. A host transaction cannot write that source.
* `apply_remote(endpoint, update)` delivers `Value`, `NoChange` or `Absent` from
  one incoming consistent edge. Duplicates are idempotent; two different
  markers for the same edge and tag are a protocol fault. `NoChange` without a
  committed value, and `Absent` after one, are rejected.
* `is_ready()` means every marked edge has delivered a marker, no operator is
  blocked, and the per-tag evaluation budget has not been exceeded.
* `commit()` publishes the staged tag and queues its effects; `abort()` discards
  the staged writes and effects and leaves committed state untouched.

**Readiness is transitive, not just dirty.** An operator downstream of an
unresolved remote edge is blocked even if it is not dirty yet. Otherwise a local
write could make it run with the producer's old value, stage a provisional
output or effect, and then run again when the remote marker arrives. The
executor computes the downstream closure of every unresolved marked source and
refuses to evaluate anything in it. A dirty operator also waits for every
instantaneous producer that is still dirty; delayed inputs read the previous
commit and never wait.

**Staged inspection.** `staged(endpoint)` is what an outgoing edge would send:
`Value(v)` when this tag staged a replacement, otherwise `NoChange` if the
source has a committed value, otherwise `Absent`. It errors with `NotSettled`
when the producer is still dirty or blocked; sending `NoChange` for a producer
that has not run would be a lie. `is_settled(endpoint)` is the predicate form.

**Ordering and budgets.** A pending tag must increase in `(logical_ns,
microstep)` and stay in the executor's epoch. The per-tag evaluation budget is
carried across every `run_ready` call, so a resumable tag cannot evade it by
arriving in several remote updates. An operator fault, a budget overrun or an
explicit abort discards the whole staged tag; no effect is published before
commit. An abort does not rewind logical time or the microstep counter: the
discarded tag's place is consumed, and any retry must use a later tag.

**Local versus distributed trace.** `fugue-runtime::Trace` remains the local
cause trace; resumable host writes and remote markers are not part of it. The
distributed harness uses `fugue-dist::SimTrace`, which records the commands and
fault-script changes that drove a run and replays them over the deterministic
memory link, comparing both nodes' histories. See `docs/DISTRIBUTED.md` §7. The
planner rejects cross-node delayed edges and clock-triggered operators in
multi-node graphs, so a resumable tag has no distributed clock cause.

## 14. Distributed profile

The implemented two-node profile is documented in `docs/DISTRIBUTED.md`:

* explicit placement splits a graph into per-node plans with synthetic remote
  sources;
* one tag is in flight, sequenced by the coordinator and committed with a
  two-phase protocol;
* consistent edges carry `Value`/`NoChange`/`Absent` markers and block their
  transitive downstream closure until resolved;
* latest edges are depth-1 caches sampled at the next Begin;
* deadlines and the deterministic failure matrix fault the whole epoch;
* QUIC with mutual TLS and a node/revision Hello carries the two-process run.

QUIC link-drop resume, per-edge queue lowering, graph/plan transport,
coordinator failover, regional faulting, wider in-flight windows, distributed
clocks and production PKI remain deferred.

## 15. Events and handlers

An event port has schema `Event<T>` and stores its payload in the same slot
table as a signal. The difference is semantic: writing the port means one
occurrence, while not writing it means no occurrence. Committing the same value
again is still a new occurrence if the operator writes it again; `Event<T>` does
not hold and compare a previous value the way a signal does. Operators that
produce events decide when to write; `demo.changes` is the first such operator.

An `on` handler names an `Event<T>` output endpoint and carries a finite list of
host-input writes. It may bind the occurrence payload:

```fugue
event changed: Event<F64> = demo.changes(level);
on changed(value) {
    out.emit(value);
}
```

The compiler resolves `changed` to its event endpoint and lowers each action to
`HandlerAction { target, arguments }`. A target is
`HandlerActionTarget::Input { endpoint }`, whose single `value` argument is a
constant or event payload; `HandlerActionTarget::Effect { operator, action,
label, fixed }`, a typed effect plan; or the scheduling targets described
below. The handler list is part of `Graph`, so it travels with the graph
artifact. The planner accepts a handler only when its
event and every action target are on the same node; cross-node handlers are not
implemented.

At runtime, `commit_tag` records which handler event slots changed in the tag it
has just committed. It then builds one handler cause per triggered handler. That
cause stages input writes and queues effect actions together, then commits as
the next microstep at the same logical instant. Input writes are visible only
after the event tag has committed, and independent handlers are ordered by their
stable handler id. Effect actions become ordinary `EffectRecord`s with the
target operator, action label, fixed fields and resolved arguments; they do not
invoke native closures.

A handler action may also be `HandlerActionTarget::Schedule { scope, delay,
actions }` or `HandlerActionTarget::CancelScope { scope }`. The runtime stores
future action batches alongside scheduled inputs and waits until logical time
reaches their instant before applying them. A batch scheduled relative to tag
`T` is due at `T + delay`; when due, its nested input writes and effect plans are
applied as an ordinary cause. `CancelScope` removes only pending batches with
the matching scope. It does not roll back committed effects, and an action
already due in the current cause set is not retroactively removed.

The scheduler chooses the earliest of clock ticks, scheduled inputs and pending
action batches. Actions still waiting in the future remain cancellable until
their instant is selected. This is why a stop event at a later tag can cancel
an action that would otherwise run before the next clock tick. Scheduled
batches are recorded in the trace with their scope and replayed at their tags;
cancelled batches never enter the trace.

Source `Sequence` is in `lib/fugue/std/time`. Its `expand` block is elaboration-time:
it takes a `List<Step>`, checks each `Step` record's `at: Duration` and
`action: Action` fields, binds the item under a scoped name, and clones the
body. No runtime loop or list exists. Records and action values are elaboration
values; action targets are resolved when a plan is constructed.

`Sequence` requires `start` and `stop` events and one module instance supplies
both. Every expanded step installs a `start` handler calling
`time::schedule_after(step.at, step.action)`. A separate `start` handler calls
`time::cancel_scope()` first, so a new start cancels the previous invocation
(last-start-wins restart policy) before scheduling its own steps. A `stop`
handler calls `time::cancel_scope()` and leaves committed effects alone.

The independent core constructor `time::Schedule { at, action }` still emits a
direct `ScheduledAction`. It remains useful for one-shot timers and
compile-time-known schedules, but `Sequence` itself now uses runtime start/stop
handlers.

`time::every(period)` adds a timer clock and a `fugue.core.clock_event` operator
with an `OnClock` trigger. It emits `Unit` once per tick. The clock is an
ordinary declared clock, so virtual-time advancement and replay use the same
timer path as other clock-triggered operators. `time::after(delay)` instead
creates a host-driven `Event<Unit>` source and schedules one Unit input action
at the delay. It therefore reuses scheduled actions, not a synthetic periodic
clock.

The handler slice supports constant or event-payload host-input writes and
typed effect actions declared by operator descriptors. Module `state`
declarations lower to private host-driven signal cells; module `on` handlers
can update them with constant `emit` actions. General state expressions,
conditional/stateful operator bodies and handlers with non-constant expressions
remain future work. The implemented subset is covered by
`crates/fugue-runtime/tests/events.rs`, `examples/events.fugue`,
`examples/timer-event.fugue`, `examples/effect-action.fugue` and
`examples/stateful-counter.fugue`.

## 15. Stateful handlers and module state

Module state is no longer a host-driven source input. Each state declaration
has a private cell per module instance with an elaboration initial value;
scalar state also owns its observable output slot. Only handler state actions
of that instance may update it. Updates are staged during the handler tag and
become committed state with that tag's commit. A fault or failed handler
evaluation discards the tag, so neither state nor inputs/effects change.

Handler microsteps run after the event tag that triggered them, in handler
source order, before later causes on the same instant. Declared event priority
is lowered from the event source into the source operator parameter
`priority`; host and UI writes into that source carry it. Handler causes
inherit their event's priority. The executor still orders causes by descending
priority, origin and sequence, with no special case for particular names.

Pure expressions in handlers reuse the bounded pure evaluator. The reactive
profile starts at 10,000 steps, depth 16, 1,000 collection elements and 65,536
bytes per handler; exhaustion returns `E_PURE_BUDGET` with the handler and span
and commits nothing. Lifted pure calls over scalar signals run as pointwise
operators; failures fault and discard the tag, and the graph carries the
checked functions and sources needed to replay them.

## 16. Native pure functions and typed host exports

A graph records native pure requirements separately from checked Fugue source
functions. Before execution, `Executor::new` compares every requirement with
the host `Registry` native functions by name, version, signature and interface
digest; a missing or incompatible function is a contract mismatch and nothing
runs. Replay performs the same check through graph construction.

Native evaluation charges the declared cost to the evaluator step budget,
checks argument and result byte/collection bounds, invokes the trusted wrapper
inside `catch_unwind` where unwinding is available, validates the returned pure
shape and converts failures to `E_NATIVE`/`E_NATIVE_PANIC` faults attached to
the call span. A fault discards its handler or operator tag exactly like a
Fugue pure error. Host-only native functions are rejected in reactive handlers
and lifted operators at compilation; reactive-safe registration is explicit.

Typed host export calls resolve and check signatures once, convert strict Rust
values to pure values, invoke `FunctionEnv::call`, verify the complete result,
and convert it back. Conversion failures include the nested field or index
path. No host fallback runs after a missing package, signature mismatch or
evaluation failure.

## 17. Milestone 15 pure language additions

Integer, enum and string operations are evaluated by the shared bounded
evaluator and obey the same step, depth, collection and byte limits. `match`
checks its scrutinee once and evaluates only the selected arm. Pure tests use
the same checker and evaluator with no executor, clock or host capability.
Timed tests (`using virtual`) instead compile the file graph and run each test
on a fresh deterministic `SimulationSession` with virtual time, in-memory
effects and mock inputs, never physical I/O. Temporal assertions (`assert
eventually within D EXPR;` and `assert always for D EXPR;`) advance the full
interval and evaluate committed output observations at the start and after
every committed tag, including the endpoint; missing committed values never
satisfy either predicate. `fugue test` fails closed on compile diagnostics,
false or failed assertions, runtime faults and pure errors.

## 18. Diagnostics, source locations and recovery

Source metadata on graph items (`OperatorInstance.source`, edge/handler/
structure/state/clock locations and compiled asset spans) is non-semantic and
excluded from deployment revisions and graph equality. Core validation and
planner diagnostics attach the source of their operator/edge/handler; runtime
diagnostics attach the faulting operator or handler source; compiler and
package diagnostics carry a 1-based line/column range with an exclusive end.
Text output keeps stable `error[CODE]: message` lines and adds location/source
context; JSON uses `{severity, code, message, location}`; LSP uses UTF-16 ranges
and contextual file references for locations outside the open document.

Package validators may return an optional `target` (`structure:<id>`,
`asset:<name>`, `operator:<id>`, `edge:<id>`); the host resolves it to source,
falling back to the validated structure/asset or the validator declaration.
Package manifest/lock failures carry their file and location where available.
Pure record fields may declare defaults; omitted constructor fields use the
checked default value.

`parse_with_recovery` recovers at top-level item, module member, function/test/
handler statement, action, test block, match and constructor boundaries, sorts
and de-duplicates syntax errors, and returns the partial AST. Compilation skips
semantic lowering when syntax errors exist; editor symbols, hover and
definition can still use the partial AST, and formatting still rejects invalid
source.
