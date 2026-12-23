---
title: Events, handlers and presence
slug: /tutorial/events-handlers-presence/
sidebar_label: Events, handlers and presence
sidebar_position: 3
---

# Events, handlers and presence

Signals hold values; events mark discrete occurrences. This chapter turns the
sensor level into `enter` and `leave` events with the bundled `presence`
package and reacts to them in handlers.

## Events and handlers

An event binding has the form `event name: Event<T> = source(...)`. Events do
not lift implicitly from signals, and an event payload must be a supported
scalar or `Unit`. Module output events are addressed with a dot, for example
`room.enter` for a `presence::Presence` instance named `room`.

Handlers attach to an event. The two handlers in this chapter's checkpoint are:

```fugue file="examples/tutorial/presence-thunder/03-events-and-presence.fugue" lines="23-29" title="Handlers on room.enter and room.leave"
```

A handler runs after its event's tag commits. Inside it, `emit(...)` writes a
whole scalar host input in a following microstep. Handlers can also update
module state or invoke typed effect actions such as `thunder_sound.play()`; the
supported statements and ordering rules are in
[Events, handlers, actions and state](/reference/events-handlers/).

## Presence

`presence::Presence` is a module from the `presence` source package, so import
it first. Its constructor takes:

- `sensor`: the `Signal<F64>` to watch
- `threshold`: values at or above this level mean present
- `hold`: how long the sensor must stay continuously below threshold before
  `leave` is emitted
- `initially_present`: whether the room starts occupied before the first sample

The module turns a sensor level into `room.enter` and `room.leave` events and a
committed `room.present` state signal. Presence is stateful: entering is
immediate and emits `enter` once, repeated high readings do not retrigger it,
leaving waits for the full `hold` of continuous absence, and a high reading
before the deadline cancels the pending leave. After a leave, a later high
reading emits a fresh `enter`. Modules can also hold private `state` cells of
their own; see
[Module state](/reference/events-handlers/) and
[Packages, validators and native modules](/reference/packages/).

## Update the program

The show does not have audio yet, so this chapter uses a `cue_lamp` host input
plus a `demo.clamp` operator as a visible stand-in for the cue's state. The
`on room.enter` and `on room.leave` handlers switch it on and off. Chapter 5
replaces the lamp with the thunder player.

```fugue file="examples/tutorial/presence-thunder/03-events-and-presence.fugue" title="03-events-and-presence.fugue"
```

Check it:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/03-events-and-presence.fugue
```

Run it with a present sensor reading:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/03-events-and-presence.fugue --virtual --input sensor=1.0
```

```text
graph: fugue
commits: 3
schedules: 0
last tag: epoch0@0ns.2
outputs:
  sensor.out = 1
  cue_lamp.out = 1
  room__detector.enter = ()
  room__detector.leave = <absent>
  room__detector.present = true
  __const1.out = 0.5
  __const2.out = 500ms
  __const3.out = false
  lamp.out = 1
effects: none
```

The initial `sensor = 1.0` is above the `0.5` threshold, so presence emits
`enter`, the handler sets `cue_lamp` to `1`, and the `lamp` operator reports
`1`. The run report shows the flattened detector endpoints
(`room__detector.enter`, `room__detector.present` and so on); in source you
address the same events and state through the module instance as `room.enter`,
`room.leave` and `room.present`.

Without `--input sensor=1.0` the sensor stays at `0`, no `enter` fires, and
`present` remains `false`.

Events only happen when the sensor changes. In the next chapter a scripted
sequence will drive the sensor through enter, leave and re-entry.
Continue to [Time and sequences](/tutorial/time-sequences/).
