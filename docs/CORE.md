# Core language slice: modules, constructors, events, actions and time

**Status:** implemented as the Core 0.5 package/module slice, the FUG-17
presence/simple-light/one-shot abstractions, plus the Core 0.6A
event/handler, Core 0.6B payload/timer, Core 0.6C typed-action, Core 0.6D
scheduled-action, Core 0.6E one-shot/stateful-module, Core 0.6F
compile-time-expansion, Core 0.6G typed-elaboration, Core 0.6H
records/action-value and Core 0.6I runtime-sequence slices. This is still a
subset of the full DESIGN §21 / LANGUAGE_SPEC §14 package model.

## Implemented

### Modules

The parser and compiler accept:

```fugue
module Clamp {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- demo.clamp(value);
}
```

Modules can be parameterized and expanded by a `let` constructor:

```fugue
module Level(initial: F64) {
    signal value: Signal<F64> = initial;
    output result: Signal<F64>;
    result <- value;
}

let c = Level { initial: 0.4; };
let out = demo.inc1(c.result);
```

The module body is expanded in a local symbol scope with stable prefixed IDs.
Input fields become module inputs; parameter fields become compile-time constants;
a connection to an output port becomes the module output. Module ports, duplicate
names and input/parameter arity are validated.

Module body `let`, `signal`, `state` and `on` declarations are expanded. A
module state declaration is a private scalar or record cell per instance,
initialized at elaboration; host inputs and UI commands cannot write it. Handlers
can read committed state, event payloads, elaboration constants and pure
functions, compute `let` bindings and update whole state values with
`state.emit(expression)`. Guarded `if`/`else if`/`else` action blocks check every
branch but evaluate only the selected one; `do name;` dispatches an elaborated
`Action`. Atomic failure leaves state and actions untouched. Conditional/stateful
operator bodies and module placement propagation remain deferred.

Module outputs can project any output port of an instantiated operator, and
handlers can name those dotted module outputs (`on room.enter`). This is how
the `presence` package exposes its `enter` and `leave` events and `present`
signal without special compiler syntax. `lib/fugue/presence` provides
`presence::Presence { sensor, threshold, hold, initially_present }`: entering
is immediate, repeated high readings do not retrigger `enter`, and leaving
waits for `hold` of continuous absence using deterministic logical-time
wakeups. See `lib/fugue/presence/README.md` and `examples/presence.fugue`.
Venue productions can declare a `sensor` role bound to a GPIO/presence sensor
device with `pin` metadata; preflight rejects a missing sensor role before the
show is armed. See `examples/haunted-room.fugue` and
`examples/venue-haunted-room-pi.fugue`.

### Constructors and lists

The parser supports generic construction and finite list literals:

```fugue
import time;

event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step(0s, => { rms.emit(0.05); }),
    ];
};
```

Constructor lookup goes through `PackageRegistry`. The source `lib/fugue/std/time`
package provides:

- `time::Sequence { steps: List<Step>; start: Event<Unit>; stop: Event<Unit>; }`
- `time::Step(Duration, Action)`, the positional constructor function, or
  `time::Step { at: Duration; action: Action; }` for direct initialization

The core `time` package also retains the lower-level
`time::Schedule { at: Duration; action: Action; }` constructor for directly
scheduled finite actions.

Unknown constructors diagnose with `E_UNKNOWN_CONSTRUCTOR`. Source packages can
be registered with `PackageRegistry::register_source_package`; imported package
modules become available as `package::Module` constructors. The CLI resolves
them from `fugue.toml` manifests or explicit `--package NAME=FILE|DIR`
overrides.

Rust-like `use` directives shorten constructor paths:

```fugue
import std;
use std::{Constant, Identity as Id};

let c = Constant { value: 0.5; };
let i = Id { value: c.result; };
```

`use package::*;` imports all module and record names from a registered
package. Duplicate aliases and unknown targets diagnose during resolution.
For example:

```fugue
import time;
use time::{Sequence, Step};

let motion = Sequence {
    start: start;
    stop: stop;
    steps: [Step(0s, => { marker.emit(1.0); })];
};
```

### Package manifests

Source packages use `fugue.toml`:

```toml
[package]
name = "std"
version = "0.1.0"
language = "0.4"
description = "Fugue standard library"

[exports]
modules = ["signal"]
```

The resolver loads `lib/fugue/std/fugue.toml` automatically when it is found from the
working directory or the source file's directory. `--package-root DIR` scans
package directories, and `--package NAME=FILE|DIR` is the explicit override.
Modules listed under `[exports]` are parsed into the package; when the list is
absent, sorted `.fugue` files are used. Manifests carry semver versions and
optional `[dependencies]`; `fugue lock` pins the resolved package versions and
relative sources in `fugue.lock`. Package digests remain deferred.

Manifests may also declare domain validators:

```toml
[[validators]]
name = "scene.hierarchy"
schema = "spatial::Scene"
function = "validate_scene"
order = 10
```

A validator names a package pure function and optionally a structural schema
and asset kind. The host loads declarations in the manifest, checks their
signatures against the `check` package context records (`Descriptor`,
`GraphSummary`, `Diagnostic`), and runs them in deterministic order. Schema
validators receive the typed descriptor payload plus the descriptor identity and
read-only graph summary; graph-wide validators receive the summary alone. Asset
preparation remains in Rust and enters pure code only as typed immutable
records. Declared validators fail closed on missing functions, signature or
result mismatches and exhausted budgets. Core `fugue_ir::validate` still runs
whatever validators report, and validators cannot mutate the graph or grant
capabilities. Users override a built-in rule set with package selection or add
house rules in another package.

### Events and handlers

An `event` binding instantiates an operator whose output is `Event<T>`:

```fugue
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = demo.changes(level);
signal out: Signal<F64> = 0.0;
let result = demo.clamp(out);

on changed(value) {
    out.emit(value);
}
```

`demo.changes` emits one event when its input value changes. The optional
handler binding captures the event payload; handler expressions may also use
state, `let` locals, elaboration constants and pure package functions. The
handler runs after the event's tag commits and writes the host input `out` in a
following microstep. Payload slots retain the last value like signals, but a tag
that does not write the event port is `NoChange`, not a second occurrence.

Event sources accept an integer `priority` named argument (higher runs first,
default 0). `host::event(priority: N)` is a capability-gated host event input
used by UI commands; repeated equal `Unit` commands are distinct occurrences.
Handlers triggered by one event run in source order in separate microsteps.

`time::every` is a second event source:

```fugue
event beat: Event<Unit> = time::every(500ms);
```

It creates a timer clock and a clock-triggered event operator. `fugue run`
advances to timer events only when an explicit `--advance` is supplied.
`examples/events.fugue` and `examples/timer-event.fugue` are the executable
examples.

`time::after(delay)` is a one-shot timer event source. It creates an externally
driven event source and one scheduled Unit write at the delay, so it uses the
same deterministic sequence-action path as other scheduled actions.
`examples/stateful-counter.fugue` combines `time::after` with a stateful module.

### Records and action values

Elaboration records are declared at top level:

```fugue
record Step {
    at: Duration;
    action: Action;
}
```

Records can be used in `List<T>` parameters, nested fields and `expand` items.
Action values are finite plans, not runtime closures:

```fugue
let stop = => {
    fixture.set(level: 0.0);
};

on go {
    do stop;
}
```

Records, lists and action values are elaboration-only. They are rejected as
signal/event/port payloads. Runtime records and runtime action values remain
deferred. Record fields may declare defaults (`pin: String = "";`), and structure
record fields may use `Option<T>` with `None`/`Some(value)`; a direct value in an
`Option` field is accepted as `Some(value)`. Omitted fields with defaults are
filled during elaboration, which keeps existing venue fixture documents valid
while new hardware kinds omit fixture-only fields.

### Structural expansion

Modules can unroll a finite compile-time list inside the module body:

```fugue
module Sequence(steps: List<Step>) {
    input start: Event<Unit>;
    input stop: Event<Unit>;

    on start {
        time::cancel_scope();
    }

    expand (index, step) in steps {
        on start {
            time::schedule_after(delay: step.at, action: step.action);
        }
    }

    on stop {
        time::cancel_scope();
    }
}
```

`expand` is elaboration-time only: it clones the body once per list element,
with a scoped `__stepN` identity suffix and an optional `F64` numeric index
constant.
Each `time::Step` supplies `at: Duration` and `action: Action` fields. The
constructor call `time::Step(0s, => { ... })` is positional only; use
`time::Step { at: 0s; action: => { ... }; }` when field names are needed. Both
forms are checked as elaboration values before expansion. `List<Step>` is a compile-time
type, not a wire type. Lists cannot depend on signals, events or other runtime
values, and runtime collection changes cannot create topology.

`time::schedule_after(delay, action)` queues a finite action batch relative to
the current tag. `time::cancel_scope()` removes pending actions belonging to
the current module instance. The source `Sequence` uses both: a `start` event
schedules every step relative to that start, a second `start` cancels the
previous invocation, and `stop` cancels only pending work. Actions already
committed are not rolled back.

A handler may also issue a typed effect action. Operators publish named actions
with parameter schemas and fixed payload fields; `demo.command` exposes
`set(level: F64)`:

```fugue
let fixture = demo.command();
on go {
    fixture.set(level: 255);
}
```

The action lowers to a finite `HandlerActionTarget::Effect` plan with an effect
label, fixed payload and typed captures. The runtime resolves constants or the
event payload after commit and queues an ordinary `EffectRecord`; it does not
call a native closure. `audio.player` also exposes `play()`, `trigger()` and
`pause()`. `play()` and `trigger()` are one-shot triggers fixed to `play: true`
and `restart: true`: the engine rewinds that player to frame zero on every
invocation, so re-entry and repeated triggers restart the sound from the start.
Each player keeps independent position and multiple players are supported;
`pause()` sets `play: false` without restarting. Both handler and sequence
effect actions are supported. `let y = f(x)` with a
checked pure package function `f` and scalar signals lifts to a pointwise pure
operator; the graph carries the checked function and source digest so replay and
deployment fail closed. `examples/effect-action.fugue` is the executable
example.

### Structural descriptors

A `structure` declaration carries a typed elaboration value as semantic graph
metadata. It is not an executable operator and it cannot be used as a signal:

```fugue
record Scene {
    name: String;
    points: List<Point>;
}

structure stage: Scene = Scene {
    name: "stage";
    points: [
        Point { x: 0.0; y: 0.0; },
    ];
};
```

The value is type-checked through the existing record/list elaboration path and
lowered to `Graph.structures` as a `StructureValue` tree. Structure ids and
schemas are validated by the core graph. Domain validators for scene, UI panel
and lighting patch descriptors are declared by source packages and invoked by
the shared host validator runner; their descriptor payloads are converted to the
schema's typed package record, while descriptor shape/decoding failures are
reported by the host before policy evaluation. Structures participate in the
deployment revision and are excluded from executable scheduling.

### Script records and Downstage

Downstage 1.0 (`.ds`) replaces Fountain as the supported script document format
(milestone 20 contract: [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) §17.1). Scripts are
data, not executable source: canonical `.ds` text is projected into a flat
`script::Script` list of anchorable elements while `lib/fugue/script` keeps
score validation and revision reconciliation. The native `fugue-lang-script` adapter
uses published `downstage-syntax`/`downstage-script` crates; only the CLI/import
layer depends on `downstage-import`/`downstage-render`.

The projection maps Downstage acts, scenes, headings, dialogue, standalone stage
directions (`action`), callouts, song containers and prose to elements in
document order, with parent links, play titles and 1-based source locations.
Comments, page breaks, metadata, cast entries, annotations, parentheticals and
inline formatting remain in `.ds`. Stable IDs keep the existing FNV-1a
`kind`/`speaker`/`text` scheme with document-wide occurrence suffixes.

`script::Element` gains defaulted `column`, `end_line`, `end_column` and `play`
fields; `script::Diagnostic` gains defaulted `severity`, `element` and source
location fields so existing `{code, message}` literals remain valid. Parsed
elements fill start and exclusive-end locations from Downstage spans. Downstage
`DS*` parse/validation diagnostics and `IMPORT_*` findings preserve codes,
severity, messages and order in the milestone-19 diagnostic envelope; import
locators remain provenance and are never converted into line/column positions.
A native module named `downstage` exposes pure parse/validate/projection calls
to packages without host I/O and is declared through `[native]` so missing or
mismatched modules fail closed. Frozen fixtures live under
`fixtures/scripts/` and include valid, body-only, prose, multi-play, diagnostic
and import cases plus a public-domain play excerpt.

Direct `.ds` script assets and show-graph score binding are deferred to a later
milestone; Downstage M2 HTML/EPUB export and out-of-scope PDF remain outside this
integration.

### Scalar expressions

The compiler lowers scalar arithmetic expressions for `F64` (and constant
`I64`) values:

```fugue
signal base: Signal<F64> = 2.0;
signal result: Signal<F64> = (base * 3.0) + 1.0;
signal angle: Signal<F64> = math.atan2(1.0, 0.0);
```

Binary `+`, `-`, `*`, `/` and unary `-` become pure `math` operators with stable
generated ids. Constant subexpressions fold before lowering. The `math` package
provides `sin`, `cos`, `atan2`, `sqrt`, `abs` and `clamp` primitives. Arithmetic
on non-`F64` types is diagnosed rather than coerced; duration and general unit
algebra remain deferred.

### Actions

`=> { ... }` captures a finite statement list. In this slice actions support
deterministic host-input writes and typed effect actions:

```fugue
=> { rms.emit(0.05); }
```

Handlers become `Graph.handlers` entries executed by the runtime. A handler
action plan is a host-input write or a named effect action declared by an
operator. A handler may also schedule a nested batch with
`time::schedule_after(delay, action)` or cancel a module instance's pending
batch with `time::cancel_scope()`.

`time::Schedule` still lowers directly into `ScheduledAction` metadata for
one-shot timers and direct schedules. Scheduled actions and handler actions
share the same plan and apply at their relative instant; effect actions queue an
`EffectRecord` after that tag commits.

### Stdlib time

`lib/fugue/std/time` is a source package. Its `Sequence` module is the user-facing
constructor; `expand` unrolls the step list into per-step `start` handlers and
the runtime schedules each action with `time::schedule_after`. Starting again
cancels the previous invocation; `stop` cancels pending actions for that
instance. `time::Step` is a source record in this package. Use `import time;`
before `time::Sequence`, and supply both event fields.

`fugue run` turns their actions into scheduled input writes or effect plans, and
auto-advances to the last scheduled input when no explicit `--advance` is
supplied. Use an explicit stop event or `--advance` for sequences that should
not run to their final start/stop timer.

The old `sequence ... at ...` syntax is removed. Its diagnostic points users at
`time::Sequence`.

### Timed behavioural tests

`fugue test` keeps pure `test "name" { ... }` blocks unchanged and adds timed
tests with an explicit virtual context:

```fugue
test "second effect fires at exactly five seconds" using virtual {
    emit start;
    advance 1s;
    assert effects count == 1;
    assert effects order == ["demo.command"];
    assert no effects during 3999ms;
    advance 1ms;
    assert effects count == 2;
}
```

Each timed test compiles the file's graph and runs on a fresh
`fugue_host::session::SimulationSession` with virtual time, in-memory effects and
mock input capabilities. It never sleeps, opens sockets, audio or devices.
Statements are `emit NAME;` / `emit NAME = EXPR;`, `advance DURATION;`,
`assert EXPR;` over committed output ports at the current instant,
`assert effects count <op> N;`, `assert effects order == ["label", ...];`,
`assert no effects during DURATION;`, `assert eventually within DURATION EXPR;`
and `assert always for DURATION EXPR;`. `no effects during` advances by the
interval and fails on any committed effect in it (inclusive). `eventually
within` advances the full interval and succeeds if `EXPR` held at the start or
after any committed observation, while `always for` fails at the first
violating or missing observation, including endpoints. Missing committed values
never satisfy either temporal predicate. Output ports are named `instance.port`
or a unique single-output `instance`. Values and durations support scalar pure
expressions and literals; a missing committed value fails rather than passing.
Text failures include the source span (`file:line:column`) and a trace excerpt
of recent trace events and effect tags; `--json` includes per-test spans,
messages and trace excerpts. `examples/timed-tests.fugue` covers five-second
firing, cancellation on an early leave, and committed value observation;
`examples/temporal-tests.fugue` covers `eventually within` and `always for`.

## Acceptance

- compiler tests cover module validation, module expansion, constructors, lists,
  actions and duplicate diagnostics;
- `examples/audio-player.fugue` and `examples/sequence-look.fugue` use
  `time::Sequence`;
- `fugue run --virtual` executes the time sequence deterministically;
- `examples/events.fugue` runs a payload-carrying event and handler;
- `examples/timer-event.fugue` runs a periodic event source under virtual time;
- `examples/effect-action.fugue` lowers a typed handler action to an effect plan;
- `examples/sequence-action.fugue` schedules typed effect actions;
- `examples/sequence-cancel.fugue` stops before later steps and leaves no trace
  of the cancelled actions;
- `examples/stateful-counter.fugue` runs a one-shot timer through module state;
- `examples/presence.fugue` exercises enter/leave events, hold time and
  repeated readings; `examples/simple-lights.fugue` drives role-bound
  `DimmableLight`/`RgbLight`; `examples/one-shot-sound.fugue` restarts thunder
  on re-entry;
- `examples/pure-tests.fugue` runs pure tests through `fugue test`; integer
  literals, enums/`match`, string built-ins and script package validation and
  reconciliation use the shared bounded evaluator;
- `examples/timed-tests.fugue` runs timed behavioural tests through
  `fugue test`: the second effect fires at exactly five seconds, leaving at two
  seconds cancels it, and committed values are asserted at instants; broken
  timing fails with a source span and trace excerpt without physical I/O;
- `examples/temporal-tests.fugue` runs `eventually within` and `always for`
  assertions over committed observations, including inclusive endpoints and
  missing-value failure;
- `examples/native-semver.fugue` calls a registered native pure function wrapping
  the crates.io `semver` crate; typed `FugueValue` conversions and export handles
  replace the venue/rehearsal handwritten adapters;
- `examples/cue-console.fugue` drives the interactive `cue::Player` through
  authorized UI commands and host events;
- `tests/handlers.rs` checks atomic budget boundaries and records timings;
- `fixtures/scripts/` freezes Downstage 1.0 valid, body-only, prose, multi-play,
  diagnostic and import fixtures plus a public-domain play excerpt for
  milestone 20;
- source metadata tests cover main-file and package-file ranges, compiler/
  validator/package locations, and multi-error parser recovery with partial AST;
  CLI text/JSON and LSP tests cover exact ranges and contextual file details;
- existing control, audio and CLI tests remain green.

### Diagnostics and source locations

Source spans on graph items are non-semantic metadata. `OperatorInstance`,
edges, handlers, structures, state/clock declarations and compiled assets record
a 1-based start/end location with an exclusive end; generated items inherit
their originating expression's span, while fully synthetic items carry none. Compiler, planner,
runtime, validator and package diagnostics use those locations in text, JSON
and LSP output without changing stable codes, messages or ordering. Package
validators may set `check::Diagnostic.target` to `structure:<id>`,
`asset:<name>`, `operator:<id>` or `edge:<id>`; empty or unresolved targets
fall back to the validated structure/asset or the validator declaration.

`parse_with_recovery` recovers at top-level item, module member, function/test/
handler statement, action and test block boundaries and returns a partial AST
plus all syntax errors in source order. Syntax errors suppress semantic
lowering, while editor features may still use the partial AST; the formatter
continues to reject invalid source.

## Deferred

- conditional/stateful operator bodies and placement propagation;
- package digests, registry-backed artifact discovery and resolving multiple
  versions of one package name in a single compilation;
- generic constructors from arbitrary packages;
- runtime records as graph ports, auto-follow state updates, and runtime action
  values;
- `.ds` script assets in show graphs and score-anchor binding against prepared
  script assets; Downstage HTML/EPUB export (upstream M2) and PDF;
- `Stream`/UI/spatial package libraries;
- native package manifests and registry-backed package artifacts; native pure
  functions are statically registered and `fugue-lang` still provides the demo
  registry (Cargo-backed host packages are milestone 16).

## Native host modules

`fugue-lang-sdk` native modules declare a name, version, provided operator/action/
asset/pure interfaces and a deterministic interface digest. `fugue-lang-host` is the
reusable command host; the `fugue` binary registers the built-in modules.
Package manifests may require modules with `[native]`, validated before
elaboration. Native requirements are recorded in graph/deployment artifacts and
checked before execution, replay and distributed preparation.
