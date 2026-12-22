# Milestone 13 — Stateful show logic in Fugue

**Status — implemented.** This is the first milestone of the
[roadmap](ROADMAP.md). It lets module handlers compute from their own state and
an event payload, choose between a finite set of authorized actions, and lift
pure functions over signals. The demonstration is an interactive cue player
whose behaviour lives in `lib/fugue/cue` and is driven from the existing UI
server.

**Not in this milestone:** typed Rust/Fugue conversions and native pure
function calls (milestone 14), integer literals, enums, `match`, extra string
built-ins and a Fugue test runner (milestone 15). The cue player uses stable
string IDs and scalar flags (with `F64` cue indices) so it does not need those
features.

## 1. Goals

The milestone must demonstrate:

* a module handler that computes a new state from committed state, the event
  payload and pure package functions;
* atomic state updates: on any type error, budget failure or evaluation error,
  no state changes and no actions are queued;
* structured module state (records of scalar fields) that is private to the
  module instance and cannot be written by the host;
* guarded action blocks that select one of a finite set of actions validated
  and authorized at compile time;
* a declared priority on event sources, so simultaneous events and their
  handlers have a specified, tested order;
* `let y = f(x)` where `f` is a pure package function and `x` and `y` are
  scalar signals, with consistent tags, bounded evaluation and trace replay;
* an interactive `cue::Player`: `go`, `next`, `back`, `jump` and `cancel`,
  with the current cue visible in a UI panel served by `fugue run --serve-ui`;
* one shared scheduling implementation behind `std/time`, `cue` and
  `timeline`, replacing the current repeated `expand` blocks where practical.

## 2. Starting point

Handler and state support is deliberately small:

| Today | Consequence for this milestone |
|---|---|
| Handler action values are a constant or the event payload; no handler locals or expressions | `count.emit(count + 1.0)` fails with `E_UNSUPPORTED_HANDLER_VALUE` |
| Handler targets are a flat list on the IR `Handler`; duplicate targets per handler are rejected | A handler cannot branch between actions |
| Module `state` lowers to a host-driven scalar source input | State is externally writable and cannot be a record |
| `time::after` and `time::every` are the only authored event sources; there is no capability-gated host event input | A UI button can write a signal but cannot raise an event, especially a repeated `Unit` event |
| `priority` is documented for event sources but no compiler path accepts or lowers it | Simultaneous ordering depends on origin and arrival sequence |
| Pure calls on signals are rejected with `E_PURE_TYPE`; `let y = f(x)` only works for elaboration constants | Rules cannot run pointwise on live values |
| Pure values and their evaluator live in `fugue-compiler::pure`, which `fugue-runtime` does not depend on | The runtime cannot evaluate a handler or lifted function today |
| `cue::Player` schedules the whole list on one `go`; `std/time` and `timeline` repeat the same handlers | GO cannot step through cues |

## 3. Design

### 3.1 Handler computation

A handler body may contain immutable `let` bindings before and inside guarded
action blocks. Expressions may read:

* module state as committed when the handler microstep begins;
* the bound event payload, if any;
* elaboration constants and expanded indices;
* pure package functions, evaluated by the one bounded evaluator.

They may not read other graph signals, clocks, randomness, device handles or
perform effects. `count.emit(count + 1.0)` and calls to package pure functions
are valid. Action arguments accept these expressions; action targets remain
statically named or elaboration values.

A handler sees one snapshot of state for its whole evaluation. State changes
are staged and become visible only when the handler microstep commits. A
handler may update a given state variable at most once on any executed path.
Several handlers on one event run in source order in separate microsteps, so
each sees the state committed by the previous handler.

### 3.2 Module state

Module state becomes a private cell per module instance rather than a graph
input. It supports the scalar types already in the graph plus records whose
fields are scalars or nested records. Enums and lists are not required by the
cue package and wait.

* A `state` declaration is an initial value computed at elaboration, as now.
* A scalar state can still feed a module output through an ordinary
  connection; the output observes the committed value.
* Only handler actions of that module instance may update state. The host,
  `--input`, UI commands and scheduled inputs cannot write it.
* An update replaces one whole state value. Field-by-field mutation is not
  added.
* State cannot hold `Action`, `Asset`, functions or opaque handles, so an
  action target can never come from runtime state.

### 3.3 Guarded action blocks

Handlers gain `if`, `else if` and `else` blocks whose branches contain action
statements. The condition is a pure `Bool` expression over handler locals.
Only the selected branch evaluates its action argument expressions and queues
actions. Every branch is still fully type-checked, target-checked and
capability-checked before execution.

Inside a selected branch, `do name;` may execute an elaboration-time `Action`
value, such as a cue's action. Those action plans are finite at elaboration;
runtime code cannot construct a target or action plan. `expand` supplies the
cue list, and guards compare the current cue ID with each cue's stable ID.
This gives finite dispatch without enum patterns, runtime indices or integer
arithmetic from milestone 15.

### 3.4 Same-instant ordering

The existing order is kept: higher declared priority first, then origin, then
sequence within one origin. Handlers caused by an event occurrence run
immediately after that event's tag commits, before later causes on the same
instant. Multiple handlers on one event run in source order.

Declared priority must be implemented, not just documented. Every event source
accepts an integer `priority`, defaulting to 0, and lowers it to the source
operator so host and UI writes carry it. The executor uses that priority for
the event cause and preserves it for the handler microsteps.

The cue package, not the runtime, chooses its ordering. For example, if GO must
take effect before a CANCEL at the same instant so CANCEL can remove what GO
scheduled, GO declares a higher priority. No runtime rule special-cases names
like `go` or `cancel`. Cancellation removes pending uncommitted actions only;
it never rolls back committed state or effects.

### 3.5 Pure calls over signals

`let y = f(x)` where `f` is a checked pure package function and `x` and `y`
are scalar signals lowers to a pointwise pure operator. It evaluates once per
dirty tag with the tag's inputs and writes through normal staging and commit.
A pure call that fails or exhausts a budget faults and discards its tag with a
diagnostic; it produces no partial outputs.

The checked function and its exact package source digest become part of the
graph's function requirement or operator artifact. Replay and deployment
preparation fail closed before execution if the function is missing or its
source differs. Lifted calls stay out of audio callbacks and effect operators.

### 3.6 Cue player

`cue::Cue` and `cue::CueList` keep their records. `cue::Player` becomes a
transport with these inputs:

* `go`: fire the selected cue and advance the selection;
* `next` / `back`: move the selection without firing;
* `jump`: select a cue by stable ID; an unknown ID is ignored;
* `cancel`: clear pending auto-follow work, leaving selection, state and
  committed effects alone.

The selection starts at the first cue, clamps at the ends and becomes empty
after the last cue fires. A `go` with no cue selected does nothing. The player
exposes the current/selected cue ID and whether a cue is selected as output
signals for a UI panel. It takes an `auto_follow: Bool` constructor parameter.
When enabled, firing a cue schedules the following cue at that following cue's
`at` delay; the first cue fires with the GO. Manual navigation or cancel clears
pending auto-follow first so the last command wins. This is a deliberate change
from "one GO schedules the whole list"; update `examples/cue-list.fugue` and
record the old behaviour in the fixture history. `time::Sequence` remains the
general auto-follow schedule.

The panel uses separate capability-gated buttons for discrete commands. A new
host event input is required so repeated presses of the same button are
distinct occurrences even when the payload is unchanged. A proposed form is
`event go: Event<Unit> = host::event(priority: 10) capability "cue.go";`.
Unchanged-command suppression must not apply at the UI boundary.

## 4. Work breakdown and exit criteria

Work in order. Each step leaves existing source packages and examples usable.

| Step | Work | Evidence required before moving on |
|---|---|---|
| 13.1 | Freeze current handler, state, event and cue/timeline/sequence behaviour in fixtures. Specify handler expressions, state commit, guarded blocks, priority lowering, lifting and the new Player transport policy in LANGUAGE_SPEC.md and SEMANTICS.md. Choose the reactive limit profile and measure baseline costs. | Current fixtures pass unchanged; the ordering matrix below has agreed expected results; the deliberate Player change is recorded. |
| 13.2 | Extract the checked pure representation and evaluator below both compiler and runtime without making runtime depend on compiler. Extend parser, formatter, AST and checker for handler `let` locals, pure expression arguments and pure calls; keep the existing host API working. | `count.emit(count + 1.0)` and a package function call work in handlers. Wrong types, unknown names, signal reads and effect calls fail with spans. Existing pure-function tests are unchanged. |
| 13.3 | Replace module state source inputs with private state cells. Support scalar and record state, whole-value updates, state outputs and atomic commit. Reject host writes to state. | A stateful counter increments and replays identically. Structured state updates atomically; failure leaves prior state unchanged; `--input` and UI writes to state are rejected. |
| 13.4 | Add guarded action blocks with pure conditionals and elaboration `Action` dispatch. Store the checked action program in IR handlers with spans; execute only the selected branch. | A fixture selects one of several actions by state or payload. Unselected branch values are not evaluated, including a branch containing a failing call. Every branch still fails check on a bad target or missing capability. |
| 13.5 | Implement declared event-source priority and host event inputs. Ensure handler microsteps follow their event occurrence and preserve order. | The same-instant matrix passes in every arrival order, over trace replay and through UI commands. Replay matches tags, commits, effects and diagnostics. |
| 13.6 | Lower lifted pure scalar functions over signals, including evaluator sharing, graph artifact/digest checks, dirty evaluation, errors and budgets. | Lifted functions keep diamond consistency, fault the whole tag on failure, reject missing or changed source before run/replay and are refused in effect/audio paths. |
| 13.7 | Rewrite `cue::Player` for interactive transport, extract the shared scheduling behaviour used by `std/time`, `cue` and `timeline`, and add a cue console example with an authorized UI panel. | Headless CLI and HTTP UI tests drive go/next/back/jump/cancel, auto-follow and cancel. Every command occurs once, unauthorized commands are rejected, and replay matches. |
| 13.8 | Measure reactive handler costs at empty, typical and budget-boundary inputs; add deterministic regression ceilings and boundary tests. Update package guides, CORE.md, CLI.md and the milestone record. | Release timings are recorded, each budget fails without partial state or actions, and workspace tests, clippy and formatting pass. |

## 5. Execution contract

* Evaluate arguments left to right and only the selected guarded branch. Direct
  and mutual recursion remain rejected.
* Use one bounded evaluator with limits on steps, depth, collection sizes and
  allocated bytes, plus an action bound per handler. Record the chosen
  reactive profile with the timings; `E_PURE_BUDGET` reports the handler and
  source span.
* A failed handler microstep commits no state and queues no state change,
  effect or schedule. It records a diagnostic; the earlier event commit
  remains. The executor stays usable.
* State updates commit with the handler microstep. Effects still queue after
  commit. Replay recomputes the same handler result from recorded causes.
* State, handlers and scheduled actions remain local to one node. Placement
  that would require transferring module state or cross-node handlers remains
  rejected; no distributed state protocol is added.
* Capability checks cover every possible action branch, not only the selected
  one.

## 6. Acceptance matrix

| Input | Expected outcome |
|---|---|
| Handler expression from state and payload | Next state is computed from the committed value; repeated runs and replay give the same state, tags, effects and diagnostics. |
| Handler type error, failed call or exhausted budget | Diagnostic names the handler and span; state, actions and effects are unchanged; later events still work. |
| Structured state record | One update replaces the whole value; unchanged fields are preserved only by constructing them in the expression; state is invisible to host inputs. |
| Guard with several branches | Exactly the selected branch acts. Unselected branches do not evaluate argument expressions or calls; all branches are schema- and capability-checked. |
| Action selected from cue list | Only actions declared in the elaborated list can run, and each runs with its authored captures. Unknown cue ID on jump leaves selection unchanged. |
| GO and CANCEL at one instant | With GO declared higher priority, GO's work is scheduled first and CANCEL removes pending work. With CANCEL first, GO's later work stands. Committed effects and state are never rolled back. |
| Same event, several handlers | Run in source order in separate microsteps; each sees preceding state commits. |
| Lifted pure function | Output updates pointwise with inputs and a diamond publishes no inconsistent value. Failure discards the tag; missing source or changed digest fails before run/replay. |
| Cue transport | First GO fires the first cue; next/back move selection; jump selects by ID; repeated GO fires once per occurrence; end clamping and cancel behave as specified. |
| UI command | A button click is accepted once with its capability, raises one event even for repeated equal Unit payloads, and is rejected without the grant. |
| Workspace regression | Existing examples, source packages, CLI, LSP, distributed rejection paths and audio tests remain green. |

## 7. Verification and costs

Add compiler tests for every new handler and state diagnostic, runtime tests for
state atomicity, guarded branch behavior, ordering and lifting, and CLI tests
for the cue console over virtual time and the live UI server. Keep the pure
function suite and existing cue/timeline fixtures as regression references.

Measure reactive handler evaluation separately from host policy calls. Start
with a smaller proposed profile than the host defaults — 10,000 steps, depth
16, 1,000 collection elements and 65,536 allocated bytes per handler —
adjust it from measured typical and worst-case timings, and record the final
values and fixture sizes with the results. Wall-clock thresholds do not belong
in CI; deterministic budget boundaries do.

## 8. Follow-on work

Milestone 14 uses the shared pure representation to add typed Rust/Fugue
conversions and native pure functions. Milestone 15 adds integer literals,
enums, `match`, string helpers and `fugue test`, letting the cue player and
scheduling package become simpler.

Left out deliberately: recursion, user-defined generics, dynamic topology,
runtime records as graph ports, cross-node state transfer, timeline seek/loop,
live editing and pause/seek of media players.

## 9. Implementation record

| Step | Delivered |
|---|---|
| 13.1 | Specification in LANGUAGE_SPEC.md §14.2 and SEMANTICS.md §15; existing event, cue and timeline fixtures kept as regressions |
| 13.2 | Shared `fugue-pure` evaluator used by compiler and runtime; handler `let` bindings, pure calls and expression action values; `Graph.pure_functions` carries checked bodies |
| 13.3 | Private module state cells with scalar and record support; atomic staged state commit; host/UI writes to state rejected; `Graph.states` |
| 13.4 | Handler `if`/`else if`/`else` guarded action blocks, elaboration `Action` dispatch, whole-branch checking and selected-branch evaluation |
| 13.5 | Declared event priorities on host events, `time::after` and `time::every`; source-ordered handler causes; capability-gated `host::event` inputs |
| 13.6 | Pure function lifting over scalar signals, pointwise graph operators, source-digest graph artifacts, tag-faulting failures |
| 13.7 | Interactive `cue::Player` (`go`, `next`, `back`, `jump`, `cancel`, `auto_follow`), `examples/cue-console.fugue`, `input` UI widget, timeline reuse of `time::Sequence` |
| 13.8 | Budget boundary and atomic-failure tests, release timing harness, documentation |

### Execution and limits

A handler evaluates top-level bindings and pure guards in a bounded `fugue-pure`
environment. Module state is private to the instance and commits with the
handler tag; the event tag that caused the handler remains committed if the
handler fails, but no state, effect, input write or schedule from the failed
handler is kept. `E_HANDLER_FAULT` records the diagnostic and the executor stays
usable. The reactive profile is 10,000 steps, depth 16, 1,000 collection items,
65,536 allocated bytes and at most 256 selected actions per handler. The
expanded handler precheck skips causes that select no actions, so guarded cue
lists do not consume microsteps for non-matching branches.

Handler expressions type-check every branch; unselected branches do not
evaluate calls or argument expressions. Guarded handlers lower to
`HandlerStep` programs; flat handlers keep the earlier action representation.
`expand` indices are `F64` elaboration constants so guards can compare selected
cue indices without introducing integer literals. Timeline players now wrap
`time::Sequence`; the cue player still schedules auto-follow through
`time::schedule_after` and uses last-command-wins scope cancellation.

### Verification and measured costs

Run `cargo test -p fugue-cli` and `cargo test --workspace`. Handler budget
boundaries and atomic rollback are covered by `crates/fugue-cli/tests/handlers.rs`.
Run the ignored release timing harness with:

```sh
cargo test --release -p fugue-cli --test handlers handler_timings -- --ignored --nocapture
```

One Linux release run measured 10,000 handler events (a double pure call, state
arithmetic, two state/output writes and a string local) at 30.7 ms total,
3.07 µs per event. The timing includes the handler precheck and its committed
handler microstep on one thread; wall-clock timings are host dependent. The
budget boundary fixture passes at its smallest sufficient step limit and fails
below it without changing committed state, input outputs or diagnostics.

### Deferred

Recursion, user-defined generics, runtime records as graph ports, cross-node
state transfer, timeline seek/loop, live editing, auto-follow updating the
player's own transport state, and pause/seek of media players.
