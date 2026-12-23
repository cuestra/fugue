---
title: Types and values
slug: /reference/types/
sidebar_label: Types and values
sidebar_position: 4
---

# Types and values

Fugue is statically typed. This page lists the scalar runtime types, the two
reactive wrappers `Signal<T>` and `Event<T>`, assets, and the types used only
during elaboration or pure evaluation.

## Scalar types

| Type | Literals and use |
| --- | --- |
| `Bool` | `true`, `false` |
| `I64` | Integer literals without a decimal point, such as `42`; integer arithmetic and comparisons in pure expressions |
| `F64` | Decimal literals, such as `0.0`, `0.5`, `2.0`; signal arithmetic is `F64` |
| `String` | Double-quoted strings with `\n`, `\t`, `\r`, `\"` and `\\` escapes |
| `Unit` | `()`; the payload of an event or signal with no meaningful value |
| `Duration` | Time literals with a unit; `500ms`, `2s` in lowered source |

Numeric literals without a decimal point are `I64` in pure expressions;
literals with a decimal point are `F64`. There is no implicit numeric
conversion in pure code: use `number.from_f64` and `number.to_f64` explicitly.
Integer overflow, division by zero and invalid conversions produce
`E_PURE_ARITHMETIC`.

Duration literals in lowered source support `ms` and `s`. Virtual test
statements also accept `ns` and `us` for `advance` and assertion intervals.
General unit algebra (`dB`, `m`, `deg`, arithmetic between units) is not
implemented; unsupported units report `E_UNSUPPORTED_UNIT`.

## Signals

`Signal<T>` holds the latest committed value of type `T`. A signal binding
requires an explicit type annotation.

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh signal enabled: Signal<Bool> = false;
@foh signal label: Signal<String> = "idle";
@foh signal window: Signal<Duration> = 500ms;
@foh let clamped = demo.clamp(level);
```

- A signal initialized with a literal creates a host-driven input (the core
  source operator). The host can write it with `.emit(...)` in a handler or
  action, and `fugue run --input NAME=VALUE` seeds it at startup.
- A signal initialized with a call or pipeline creates the operator or
  expression under that binding name. For example,
  `signal result: Signal<F64> = (base * 3.0) + 1.0;` lowers scalar arithmetic
  operators.
- A signal update is a replacement, not an event history. Equal values still
  commit; `demo.changes(signal)` is the explicit signal-to-event conversion.
- Pure operators lift pointwise over signals: they run when an input changes
  and produce a new output for that tag.
- Only supported scalar payloads can be wrapped in `Signal<T>`. Records,
  lists, actions and assets are not runtime signal payloads; wrapping them
  reports `E_UNSUPPORTED_TYPE`.

A host-driven signal can require a capability. The capability is written after
the initializer:

```fugue
signal level: Signal<F64> = 0.5 capability "lighting.control";
let clamped = demo.clamp(level);
```

Hosts must grant `--capability lighting.control` before writing `level`;
virtual tests grant the capabilities declared by the source to their mock
inputs. `host::event` uses the same `capability "..."` suffix.

## Events

`Event<T>` is a discrete occurrence with a payload of scalar type `T` (or
`Unit`). Event bindings also require explicit types. Events never lift
implicitly from signals.

```fugue
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = demo.changes(level);
event beat: Event<Unit> = time::every(500ms);
event go: Event<Unit> = host::event(priority: 10) capability "go";

on changed(value) {
    level.emit(value);
}
on beat {
    level.emit(0.0);
}
on go {
    level.emit(1.0);
}
```

- `demo.changes(level)` emits `Event<F64>` when the signal's committed value
  changes.
- `time::after(delay)` is a one-shot timer event and `time::every(period)` is
  a periodic timer event. Both are built-in sources and do not require an
  import.
- `host::event()` is a capability-gated host input. Its optional `priority`
  named argument defaults to `0`; higher priority events run first.
- Module output events are addressed with a dot, for example `on room.enter`
  for the `presence::Presence` package.

An `event` binding must not be given `Signal<...>` as its type (`E_EVENT_TYPE`).
Handlers and ordering are covered in
[Events, handlers, actions and state](/reference/events-handlers/).

## Assets

Assets are declared with a kind and a locator:

```fugue
asset thunder: Audio = "assets/thunder.wav";
let sound = audio.player(asset: thunder);
```

`Audio` is built in and `Gdtf` is registered by the lighting package. Asset
values are immutable references; they can be passed to operators and stored in
records/module parameters (for example `Asset<Gdtf>`), but they are not runtime
signal/event values. Path meaning is defined by the consuming host adapter.

## Elaboration-only and pure types

These types are used while elaborating the graph or inside pure code. They are
not allowed as runtime `Signal<T>` or `Event<T>` payloads.

| Type | Meaning |
| --- | --- |
| `List<T>` | Compile-time list used by constructors and `expand`; not a runtime collection |
| `Option<T>` | `None` or `Some(value)`; a missing `Option` needs an expected `Option` type |
| `Result<T, E>` | `Ok(value)` or `Err(value)` |
| `Map<T>` | String-keyed pure map used by package functions and validators |
| Record types | Named fields, declared with `record`; fields may have defaults |
| Enum types | Named variants, declared with `enum` and consumed by `match` |
| `Action` | Finite elaboration-time action plan captured by `=> { ... }` |
| `Asset<Kind>` | Typed asset reference when used as an elaboration value |

Records and enums are declared at the top level; lists, records, options,
results, maps and actions are values of the pure/elaboration layer. See
[Modules, records, lists and enums](/reference/modules-records/) for
construction syntax and defaults.

## Type-checking rules

- Bindings are checked statically; there is no implicit narrowing between
  numeric types.
- `Signal<T>` and `Event<T>` require an explicit type and a supported scalar
  `T`; an event binding with a non-event type is `E_EVENT_TYPE`.
- `Duration` values cannot be combined with bare numbers or converted between
  clocks implicitly.
- A record field declared as `Option<T>` accepts `None` or `Some(value)` in
  pure code. Structure elaboration also accepts a direct value in an `Option`
  field as `Some(value)` when elaborating a `structure`.
- Pure functions, records, lists and actions are rejected where a graph port
  payload is required; this is reported as a type/unsupported-type diagnostic
  rather than a silent coercion.
