# Milestone 4 — Assets, audio and control adapters

**Status:** in progress. Steps 4.1 (SDK audio contract), 4.2 (asset store), 4.3
(Symphonia decoder and offline engine), 4.4 (CPAL adapter), 4.5 (OSC), 4.6
(sACN) and 4.7 (two-process demo) are implemented; 4.8 docs remains. The exit
tests are `crates/fugue-sdk/tests/audio.rs`,
`crates/fugue-sdk/tests/audio_no_alloc.rs`,
`crates/fugue-media/tests/assets.rs`,
`crates/fugue-media/tests/audio.rs`,
`crates/fugue-media/tests/device.rs`,
`crates/fugue-media/tests/device_no_alloc.rs`,
`crates/fugue-media/tests/osc_control.rs`,
`crates/fugue-io/tests/osc_codec.rs`,
`crates/fugue-io/tests/osc_udp.rs`,
`crates/fugue-io/tests/sacn_codec.rs`,
`crates/fugue-io/tests/sacn_udp.rs` and
`crates/fugue-demo/tests/two_process_audio.rs`. **Target:** DESIGN.md §18.4 —
"Asset cache, audio player, gain/mix/RMS and OSC/sACN adapters. Demonstrate
local audio with remote lighting."

**Decisions taken:** WAV plus Symphonia formats, an offline deterministic audio
backend with an optional CPAL device adapter, and a two-process QUIC demo (parent
= coordinator + audio node A, child = lighting node B).

Milestone 4 is the first media vertical slice. It must keep audio out of the
control executor and keep device I/O out of tests. The two-node control
transport from milestone 3 already provides the remote path for the RMS →
lighting control signal; this milestone adds the media and protocol adapters
around it.

## 1. Goal and non-goals

The slice must show:

* a content-addressed asset store that verifies data and distinguishes cached,
  verified, decoded and armed states;
* an audio source decoded from a real asset, passed through gain and a mixer,
  analysed to RMS, and rendered to an offline buffer;
* an optional CPAL callback adapter with no allocation, locks, blocking I/O or
  logging in the callback;
* OSC messages over UDP that trigger playback and gain;
* sACN/E1.31 packets over UDP carrying the RMS-derived lighting level from a
  remote node;
* a two-process run: audio is rendered locally on the parent, the lighting
  value crosses QUIC, and the child sends sACN to a loopback receiver.

**Not in this milestone**

* video, media transport (RTP/AES67/ST 2110), recording, resampling or
  sample-accurate automation;
* a dynamic audio graph described by the language or IR; the first DSP pipeline
  is code-built;
* scheduled audio start, clock mapping, prepare/arm/start and a real two-process
  readiness protocol (milestone 5);
* remote asset transfer; the two-process test shares a local store path;
* a user-facing CLI (milestone 6); the demo is an integration test/example;
* production device enumeration, hot-plug, exotic codecs or multichannel maps.

The audio engine is deliberately separate from `fugue-runtime`'s control
executor. The control exchange is a bounded-rate RMS signal, not audio samples.

## 2. Crates and layout

| Crate | Contents |
|---|---|
| `fugue-sdk` | `AudioProcessor`, `AudioConfig`, `AudioContext`, borrowed `AudioView`/`AudioViewMut`; no media codecs |
| `fugue-media` (new) | asset store, manifest, Symphonia decoder, decoded source/ring buffer, gain, mixer, RMS, offline and CPAL backends |
| `fugue-io` (new) | OSC 1.0 messages/bundles, sACN/E1.31 packets, UDP listener/sender adapters |
| `fugue-dist` | extends `NodeHost`/`NodeRuntime` with effect draining |
| `fugue-demo` (new) | audio/lighting fixture, child binary and two-process integration test |

Dependency direction:

```
fugue-ir ← fugue-sdk ← fugue-media
fugue-io (standalone OSC/sACN adapters)
fugue-media + fugue-io + fugue-dist ← fugue-demo
```

`fugue-media` must not depend on `fugue-dist`; the control bridge is a host
concern and lives in the demo/test layer initially. If the bridge grows, extract
a `fugue-host` crate.

## 3. Asset store

### 3.1 Identity and manifest

* `AssetId` is a 32-byte BLAKE3 digest of the encoded file.
* `AssetManifest` records the id, media kind, byte size, codec/container,
  sample rate, channels, duration and decoder requirements. Paths are build-time
  locators, never runtime identity.
* The manifest is revision-pinned and may be embedded in the graph/plan later;
  this slice exposes it as a Rust value and JSON fixture.

### 3.2 Local content-addressed store

```
store/
  objects/<first2>/<remaining>   verified bytes
  manifests/<id>.json            optional inspection metadata
  pinned                         ids retained against eviction
  quotas.json                    optional size limits
```

* `put(bytes) -> AssetId`: write a temporary file, hash while writing/streaming,
  fsync, atomically rename into place. Existing identical content is reused.
* `get(id) -> VerifiedAsset`: verify the digest (and optionally length) before
  returning; corruption removes the cached entry and reports a fault.
* `pin`/`unpin`: pinned objects are never evicted.
* `quota`: enforce a byte limit; eviction skips pinned objects.
* States are explicit: `Cached`, `Verified`, `Decoded`, `Prepared`, `Armed`.
  `Decoded`/`Prepared` are in-memory, not store directories.

4.2 implements `Cached` (the object path exists) and `Verified`
([`VerifiedAsset`]); `Decoded`/`Prepared`/`Armed` arrive with the decoder and
player. `put` hashes the caller's bytes before the temporary-file write; a
streaming ingest API can hash while writing without changing identity.

### 3.3 Asset availability

An audio player requires a verified asset before it can be armed. A missing or
corrupt required asset prevents arm and reports a diagnostic. Asset transfer
from another node is deferred; the two-process demo uses a shared local store.

## 4. Audio engine

### 4.1 Formats and decoding

* Symphonia is the decoder (`WAV`, `FLAC`, `MP3`, `OGG/Vorbis` in the first
  slice; the exact feature list is pinned at implementation time).
* Probe first: sample rate, channels, duration, codec. Reject unsupported or
  malformed files with a structured diagnostic.
* Offline path: decode the whole asset into a bounded decoded buffer.
* Device path: a decoder worker feeds a bounded, preallocated ring buffer; the
  real-time callback only reads from it.
* File size, decoded duration and channel count are bounded. Parsers are treated
  as an attack surface.

4.3 pins the Symphonia features to `wav`, `pcm`, `flac`, `mp3`, `ogg` and
`vorbis`, bounds encoded bytes, decoded frames, channels and decoded memory, and
exercises the WAV path with generated fixtures. The other compiled decoders are
available but have no CI fixture yet.

### 4.2 Formats and blocks

```rust
struct AudioFormat { sample_rate: u32, channels: u16 }
struct AudioBlock { frames: usize, channels: u16, data: Vec<f32> } // offline
```

* Internal processing is non-interleaved `f32` at the source format; a declared
  conversion point handles interleaved/device formats.
* Blocks are fixed for a run (e.g. 128 frames for CPAL, configurable offline).
* No allocation in the device callback; offline may allocate between blocks.

### 4.3 DSP pipeline

The first pipeline is code-built:

```
decoded source → gain → mixer ─┬→ output sink
                               └→ RMS window → control value
```

* Source: decoded asset with sample position; play/stop.
* Gain: linear amplitude, clamped, optional per-block ramp to avoid clicks.
* Mixer: fixed number of inputs, saturating or headroom policy declared; no
  unbounded summing.
* RMS: window over N frames (default 20 ms), emits `f64` in `[0, 1]` at a
  bounded control rate. The window latency is declared with the value.
* A later step can expose these as `AudioProcessor` implementations and map an
  audio graph from IR; M4 uses a fixed pipeline. `Gain` already implements the
  SDK `AudioProcessor` contract as well as the offline in-place operation.

4.3 implements `DecodedSource`, `Gain`, `Mixer`, `RmsMeter`, `render_offline`
and a 16-bit PCM WAV writer. `render_offline` reports overall peak/RMS, per-block
statistics and completed RMS windows with their declared latency.

### 4.4 Backends

**Offline backend (default, tested).** Renders a requested duration into an
in-memory buffer and reports per-block RMS and peak. The audio/lighting test uses
this path. It writes a WAV fixture for inspection when requested.

**CPAL backend (`cpal-backend` feature).** Opens a device and drives the same
pipeline from the callback. The callback reads preallocated decoded buffers,
processes into a preallocated output block and publishes counters through
atomics. It never allocates, locks, blocks, logs or fetches assets. Underruns,
callback max/p99 duration and sample position are exported. No CI test requires a
device; the adapter is exercised manually on a documented machine.

4.4 implements the device-independent `DeviceRenderer` plus a CPAL 0.18 output
adapter behind the non-default `cpal-backend` feature. The renderer owns an
`Arc<DecodedAudio>`, writes interleaved samples through a caller-supplied
conversion and reports position, underrun frames and completion. `CpalOutput`
rejects a device sample rate different from the source (no resampling) and a
device with fewer channels (no downmix); extra device channels stay silent. The
callback counts frames, underruns, stream errors, callback max and a 128-entry
p99 ring through atomics.

Manual check on a machine with an output device and ALSA development headers:

```sh
cargo run -p fugue-media --example cpal_play --features cpal-backend -- path/to/file.wav
```

`crates/fugue-media/tests/device_no_alloc.rs` proves the callback core does not
allocate; it does not open a device.

## 5. Control/media bridge

* The audio node exposes a host input `rms` (or a named media signal) to the
  control graph. Every control interval (default 20 ms) the host submits the
  current RMS value as a transaction. This is a bounded-rate control signal, not
  audio.
* The lighting node maps the received RMS through a clamp/normalize operator and
  queues an sACN effect. The effect is performed after the tag commits through
  `NodeHost`'s effect drain.
* OSC `/audio/play`, `/audio/stop` and `/audio/gain` are host commands to the
  audio engine in this slice. They are not graph effects yet; graph-driven audio
  effects and sample-accurate automation are later work.
* Control-to-media feedback has the one-tag/one-interval delay of the existing
  transport; no instantaneous audio→control→audio loop is allowed.
* The 20 ms interval is a control budget, not a hard real-time promise.

## 6. OSC

Implement OSC 1.0 in `fugue-io` without a dependency:

* messages: address pattern, type tag string, `i32`, `f32`, `f64`, `String`,
  `Blob`, `T`/`F`/`N`/`I`; bundles with timetags;
* exact address matching only for M4; no pattern-expansion engine;
* UDP IPv4/IPv6 listener and sender; bounded packet size (e.g. 64 KiB);
* malformed/oversized packets produce a diagnostic and are dropped;
* listener runs on a worker thread/task and forwards decoded messages over a
  bounded channel; it never blocks the audio callback.

A test sends `/audio/play` and `/audio/gain` over loopback and verifies the audio
engine state.

4.5 implements `OscMessage`, the supported `OscArg` variants, `OscBundle` with an
`OscTimetag`, a 64 KiB encode/decode limit, exact address matching and nested
bundle depth limits. `OscSender` binds to the destination address family and
sends one datagram at a time. `OscListener` binds IPv4 or IPv6, runs a worker
thread, decodes with the configured packet limit and forwards `OscEvent`s over
a bounded `sync_channel` using `try_send`. Malformed and oversized datagrams
become diagnostics; channel overflow increments a drop counter. The listener
never blocks a consumer or the audio callback.

The command-to-engine bridge is still a demo-layer mapping: the loopback test in
`crates/fugue-media/tests/osc_control.rs` applies `/audio/play`, `/audio/gain`
and `/audio/stop` to `DecodedSource` and `Gain`. Graph-driven OSC effects remain
later work.

## 7. sACN / E1.31

Implement the data-packet subset in `fugue-io`:

* root layer, framing layer and DMP layer;
* universe (1–63999), priority, sequence, source name/CID;
* 512 DMX slots; start-code zero; intensity in slot 1 for the demo;
* UDP unicast for the loopback test, multicast configuration for production;
* bounded packet size and field validation;
* sender and receiver/decoder for tests.

The lighting node's effect carries universe, channel, level and priority. The
receiver test decodes packets and asserts that the level tracks the RMS signal
with the expected block/window delay.

4.6 implements `SacnPacket` and the root/framing/DMP encoder and decoder for the
fixed 638-byte data packet: CID, source name, priority, sync address, sequence,
options, universe, start code zero and 512 slots. It validates layer lengths,
vectors, universe (1–63999), priority (0–200), source-name bounds, DMP count and
reserved option bits. `SacnSender` sends packets or single-channel `SacnLevel`
effects with an automatic sequence; `SacnReceiver` decodes unicast datagrams and
maps receive timeouts explicitly. Multicast group membership remains deferred;
the sender can still address a multicast destination.

## 8. Two-process audio/lighting demo

The parent process is the coordinator plus audio node A; the child is lighting
node B. The existing QUIC/mTLS host from milestone 3 is extended, not replaced.

```
test process (parent)                         child process
  coordinator                                  node B
  node A: rms input → clamp ── consistent ──►   sACN effect
  audio engine (offline)                         │
  OSC listener (/audio/play, /audio/gain)        └─ UDP sACN → loopback receiver
  asset store (shared path)                         (test process)
```

Flow:

1. Generate or load a short WAV test asset; put it in the local store; verify it.
2. Build the audio/lighting fixture: A has the `rms` host input and a clamp
   operator; B has the sACN effect operator; the edge is consistent with a
   timeout.
3. Parent listens on QUIC and OSC; child dials QUIC with its mTLS identity and
   the parent's sACN receiver address.
4. The test sends OSC `/audio/play` and a gain, then starts the offline audio
   render.
5. Every 20 ms the parent submits the RMS value through `CoordinatorHost`; the
   control transaction reaches B.
6. B drains the sACN effect after commit and sends a UDP packet to the test
   receiver.
7. Assertions:
   * audio output is non-silent and has the expected RMS/peak within tolerance;
   * sACN packets are well formed and their intensity follows the RMS (e.g.
     louder gain produces a higher slot value) with bounded delay;
   * no fault; both nodes commit every tag; the process pair shuts down cleanly.
8. Optional manual CPAL run uses the same fixture with the device backend.

The demo is an integration test/example, not a CLI. Graph/plan transport is still
the shared fixture; asset transfer is the shared store.

4.7 implements this as `fugue-demo`. The fixture puts `rms -> demo.clamp` on A
and the `demo.sacn` effect operator on B, with a consistent 500ms remote edge.
`NodeHost::run_with_effects` drains effects only after the node handles the
commit and the child turns each effect into a `SacnLevel` UDP packet. The parent
stores and decodes a generated WAV, uses a loopback OSC listener for
`/audio/play` and `/audio/gain`, renders two offline passes at gain 0.5 and 1.0,
submits each 20ms RMS window through `CoordinatorHost`, and asserts that the
received sACN levels rise, no node faulted, and the child exits cleanly.

## 9. Work breakdown

Each step is independently testable.

| Step | Deliverable | Exit test |
|---|---|---|
| 4.1 `fugue-sdk` audio traits | `AudioProcessor`, `AudioConfig`, `AudioContext`, borrowed views — **done** | A test processor compiles and processes a block without allocation |
| 4.2 `fugue-media` asset store | BLAKE3 ids, atomic put/get, verify, pin, persisted quota, manifest — **done** | Identical bytes reuse one object; corruption is detected; pinned objects survive eviction |
| 4.3 Decoder and offline engine | Symphonia probe/decode, decoded source, gain, mixer, RMS, WAV output — **done** | A generated sine decodes; gain and RMS match analytic values; output buffer is non-silent |
| 4.4 CPAL adapter | Feature-gated callback, preallocated buffers, counters — **done** | Manual device run reports sample position, callback max and underruns; no allocation in callback (source review) |
| 4.5 OSC | Codec + UDP send/listen — **done** | Message/bundle round-trip; malformed/oversized dropped; `/play` and `/gain` reach the engine |
| 4.6 sACN | Codec + UDP send/receive — **done** | Packet round-trip; universe/channel/priority/sequence validated; malformed rejected |
| 4.7 Two-process demo | Audio/lighting fixture, host effect draining, child mode, QUIC run — **done** | Parent audio is non-silent; child sACN intensity tracks RMS; no fault; clean shutdown |
| 4.8 Docs | `docs/MEDIA.md`, README, MILESTONE_4 status | Reader can reproduce the demo and knows every deferred item |

Steps 4.2/4.3 are the critical path; 4.5/4.6 can proceed in parallel. Start the
two-process demo only after the offline engine and both codecs are green.

## 10. Acceptance mapping

| DESIGN.md §17 area | M4 test |
|---|---|
| Assets | Corrupt/missing prevents arm; identical digest reuses cache; pin/quota behavior |
| Audio | 48 kHz WAV/decoded playback; gain/mix/RMS analytic checks; offline output; optional CPAL callback counters |
| Control bridge | RMS crosses the consistent edge to the lighting node with bounded delay |
| Adapters | OSC round-trip and UDP command; sACN packet round-trip and live level |
| Two processes | Parent audio + child sACN over QUIC/mTLS; no fault; clean shutdown |
| Resource bounds | Bounded decoded buffer/ring; bounded OSC/sACN packets; no audio payload in control frames |

## 11. Deferred and open

* Dynamic audio graphs in IR; `AudioProcessor` is exercised by a code-built
  pipeline first.
* Sample-accurate automation, ramps and timestamped media commands.
* Resampling, channel maps, device negotiation, hot-plug and media transport.
* Remote asset transfer; the demo shares a local store.
* Clock mapping, scheduled audio start and prepare/arm/start (milestone 5).
* Video and A/V synchronization.
* Production device selection and CI hardware.
* OSC pattern matching and full type coverage beyond the M4 subset.
* sACN synchronization packets, universe discovery and multicast group
  management beyond the basic sender/receiver.

## 12. Risks

* **Symphonia feature surface** can pull more codecs than intended; pin the
  feature set and test the formats claimed.
* **CPAL callbacks** are hard to test deterministically; keep the offline path
  authoritative and the device adapter feature-gated.
* **Decoder workers** can grow into a buffering project; the first slice decodes
  offline, and the device ring buffer is bounded and simple.
* **sACN timing** depends on the control interval and window latency; report the
  measured delay, not a claimed hard bound.
* **Two-process host complexity**: effect draining and the media loop touch the
  M3 host. Keep the bridge in the demo layer until its shape stabilises.
* **Asset hashing** uses BLAKE3 as specified; if its build is unavailable in a
  target environment, record the fallback digest algorithm in the manifest
  rather than changing identity silently.
