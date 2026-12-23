# Fugue examples

These files use the built-in `demo` registry supplied by `fugue-lang`.

The completed docs tutorial project is in
[`tutorial/presence-thunder/`](tutorial/presence-thunder/); its README has the
check, test and virtual-run commands.

| File | Shows |
|---|---|
| `basic-level.fugue` | The smallest single-node control graph: a host-driven source and one pure operator. |
| `clocked-edge.fugue` | A clock declaration and a `deploy { edge ... }` refinement of consistency, deadline and clock on one node. |
| `two-node-latest.fugue` | Explicit placement on two nodes and an explicit latest edge with a deadline. |
| `audio-lighting.fugue` | The milestone-4 control graph: an audio RMS source, a control clamp, and an sACN lighting effect across audio/control/lighting nodes. |
| `sequence-look.fugue` | An 11-second `time::Sequence` of scheduled input writes driving the audio/lighting graph; it stops at 12s. |
| `events.fugue` | A `demo.changes` event source and an `on(value)` handler that forwards the event payload to a host input. |
| `timer-event.fugue` | A `time::every(500ms)` event source and an `on` handler. |
| `effect-action.fugue` | A typed `demo.command` handler action lowered to an effect plan. |
| `sequence-action.fugue` | A `time::Sequence` that schedules typed effect actions. |
| `sequence-cancel.fugue` | A `time::Sequence` stopped at 1s: later steps never run or enter the trace. |
| `stateful-counter.fugue` | A `time::after` one-shot driving a module state cell. |
| `native-semver.fugue` | A pure function calling the registered crates.io `semver::parse` native function. |
| `pure-tests.fugue` | Pure test declarations run with `fugue test`. |
| `timed-tests.fugue` | Timed virtual behavioural tests (five-second effect, early-leave cancellation, committed values) run with `fugue test`. |
| `temporal-tests.fugue` | Temporal virtual assertions (`eventually within`, `always for`) sampled across committed observations. |
| `scalar-math.fugue` | Scalar arithmetic expressions and native `math.atan2` lowering to pure operators. |
| `scene-structure.fugue` | A generic structural descriptor with nested records and a list. |
| `spatial-transform.fugue` | Nested 2D transforms and `Aim2D` written in `lib/fugue/spatial`. |
| `spatial-scene.fugue` | A `spatial::Scene` structural descriptor with parented objects and `examples/assets/spatial-scene.gltf`. |
| `spatial-aim.fugue` | A tracked marker driving a deterministic virtual moving head. |
| `lighting-fixture.fugue` | A `lighting::Fixture` and a validated `lighting::Patch` using the example GDTF profile. |
| `lighting-hybrid.fugue` | The same desired aim driving a virtual head and an sACN fixture, with desired/measured scene properties. |
| `lighting-bound.fugue` | A production fixture bound by logical role, resolved against a venue document. |
| `simple-lights.fugue` | Role-bound `lighting::DimmableLight` and `lighting::RgbLight` with no pan, tilt or DMX address in show logic. |
| `venue-room.fugue` | A venue inventory binding the simple light roles to dimmer/RGB profiles and sACN addresses. |
| `haunted-room.fugue` | Shared haunted-room show source with logical `sensor`, `wash`, `lightning` and `speaker` roles and no hardware addressing. |
| `venue-haunted-room-simulated.fugue` | Hardware-free simulated venue for the haunted-room show. |
| `venue-haunted-room-pi.fugue` | Raspberry Pi venue for the same show: GPIO sensor, ALSA speaker and sACN lights. |
| `venue-a.fugue`, `venue-b.fugue` | Two configured venue inventories with different fixture addresses for the same production. |
| `deployment-a.fugue` | Explicit revision-pinned role bindings for the `house-a` venue. |
| `observed-a.fugue` | A matching observed inventory snapshot used by preflight mismatch checks. |
| `cue-list.fugue` | A `cue::Player` with auto-follow scheduling two actions from GO and cancel. |
| `cue-console.fugue` | An interactive `cue::Player` with GO/Next/Back/Jump/Cancel UI controls and authorized host events. |
| `timeline.fugue` | A `timeline::Player` sharing `time::Sequence` to cross two scheduled events. |
| `script-score.fugue` | A normalized script element and stable score anchor. |
| `rehearsal.fugue` | An authored virtual rehearsal entry preset. |
| `ui-control.fugue` | A runnable slider/indicator panel for `fugue run --serve-ui` and authorized UI commands. |
| `house-rule.fugue` | A panel checked by the example `house` package validator under `examples/house-rules`. |
| `audio-player.fugue` | Graph-driven audio: an asset-backed `audio.player`, graph gain/play inputs and sequence control. |
| `presence.fugue` | A `presence::Presence` sensor with repeated readings, hold-time leave and re-entry enter events. |
| `one-shot-sound.fugue` | Presence-triggered thunder using `audio.player.play()` one-shot restarts on every re-entry. |
| `package-user.fugue` | Uses a module from `lib/gain.fugue` through `--package lib=...`. |
| `stdlib.fugue` | Uses `std::{Constant, Identity}` from the `lib/fugue/std` source package through a `use` directive. |

Run them from the repository root:

```sh
cargo run -q -p fugue-lang --bin fugue -- check examples/basic-level.fugue
cargo run -q -p fugue-lang --bin fugue -- inspect examples/clocked-edge.fugue
cargo run -q -p fugue-lang --bin fugue -- build examples/two-node-latest.fugue --json
cargo run -q -p fugue-lang --bin fugue -- inspect examples/audio-lighting.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/audio-lighting.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/basic-level.fugue --input level=2
cargo run -q -p fugue-lang --bin fugue -- run examples/events.fugue --input level=0.5 --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/effect-action.fugue --input level=0.5 --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-action.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-cancel.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/timer-event.fugue --advance 1.1s --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/stateful-counter.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/scalar-math.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- inspect examples/scene-structure.fugue
cargo run -q -p fugue-lang --bin fugue -- check examples/spatial-transform.fugue --package-root lib
cargo run -q -p fugue-lang --bin fugue -- check examples/spatial-scene.fugue --package-root lib
cargo run -q -p fugue-lang --bin fugue -- sim examples/spatial-aim.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- check examples/lighting-hybrid.fugue --package-root lib
cargo run -q -p fugue-lang --bin fugue -- sim examples/lighting-hybrid.fugue --package-root lib --asset-root examples/assets
cargo run -q -p fugue-lang --bin fugue -- sim examples/lighting-hybrid.fugue --package-root lib --asset-root examples/assets --sacn 127.0.0.1:5568
cargo run -q -p fugue-lang --bin fugue -- run examples/lighting-bound.fugue --venue examples/venue-a.fugue --asset-root examples/assets --virtual
cargo run -q -p fugue-lang --bin fugue -- preflight examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- preflight examples/haunted-room.fugue --venue examples/venue-haunted-room-simulated.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- preflight examples/haunted-room.fugue --venue examples/venue-haunted-room-pi.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- sim examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- run examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --package-root lib --virtual --sacn 127.0.0.1:5568
cargo run -q -p fugue-lang --bin fugue -- run examples/presence.fugue --package-root lib --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/one-shot-sound.fugue --package-root lib --asset-root examples/assets --virtual
cargo run -q -p fugue-lang --bin fugue -- sim examples/lighting-bound.fugue --venue examples/venue-b.fugue --asset-root examples/assets
cargo run -q -p fugue-lang --bin fugue -- preflight examples/lighting-bound.fugue --venue examples/venue-a.fugue --deployment examples/deployment-a.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- viz examples/spatial-scene.fugue --output /tmp/fugue-stage.svg
# sequence examples require `import time;`
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-look.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-look.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/audio-lighting.fugue --virtual --sacn 127.0.0.1:5568
cargo run -q -p fugue-lang --bin fugue -- run examples/audio-lighting.fugue --virtual --osc 127.0.0.1:9000
cargo run -q -p fugue-lang --features cpal-backend --bin fugue -- \
  run examples/sequence-look.fugue --audio /path/to/tone.wav --audio-gain 0.8
```

`check` exits zero with no output for a valid file. `inspect` and `build` print a
graph summary and a deployment-plan revision. `run` executes locally in virtual
time in one executor, prints output values and recorded effects, and does not
enforce placement. `sequence-look.fugue` runs to its final 11s cue and stop timer in real time;
add `--virtual` to execute it instantly. `--sacn` and `--osc` transmit effects to
local UDP sinks. `audio-player.fugue` uses the graph-driven audio path; build
with `--features cpal-backend` to hear it. `presence.fugue` counts two enters
and one leave across repeated readings and re-entry; `one-shot-sound.fugue`
shows `play()` restarting the sound from the start after re-entry.
`simple-lights.fugue` resolves `wash` and `glow` by role against
`venue-room.fugue`. `haunted-room.fugue` is the same source for both
`venue-haunted-room-simulated.fugue` and `venue-haunted-room-pi.fugue`;
missing sensors, duplicate pins/addresses and incompatible capabilities fail
preflight before activation. `events.fugue` runs a payload-carrying
event and `on(value)` handler; `--input level=0.5` changes the source value.
`timer-event.fugue` fires `time::every(500ms)` and needs `--advance` so virtual
time reaches its ticks. `effect-action.fugue` turns `fixture.set(level: 255.0)`
into a typed effect plan rather than a host-input write. `sequence-action.fugue`
applies those effect plans at relative sequence times. `sequence-cancel.fugue`
stops before later steps; cancelled actions do not appear in the effects or
trace. `stateful-counter.fugue`
shows a one-shot timer updating a module state cell. Clocked cross-node edges
are not part of the current distributed profile, so the clock example stays on
one node.

## Package validators and house rules

`examples/house-rules` is a source package that adds a validator to the built-in
`ui::Panel` schema without rebuilding the host:

```sh
cargo run -q -p fugue-lang --bin fugue -- check examples/house-rule.fugue --package-root lib
cargo run -q -p fugue-lang --bin fugue -- check examples/house-rule.fugue --package-root lib --package house=examples/house-rules
```

The first command succeeds with the stock `ui` package. The second adds
`E_HOUSE_PANEL_TITLE`. To replace a built-in rule set, copy its package (for
example `lib/fugue/ui`) into a project directory, edit its `validation.fugue`,
and select it with `--package ui=house/ui`; no host rebuild is needed. Core
`fugue_ir::validate` checks always run independently of package validators.

## Cargo-backed native host example

`examples/native-host` is a standalone Cargo workspace using `fugue-lang-host` and `examples/fugue-semver-native` to provide the `semver_ext` native module. See its source package under `examples/native-host/packages/semver`.
