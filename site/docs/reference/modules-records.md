---
title: Modules, records, lists and enums
slug: /reference/modules-records/
sidebar_label: Modules, records, lists and enums
sidebar_position: 7
---

# Modules, records, lists and enums

Fugue composes graphs with modules and elaborates typed data with records,
enums, lists, pure functions and structural descriptors. These are the
implemented composition facilities; user-defined generics, recursion and
runtime-created topology are not part of this profile.

## Modules

A module is a reusable graph template with typed parameters, input and output
ports, and optional private state and handlers:

```text
module Name(parameter: Type, ...) {
    input port: Signal<T> / Event<T>;
    output port: Signal<T> / Event<T>;
    state cell: Type = constant;
    ... declarations, bindings, connections and handlers ...
}
```

Instantiate it with a constructor and name the instance:

```fugue
module Level(initial: F64) {
    signal value: Signal<F64> = initial;
    output result: Signal<F64>;
    result <- value;
}

node foh;
let c = Level { initial: 0.4; };
let out = demo.clamp(c.result);
```

- `module Level(initial: F64)` declares a compile-time parameter. Parameters are
  supplied in the constructor (`initial: 0.4;`) and substituted during
  elaboration.
- `input` ports become instance inputs; `output` ports become instance outputs
  read with `instance.port`. A connection to an output port (`result <- ...;`)
  exposes one of the module's graph outputs.
- Module bodies are expanded in a local symbol scope with stable prefixed
  identity. Duplicate names, missing input/parameter arguments and wrong arity
  are diagnosed. Module parameters are immutable pure locals in state
  initializers and handler expressions, so a list parameter can drive a lookup
  table defined by a show package.
- Implemented module members include `input`, `output`, `state`, `let`,
  `signal`, `event`, `on`, `expand` and nested bindings/connections. Module
  placement propagation and conditional runtime topology are not implemented.
- A module state cell is private per instance; module handlers update it with
  `state.emit(...)` and it can feed an output signal. See
  [Events, handlers, actions and state](/reference/events-handlers/).

## `expand` and lists

`expand` unrolls a finite elaboration-time list inside a module:

```fugue
record Entry {
    value: F64;
}

module Fanout(entries: List<Entry>) {
    input value: Signal<F64>;
    output result: Signal<F64>;

    expand (index, entry) in entries {
        let scaled = demo.clamp(value);
    }

    result <- value;
}

signal level: Signal<F64> = 0.0;
let fanout = Fanout {
    value: level;
    entries: [Entry { value: 0.1; }];
};
let out = demo.clamp(fanout.result);
```

- Forms are `expand (index, item) in list { ... }` and `expand item in list { ... }`.
  The optional first binding is a numeric index constant; the second is the
  element value.
- The list must be an elaboration-time `List<T>`. It cannot depend on signals,
  events or other runtime values.
- The body is cloned once per element with scoped identities. Body members are
  type-checked and can include nested `expand` blocks, handlers, bindings and
  connections.
- `List<T>` is a compile-time type, not a wire type. Lists are used by
  constructors and `expand`; runtime collection updates cannot create graph
  topology.

## Records and enums

Records are top-level named-field types. Fields end with `;` and may declare a
default with `= expression`:

```fugue
record Thresholds {
    low: F64;
    high: F64 = 0.8;
}
```

Enums have unit variants or named-field variants:

```fugue
enum Outcome {
    Idle,
    Active { level: F64; },
}

fn level_for(outcome: Outcome) -> F64 {
    match outcome {
        Outcome::Idle => 0.0,
        Outcome::Active { level } => level,
    }
}

test "match selects the active level" {
    level_for(Outcome::Active { level: 0.4; }) == 0.4
}
```

- Construct records with `Record { field: value; ...; }`; omitted fields with
  defaults use their default values.
- Construct enum variants with `Enum::Variant` or
  `Enum::Variant { field: value; ...; }`.
- `match` is an expression. Each arm destructures a variant; all variants must
  be covered and only the selected arm evaluates. Missing or duplicate arms
  report `E_PURE_MATCH`.
- `match` also accepts scalar scrutinees of type `Bool`, `I64`, `F64`,
  `String` or `Duration`. Scalar arms use literal patterns or `_`; the literal
  must have the same type as the scrutinee, a `_` arm is required for
  exhaustiveness, and duplicate literal arms report `E_PURE_MATCH`:

```fugue
fn cue_label(cue: I64) -> String {
    match cue {
        0 => "preshow",
        1 => "curtain",
        _ => "other",
    }
}
```
- `Option<T>` values use `None` and `Some(value)`. In pure code a field declared
  as `Option<T>` requires `Some(value)` or `None`; `None` needs an expected
  `Option` type. Structure elaboration also accepts a direct value in an
  `Option` field as `Some(value)`.
- `Result<T, E>` values use `Ok(value)` and `Err(value)`.

## Constants

Top-level `const` declarations bind immutable elaboration-time values. They are
usable from pure functions, handler expressions, module parameters, signal
initializers and `structure` values:

```fugue
record Look {
    wash: F64;
}

const PRESHOW: Look = Look { wash: 0.05; };
const LOOKS: List<Look> = [
    PRESHOW,
    Look { wash: 0.45; },
];
const START: F64 = 0.05;

fn look(cue: I64) -> Look {
    list.get_or(LOOKS, cue, PRESHOW)
}
```

Constants are evaluated once during checking. They cannot call graph operators,
clocks or effects; recursive constant definitions report `E_PURE_RECURSION` and
type mismatches report `E_PURE_TYPE`. A constant used by a checked function is
embedded in the graph's checked-function body and participates in deployment
digests.

## Structures

A `structure` declaration attaches a typed elaboration value to the graph as a
structural descriptor. It is included in the graph's structures and deployment
revision and checked by package validators, but it is not an executable
operator and cannot be used as a signal.

```fugue
record Point {
    x: F64;
    y: F64;
}

record Scene {
    name: String;
    points: List<Point>;
}

structure stage: Scene = Scene {
    name: "stage";
    points: [
        Point { x: 0.0; y: 0.0; },
        Point { x: 2.0; y: 3.0; },
    ];
};
```

Structure values pass through the same record/list elaboration checks as
other elaboration values. Domain validators in source packages can inspect
structure descriptors and report diagnostics; core graph validation always
runs as well. See
[Packages, validators and native modules](/reference/packages/).

## Constructors

Constructor lookup goes through the package registry:

- Records, enums, modules and package-specific constructors use
  `Path { field: value; ...; }`, for example `time::Step { at: 0s; action: ... }`.
- Some constructors also publish a positional call form, such as
  `time::Step(0s, => { ... })`. Field-name construction is available when names
  are needed.
- Unknown constructors report `E_UNKNOWN_CONSTRUCTOR`; missing required fields
  and duplicate or unknown fields are diagnosed during elaboration.
- Elaboration-time records, lists and actions are rejected as signal, event or
  port payloads. Runtime records and runtime action values are not implemented.

The pure-function and action-expression rules are in
[Expressions and calls](/reference/expressions/) and
[Events, handlers, actions and state](/reference/events-handlers/).
