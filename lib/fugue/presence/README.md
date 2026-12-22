# Fugue presence package

`presence::Presence` turns a sensor level into `enter` and `leave` events and
a committed `present` signal. Show logic supplies only the logical sensor and
policy; the sensor transport and device are provided by the host.

```fugue
import presence;

signal sensor: Signal<F64> = 0.0;

let room = presence::Presence {
    sensor: sensor;
    threshold: 0.5;
    hold: 500ms;
    initially_present: false;
};

on room.enter {
    // ...
}
on room.leave {
    // ...
}
```

## Semantics

* `sensor >= threshold` is present. A non-finite sensor level counts as absent;
  an absent threshold defaults to `0.5`, absent `hold` to `0s`, and absent
  `initially_present` to `false`.
* `initially_present` sets the occupancy before the first sample. The initial
  sensor sample is evaluated against that state: a high initial sample with
  `initially_present: false` emits `enter` at the initial commit, and a low
  initial sample with `initially_present: true` starts the leave hold.
* Entering is immediate and emits exactly one `enter` event. Repeated readings
  at or above the threshold do not retrigger `enter`.
* Leaving waits for `hold` of continuous absence. The deadline is fixed when
  the first low reading arrives; repeated low readings do not extend it. A
  high reading before the deadline cancels the pending leave. With `hold: 0s`
  the `leave` event is emitted on the low reading.
* After `leave`, a later high reading emits a fresh `enter` event. Multiple
  `Presence` instances have independent state and deadlines.

The detector is the native `presence.detector` operator. It uses logical-time
wakeups, so hold deadlines are deterministic under virtual time, replay and
the wall-clock host run loop; no wall clock or thread is consulted.
