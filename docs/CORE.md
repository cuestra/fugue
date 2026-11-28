# Core language slice: modules, constructors, events, actions and time

**Status:** implemented as the Core 0.5 package/module slice plus the Core 0.6A
event/handler slice. This is still a subset of the full DESIGN §21 /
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

Module body `let` and `signal` declarations are expanded. Module `state` remains
deferred. Module placement is not yet propagated to generated operators.

### Constructors and lists

The parser supports generic construction and finite list literals:

```fugue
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

on changed {
    out.emit(1.0);
}
```

`demo.changes` emits one event when its input value changes. The handler runs
after the event's tag commits and writes the host input `out` in a following
microstep. Event payloads are stored like signal payloads but do not hold a
previous value: a tag that does not write the event port is `NoChange`, not a
second occurrence.

The first handler slice accepts only `<host-input>.emit(constant)` actions.
Event-payload capture, non-constant action expressions and handlers inside
modules remain deferred. `examples/events.fugue` is the executable example.

### Actions

`action { ... }` captures a finite statement list. In this slice actions support
only deterministic host-input writes:

```fugue
action { rms.emit(0.05); }
```

Sequence actions lower into `ScheduledInput` metadata; handler actions become
`Graph.handlers` entries executed by the runtime. Other action targets are
reported as unsupported rather than silently ignored.

### Stdlib time

`time::Sequence` and `time::Step` are the first standard-library constructors.
`fugue run` turns their actions into scheduled input writes, and auto-advances
to the last step when no explicit `--advance` is supplied.

The old `sequence ... at ...` syntax is removed. Its diagnostic points users at
`time::Sequence`.

## Acceptance

- compiler tests cover module validation, module expansion, constructors, lists,
  actions and duplicate diagnostics;
- `examples/audio-player.fugue` and `examples/sequence-look.fugue` use
  `time::Sequence`;
- `fugue run --virtual` executes the time sequence deterministically;
- `examples/events.fugue` runs an event source and handler under virtual time;
- existing control, audio and CLI tests remain green.

## Deferred

- module state, stateful-module runtime semantics and placement propagation;
- version pinning, dependency resolution, package digests and package artifact
  discovery;
- generic constructors from arbitrary packages;
- action targets beyond deterministic input writes;
- event-payload capture, non-constant handler expressions and module handlers;
- `Stream`/UI/spatial package libraries;
- registry introspection and native package manifests.
