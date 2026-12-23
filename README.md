# Fugue

A Rust-native runtime for distributed, time-aware, heterogeneous dataflow:
show control, installations, audio, video, device orchestration. The design and
the language are drafted in `docs/`.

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

Milestone 3.1 adds `fugue-lang-dist`: a validated graph is split by explicit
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

Milestone 4.1 adds the allocation-free audio-processor contract to `fugue-lang-sdk`.
Milestone 4.2 adds `fugue-lang-media` with a BLAKE3 content-addressed asset store:
atomic writes, verified reads, corruption eviction, pinning, quotas and JSON
manifests. Milestone 4.3 adds Symphonia probing/decoding, planar audio buffers,
a play/stop source, gain, a fixed-input mixer, an RMS window, a deterministic
offline renderer and a 16-bit WAV writer. Milestone 4.4 adds the
feature-gated CPAL output adapter: a callback-safe device renderer, atomic
position/underrun/timing counters and a manual playback example. Milestone 4.5
adds `fugue-lang-io`: a dependency-free OSC 1.0 codec, exact address matching,
nested bundles, and bounded UDP listener/sender adapters; a loopback test drives
the audio engine. Milestone 4.6 adds the sACN/E1.31 data packet, level effects,
unicast sender/receiver and strict layer validation. Milestone 4.7 adds
`fugue-lang-demo`: a consistent RMS edge across two processes over QUIC, host effect
draining, a child sACN sender and an integration test that combines the offline
audio engine, OSC commands, sACN lighting and clean shutdown. `docs/MEDIA.md`
records the implemented media profile, reproduction steps and every deferral.
Milestone 5 adds `fugue-lang-clock` and the lifecycle layer: show/local clock
mapping with drift/step rejection, absolute executor time, prepared/armed
scheduled players, PREPARE/ARM/START/STOP over QUIC, start reports and a
two-process coordinated-playback test. `docs/TIMING.md` records the implemented
timing profile and measured behavior. Milestone 6 adds `fugue-lang-compiler` and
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
crates/fugue-ir        canonical graph IR, tags, wire values, validation
crates/fugue-sdk       operator contracts, audio-processor contract, registry, typed graph builder
crates/fugue-runtime   local executor: tags, staging, clocks, effects, replay, resumable tags
crates/fugue-dist      planner, wire, memory fault matrix, coordinator/node, QUIC/mTLS host
crates/fugue-media     BLAKE3 asset store, Symphonia decoder, DSP, offline and optional CPAL output
crates/fugue-io        dependency-free OSC and sACN/E1.31 codecs and UDP adapters
crates/fugue-clock     show/local clock mapping, synthetic/system clocks and admission
crates/fugue-compiler  text frontend: lexer, parser, resolver, v1 IR lowering and diagnostics
crates/fugue-lang      the `fugue` binary: check, inspect, build, run and lsp
crates/fugue-spatial   spatial math primitives and schemas for the Fugue spatial library
crates/fugue-scene     scene descriptor validation and snapshots
crates/fugue-sim       virtual spatial devices and deterministic scenarios
crates/fugue-viz       Bevy-backed read-only scene viewport with SVG/HTML export
crates/fugue-demo      audio/lighting and scheduled-playback fixtures, children and tests
examples/*.fugue       runnable text-frontend examples; see examples/README.md
examples/assets/       small example assets, including the spatial glTF triangle
site/                  public Docusaurus documentation site; see site/README.md
docs/LANGUAGE_SPEC.md  language draft (0.3)
docs/DESIGN.md         technical design draft (0.3)
docs/SEMANTICS.md      executor semantics: the decisions the drafts leave open
docs/MILESTONE_3.md    distributed-control plan and the 3.1–3.7 boundary
docs/MILESTONE_4.md    asset, audio, OSC, sACN and demo plan and 4.1–4.8 status
docs/MEDIA.md          implemented media profile, reproduction and deferrals
docs/MILESTONE_5.md    clocks, lifecycle, timing and coordinated-playback plan/status
docs/MILESTONE_6.md    text frontend, CLI, diagnostics and frontend-equivalence plan/status
docs/MILESTONE_7.md    spatial schemas, Fugue transforms and headless simulation plan
docs/MILESTONE_8.md    calibrated fixtures, authorized inputs and hybrid visualization plan/status
docs/MILESTONE_9.md    venue inventory, typed bindings, ownership, preflight and cue/timeline plan
docs/MILESTONE_10.md   browser UI, headless interaction, scripts, rehearsal and agent tooling plan
docs/MILESTONE_11.md   pure Fugue functions, bounded evaluation and rehearsal policy migration
docs/MILESTONE_12.md   venue policy, binding resolution and observed inventory in Fugue
docs/MILESTONE_13.md   stateful show logic, handler computation and interactive cue playback
docs/MILESTONE_14.md   typed Rust/Fugue values, export handles and native pure functions
docs/MILESTONE_15.md   integers, enums, strings, fugue test and script policy migration
docs/MILESTONE_16.md   reusable host, native modules, Cargo projects and native lock entries
docs/ROADMAP.md        proposed roadmap: show logic in Fugue, Rust and Cargo interop
docs/RELEASING.md     packaging, crates.io publishing and release procedure
docs/LIGHTING.md       implemented fixture profiles, patches, GDTF subset and sACN output
docs/CLI.md            implemented text subset, CLI commands, diagnostics and deferrals
docs/AUDIO_GRAPH.md    implemented A.1–A.6 graph-driven asset, player and CPAL audio profile
docs/CORE.md           implemented package-backed modules, events, handlers, actions and stdlib time
lib/fugue/             source-library root (std, spatial and lighting packages)
lib/fugue/std/         TOML-manifested source standard library (signal and time packages)
lib/fugue/spatial/     source spatial records, transforms and aim modules
lib/fugue/lighting/    source fixture profiles, patches, simple lights and sACN adapter modules
lib/fugue/presence/    source presence module over a sensor level
lib/fugue/venue/       source venue inventory, validation, resolution and observed comparison
lib/fugue/cue/         source cue-list records and GO/cancel player
lib/fugue/timeline/    source timeline records and event-crossing player
lib/fugue/ui/          source panel, layout and widget descriptors
lib/fugue/script/      source script, anchor, annotation and score records
lib/fugue/rehearsal/   source rehearsal entry presets and reconciliation records
crates/fugue-tooling/  shared read-only tool descriptors and projections
crates/fugue-mcp/      read-only MCP adapter over the tooling surface
crates/fugue-bench/    version-pinned FugueBench corpus and metrics
fugue.lock              resolved source-package versions and paths for the repository examples
docs/TIMING.md         implemented clock/lifecycle profile and timing limits
docs/DISTRIBUTED.md    implemented distributed profile, transport and limits
editors/vscode/        minimal VS Code language client for `fugue lsp`
```

Dependency direction is one way: `fugue-lang-ir` ← `fugue-lang-sdk` ← `fugue-lang-runtime`,
`fugue-lang-ir` ← `fugue-lang-dist`, `fugue-lang-ir` ← `fugue-lang-sdk` ← `fugue-lang-media`,
`fugue-lang-ir` ← `fugue-lang-clock`, and `fugue-lang-ir` ← `fugue-lang-sdk` ← `fugue-lang-compiler`.
`fugue-lang` is the process boundary over `fugue-lang-compiler`, `fugue-lang-dist` and the
built-in demo registry. `fugue-lang-io` is a standalone protocol/transport crate; the
audio/OSC bridge lives in the media and demo integration tests. `fugue-lang-demo`
combines the media, I/O, clock and distributed crates for the two-process demos.
The IR is data, so a graph authored here can be shipped to a node that has no SDK
code at all; operators are resolved by `(kind, version)` at deployment.

## Try it

```sh
cargo test          # 220 integration tests and 2 doctests: conformance, validation,
                    # semantics, effects, replay, placement, resumable tags, wire,
                    # distributed control, latest edges, failure injection, QUIC,
                    # scenario replay, audio contracts, assets, decoding, DSP,
                    # the device callback, OSC/sACN codecs, UDP loopback, clock
                    # mapping, lifecycle, scheduled two-process playback, the text
                    # frontend, events and handlers, typed actions, compile-time
                    # expansion, records and action values, formatting,
                    # diagnostics, CLI and frontend equivalence
cargo run -q -p fugue-lang --bin fugue -- check examples/basic-level.fugue
cargo run -q -p fugue-lang --bin fugue -- fmt examples/basic-level.fugue --check
cargo run -q -p fugue-lang --bin fugue -- inspect examples/clocked-edge.fugue
cargo run -q -p fugue-lang --bin fugue -- build examples/two-node-latest.fugue --json
cargo run -q -p fugue-lang --bin fugue -- run examples/audio-lighting.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/events.fugue --input level=0.5 --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/effect-action.fugue --input level=0.5 --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-action.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/timer-event.fugue --advance 1.1s --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/stateful-counter.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/sequence-look.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/audio-player.fugue --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/presence.fugue --package-root lib --virtual
cargo run -q -p fugue-lang --bin fugue -- preflight examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --package-root lib
cargo run -q -p fugue-lang --bin fugue -- run examples/simple-lights.fugue --venue examples/venue-room.fugue --asset-root examples/assets --package-root lib --virtual
cargo run -q -p fugue-lang --bin fugue -- run examples/one-shot-sound.fugue --package-root lib --asset-root examples/assets --virtual
cargo run -q -p fugue-lang --features cpal-backend --bin fugue -- run examples/audio-player.fugue
cargo run -q -p fugue-lang --bin fugue -- check examples/package-user.fugue \
  --package lib=examples/lib/gain.fugue
cargo run -q -p fugue-lang --bin fugue -- check examples/stdlib.fugue
```

`fugue run` is real-time by default; add `--virtual` for an instant deterministic
run. `--sacn HOST:PORT` and `--osc HOST:PORT` transmit recorded effects, and
`--audio FILE` is a sidecar; graph audio uses the asset-backed `audio.player`
path and the same `--features cpal-backend` build.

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
For a manual CPAL run (feature `cpal-backend`, real output device):
`cargo run -p fugue-lang-media --example cpal_play --features cpal-backend -- FILE.wav`.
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

