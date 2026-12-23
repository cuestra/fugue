---
title: Schedule and cancel a cue sequence
slug: /cookbook/schedule-and-cancel-cue-sequence/
sidebar_label: Schedule and cancel cues
sidebar_position: 2
---

# Schedule and cancel a cue sequence

## Problem

Run a list of timed actions from a start event, and cancel the actions that
have not yet run when a stop or leave event arrives.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `time` source package, which provides `time::Sequence` and
  `time::Step`, plus the example files from the repository clone.

## Source

Scheduling two typed effect actions relative to `start` is
`examples/sequence-action.fugue`:

```fugue file="examples/sequence-action.fugue"
```

Cancelling the remaining steps from a stop event is
`examples/sequence-cancel.fugue`:

```fugue file="examples/sequence-cancel.fugue"
```

## Command

```sh
fugue run examples/sequence-action.fugue --virtual
fugue run examples/sequence-cancel.fugue --virtual
```

## Expected output

`sequence-action.fugue` applies both effects at their scheduled times:

```text
graph: fugue
commits: 9
schedules: 2
last tag: epoch0@3000000000ns.1
outputs:
  start.out = ()
  stop.out = ()
effects:
  fixture [demo.command] epoch0@1000000000ns.0 channel=1 level=0.25
  fixture [demo.command] epoch0@2000000000ns.0 channel=1 level=0.75
```

`sequence-cancel.fugue` applies the `0s` effect and cancels the `2s` and `4s`
steps when `stop` fires at `1s`:

```text
graph: fugue
commits: 9
schedules: 2
last tag: epoch0@1000000000ns.1
outputs:
  start.out = ()
  stop.out = ()
effects:
  fixture [demo.command] epoch0@0ns.6 channel=1 level=0.1
```

Both commands exit with status `0`.

## Why it works

- `time::Sequence` takes a `start` event, a `stop` event and a list of
  `time::Step` values. Each `start` occurrence schedules the steps relative to
  that occurrence.
- `demo.command()` is a typed command operator. Calling `fixture.set(level: ...)`
  lowers to a finite effect plan, and the sequence runner applies the plan at
  the step's relative time. The effect trace shows the `demo.command` label,
  channel and level.
- When `stop` fires at `1s`, pending uncommitted actions are cancelled. They
  never enter the effect trace; effects that already committed are not rolled
  back.
- `--virtual` runs the schedule against logical time in the local executor, so
  the same steps execute without sleeping.

See [Time, sequences and testing](/reference/time-testing/) for `time::Sequence`,
`time::Step` and cancellation semantics, and
[Events, handlers, actions and state](/reference/events-handlers/) for typed
effect actions.

## Variations

- Schedule host-input writes instead of effects with
  `examples/sequence-look.fugue`; it advances through a 12-second light look and
  stops at its final `stop` timer.
- Use `examples/cue-list.fugue` for a higher-level `cue::Player` with GO,
  next/back/jump navigation, auto-follow and an explicit cancel event.
- For lower-level scheduling inside a handler or module body, use
  `time::schedule_after(delay, action)` and `time::cancel_scope()`. See the
  [time reference](/reference/time-testing/) for their rules.

## Limits

- `stop` cancels pending actions only. It cannot undo state or effects that
  already committed, or an action already due at the same tag.
- Starting a sequence again cancels pending steps from the previous invocation;
  the last start wins.
- Actions are finite plans built from declared operator actions and
  host-input/state writes. They are not runtime closures and cannot be created
  from runtime signal values.
- `--virtual` is deterministic logical time, not wall-clock scheduling. Hardware
  timing and device behaviour are separate concerns.

## Related

- [Language reference: time, sequences and testing](/reference/time-testing/)
- [Language reference: events, handlers, actions and state](/reference/events-handlers/)
- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- Source: `examples/sequence-action.fugue`, `examples/sequence-cancel.fugue`,
  `examples/sequence-look.fugue`, `examples/cue-list.fugue`
