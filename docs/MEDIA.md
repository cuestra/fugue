# Fugue — Assets, Audio and Control Adapters

**Status:** milestone 4.1–4.8 implemented. **Scope:** a local content-addressed
asset store, an offline-first audio engine, an optional CPAL output adapter, OSC
and sACN/E1.31 UDP adapters, and a two-process audio/lighting demo over the
milestone-3 QUIC control carrier. This document records what the implementation
does and every deliberate deferral. `docs/MILESTONE_4.md` is the plan and
decision record; `docs/DISTRIBUTED.md` describes the control carrier underneath.

The media layer is deliberately outside `fugue-lang-runtime`'s control executor.
Audio samples never enter the control transaction. The only media value that
does is a bounded-rate RMS scalar on a normal consistent edge.

## 1. Code map

| Path | Role |
|---|---|
| `crates/fugue-sdk/src/audio.rs` | `AudioProcessor`, `AudioConfig`, `AudioContext`, borrowed planar views |
| `crates/fugue-media/src/asset.rs` | BLAKE3 `AssetId`, atomic store, verification, pin/quota, manifests |
| `crates/fugue-media/src/audio/buffer.rs` | `AudioFormat`, planar `AudioBuffer`, `DecodedAudio` |
| `crates/fugue-media/src/audio/decode.rs` | bounded Symphonia probe/decode |
| `crates/fugue-media/src/audio/dsp.rs` | source, gain, fixed mixer, RMS window |
| `crates/fugue-media/src/audio/offline.rs` | deterministic renderer and statistics |
| `crates/fugue-media/src/audio/wav.rs` | 16-bit PCM WAV writer |
| `crates/fugue-media/src/audio/device.rs` | callback-safe interleaved device renderer |
| `crates/fugue-media/src/audio/cpal_backend.rs` | `cpal-backend` feature: output stream and counters |
| `crates/fugue-media/examples/cpal_play.rs` | manual device playback example |
| `crates/fugue-io/src/osc/` | OSC 1.0 codec, bounded listener, sender |
| `crates/fugue-io/src/sacn/` | E1.31 data packet, sender, receiver, level effect |
| `crates/fugue-dist/src/host.rs` | `NodeHost::run_with_effects` effect draining |
| `crates/fugue-demo/src/fixture.rs` | two-node audio/lighting graph |
| `crates/fugue-demo/src/bin/fugue-light-node.rs` | child lighting process |
| `crates/fugue-demo/tests/two_process_audio.rs` | end-to-end demo test |

Dependency direction:

```
fugue-ir ← fugue-sdk ← fugue-media
fugue-ir ← fugue-sdk ← fugue-runtime ← fugue-dist
fugue-io (standalone OSC/sACN adapters)
fugue-media + fugue-io + fugue-dist ← fugue-demo
```

`fugue-lang-media` does not depend on `fugue-lang-dist`; the demo-layer bridge owns that
combination. `fugue-lang-io` has no external dependencies.

## 2. Asset store

Identity is the BLAKE3 digest of the encoded file, never a path. An
`AssetManifest` records id, kind, codec, byte size, sample rate, channels,
duration and optional decoder requirements; the manifest is JSON for inspection.

The local store has this shape:

```
store/
  objects/<first2>/<remaining>
  manifests/<id>.json
  pinned
  quotas.json
  tmp/
```

* `put(bytes)` hashes, checks quota capacity, writes and syncs a temporary file,
  then atomically renames it into the object tree.
* `get(id)` reads and re-hashes the object. A mismatch removes the cached entry
  and returns a `Corrupt` error.
* `pin`/`unpin` persist to `pinned`; eviction skips pinned objects.
* The byte quota persists to `quotas.json`; `put` evicts unpinned objects before
  admitting new content and refuses when pinned content leaves no room.
* `decode_asset` verifies through the store before handing bytes/path to the
  decoder.

The store distinguishes **cached** (path exists) and **verified**
(`VerifiedAsset`). `DecodedAudio` is the in-memory decoded state. The planned
explicit `Prepared` and `Armed` player states are not implemented; preparation
and arming belong with the milestone-5 readiness protocol.

## 3. Decoding and audio

`decode_file` and `decode_bytes` probe with Symphonia, then decode the whole
asset into planar `f32` channels. The pinned feature set is WAV/PCM, FLAC, MP3
and OGG/Vorbis. WAV is exercised by generated fixtures in CI; the other formats
are compiled but do not yet have repository fixtures.

Decode limits are explicit and configurable through `DecodeLimits`:

* encoded file: 64 MiB;
* decoded frames: 28.8 million (10 minutes at 48 kHz);
* channels: 8;
* decoded memory: 256 MiB.

The decoder rejects malformed containers, unsupported codecs, truncation,
inconsistent declared/decoded formats, zero-frame streams and every limit
violation. Packet decode errors are fatal for an asset rather than silently
skipped.

Graph-driven audio players support one-shot triggers. A committed `play()`
action carries `play: true` and `restart: true`; the engine or CPAL adapter
rewinds that player to frame zero before starting. Every trigger therefore
plays the asset from the start, including re-entry and repeated triggers, while
the `play: Signal<Bool>` level input resumes from the retained position. Players
are keyed by operator id and keep independent positions; multiple prepared
players are supported, and the no-device `render_frames` path is deterministic.

Venue documents may describe an audio output role as a `venue::Device` of
kind `speaker` (or `audio_output`) with a `hardware_address` such as an ALSA
PCM address and an `audio.output` capability. The show source still names only
the logical role and asset; preflight checks the speaker device and role
capability before activation. Sensor and speaker venue metadata never enters
the audio DSP path or show source.

The DSP primitives are deliberately separate:

* `DecodedSource` has play/stop/seek and a frame position.
* `Gain` is clamped to `[0, 8]`, ramps over one block when changed, and also
  implements the SDK `AudioProcessor` contract.
* `Mixer` has a fixed input count and an explicit `Average` or `SumClamped`
  policy. There is no unbounded summing; it is a tested primitive, not yet
  wired into the single-source demo renderer.
* `RmsMeter` emits one reading per completed window, across all channels, with
  the window length as its declared latency.

`render_offline` drives `DecodedSource → Gain → output`, computes overall and
per-block RMS/peak, collects completed RMS readings from the same blocks, and
writes no file unless asked. The M4 demo uses one source, so the mixer is not
needed on its live path. `write_wav`/`encode_wav` produce 16-bit PCM for
inspection and round-trip tests.

The default offline block is 128 frames; callers set the RMS window. Use
`OfflineRenderConfig::for_format` to derive a 20 ms window from the source rate.

## 4. CPAL output

`cpal-backend` is a non-default feature. `CpalOutput::open_default` opens the
default output device and starts its callback in silence; `play`, `stop`,
`restart` (rewind to frame zero) and `set_gain` then act through atomics. The
engine opens one output stream per prepared player in the CPAL build; player
positions and trigger state remain independent.

The device-independent `DeviceRenderer` owns an `Arc<DecodedAudio>` and writes
interleaved samples into the caller's buffer through a declared f32 conversion.
The callback core does not allocate, lock, block, log or fetch assets.
`crates/fugue-media/tests/device_no_alloc.rs` proves the core is allocation-free.

Constraints and counters:

* the device sample rate must equal the source rate; resampling is deferred;
* the device may have more channels than the source (extra channels are silent)
  but not fewer; downmix is deferred;
* underrun frames/events, source position, callback count, stream errors,
  callback maximum and a 128-entry p99 window are published atomically.

No CI test opens a device. Manual playback example:

```sh
cargo run -p fugue-lang-media --example cpal_play --features cpal-backend -- FILE.wav
```

On Linux the feature requires ALSA development headers. The example is a manual
check; it is not part of `cargo test`.

## 5. OSC

`fugue-io::osc` implements the M4 OSC 1.0 subset without a dependency:

* messages with `i32`, `f32`, `f64`, `String`, `Blob`, `T`/`F`/`N`/`I`;
* bundles with NTP-style timetags (recorded, not scheduled);
* exact address equality only; no pattern expansion;
* 64 KiB packet limit and bounded bundle nesting;
* IPv4/IPv6 UDP sender and listener.

`OscListener` runs a worker thread, decodes with a configurable packet limit and
forwards packets and malformed/oversized diagnostics through a bounded
`sync_channel` using `try_send`. Channel overflow is counted as `dropped` and
never blocks the consumer. The listener has counters for received, decoded,
malformed, oversized, dropped and IO-error datagrams.

`/audio/play`, `/audio/stop` and `/audio/gain` are demo-layer host commands.
They are not graph effects and are not sample-accurate. The integration test in
`crates/fugue-media/tests/osc_control.rs` applies them to `DecodedSource` and
`Gain`; the demo test uses play and gain before rendering.

## 6. sACN / E1.31

`fugue-io::sacn` implements the fixed 638-byte E1.31 data packet:

* root, framing and DMP layers with exact length/vector validation;
* CID, source name, priority, sync address, sequence and options;
* universe 1–63999, priority 0–200, one start code and 512 slots;
* start code zero; slot 1 is the usual intensity;
* unicast IPv4/IPv6 sender and receiver.

`SacnSender` sends a complete packet or a single-channel `SacnLevel` effect,
assigning sequence numbers per sender. `SacnReceiver` decodes unicast datagrams
and maps receive timeouts explicitly. Malformed, oversized and out-of-range
packets are rejected.

The lighting effect carries `(universe, channel, level, priority)`. The demo
uses universe 1, channel 1 and priority 100 and converts `round(level * 255)` to
a DMX byte.

Multicast group membership, synchronization packets, universe discovery and
sequence-loss recovery are deferred. The sender can address a multicast
destination, but the receiver does not join a multicast group.

## 7. Two-process audio/lighting demo

`crates/fugue-demo` adds a fixture and a child binary. The parent runs the
coordinator and audio node A; the child runs lighting node B over authenticated
QUIC.

```
test process (parent)                         child process
  coordinator                                  node B
  node A: rms input → clamp ── consistent ──►   demo.sacn effect
  audio engine (offline)                         │
  OSC listener (/audio/play, /audio/gain)        └─ UDP sACN → loopback receiver
  asset store (local path)                           (test process)
```

Flow:

1. Generate a 48 kHz stereo WAV sine, put it in the asset store, verify and
   decode it.
2. Build the shared fixture: A has the host-driven `rms` input and a clamp; B
   has the `demo.sacn` effect operator; the A→B edge is consistent with a
   500 ms deadline.
3. Start the parent QUIC endpoint and OSC listener; spawn the child with its
   mTLS identity and the parent's sACN receiver address.
4. Send `/audio/play` and `/audio/gain` over loopback OSC; apply them to the
   audio state.
5. Render the asset offline at gain 0.5 and again at 1.0.
6. Submit each 20 ms RMS window through `CoordinatorHost` as `rms` writes.
7. `NodeHost::run_with_effects` drains the sACN effect only after the child
   commits the tag; the child sends a `SacnLevel` packet to the test receiver.
8. Assert that the quiet levels are all below the loud levels, the audio output
   matches analytic RMS/peak within tolerance, no node faulted, and the child
   exits cleanly.

The child exits when the parent closes the QUIC connection. Effects already
performed are not rolled back if a later tag faults, matching the executor's
effect contract.

## 8. How to verify

```sh
cargo test
cargo test --workspace
cargo test -p fugue-lang-media
cargo test -p fugue-lang-io
cargo test -p fugue-lang-demo --test two_process_audio -- --nocapture
```

The full default suite currently passes **120 integration tests and 2
doctests**; `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D
warnings` are clean.

Important suites:

| Test | What it establishes |
|---|---|
| `fugue-sdk/tests/audio*` | allocation-free borrowed audio blocks |
| `fugue-media/tests/assets.rs` | content identity, corruption, pins, quotas, manifests |
| `fugue-media/tests/audio.rs` | decode, analytic gain/RMS/peak, mixer, RMS windows, WAV |
| `fugue-media/tests/device*` | callback core, downmix refusal, allocation freedom |
| `fugue-io/tests/osc_*` | OSC codec, loopback, diagnostics, bounds |
| `fugue-io/tests/sacn_*` | E1.31 layers, fields, UDP loopback, errors |
| `fugue-demo/tests/two_process_audio.rs` | full parent/child audio/lighting run |

The CPAL feature is compile- and clippy-checked but is not exercised by CI
devices.

## 9. Resource bounds

* Asset objects are digest-verified; atomic temporary writes; pinned quota
  eviction.
* Decode limits bound encoded bytes, frames, channels and decoded memory.
* OSC: 64 KiB packet, bounded bundle depth, listener channel capacity 64 by
  default, non-blocking `try_send`.
* sACN: fixed 638-byte data packet, receiver buffer 2048 bytes, unicast decode.
* Audio blocks are caller-sized; the device callback is allocation-free.
* The demo's control payload is one `f64` RMS value; audio samples never cross
  the control transport.

## 10. Deferred and open

* Dynamic audio graphs in the language/IR; the current DSP pipeline is
  code-built.
* Sample-accurate automation, timestamped media commands and scheduled audio
  start.
* Resampling, downmix, channel maps, device negotiation, hot-plug and media
  transport.
* Remote asset transfer; the demo uses a local store path.
* Explicit `Prepared`/`Armed` player states and the milestone-5
  prepare/arm/start readiness protocol.
* Clock mapping, scheduled audio start and cross-node delayed media edges.
* Video and A/V synchronization.
* Production device enumeration, CI audio hardware and long-run device tests.
* OSC pattern matching, full type coverage beyond the M4 subset, strict bundle
  scheduling and bundle timestamp execution.
* OSC `Int64`/timetag/char arguments.
* sACN multicast group membership, synchronization packets, universe discovery,
  sequence-loss handling and non-data packets.
* CPAL resampling, channel maps and device selection.
* The distributed control deferrals in `docs/DISTRIBUTED.md` §10 still apply:
  QUIC link-drop resume, per-edge queue lowering, graph/plan transport,
  coordinator failover, regional faulting, distributed clocks and production
  PKI.
* A user-facing CLI remains milestone 6; the demo is an integration test, not a
  CLI.
