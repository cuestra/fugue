---
title: Events, handlers, actions and state
slug: /reference/events-handlers/
sidebar_label: Events, handlers and state
sidebar_position: 6
---

# Events, handlers, actions and state

Events are discrete occurrences. Handlers react to events after their tag
commits. Actions are the finite effects a handler can enqueue, and module
state is private per-instance storage that handlers can update atomically.

## Event sources

An event binding has the form `event name: Event<T> = source(...)`. Supported
sources are:

| Source | Meaning |
| --- | --- |
| `demo.changes(signal)` | Emits `Event<F64>` when the signal's committed value changes |
| `time::after(delay)` | One-shot `Event<Unit>` at a logical delay; optional `priority` |
| `time::every(period)` | Periodic `Event<Unit>`; optional `priority` |
| `host::event()` | Capability-gated `Event<T>` input from the host; optional `priority` |
| Module output event | A module input mapped from an event output, for example `room.enter` |

`time::after` and `time::every` are built-in event sources and do not need an
import. `demo.changes`, `host::event` and the module examples are built-in or
package operators.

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

- `T` must be a supported scalar (`Bool`, `I64`, `F64`, `String`, `Duration`
  or `Unit`); an event binding with a non-event type is `E_EVENT_TYPE`.
- **Priority:** higher declared `priority` runs first, default `0`, followed by
  stable origin and sequence. `host::event(priority: 10)` is one way to order
  simultaneous host commands.
- **Capabilities:** a `capability "name"` suffix on a host input or event source
  requires the host to grant it with `--capability name`. Handlers and virtual
  tests do not grant capabilities implicitly; virtual tests grant the
  capabilities declared by the source to their mock inputs.
- `time::after` and `time::every` use logical time. A periodic timer only fires
  when logical time advances to its ticks; see
  [Time, sequences and testing](/reference/time-testing/).

## Handlers

A handler has the form:

```text
on EVENT[(payload)] {
    let binding = expression;
    action statements or if / else if / else blocks;
}
```

- `EVENT` is a declared event binding or a dotted module output event such as
  `room.enter` for `presence::Presence`.
- The optional `(payload)` binds the event payload for the handler body. The
  payload is available to `let` bindings, conditions and action arguments.
- `let` bindings are allowed only at the top of the handler, before action
  statements. They may read the payload, module parameters, committed module
  state, elaboration constants and pure functions; they may not read graph
  signals, clocks or effects (`E_PURE_EFFECT` / `E_PURE_TYPE`).
- Statements after bindings are host-input writes, state updates, typed effect
  actions, `do name;` action references, or guarded `if` / `else if` / `else`
  blocks. Every branch is checked; only the selected branch evaluates.
- A handler caused by an event runs in the following microstep, after the
  event's tag commits. Multiple handlers on one event run in source order in
  separate microsteps. Handler actions cannot be rolled back by cancellation.

A guarded host-input write:

```fugue
signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);
event go: Event<F64> = host::event(priority: 10) capability "level.set";

on go(value) {
    let target = value * 0.5;
    if target >= 0.5 {
        level.emit(1.0);
    } else {
        level.emit(target);
    }
}
```

## Actions

Actions are finite plans. The supported action statements are:

- **Host-input write:** `input.emit(expression);` writes a whole scalar host
  input in a following microstep. Writes are complete values, not partial
  updates.
- **State update:** `state.emit(expression);` updates a module state cell.
- **Typed effect action:** `operator.action(args...);` where the operator
  descriptor publishes that action with a typed schema and fixed payload. The
  runtime resolves arguments after the event commits and queues an ordinary
  effect. Examples include `fixture.set(level: 255.0)` and
  `player.play()` / `player.pause()`.
- **Action reference:** `do name;` executes an elaboration-time `Action` value.

A typed effect action from a handler:

```fugue
signal level: Signal<F64> = 0.0;
event go: Event<F64> = demo.changes(level);
let fixture = demo.command();

on go(value) {
    fixture.set(level: 255.0);
}
```

An elaboration-time action value:

```fugue
let fixture = demo.command();
event go: Event<Unit> = time::after(1s);

let stop = => {
    fixture.set(level: 0.0);
};

on go {
    do stop;
}
```

Action values are finite plans, not runtime closures. They cannot be
constructed from runtime values, stored in signals or passed as wire payloads.
Only declared operator actions and host-input/state writes are accepted; other
targets produce `E_UNSUPPORTED_HANDLER_ACTION` or
`E_UNSUPPORTED_SEQUENCE_ACTION` as appropriate.

## Module state

A module `state` declaration creates a private cell per module instance:

- The initializer is an elaboration constant. State can hold scalar or record
  fields; actions, assets, functions and handles are rejected.
- Hosts, UI commands and scheduled input writes cannot write module state. Only
  handlers inside that module instance can update it with `state.emit(...)`.
- A handler snapshots state when its microstep begins. Updates are staged and
  commit atomically with the handler microstep; each state variable may be
  updated at most once on an executed path.
- A failed expression, type error or exhausted budget commits no state and
  queues no action, effect or schedule.
- A scalar state may feed a module output signal and is observed at its
  committed value.

```fugue
module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;

    on tick {
        count.emit(1.0);
    }
}

event go: Event<Unit> = time::after(1s);
let counter = Counter {
    tick: go;
};
let out = demo.clamp(counter.result);
```

`Counter` starts at `0.0`, updates its state when `tick` fires, and exposes the
committed value through `result`. Module declarations and instances are
covered in [Modules, records, lists and enums](/reference/modules-records/).

## Action scheduling from handlers

Handlers and modules can use two low-level built-in action calls:

- `time::schedule_after(delay: DURATION, action: ACTION);` queues a finite
  action batch relative to the current tag.
- `time::cancel_scope();` removes pending actions belonging to the current
  module instance.

The `time::Sequence` package module is built on these primitives; see
[Time, sequences and testing](/reference/time-testing/). Cancellation affects
pending uncommitted actions only. Committed state and effects are never rolled
back.
