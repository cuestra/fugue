# Fugue

A Rust-native runtime for distributed, time-aware, heterogeneous dataflow:
show control, installations, audio, video, device orchestration. The design and
the language are drafted in `docs/`.

## Install

Install the `fugue` CLI from crates.io with Rust 1.97.1 or newer:

```sh
cargo install fugue-lang
```

For graph audio on a real output device, include the CPAL backend:

```sh
cargo install fugue-lang --features cpal-backend
```

On Linux the CPAL feature build needs ALSA development headers and `pkg-config`.
The installed binary includes the bundled `lib/fugue` source packages, so
`presence`, `time`, `lighting`, `venue`, `ui` and the other bundled packages
resolve without a repository checkout.

Contributors working from a source checkout can build the same binary with
Cargo:

```sh
cargo build -p fugue-lang --bin fugue --locked
# or run without installing:
cargo run -q -p fugue-lang --bin fugue -- --version
```

## Documentation

Public documentation is at **<https://fugue.cuestra.io>**, with a hands-on
tutorial, the implemented-language reference and a runnable cookbook.

The Docusaurus site lives in [`site/`](site/README.md). Contributor
instructions, local preview, snippet transclusion rules and CI checks are in
[`site/README.md`](site/README.md). Run the docs checks from the repository
root:

```sh
pnpm --dir site install --frozen-lockfile
pnpm --dir site test:snippets
pnpm --dir site check:snippets
pnpm --dir site check:commands
pnpm --dir site typecheck
pnpm --dir site build
pnpm --dir site test:docs-guards
cargo build -p fugue-lang --bin fugue --locked
pnpm --dir site check:examples
```

This repository requires Rust 1.97.1 or newer. It has **milestones 1–6 of
`docs/DESIGN.md` §18 complete**, plus
the Milestone 7 spatial subset: Fugue transforms/aim, scene validation, virtual
moving-head simulation and a read-only Bevy viewport with live scene feeds,
glTF geometry loading and SVG/HTML export. The local layer,
two-node distributed control profile, media vertical slice, clock/lifecycle
playback and text frontend with a `fugue` CLI are all in place.
The local layer is graph IR, validation, a typed Rust builder, a manual operator
registry, a logical-time executor, and recorded-cause replay. It demonstrates
the diamond consistency case, delayed feedback, scheduled actions under virtual
time, and a run replayed to the same tags, commits, effects and diagnostics.

Milestone 3.1 adds `fugue-lang-core`: a validated graph is split by explicit
placement into one plan per node, every cross-node edge is recorded on both
sides, and the destination gets a synthetic local source. Milestone 3.2 adds
resumable tags to the executor. Milestone 3.3 adds the bounded frame codec,
deterministic memory link, and the coordinator/node two-phase transaction.
Milestone 3.4 adds the latest-edge cache and tag-boundary resampling. Milestone
3.5 adds the virtual clock, tag deadlines, fault injection and bounded transport
queues. Milestone 3.6 adds the authenticated QUIC carrier, mutual TLS, the
plan-revision handshake and a real two-process diamond. Milestone 3.7 adds
`docs/DISTRIBUTED.md` and replayable `SimTrace` scenarios. Link-drop
resend/resume and per-edge queue lowering remain the transport gaps.

Milestone 4.1 adds the allocation-free audio-processor contract to `fugue-lang-core`.
Milestone 4.2 adds `fugue-lang-core` with a BLAKE3 content-addressed asset store:
atomic writes, verified reads, corruption eviction, pinning, quotas and JSON
manifests. Milestone 4.3 adds Symphonia probing/decoding, planar audio buffers,
a play/stop source, gain, a fixed-input mixer, an RMS window, a deterministic
offline renderer and a 16-bit WAV writer. Milestone 4.4 adds the
feature-gated CPAL output adapter: a callback-safe device renderer, atomic
position/underrun/timing counters and a manual playback example. Milestone 4.5
adds `fugue-lang-core`: a dependency-free OSC 1.0 codec, exact address matching,
nested bundles, and bounded UDP listener/sender adapters; a loopback test drives
the audio engine. Milestone 4.6 adds the sACN/E1.31 data packet, level effects,
unicast sender/receiver and strict layer validation. Milestone 4.7 adds
`fugue-lang-core`: a consistent RMS edge across two processes over QUIC, host effect
draining, a child sACN sender and an integration test that combines the offline
audio engine, OSC commands, sACN lighting and clean shutdown. `docs/MEDIA.md`
records the implemented media profile, reproduction steps and every deferral.
Milestone 5 adds `fugue-lang-core` and the lifecycle layer: show/local clock
mapping with drift/step rejection, absolute executor time, prepared/armed
scheduled players, PREPARE/ARM/START/STOP over QUIC, start reports and a
two-process coordinated-playback test. `docs/TIMING.md` records the implemented
timing profile and measured behavior. Milestone 6 adds `fugue-lang-core` and
`fugue-lang`: a hand-written span-preserving lexer/parser, resolver and v1
lowering to the canonical IR, stable diagnostics with rendered source locations,
`fugue check`, `inspect`, `build` and local `run`, graph-driven single-player
audio, and a first library-first core slice with modules, constructors,
executable events and handlers, typed actions, package-backed `time::Sequence`,
semver source-package dependencies with `fugue.lock`, and a minimal `fugue lsp`
server with a VS Code client. `docs/CLI.md` records the implemented source
subset, CLI behavior and every deferral. FUG-17 adds the source `presence` package (sensor level to
`enter`/`leave` events with initial state and logical-time hold), role-bound
`lighting::DimmableLight`/`RgbLight` over dimmer/RGB GDTF channels, and
one-shot `audio.player` triggers that restart from frame zero on every trigger
across multiple independent players.

## Layout

```
lib/                    fugue-lang-library: bundled lib/fugue source packages and domain libraries
crates/fugue-lang-core/ fugue-lang-core: IR, pure evaluator, SDK, compiler, runtime, dist, I/O, media, bundle, demo, spatial
crates/fugue-lang/      fugue-lang: CLI binary `fugue`, reusable host, tooling, MCP and bench
crates/fugue-lang-viz/  fugue-lang-viz: Bevy-backed read-only scene viewport with SVG/HTML export
crates/fugue-lang-derive/ fugue-lang-derive: FugueValue derive proc macro
lib/fugue/              source packages embedded in fugue-lang-library (std, spatial, lighting, venue, ui, script, ...)
examples/               runnable text-frontend examples and small assets; see examples/README.md
site/                   public Docusaurus documentation site; see site/README.md
docs/                   design, language, CLI, deployment and milestone documents
editors/vscode/         minimal VS Code language client for `fugue lsp`
fugue.lock              resolved source-package versions and paths for the repository examples
```

Dependency direction is one way: `fugue-lang` (CLI + host) depends on
`fugue-lang-core`, `fugue-lang-library` and `fugue-lang-viz`;
`fugue-lang-library` and `fugue-lang-viz` depend on `fugue-lang-core`; and
`fugue-lang-core` depends on `fugue-lang-derive`. The IR is data, so a graph
authored here can be shipped to a node that has no SDK code at all; operators
are resolved by `(kind, version)` at deployment.

## Try it

From a source checkout, `cargo test` runs 220 integration tests and 2 doctests:
conformance, validation, semantics, effects, replay, placement, resumable tags,
wire, distributed control, latest edges, failure injection, QUIC, scenario
replay, audio contracts, assets, decoding, DSP, the device callback, OSC/sACN
codecs, UDP loopback, clock mapping, lifecycle, scheduled two-process playback,
the text frontend, events and handlers, typed actions, compile-time expansion,
records and action values, formatting, diagnostics, CLI and frontend
equivalence.

With `fugue` installed as above, run the examples from the repository root (the
clone supplies `examples/` and its assets):

```sh
fugue check examples/basic-level.fugue
fugue fmt examples/basic-level.fugue --check
fugue inspect examples/clocked-edge.fugue
fugue build examples/two-node-latest.fugue --json
fugue run examples/audio-lighting.fugue
fugue run examples/events.fugue --input level=0.5 --virtual
fugue run examples/effect-action.fugue --input level=0.5 --virtual
fugue run examples/sequence-action.fugue --virtual
fugue run examples/timer-event.fugue --advance 1.1s --virtual
fugue run examples/stateful-counter.fugue --virtual
fugue run examples/sequence-look.fugue
fugue run examples/audio-player.fugue --virtual
fugue run examples/presence.fugue --virtual
fugue preflight examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets
fugue run examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --virtual
fugue run examples/one-shot-sound.fugue --virtual
# With the cpal-backend feature installed:
fugue run examples/audio-player.fugue
fugue lock examples/package-user.fugue \
  --package lib=examples/lib/gain.fugue \
  --lockfile /tmp/fugue-package-user.lock
fugue check examples/package-user.fugue \
  --package lib=examples/lib/gain.fugue \
  --lockfile /tmp/fugue-package-user.lock
fugue check examples/stdlib.fugue
```

`fugue run` is real-time by default; add `--virtual` for an instant deterministic
run. `--sacn HOST:PORT` and `--osc HOST:PORT` transmit recorded effects, and
`--audio FILE` is a sidecar; graph audio uses the asset-backed `audio.player`
path and requires the `cpal-backend` feature installed as above.

`examples/audio-lighting.fugue` mirrors the milestone-4 control graph: an audio
RMS source, a clamp on a control node, and an sACN lighting effect on a lighting
node. `fugue run` executes it in one local executor and prints the output values
plus the recorded sACN effect. With `--sacn HOST:PORT` or `--osc HOST:PORT` it
transmits those effects. `examples/audio-player.fugue` uses an asset and an
`audio.player` node with graph-controlled gain/play; the `cpal-backend` build
plays it on the default device. It does not enforce placement. See
`examples/README.md` for the full set.

The shortest way to see the shape of the API is
`crates/fugue-runtime/tests/diamond.rs`: it builds `x → (a = 2x, b = x + 1) → c
= a + b`, runs it under virtual time, and asserts that `c` commits `31` and `61`
and never the mixed-version `51` that a naive evaluator would publish.

`crates/fugue-compiler/tests/equivalence.rs` builds the same scalar diamond and a
clock/edge-policy graph through the text compiler and `GraphBuilder`, then
asserts semantic graph equality and equal deployment revisions.
`crates/fugue-lang/tests/cli.rs` exercises check, inspect, build, JSON summaries,
diagnostic spans, warning policy and exit codes.

`crates/fugue-runtime/tests/trace.rs` shows the recording boundary: enable
recording, drive the executor, keep the `Trace`, and replay it into a fresh
executor. Replay compares tags, commits, effects and diagnostics, including a
write that arrives after its instant has already committed and a tag whose
operator faulted.

`crates/fugue-dist/tests/plan.rs` shows the placement split: the diamond becomes
an A plan (`x`, `a`, `c`) and a B plan (`b`), with `x` and `b` recorded as the
two cross-node edges and a synthetic local source on each receiving side.

`crates/fugue-runtime/tests/resumable.rs` shows the distributed tag lifecycle:
mark a source as remote, begin a tag, watch a downstream operator stay blocked,
deliver a value or no-change marker, then commit or abort.

`crates/fugue-sdk/tests/audio_no_alloc.rs` arms a counting allocator around a
prepared block and proves the audio-processor contract does not allocate.
`crates/fugue-media/tests/assets.rs` covers content identity, atomic put/get,
corruption eviction, pinning, quotas and manifest round-trips.
`crates/fugue-media/tests/audio.rs` generates a WAV sine, decodes it through
Symphonia, checks analytic gain/RMS/peak, exercises the mixer and RMS window,
and round-trips the rendered WAV. `crates/fugue-media/tests/device.rs` covers
the callback core; `device_no_alloc.rs` proves that core does not allocate.
From a source checkout, for a manual CPAL run (feature `cpal-backend`, real
output device):
`cargo run -p fugue-lang-core --example cpal_play --features cpal-backend -- FILE.wav`.
`crates/fugue-io/tests/osc_codec.rs` round-trips every supported OSC argument
and nested bundles; `osc_udp.rs` exercises loopback, malformed and oversized
datagrams and shutdown. `crates/fugue-media/tests/osc_control.rs` sends
`/audio/play`, `/audio/gain` and `/audio/stop` over UDP and checks the audio
engine state. `crates/fugue-io/tests/sacn_codec.rs` validates the E1.31 layers
and fields; `sacn_udp.rs` exercises unicast packets, level/sequence effects,
timeouts, malformed and oversized datagrams.
`crates/fugue-demo/tests/two_process_audio.rs` runs the full milestone-4 demo:
a shared asset is decoded, OSC commands set play/gain, 20ms RMS windows cross a
consistent QUIC edge, and the child’s sACN levels rise with gain before clean
shutdown. `crates/fugue-demo/tests/two_process_timing.rs` runs the milestone-5
demo: both nodes prepare and arm a shared WAV, start at one show instant and
report measured start skew.

`crates/fugue-dist/tests/distributed.rs` runs the A/B diamond through the
in-process coordinator and memory link, including a node fault and stale
markers. `crates/fugue-dist/tests/latest.rs` shows latest coalescing and
tag-boundary sampling. `crates/fugue-dist/tests/failure.rs` covers deadlines,
duplication, delay, drop, partition/heal, early progress, queue bounds and
wrong epochs. `crates/fugue-dist/tests/two_process.rs` runs the same diamond
across a parent coordinator + node A and a child node B over mutually
authenticated QUIC. `crates/fugue-dist/tests/replay.rs` replays two-node
scenarios over the memory link and compares both histories.

## What is deliberately absent

`docs/SEMANTICS.md` §10 lists the slice-1 limits and the reasons for them —
scalar-only slots, one producer per input, delays that mean one tag locally, no
consistency regions. §11 is the record of the seven contradictions implementing
the drafts turned up, how LANGUAGE_SPEC 0.3 resolved each, and how that was
checked; the spec's own §13 lists what stays open. §12 defines what a trace
records, why replay uses the applied tag rather than re-scheduling inputs, and
what a trace deliberately does not capture.

`docs/DISTRIBUTED.md` §10 lists the distributed deferrals: QUIC link-drop
resume, per-edge queue lowering, graph/plan transport, coordinator failover,
regional faulting, pipelines wider than one tag, distributed clocks, latest
datagrams, remote effects and production PKI.

`docs/MEDIA.md` §10 lists the media deferrals: dynamic audio graphs,
sample-accurate automation, resampling/downmix/hot-plug, remote asset transfer,
prepared/armed readiness, video, production devices, the remaining OSC subset,
and sACN multicast/sync/discovery.

`docs/CLI.md` §7 lists the frontend deferrals: native module loading, full unit
algebra, full stream/DSP audio graphs, canonical Graph assets (A.7), non-input
sequence actions, spatial bind/observe, exports and textual delayed edges,
`fugue deploy`, canonical graph serialization, complete parser recovery and
production packaging. Sequence lowering is limited to deterministic
`<input>.emit(literal)` scheduled writes; `--audio` remains a sidecar file path.

