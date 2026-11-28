# Core language slice: modules, constructors, actions and time

**Status:** implemented as the Core 0.5 package/module slice. This is still a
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
modules become available as `package::Module` constructors. The CLI exposes this
as `--package NAME=FILE` and supports directory packages such as `--package
std=lib/std`.

Rust-like `use` directives shorten constructor paths:

```fugue
import std;
use std::{Constant, Identity as Id};

let c = Constant { value: 0.5; };
let i = Id { value: c.result; };
```

`use package::*;` imports all module names from a registered package. Duplicate
aliases and unknown targets diagnose during resolution.

### Actions

`action { ... }` captures a finite statement list. In this slice actions support
only deterministic host-input writes:

```fugue
action { rms.emit(0.05); }
```

Actions lower into the same `ScheduledInput` metadata used by the sequence
runner. Other action targets are reported as unsupported rather than silently
ignored.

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
- existing control, audio and CLI tests remain green.

## Deferred

- module `state` and placement propagation;
- package manifests, version pinning and package artifact discovery;
- generic constructors from arbitrary packages;
- action targets beyond deterministic input writes;
- event/state runtime semantics;
- `Stream`/UI/spatial package libraries;
- canonical package manifests and registry introspection.
