# Core language slice: modules, constructors, events, actions and time

**Status:** implemented as the Core 0.5 package/module slice plus the Core 0.6A
event/handler, Core 0.6B payload/timer, Core 0.6C typed-action, Core 0.6D
scheduled-action, Core 0.6E one-shot/stateful-module, Core 0.6F
compile-time-expansion, Core 0.6G typed-elaboration and Core 0.6H
records/action-value slices. This is still a subset of the full DESIGN §21 /
LANGUAGE_SPEC §14 package model.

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
module state declaration lowers to a private host-driven signal cell with its
initial value; a module handler can update it with `state.emit(constant)`. More
general state expressions, conditional/stateful operator bodies and module
placement propagation remain deferred.

### Constructors and lists

The parser supports generic construction and finite list literals:

```fugue
import time;

let look = time::Sequence {
    steps: [
        time::Step {
            at: 0s;
            action: action { rms.emit(0.05); };
        },
    ];
};
```

Constructor lookup goes through `PackageRegistry`. The built-in `time` package
registers:

- `time::Sequence { steps: [...] }`
- `time::Step { at: Duration; action: Action; }`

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

`use package::*;` imports all module names from a registered package. Duplicate
aliases and unknown targets diagnose during resolution.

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

The resolver loads `lib/std/fugue.toml` automatically when it is found from the
working directory or the source file's directory. `--package-root DIR` scans
package directories, and `--package NAME=FILE|DIR` is the explicit override.
Modules listed under `[exports]` are parsed into the package; when the list is
absent, sorted `.fugue` files are used. Version pinning, dependency resolution
and package digests remain deferred.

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
handler binding captures the event payload; an action value may be the payload
or an elaboration-time constant. The handler runs after the event's tag
commits and writes the host input `out` in a following microstep. Payload slots
retain the last value like signals, but a tag that does not write the event port
is `NoChange`, not a second occurrence.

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
let stop = action {
    fixture.set(level: 0.0);
};

on go {
    do stop;
}
```

Records, lists and action values are elaboration-only. They are rejected as
signal/event/port payloads. Runtime records and runtime action values remain
deferred.

### Structural expansion

Modules can unroll a finite compile-time list inside the module body:

```fugue
module Sequence(steps: List<Step>) {
    expand (index, step) in steps {
        let scheduled = time::Schedule {
            at: step.at;
            action: step.action;
        };
    }
}
```

`expand` is elaboration-time only: it clones the body once per list element,
with a scoped `__stepN` identity suffix and an optional numeric index constant.
Each `time::Step` supplies `at: Duration` and `action: Action` fields; both are
checked as elaboration values before expansion. `List<Step>` is a compile-time
type, not a wire type. Lists cannot depend on signals, events or other runtime
values, and runtime collection changes cannot create topology. General
compile-time record types remain deferred.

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
call a native closure. `audio.player` also exposes `play()` and `pause()`.
Both handler and sequence effect actions are supported. Non-constant general
action expressions and module handlers remain deferred.
`examples/effect-action.fugue` is the executable example.

### Actions

`action { ... }` captures a finite statement list. In this slice actions support
only deterministic host-input writes:

```fugue
action { rms.emit(0.05); }
```

Sequence actions lower into `ScheduledAction` metadata; handler actions become
`Graph.handlers` entries executed by the runtime. Both use the same action plan:
a host-input write or a named effect action declared by an operator. Scheduled
actions are applied at their relative instant, and effect actions queue an
`EffectRecord` after that tag commits.

### Stdlib time

`lib/std/time` is a source package. Its `Sequence` module is the user-facing
constructor; `expand` unrolls the step list and the core `time::Schedule`
constructor records each scheduled action. `time::Step` is a source record in
this package. Use `import time;` before `time::Sequence`.

`fugue run` turns their actions into scheduled input writes or effect plans, and
auto-advances to the last step when no explicit `--advance` is supplied.

The old `sequence ... at ...` syntax is removed. Its diagnostic points users at
`time::Sequence`.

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
- `examples/stateful-counter.fugue` runs a one-shot timer through module state;
- existing control, audio and CLI tests remain green.

## Deferred

- general state expressions, conditional/stateful operator bodies and placement
  propagation;
- version pinning, dependency resolution, package digests and package artifact
  discovery;
- generic constructors from arbitrary packages;
- non-constant general handler expressions, general compile-time records and
  module handlers;
- `Stream`/UI/spatial package libraries;
- registry introspection and native package manifests.
