# Core language slice: modules, constructors, actions and time

**Status:** implemented as a first core/package slice. This is intentionally
smaller than the full DESIGN §21 / LANGUAGE_SPEC §14 package model.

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

A zero-parameter module can be expanded by a `let` constructor:

```fugue
let c = Clamp { value: level; };
let out = demo.inc1(c.result);
```

The module body is expanded in a local symbol scope. Input fields become the
module inputs; a connection to an output port becomes the module output. Module
ports and duplicate names are validated.

Current limits:

- compile-time module parameters are parsed but not expanded;
- module body `let`/`signal`/`state` declarations are not expanded yet;
- module bodies are currently connection-only;
- module placement is not propagated to generated operators.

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

The only registered constructor family in this slice is:

- `time::Sequence { steps: [...] }`
- `time::Step { at: Duration; action: Action; }`

Unknown constructors diagnose with `E_UNKNOWN_CONSTRUCTOR`.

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

The old `sequence ... at ...` syntax remains temporarily as a compatibility
form, but new examples use `time::Sequence`.

## Acceptance

- compiler tests cover module validation, module expansion, constructors, lists,
  actions and duplicate diagnostics;
- `examples/audio-player.fugue` and `examples/sequence-look.fugue` use
  `time::Sequence`;
- `fugue run --virtual` executes the time sequence deterministically;
- existing control, audio and CLI tests remain green.

## Deferred

- parameterized module expansion;
- module `let`/`signal`/`state` body expansion;
- generic constructors from arbitrary packages;
- action targets beyond deterministic input writes;
- event/state runtime semantics;
- `Stream`/UI/spatial package libraries;
- canonical package manifests and registry introspection.
