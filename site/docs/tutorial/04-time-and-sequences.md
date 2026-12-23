---
title: Time and sequences
slug: /tutorial/time-sequences/
sidebar_label: Time and sequences
sidebar_position: 4
---

# Time and sequences

The show needs a timeline: enter at `0s`, leave at `1s`, and re-enter later.
This chapter introduces logical-time events, the `time::Sequence` module and
cancellation.

## Timers and scheduled actions

Two built-in event sources create logical-time events:

- `time::after(delay)` emits `Event<Unit>` once at a logical delay.
- `time::every(period)` emits `Event<Unit>` at periodic logical-time ticks.

Both accept an optional `priority` named argument (default `0`). They are
built-in sources and do not need an import; `time::Sequence` comes from the
`time` package, so the program still writes `import time;`.

`time::Sequence` is a source package module for finite relative schedules:

- `start: Event<Unit>` begins a run; each start schedules the steps relative to
  that occurrence. Starting again cancels pending steps from the previous run
  (last start wins).
- `stop: Event<Unit>` cancels pending uncommitted actions for the instance.
  It cannot undo state or effects that already committed.
- `steps: List<time::Step>` lists each step's `at: Duration` and `action`. A
  step action is an elaboration-time `Action` written `=> { ... }`, containing
  deterministic host-input writes such as `sensor.emit(1.0)` or typed effect
  actions such as `thunder_sound.play()`.

The `time` package's `Sequence` module is implemented with the lower-level
`time::schedule_after` and `time::cancel_scope` actions. The full timer,
sequence and cancellation model is in
[Time, sequences and testing](/reference/time-testing/).

## Update the program

Add two events, `start` at `0s` and `stop` at `2s`, and a `time::Sequence` with
three sensor readings: high at `0s`, low at `1s`, and high again at `3s`.

Because `stop` fires at `2s`, it cancels the pending `3s` step before it can
run. This is the cancellation demonstration in this chapter: the run ends at
`2s` and the room is left empty. Chapter 5 moves `stop` to `5s` so the
re-entry at `3s` can trigger the sound.

```fugue file="examples/tutorial/presence-thunder/04-time-and-sequences.fugue" title="04-time-and-sequences.fugue"
```

Check it:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/04-time-and-sequences.fugue
```

Run it in virtual time. With no explicit `--advance`, `fugue run` advances
through the compiler-known schedule and stops at the `2s` stop event:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/04-time-and-sequences.fugue --virtual
```

```text
graph: fugue
commits: 13
schedules: 2
last tag: epoch0@2000000000ns.1
outputs:
  sensor.out = 0
  cue_lamp.out = 0
  room__detector.enter = ()
  room__detector.leave = ()
  room__detector.present = false
  __const1.out = 0.5
  __const2.out = 500ms
  __const3.out = false
  lamp.out = 0
  start.out = ()
  stop.out = ()
effects: none
```

The timeline is:

1. `0s`: `sensor.emit(1.0)` fires `room.enter`; the handler sets `cue_lamp`
   to `1` and `lamp.out` becomes `1`.
2. `1s`: `sensor.emit(0.0)` starts the `500ms` leave hold.
3. `1.5s`: the hold expires, `room.leave` fires, and the handler sets
   `cue_lamp` back to `0`.
4. `2s`: `stop` cancels the pending `3s` step. `last tag` is
   `epoch0@2000000000ns.1`, and `sensor` stays `0`, `present` stays `false`.

The canceled step never commits or enters the effect trace. Passing an explicit
shorter `--advance` bounds the run in the same way; see
[Diagnostics and CLI](/reference/diagnostics-cli/) for run options.

Next, [Play a one-shot sound](/tutorial/one-shot-sound/).
