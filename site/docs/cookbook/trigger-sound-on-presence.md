---
title: Trigger a sound on presence
slug: /cookbook/trigger-sound-on-presence/
sidebar_label: Sound on presence
sidebar_position: 1
---

# Trigger a sound on presence

## Problem

Play a one-shot sound when a presence sensor reports someone in the room, pause
it when they leave, and restart it from the beginning on the next entry.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `presence` and `time` source packages and the example audio asset
  `examples/assets/tone.wav` from the repository clone. To play audio on a real
  output device, install the CLI with `cargo install fugue-lang --features
  cpal-backend`.

## Source

The complete show is `examples/one-shot-sound.fugue`:

```fugue file="examples/one-shot-sound.fugue"
```

## Command

```sh
fugue run examples/one-shot-sound.fugue --virtual
```

## Expected output

```text
audio: players=1 source_frames=96000 callbacks=0 underruns=0 stream_errors=0
graph: fugue
commits: 15
schedules: 2
last tag: epoch0@4000000000ns.1
outputs:
  sensor.out = 1
  sound_gain.out = 1
  sound_enabled.out = false
  room__detector.enter = ()
  room__detector.leave = ()
  room__detector.present = true
  __const1.out = 0.5
  __const2.out = 500ms
  __const3.out = false
  start.out = ()
  stop.out = ()
effects:
  thunder_sound [audio.player] epoch0@0ns.0 asset="thunder" gain=1 play=false restart=false
  thunder_sound [audio.player] epoch0@0ns.7 gain=1 play=true restart=true
  thunder_sound [audio.player] epoch0@1500000000ns.1 gain=1 play=false restart=false
  thunder_sound [audio.player] epoch0@2000000000ns.1 gain=1 play=true restart=true
```

The run exits with status `0`. `--virtual` executes the four-second schedule
instantly and never opens an audio device.

## Why it works

- `presence::Presence` watches the `sensor` signal. It emits one `enter` when
  the level crosses `0.5`, and waits for `500ms` of continuous absence before
  emitting `leave`.
- `on room.enter` calls `thunder_sound.play()`. `play()` is a one-shot trigger,
  so the second entry at `2s` restarts the sound from frame zero even though the
  earlier playback has not finished.
- `on room.leave` calls `thunder_sound.pause()`. The leave happens at `1.5s`,
  after the `500ms` hold expires.
- `time::Sequence` drives the sensor readings at `0s`, `1s` and `2s` so the same
  show can be checked deterministically. The effect list records the initial
  silent state, both starts, and the pause.

See [Events, handlers, actions and state](/reference/events-handlers/) for
handlers and typed effect actions, [Time, sequences and testing](/reference/time-testing/)
for `time::Sequence`, and [Program structure and deployment](/reference/program-structure/)
for assets.

## Variations

The tested tutorial project at
`examples/tutorial/presence-thunder/presence_thunder.fugue` wires the same
presence and one-shot audio ideas to four virtual-time tests, including a
re-entry within the hold period:

```sh
fugue test \
  examples/tutorial/presence-thunder/presence_thunder.fugue
```

```text
test entering plays thunder and leaving waits for the hold ... ok
test repeating a high reading does not retrigger thunder ... ok
test returning within the hold cancels the leave ... ok
test re-entering after leaving plays thunder again ... ok
4 passed, 0 failed
```

Change `threshold` or `hold` in the `presence::Presence` constructor to tune the
sensor behaviour. Replace `examples/assets/tone.wav` with your own WAV asset for
real playback.

## Limits

- The default CLI install verifies and prepares graph audio and reports its
  lifecycle; it does not emit sound. Install with `cargo install fugue-lang
  --features cpal-backend` and omit `--virtual` to open your audio output.
- `audio.player` resolves an `Audio` locator from the source file's directory,
  or from the exact directory passed with `--asset-root`. The locator in this
  example already starts with `assets/`, so the command above relies on the
  source directory (`examples/`) and does not pass `--asset-root`.
- `play()` restarts from the beginning; there is no queueing or cross-fade in
  this profile. Presence only emits `enter` and `leave`; it does not debounce a
  noisy sensor beyond the `hold` time.

## Related

- [Language reference: events, handlers, actions and state](/reference/events-handlers/)
- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: program structure and deployment](/reference/program-structure/)
- [Language reference: time, sequences and testing](/reference/time-testing/)
- [Tutorial overview](/tutorial/)
- Source: `examples/one-shot-sound.fugue`,
  `examples/tutorial/presence-thunder/presence_thunder.fugue`
