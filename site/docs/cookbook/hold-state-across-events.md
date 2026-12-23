---
title: Hold state across events
slug: /cookbook/hold-state-across-events/
sidebar_label: Hold state across events
sidebar_position: 3
---

# Hold state across events

## Problem

Keep a value inside a module between events, update it atomically from a
handler, and expose the committed value as a signal.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The example file from the repository clone. No external assets or extra
  packages are required; `time::after` and `demo.clamp` are built in.

## Source

The complete example is `examples/stateful-counter.fugue`:

```fugue file="examples/stateful-counter.fugue"
```

## Command

```sh
fugue run examples/stateful-counter.fugue --virtual
```

## Expected output

```text
graph: fugue
commits: 3
schedules: 1
last tag: epoch0@1000000000ns.1
outputs:
  go.out = ()
  counter__count.out = 1
  out.out = 1
effects: none
```

The run exits with status `0`.

## Why it works

- `module Counter` declares a private state cell `count` initialized to `0.0`,
  an input event `tick`, an output signal `result`, and a handler on `tick`.
- `time::after(1s)` emits `go` once at `1s`. That event is wired to
  `Counter.tick`, so the handler runs and calls `count.emit(1.0)`.
- The handler's state update commits atomically with its microstep. The output
  connection `result <- count` exposes the committed value, which `demo.clamp`
  observes as `1`.
- `commits: 3` reflects the initial commit, the timer event, and the handler's
  state update. No effects are produced.

See [Events, handlers, actions and state](/reference/events-handlers/) for
module state and handler atomicity, and
[Modules, records, lists and enums](/reference/modules-records/) for module
ports and instantiation.

## Variations

- To count several events, make the handler increment instead of setting a
  fixed value: `count.emit(count + 1.0);`, and drive `tick` from
  `time::every(500ms)` instead of a one-shot timer.
- `examples/presence.fugue` uses the same pattern with separate `enters` and
  `leaves` state cells updated by `room.enter` and `room.leave` handlers.
- A state cell can hold scalar or record fields; expose a scalar through an
  output signal when another operator or a UI widget needs to read it.

## Limits

- Only handlers inside the module instance can update its state. Hosts, UI
  commands and scheduled input writes cannot write module state directly.
- A handler may update each state variable at most once on an executed path.
- The initializer is an elaboration constant. Assets, actions, functions and
  handles are rejected as state fields, and state cannot hold runtime
  collections.
- Cancellation never rolls back committed state.

## Related

- [Language reference: events, handlers, actions and state](/reference/events-handlers/)
- [Language reference: modules, records, lists and enums](/reference/modules-records/)
- [Language reference: types and values](/reference/types/)
- [Language reference: time, sequences and testing](/reference/time-testing/)
- Source: `examples/stateful-counter.fugue`, `examples/presence.fugue`
