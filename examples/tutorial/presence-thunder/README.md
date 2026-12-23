# Presence-triggered thunder

The completed project for the Fugue tutorial. It turns a sensor level into
presence events, plays a one-shot thunder cue when someone enters, pauses after
the visitor leaves, and restarts the sound on the next entry.

## Layout

- `presence_thunder.fugue` — the finished show and its virtual-time tests
- `01-first-program.fugue` — chapter 1 checkpoint: one node, signal and pure operator
- `02-signals-and-operators.fugue` — chapter 2 checkpoint: sensor input and clamp
- `03-events-and-presence.fugue` — chapter 3 checkpoint: presence and handlers
- `04-time-and-sequences.fugue` — chapter 4 checkpoint: timers, sequence and cancellation
- `05-one-shot-sound.fugue` — chapter 5 checkpoint: the finished show without tests
- `assets/thunder.wav` — the cue used by `audio.player`; this is a short test
  tone copied from `examples/assets/tone.wav`, so replace it with your own WAV
  to hear a real thunder effect
- `README.md` — this file

The show treats the sensor as present at `0.5` or above and waits `500ms` of
continuous absence before emitting `leave`. The included `time::Sequence`
simulates a visitor entering at `0s`, leaving at `1s`, and re-entering at `3s`,
then stops at `5s`.

## Run from the repository root

Prebuilt CLI binaries are not available yet, so these commands build and run
`fugue` from the source checkout:

```sh
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-lang --bin fugue -- test examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/presence_thunder.fugue --virtual
```

If you have already built a `fugue` binary, the same commands are:

```sh
fugue check examples/tutorial/presence-thunder/presence_thunder.fugue
fugue test examples/tutorial/presence-thunder/presence_thunder.fugue
fugue run examples/tutorial/presence-thunder/presence_thunder.fugue --virtual
```

`--virtual` runs the sequence instantly without sleeping or opening an audio
device. In the default CLI build, graph audio verifies and prepares the asset
and reports its lifecycle; build with `--features cpal-backend` and omit
`--virtual` to open your default audio output.

The tests should report:

```text
4 passed, 0 failed
```

The virtual run records four `audio.player` effects: the initial silent state,
thunder starting at `0s`, pausing at `1.5s` after the hold expires, and
restarting at `3s` on the second entry. The script stops at `5s`.

## How the pieces fit together

- `presence::Presence` turns the `sensor` signal into `enter` and `leave`
  events.
- `on room.enter` calls `thunder_sound.play()`, which is a one-shot trigger:
  every entry restarts the cue from frame zero.
- `on room.leave` calls `thunder_sound.pause()`.
- `time::Sequence` scripts the simulated sensor readings.

The tutorial pages embed each checkpoint and the show logic directly from these
files using the docs snippet transclusion in `site/`. Line-range transclusions
refer to the current line numbers; update the page's line ranges if you add or
remove lines above an embedded section. Each checkpoint is a complete program
that passes `fugue check` and `fugue test`.
