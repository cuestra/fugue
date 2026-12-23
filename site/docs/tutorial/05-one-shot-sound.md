---
title: Play a one-shot sound
slug: /tutorial/one-shot-sound/
sidebar_label: Play a one-shot sound
sidebar_position: 5
---

# Play a one-shot sound

The cue now has the right events and timing. This chapter replaces the
`cue_lamp` stand-in with a real audio player driven by a WAV asset.

## Assets

An asset is declared with a kind and a locator, as in
`asset thunder: Audio = "assets/thunder.wav";`. `Audio` is a built-in asset
kind. The locator is opaque to the compiler; for
graph audio the runtime resolves relative paths from the source file's
directory or from `--asset-root`. Assets are immutable content references and
are passed to operators as parameters, not as signal payloads. See
[Assets](/reference/program-structure/) and
[Types and values](/reference/types/) for the asset rules.

The tutorial project ships `examples/tutorial/presence-thunder/assets/thunder.wav`
as a short test tone (copied from `examples/assets/tone.wav`), so the virtual
run has a real file to decode. Replace it with your own WAV to hear a longer
thunder effect.

## `audio.player`

The player instance, its connections and its handlers are:

```fugue file="examples/tutorial/presence-thunder/05-one-shot-sound.fugue" lines="34-45" title="audio.player and its handlers"
```

`audio.player` is a host-registry effect operator with two signal inputs:

- `gain: Signal<F64>` controls the playback gain. The show drives it from
  `sound_gain`, initialized to `0.8`.
- `play: Signal<Bool>` starts and stops playback from the graph. The show
  connects it to `sound_enabled`, initialized to `false`.

The player also exposes typed actions:

- `play()` and `trigger()` are one-shot triggers: they request
  `gain=1, play=true, restart=true`, restarting the player from frame zero on
  every occurrence, even if the previous sound has not finished.
- `pause()` requests `gain=1, play=false, restart=false` without restarting.

That restart flag is why the handlers call `thunder_sound.play()` instead of
only writing `sound_enabled.emit(true)`: the action says "restart from the
beginning now", while a signal write sets the play input without requesting a
restart. Run `fugue registry` to see the operator's inputs, actions and fixed
payloads.

## Update the program

Remove the `cue_lamp` signal and its `lamp` operator, add the asset and player,
and move `stop` from `2s` to `5s` so the `3s` re-entry is not canceled and can
restart the cue.

```fugue file="examples/tutorial/presence-thunder/05-one-shot-sound.fugue" title="05-one-shot-sound.fugue"
```

Check it:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/05-one-shot-sound.fugue
```

Run it in virtual time:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/05-one-shot-sound.fugue --virtual
```

```text
audio: players=1 source_frames=96000 callbacks=0 underruns=0 stream_errors=0
graph: fugue
commits: 15
schedules: 2
last tag: epoch0@5000000000ns.1
outputs:
  sensor.out = 1
  sound_gain.out = 0.8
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
  thunder_sound [audio.player] epoch0@0ns.0 asset="thunder" gain=0.8 play=false restart=false
  thunder_sound [audio.player] epoch0@0ns.7 gain=1 play=true restart=true
  thunder_sound [audio.player] epoch0@1500000000ns.1 gain=1 play=false restart=false
  thunder_sound [audio.player] epoch0@3000000000ns.1 gain=1 play=true restart=true
```

The four recorded effects are the whole cue:

1. `0s`: the initial silent player state (`gain=0.8`, `play=false`).
2. `0s`: `room.enter` calls `thunder_sound.play()`; playback starts with
   `gain=1`, `play=true`, `restart=true`.
3. `1.5s`: the sensor went low at `1s` and the `500ms` hold expired, so
   `room.leave` calls `thunder_sound.pause()`.
4. `3s`: the second `room.enter` calls `play()` again and restarts the cue from
   frame zero. The sequence stops at `5s`.

In the default CLI build, graph audio verifies, decodes and prepares the asset
and reports this lifecycle without opening an audio device, which is why the
`audio:` status line shows zero callbacks. To listen on your default output,
build with the CPAL feature and omit `--virtual`:

```bash
cargo run -q -p fugue-lang --features cpal-backend --bin fugue -- run examples/tutorial/presence-thunder/05-one-shot-sound.fugue
```

That run takes about five seconds and plays the cue in real time.

Now [Test it with virtual time](/tutorial/virtual-time-tests/).
