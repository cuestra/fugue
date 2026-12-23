# Graph-driven audio plan

**Status:** implemented A.1–A.6 plus one-shot restarts and multiple players;
A.7 canonical assets remains deferred. **Target:** make a text/Rust graph own an audio asset,
a player and its control inputs, then run it through the local `fugue run` host
and CPAL output.

This is a post-milestone-6 extension. It does not change the control executor's
rule that audio samples are outside the control graph and outside the real-time
callback's control path.

The implemented local profile is:

* `asset name: Audio = ...` → `CompileOutput.assets`;
* `audio.player(asset: name)` → one no-output effect operator with `gain` and
  `play` inputs and `play()`/`pause()` actions;
* `AudioEngine` in `fugue-lang-media` → `AssetStore` verification, decode,
  prepare/arm and optional CPAL output;
* `fugue run --asset-root` → asset resolution, preparation, effect routing,
  duration extension and shutdown summary;
* `examples/audio-player.fugue` → asset, graph gain/play and sequence control;
* `examples/one-shot-sound.fugue` → presence-triggered thunder restarted from
  the start on re-entry.

## 1. Goal

A graph like this should run locally with real audio:

```fugue
import audio;

asset track: Audio = "assets/track.wav";

node foh;

@foh signal level: Signal<F64> = 0.6;
@foh signal playing: Signal<Bool> = true;

@foh let music = audio.player(asset: track);
@foh music.gain <- level;
@foh music.play <- playing;

sequence playback {
    at 0s { playing.emit(true); }
    at 4s { level.emit(0.2); }
    at 8s { playing.emit(false); }
}
```

The graph controls asset identity, play/pause and gain. The audio adapter owns
decode, player state and CPAL output.

## 2. Scope

In the first implementation:

* any number of graph-driven audio players per graph, each with independent
  source position and trigger state;
* one default output device, with one CPAL output stream per player in the
  feature-gated build;
* `Signal<F64>` gain and `Signal<Bool>` play control plus one-shot trigger
  actions;
* WAV/other Symphonia-supported files already accepted by `fugue-lang-media`;
* asset paths resolved relative to the source file, with an override root;
* asset identity through the existing `AssetStore`;
* real-time `fugue run` integration and sequence-driven control;
* feature-gated CPAL (`--features cpal-backend`);
* deterministic fake/offline audio tests in CI.

Not in this slice:

* audio sample edges in the control graph;
* `audio.gain`, `audio.mix`, `audio.rms` DSP graphs;
* sample-accurate automation or ramps;
* resampling or downmix;
* remote assets and deployment transport;
* video, media clocks beyond the current real-time host;
* replacing the existing direct `--audio FILE` sidecar path.

## 3. Architecture decision

### 3.1 Keep audio outside the control executor

The control executor continues to carry scalar slots and effect records only.
An `audio.player` node is an **effect operator** with scalar control inputs:

```text
gain: Signal<F64> ──┐
play: Signal<Bool> ─┴─► audio.player (effect) ──► audio.* effects
```

The player emits an effect after commit. `fugue run` drains that effect and
passes it to an audio engine. No audio sample is stored in an IR slot, an edge
queue or a control transaction.

### 3.2 Effect protocol

Use one effect label, `audio.player`, with a small payload:

```text
asset   : String asset name
gain    : F64
play    : Bool
restart : Bool
```

The effect sink keys players by operator id. It loads the asset once, then
updates gain/play/restart without re-decoding. `restart: true` rewinds that
player to frame zero before starting; `restart: false` is level play/pause and
retains the source position. Older effect records without `restart` are read as
`false`.

### One-shot trigger policy

`play()` is a one-shot trigger: it emits `play: true, restart: true`, so every
invocation plays the sound from the start even if the previous playback is
still running or has ended. This is what makes re-entry deterministic: the
presence `leave` event pauses/stops the sound, and the next `enter` triggers it
from the beginning. An explicit `trigger()` action has the same fixed fields;
`pause()` emits `play: false, restart: false`.

The `play: Signal<Bool>` input is a level control and does not implicitly
restart: `true` starts or resumes from the retained position and `false` pauses.
A one-shot sound that must restart on every event should use the `play()` action
(or send `restart` in an effect). Each prepared player has its own position, so
re-triggering one player never rewinds another; multiple players can overlap
and are reported independently by `AudioEngine` (`position_frames`,
`render_frames`, per-player state, summary totals).

### 3.3 Asset resolution

For this slice, asset declarations are a compiler sidecar:

```rust
pub struct CompiledAsset {
    pub name: String,
    pub kind: AssetKindText,
    pub path: String,
}
```

`CompileOutput` gains `assets: Vec<CompiledAsset>`. This keeps `fugue-lang-ir`
independent of the media crate while the asset/canonical-plan shape is still
being designed. The CLI resolves paths and inserts bytes into `AssetStore`,
letting the existing content-addressed store compute the `AssetId`.

A later revision should promote asset declarations into `Graph.assets` once
canonical graph serialization and deployment revisions are ready. Until then,
asset identity is local-run metadata and is not part of graph equality.

### 3.4 Where the audio engine lives

Put the device-independent engine in `fugue-lang-media`, next to `AudioPlayer` and
`CpalOutput`. The CLI owns the process-level sink and registry wiring:

```text
fugue-cli
  ├── built-in registry (includes audio.player)
  ├── EffectSinks
  │     ├── sACN / OSC
  │     └── AudioEngine
  └── CPAL feature gate → fugue-media::CpalOutput
```

`fugue-lang-runtime` remains unchanged: no audio samples, no device callbacks and no
media decoding in the control executor.

### 3.5 Lifecycle

Before the graph starts:

1. resolve every compiled asset path;
2. put/verify bytes in `AssetStore`;
3. load and decode the player once;
4. prepare and arm the player;
5. open the default CPAL output if enabled.

During the run:

1. initial commit emits the first `audio.player` effect;
2. the sink starts/reuses the player and applies gain/play;
3. later input/sequence commits update gain or play;
4. the sink updates atomics; the CPAL callback never locks, allocates or
   touches the asset store;
5. at shutdown, stop the stream and report position/underrun/stream errors.

If decoding, asset verification or device opening fails, the run fails before
the graph starts. A missing required asset must not silently become silence.

## 4. Source subset and lowering

### 4.1 Assets

The parser already accepts `asset name: Audio = "path";`. The compiler currently
emits `E_UNSUPPORTED_ASSET`; this slice replaces that with:

* duplicate-name checks;
* `Audio` kind acceptance (other kinds remain unsupported);
* path capture in `CompileOutput.assets`;
* an asset symbol table for operator arguments.

Relative paths resolve against the source file's directory. A CLI
`--asset-root DIR` can override the base directory for deployment-style
layouts.

### 4.2 Operator arguments

`audio.player` takes the asset as a named compile-time argument:

```fugue
audio.player(asset: track)
```

This is the first non-signal operator argument. The compiler needs a small
argument classification rule:

* `asset:` arguments resolve an asset binding and become an operator parameter;
* other named arguments continue to map to input ports;
* a signal in an asset position is `E_TYPE_MISMATCH`.

The parameter is a string asset name (and, in the later canonical form, an
`AssetId`), not a media handle.

### 4.3 Audio player operator

Register a built-in descriptor:

```text
kind:       audio.player
version:    0.1.0
execution:  Effect
inputs:     gain: Signal<F64>
            play: Signal<Bool>
outputs:    none
params:     asset
```

The effect implementation only records intent. It never opens a device or
decodes a file. `let` bindings for no-output effect operators already work.

The player has no output port, so it cannot feed another audio node in this
slice. `music.gain`/`music.play` are input-target paths and are already supported
by the connection resolver.

Default behavior when an input is absent:

* `gain` defaults to `1.0`;
* `play` defaults to `true` after the first effect;
* `restart` defaults to `false` for a level effect and `true` for the `play()`/
  `trigger()` handler actions.

### 4.4 Sequence and control interaction

The existing sequence subset can drive host inputs:

```fugue
at 4s { level.emit(0.2); }
at 8s { playing.emit(false); }
```

This is deliberate: sequence commands and graph inputs both become ordinary
commits, and the effect sink applies them. No new sequence action syntax is
needed for the first slice.

## 5. Audio engine behavior

`AudioEngine` owns:

* `AssetStore` / resolved asset bytes;
* `AudioPlayer` state and decoded data;
* `CpalOutput` (feature-gated);
* per-operator player state, source position, last-applied gain/play/restart,
  and a deterministic no-device `render_frames` path for tests and offline
  hosts.

It exposes a small effect-facing API:

```rust
fn apply(&mut self, operator: &OperatorId, effect: &EffectRecord) -> Result<(), String>;
fn start(&mut self) -> Result<(), String>;
fn stop(&mut self) -> Result<AudioSummary, String>;
```

The CPAL callback uses the existing allocation-free `DeviceRenderer` path.
Gain and play are atomics; an effect update must not block the callback.

`AudioSummary` reports source frames, device format, callbacks, underruns and
stream errors. It is printed by `fugue run` unless `--json` is active.

## 6. Work breakdown

Each step is independently testable.

| Step | Deliverable | Exit test |
|---|---|---|
| A.1 Assets in compiler output | `CompiledAsset`, duplicate/type diagnostics, relative-path capture | done — asset declarations lower; duplicate/unsupported kinds diagnose |
| A.2 `audio.player` descriptor and effects | Built-in effect operator, asset argument, `audio.player` payload | done — graph emits asset/gain/play intent |
| A.3 Audio engine and CPAL sink | Asset load/decode/prepare/arm, player start/gain/play, optional CPAL stream | done — no-device tests and manual CPAL run pass |
| A.4 `fugue run` wiring | `--asset-root`, audio sink selection, real-time lifecycle, JSON suppression of human audio output | done — asset graph runs in virtual/fake mode; CPAL reports stats |
| A.5 Sequence/control integration | Gain/play writes from inputs and sequences; shutdown and audio duration policy | done — sequence changes gain/play; run ends cleanly |
| A.6 Example and docs | `examples/audio-player.fugue`, docs section, feature/build instructions | done — example and feature instructions are present |
| A.7 Canonical assets | Move asset declarations/IDs into `Graph` and deployment revision | deferred |

A.1–A.6 form the first vertical slice and are implemented. A.7 should follow
only after the local audio path is stable.

## 7. Acceptance tests

CI/no-device:

* asset declarations with duplicate/unknown/unsupported-kind diagnostics;
* `audio.player` graph lowering and effect payloads;
* fake audio sink applying gain/play changes;
* sequence-driven audio state changes;
* missing asset/device errors produce actionable diagnostics;
* `--virtual` rejects device output or uses a fake sink deterministically;
* existing control, distributed, media and CLI tests stay green.

Feature/manual:

* build with `--features cpal-backend`;
* generate/use a local WAV;
* run the example with real-time pacing;
* verify source position advances, gain changes apply, play false stops output,
  and shutdown reports no panic/unbounded drop.

## 8. Deferred

* Full audio DSP graph and stream ports.
* Mixing multiple sources into one device stream and output routing; multiple
  players currently open independent output streams in the CPAL build.
* Sample-accurate automation, ramps and resampling.
* Audio input/capture and device selection by name.
* PTP/media clock integration and latency compensation.
* Remote asset transfer, plan transport and deployment.
* Canonical `Graph.assets`, asset manifests in revisions and migration of the
  direct `--audio` sidecar.

## 9. Risks

* **Asset identity drift**: paths are not identities. The first slice may use
  paths locally, but deployment must use the manifest/`AssetId` and include it
  in the revision.
* **Effect timing**: audio starts after a control commit. This is acceptable for
  the local probe but does not provide sample-accurate scheduling.
* **Callback responsibility**: never decode, fetch or allocate in CPAL. The
  existing `DeviceRenderer` contract is the boundary.
* **Gain/play semantics**: absent inputs and effect coalescing need explicit
  defaults and tests, or the player will appear to ignore changes.
* **Device availability**: CPAL remains a feature/manual path; CI must use
  offline/fake sinks and must not require an audio device.
* **Scope creep**: audio stream graphs and mixing are a larger milestone; keep
  the first slice to one effect-driven player.
