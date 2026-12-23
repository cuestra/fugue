# Fugue — Technical Design

**Version:** 0.3 draft · **Companion:** LANGUAGE_SPEC.md

## 1. Objectives and decisions

Build a Rust-native, embeddable runtime for distributed, temporal, heterogeneous dataflow. The textual DSL, Rust builder and visual authoring tools share a canonical graph IR. Initial target is non-safety-critical entertainment control on Linux, with portable control execution later. Cuestra is a prospective host, not a dependency. Avoid implementing codecs, PTP stacks or a general-purpose language from scratch. The core must be usable without cloud services.

Success means a two-node demonstration can preload an audio asset, schedule playback, derive an RMS signal and drive a remote lighting output, while exposing timing and failure diagnostics. Hard real-time certification, automatic placement, full video compositing, arbitrary live graph edits and exactly-once effects are non-goals for the first release.

## 2. Architecture

```mermaid
flowchart TD
    DSL[Text DSL] --> IR[Typed graph IR]
    SDK[Rust graph builder] --> IR
    UI[Visual authoring] --> IR
    IR --> V[Validator and planner]
    V --> A[Node A plan]
    V --> B[Node B plan]
    A --> R1[Node runtime]
    B --> R2[Node runtime]
    R1 <-->|Control and media edges| R2
    CAS[Asset store] --> R1
    CAS --> R2
    IR --> Scene[Typed library descriptors]
    Scene --> Viz[Visualizer]
    R1 -->|State telemetry| Viz
    R2 -->|State telemetry| Viz
```

The compiler elaborates templates and syntax into graph instances. Validation is shared across frontends. The planner resolves operator versions, node capabilities, clock domains, transport and asset requirements. Each node receives a revision-pinned plan. The coordinator manages deployment and monitoring, but does not participate in every signal update or audio callback.

## 3. Workspace and dependencies

Start with five crates: `fugue-lang-core` (schemas and validation), `fugue-lang-core` (typed builder and operator contracts), `fugue-lang-core` (local scheduling, clocks and transport), `fugue-lang-core` (audio and assets), `fugue-cli` (run/deploy/inspect). Add `fugue-lang-core`, `fugue-macros`, `fugue-video` and transport-specific crates when justified. Candidate libraries: serde, petgraph, Tokio, Quinn, BLAKE3, CPAL, Symphonia, tracing, proptest; later Chumsky, GStreamer and wgpu. These are candidates, not audited dependency selections. Keep platform-specific libraries behind feature gates.

## 4. Canonical IR

Use a versioned, serializable graph with stable IDs, independent of Rust memory layout. Separate graph intent from resolved deployment plan. A graph may additionally contain generic typed structural descriptors referencing graph ports. Scene, UI, score and venue descriptors are library schemas, not special core IR variants. A graph contains module requirements, type schemas, assets, clock declarations, operator instances, edges, handlers and exported ports. Each operator records kind/version, parameters, port schemas, execution class and capability requirements. Each edge records endpoints, consistency, clock, queue policy and optional transport constraints. Source locations and editor layout are non-semantic metadata.

```json
{
  "schema_version": 7,
  "operators": [
    {"id":"rms", "kind":"audio.rms", "version":"0.1.0",
     "parameters":{"window_ns":20000000}, "placement":"foh"},
    {"id":"wash", "kind":"dmx.intensity", "version":"0.1.0",
     "placement":"stage"}
  ],
  "edges": [
    {"from":"rms.energy", "to":"wash.level",
     "policy":"latest", "timeout_ns":500000000}
  ]
}
```

This is an illustrative fragment, not a complete valid graph. Use JSON for inspection and authoring initially; choose a canonical binary encoding only after profiling. Compute revision digests over a documented canonical representation, excluding editor metadata. Stable IDs must survive unrelated edits; do not derive them solely from topological order. Version schemas independently from operator implementations. Reject unknown required features.

## 5. Compilation and deployment planning

Pipeline: parse → name resolution → type inference/checking → graph elaboration → validation → placement → transport lowering → per-node plans. Validate strongly connected components after removing explicitly delayed edges. Check single producers, clock conversions, capability requirements, media format compatibility and queue bounds. Use explicit placement initially; unplaced operators run on a default node only in single-node mode. Later cost-based placement can consider bandwidth, CPU/GPU availability and latency, but must never relocate physical effects without permission.

Remote edges lower to paired send/receive operators with stable edge IDs. Pure subgraphs may eventually be replicated or moved only if semantic equivalence is preserved. A plan includes graph digest, epoch, operator artifacts, resource bindings, required assets and negotiated formats. Diagnostic errors should identify the original source span or graph node.

## 6. Rust SDK and operator registry

```rust
pub trait ControlOperator: Send {
    fn evaluate(&mut self, ctx: &EvalContext,
                inputs: &InputSnapshot,
                outputs: &mut OutputBatch) -> Result<(), OperatorError>;
}
pub trait AudioProcessor: Send {
    fn prepare(&mut self, config: &AudioConfig) -> Result<(), PrepareError>;
    fn process(&mut self, ctx: &AudioContext,
               input: AudioView<'_>, output: AudioViewMut<'_>);
}
```

Illustrative APIs: define concrete types and lifetime rules in the SDK before stabilising traits. Factories instantiate operators from validated parameters. Registry descriptors provide stable identifiers, type schemas, effects and execution constraints. A typed builder exposes `Signal<T>`, `Event<T>` and `Stream<T>` graph handles, not runtime values. Derive macros generate descriptors and schema mappings later; manual registration is sufficient for MVP. Native modules are statically linked. Dynamic plugins require a versioned C ABI or process protocol; WASM/WIT is a later option for isolated control operators. Rust `Send` does not guarantee real-time safety or purity.

## 7. Local reactive execution

Maintain a topologically ordered graph, committed signal slots, per-tag staged outputs and bounded event queues. For each input tag, mark reachable operators dirty, evaluate in dependency order and stage outputs. Commit the batch before exposing it to downstream external observers. Effects are queued after commit; failed effects produce diagnostics, not rollback of physical actions. State operators read prior committed state and stage new state. Use a deterministic single-threaded executor first; parallelize independent pure work only after measuring.

Time-driven operators use a scheduler with injectable clock and priority queue. Virtual time advances to the next scheduled tag during tests. Guard against unbounded microsteps and excessive operator execution time. The async I/O runtime supplies timestamped inputs and consumes effects; it does not run the audio callback.

## 8. Distributed progress and consistency

For the MVP, use a coordinator-sequenced control transaction profile: a single logical sequencer assigns tags to admitted consistent inputs and distributes batches to participating nodes. For each consistent remote edge, the sender emits a value or explicit no-change/progress marker per relevant tag. The receiver waits for all required predecessors before committing. Process tags in order within a bounded in-flight window. A timeout faults the affected region; do not silently downgrade consistency. This is deliberately conservative and introduces a coordinator dependency for new consistent transactions. Already scheduled local playback can continue under its declared disconnect policy.

Latest edges bypass this barrier, using sequence numbers and staleness tracking. A later decentralised algorithm may use per-edge frontiers or vector dependencies; it must demonstrate equivalent semantics before replacing the sequencer. A full global barrier at audio sample rate is explicitly prohibited. Control regions operate at bounded event/control rates, and media clocks are separate.

Example: x=20 is tagged 42. Branch A sends 40; branch B sends 21. The join waits until both tag-42 values (or appropriate progress markers) arrive, then commits 61. If B misses its deadline, the join faults instead of emitting 51.

## 9. Transport

Use authenticated QUIC connections between nodes for control. Reliable streams carry commands, consistent updates, progress markers and deployment messages; datagrams may carry latest telemetry. Frame headers include protocol version, epoch, edge ID, sequence, logical tag and optional presentation time. Bound frame size and queue depth; reject unknown epochs and incompatible schemas. Separate high-priority commands from bulk diagnostics. QUIC delivery is not a deadline guarantee. Acknowledgement means accepted or executed only when explicitly distinguished in the protocol.

Reconnect exchanges revision and epoch, re-establishes current signal snapshots and discards expired commands. Deduplication is bounded by epoch and retention window. Crash recovery does not promise exactly-once device effects. Media transports are separate adapters (RTP/AES67, ST 2110, SRT/WebRTC as appropriate), not generic serialized control messages. Initial implementation can use only local audio and remote scalar control.

## 10. Clock service and scheduling

Expose `Clock::now`, mapping between clock domains, uncertainty and health. On Linux, integrate with system/PTP clock facilities rather than implement PTP. Use monotonic local scheduling mapped to the show clock; handle clock steps by invalidating mappings or rearming, not silently changing committed schedules. Track audio device sample position and display presentation separately. Measure output latency and compensate where possible.

For a scheduled action at T, admission requires sufficient lead time for network delivery, preparation and scheduling. A practical budget is lead ≥ estimated delivery bound + preparation bound + clock uncertainty margin + scheduling margin. On general-purpose networks these are measured operating budgets, not proven worst-case bounds. Report requested versus actual presentation time and uncertainty. Test using synthetic drift, jitter and clock steps.

## 11. Asset subsystem

Build resolves paths, hashes content with BLAKE3, probes metadata and creates a manifest. A content-addressed store supports local disk and optionally HTTP/object storage. Nodes download to temporary files, verify digest, then atomically publish to cache. Use chunked transfer/resume later for large files; pin required assets for active revisions. Enforce disk quotas and prevent eviction of pinned content. Separate cached, verified, decoded/prepared and armed states. Never fetch a required asset on the real-time callback. Treat media parsers as an attack surface; limit sizes and resource use.

## 12. Media execution

Audio: CPAL device callback drives fixed or negotiated blocks. Decoder workers feed bounded preallocated ring buffers. A compiled DSP graph runs in dependency order using a buffer pool. Timestamped parameter commands enter via bounded SPSC queues; map show timestamps to sample offsets and apply ramps or step changes as declared. No allocation, locks, blocking I/O or logging in the callback; publish counters through atomics or queues. A 128-frame block at 48 kHz spans 2.67 ms; actual end-to-end latency includes device, decoder and network buffering. Measure callback duration and underruns rather than promise this as total latency.

Video: later use GStreamer for decoding/transport and wgpu or native GPU backends for composition. Negotiate frame formats, colour space, clock and ownership. Preserve GPU-local resources; external-memory import is platform-specific and not guaranteed zero-copy. Use bounded frame queues, presentation deadlines and explicit late-frame policy. Avoid routing frame payloads through the control executor.

Control/media bridge: latest parameters may use atomic snapshots, while sample-accurate automation needs ordered timestamped commands. Analysis operators emit bounded-rate signals with source timestamps and declared window latency. Feedback from media to control and back must include explicit delay to avoid instantaneous cycles.

## 13. Deployment lifecycle

Coordinator sends PREPARE(revision, epoch, plan); nodes validate capabilities, fetch assets and initialize resources, returning READY or ERROR. ARM pins resources and establishes clock health. START(T) is sent with lead time; nodes acknowledge admission and execute locally at T. STOP cancels pending work and applies declared output policy. Heartbeats report health, not timing correctness. A two-phase readiness protocol cannot guarantee atomic physical start during a partition; report partial start and issue best-effort stop according to production policy. For MVP, reject hot edits while running; stop and deploy a new epoch. Later migration requires stable IDs, compatible state schemas and explicit transition boundaries.

## 14. Host API and observability

Expose compile/validate, prepare, arm, start, stop, emit, subscribe and inspect APIs. The Rust host owns runtime lifecycle; a Cuestra adapter may translate cues or timelines into IR without textual round-tripping. Export graph topology, operator health, signal values and staleness, queue depth, dropped frames, underruns, clock uncertainty, asset readiness and requested/actual event timestamps. Record external inputs, clock reads, seeds, graph digest and operator versions for replay. Media recording is opt-in due to bandwidth and privacy; replay without captured media cannot reproduce media-derived outputs. Avoid unbounded telemetry and redact secrets.

## 15. Security and failure model

Authenticate node identities, authorize deployment and command injection, and restrict device/asset capabilities. Use TLS credentials provisioned out of band. Reject malformed or oversized graphs and messages. Native Rust modules are trusted code; untrusted extensions need process or WASM isolation with resource limits. Failures include node crash, partition, clock degradation, asset corruption, queue overflow and device loss. Default to fault and notify; per-output hold/fade/silence policies must be configured and tested. Do not use this runtime as a safety-rated interlock for machinery, pyrotechnics or life-safety systems.

## 16. Spatial architecture, visualization and simulation

### 16.1 Separation of responsibilities

Spatial support is an optional library of Fugue. The runtime remains authoritative for control state, and the renderer is a subscriber. The scene hierarchy describes spatial relationships; it is not the dependency graph or deployment topology. Transform computations lower to ordinary typed operators, so their placement, progress and failure semantics remain unchanged. Do not require Bevy, a GPU or a physics engine on headless nodes.

Add `fugue-lang-core` (math and frame operators), `fugue-lang-library` (schemas and descriptors), `fugue-lang-library` (virtual devices and scenarios), `fugue-lang-viz` (viewport), and later `fugue-lang-library` and `fugue-mvr` (interchange and fixture mapping). Use glam internally, with stable wire types independent of its layout. Bevy/wgpu is the initial native renderer candidate; browser delivery can use Bevy WASM or Three.js behind the same scene protocol. Rapier is a later optional physics backend. These choices are not benchmarked.

### 16.2 Scene IR and validation

The spatial library descriptor is revision-pinned and uses stable object IDs, schema references, parent IDs, geometry asset IDs and property-to-port mappings. Example fragment:

```json
{
  "structures": [{"schema":"spatial.scene@1", "value": {
    "objects": [
      {"id":"spot", "schema":"lighting.moving_head@1",
       "parent":"stage", "properties": {
         "orientation":{"port":"aim.output"},
         "intensity":{"port":"level.output"}
       }}
    ]
  }}]
}
```

This fragment omits the referenced objects and ports. Validate unique IDs, parent existence, acyclic hierarchy, schema compatibility, units, transform conventions and property producer uniqueness. Include semantic scene data in the revision digest; exclude viewport camera position and editor layout. Static geometry uses the existing content-addressed asset subsystem. Importers normalize coordinate conventions, preserve source identifiers where possible and report unsupported features instead of silently inventing device mappings.

### 16.3 State replication and rendering

Expose an authorized scene subscription with revision, epoch, object ID, property ID, logical tag, optional presentation timestamp, value and quality/staleness. Initial subscription obtains a snapshot and a sequence cursor at a defined boundary; subsequent deltas carry sequence numbers. On gaps or revision changes, discard incompatible deltas and resnapshot. For consistent visualization, publish complete committed transactions; for latest telemetry, label mixed-age state and permit coalescing. Bound subscriber queues and rates; a slow viewer must never block control or audio execution.

The viewport maps object IDs to local ECS entities, loads verified geometry asynchronously and updates render transforms on its own frame loop. Interpolate timestamped poses within a bounded presentation buffer; mark stale data and distinguish commanded from measured pose. Rendering does not change runtime state. Media previews use separate negotiated streams with explicit authorization and bandwidth limits. Do not send raw audio/video through property deltas.

Interactive edits have two distinct paths: design-time scene changes create a new graph revision; runtime manipulation emits authorized input events or signal updates through declared sources. A read-only observer cannot write to hardware. For the MVP, structural edits require stop/redeploy as elsewhere in the runtime.

### 16.4 Hardware adapters and simulation

A fixture adapter maps semantic properties to calibrated pan/tilt, intensity and colour channels using a fixture profile and patch. Validate address conflicts, channel ranges, axis limits and configured loss-of-tracking policy before arm. Keep requested state and measured feedback separate; DMX transmission is not confirmation of fixture motion. A simulation adapter consumes the same desired properties and may model response delay and limits. Both use the existing source/sink interfaces and capability checks.

The simulation harness drives the executor with virtual time and recorded or synthetic input traces. Advance to the next scheduled occurrence rather than depending on wall-clock rendering frames. Deterministic tests use explicit seeds, fixed operator versions and defined ordering. Physics, if enabled, runs at an explicit timestep and is treated as a stateful operator; fidelity and cross-platform reproducibility are separate validation problems. Default simulation capabilities deny physical I/O. Hybrid mode requires explicit binding selection and arming, and real hardware continues to use physical clocks. No safety-rated machinery control is provided.

### 16.5 Interchange and spatial media

Prioritize glTF/GLB for geometry, GDTF for lighting fixture profiles and MVR for venue/fixture interchange. Treat OpenUSD and URDF as later import/export candidates, not canonical IR dependencies. Use the existing asset cache for geometry and profile content; restrict archive extraction, parser resource use and external references. Spatial audio and projection mapping are explicit render operators consuming poses, geometry and media streams. Their control-to-media bridges use existing clock mapping and buffering contracts. Acoustic modelling, photometric accuracy, occlusion and projector calibration are deferred beyond the initial viewport.

### 16.6 Spatial acceptance criteria

| Area | Acceptance test |
|---|---|
| Transform math | Nested rigid transforms agree with known reference poses; reject cycles and frame mismatches |
| Reactivity | Tracking update drives aim and virtual fixture from the same committed state |
| Replication | Inject dropped deltas and revision changes; viewer resnapshots and labels stale state |
| Isolation | Slow/disconnected viewer cannot stall control or audio; headless build runs without GPU |
| Simulation | Replay virtual-time scenario twice and compare ordered control outputs |
| Hardware | Validate patch conflicts and limits; verify sACN mapping against a test fixture or receiver |
| Security | Simulation cannot access physical adapters by default; unauthorized viewer writes fail |

The spatial MVP is a geometric preview, not a photometrically accurate lighting simulator or a safety validation tool. No frame-rate or timing targets are claimed until measured on documented hardware.

## 17. Verification and acceptance

| Area | Proposed acceptance test |
|---|---|
| Local semantics | Diamond graph never publishes mixed versions; deterministic replay of recorded scalar inputs |
| Distribution | Inject delay, duplication, disconnect and reconnect; consistent join faults on missing progress |
| Clock | Simulate drift and steps; reject commands outside declared uncertainty/lead budget |
| Assets | Corrupt or missing file prevents arm; identical digest reuses cache |
| Audio | 48 kHz playback and RMS; measure callback p99/max and underruns under representative load |
| Scheduling | Two nodes report requested/actual start; measure skew with loopback or external capture |
| Resource bounds | Saturate queues; verify declared overflow policy and bounded memory |
| Security | Reject unauthorized commands, invalid epochs and malformed payloads |

Use unit tests, property tests, virtual-time simulation and integration tests with two processes. Add hardware-in-loop tests for audio/DMX timing. Initial engineering targets (not measured guarantees): 30 minutes of playback without underruns on a documented test machine, and scheduled two-node control skew below 5 ms on a healthy wired LAN with suitable clock sync. Publish hardware, load, measurement method and observed distribution. Audio sample alignment is a separate later target.

## 18. Implementation milestones

1. Graph IR, validation, typed builder and manual operator registry. Demonstrate a local diamond graph and delayed feedback.
2. Virtual-time executor, events, state and trace replay. Demonstrate scheduled actions and deterministic tests.
3. Two-process transport, explicit placement, latest edges and sequenced consistent transactions. Demonstrate failure injection.
4. Asset cache, audio player, gain/mix/RMS and OSC/sACN adapters. Demonstrate local audio with remote lighting.
5. Clock mapping, prepare/arm/start protocol and timing instrumentation. Demonstrate coordinated playback on two nodes.
6. Text parser, generic constructors, module composition, CLI, formatter and structured diagnostics. Verify textual and Rust frontends produce equivalent IR; expose registry introspection and draft-check tooling.
7. Spatial schemas, transform operators and headless simulation; add a read-only Bevy viewport and glTF loading. Demonstrate a tracked marker driving a virtual moving head.
8. Add calibrated GDTF fixture binding, authorized interactive inputs and hybrid visualization; demonstrate the same desired state driving a virtual fixture and sACN hardware.
9. Venue inventory, typed bindings, resource ownership, virtual venue and preflight; add cue list/timeline libraries and editor projections.
10. Browser UI, headless interaction tests, script anchors and rehearsal presets; integrate agent tools and benchmark generation.
11. [Implement rehearsal policy in Fugue](MILESTONE_11.md) using typed pure functions, bounded evaluation and collections. Verify parity with the Rust helpers.
12. [Implement venue policy in Fugue](MILESTONE_12.md) with bounded inventory validation, binding resolution and observed comparison. Keep patch I/O and resource enforcement native.
13. Milestones 13–17 are proposed in the [roadmap](ROADMAP.md): stateful behaviour, a typed Rust boundary, library language features, Cargo-backed packages and domain rules in Fugue. Self-compilation is not a goal.

Later: optional video, spatial media, score following, sandboxed plugins, decentralised progress and live edits only after profiling and semantic review.

Each milestone is a testable vertical slice, not a calendar commitment. Prefer the Rust SDK before the parser so the runtime can be evaluated independently of syntax.

## 19. Risks and unresolved decisions

| Risk | Mitigation |
|---|---|
| Scope expands into a full media framework | Reuse existing codecs and backends; audio-only MVP |
| Consistency stalls under network jitter | Explicit latest boundaries; bounded waits and diagnostics |
| Hardware clocks drift | Clock mappings, resampling and measured uncertainty |
| Native plugins violate execution contracts | Trusted modules, profiling, isolation for untrusted code |
| IR freezes too early | Versioned experimental schemas and conformance fixtures |
| Distributed start partially succeeds | Readiness checks, explicit failure reporting and output policies |

Open design work: scene schema evolution, calibration, pose interpolation, browser renderer selection and spatial simulation fidelity; formal progress protocol under multiple sources, schema canonicalization, operator state snapshots, transport security provisioning, media format negotiation, plugin ABI and deployment grammar. No implementation or benchmark has been performed for this draft.

## 20. Prior art and reading

Conceptual references (not a current-version dependency audit): [Lingua Franca](https://www.lf-lang.org/) for logical time and distributed reactors; [Timely Dataflow](https://github.com/TimelyDataflow/timely-dataflow) for progress tracking; [GStreamer](https://gstreamer.freedesktop.org/) for media clocks and negotiation; [Faust](https://faust.grame.fr/) for DSP composition; [Antescofo](https://antescofo-doc.ircam.fr/) for live temporal programming; [Halide](https://halide-lang.org/) for separating algorithm and schedule; [Wasmtime](https://wasmtime.dev/) for portable isolated extensions. Study these before committing to a novel runtime algorithm.

Spatial references: [glTF](https://www.khronos.org/gltf/), [GDTF/MVR](https://gdtf-share.com/), [ROS TF2](https://docs.ros.org/en/rolling/Concepts/Intermediate/About-Tf2.html), [Bevy](https://bevy.org/), [Rapier](https://rapier.rs/) and [OpenUSD](https://openusd.org/). These are conceptual references, not verified integration commitments.


## 21. Library-first architecture and authoring

Version 0.3 supersedes the earlier specialized scene/sequence syntax and separate universal scene/UI IR proposal. Keep the core small: typed reactive graph, logical time, state, effects, modules, placement and generic structural construction. Package schemas describe domain objects, child slots, event ports, capability requirements and editor metadata. A library validator handles domain constraints; core validation still enforces types, graph invariants and capabilities. Required unknown schemas fail closed. Specialized media backend IRs remain implementation details.

Use a common package manifest and registry for Rust and Fugue packages. Pin package versions and artifact digests. Start with static linking and trusted validators; later isolate executable extensions. A deferred action lowers to a finite effect plan with target and typed captures, not a native closure. Resolve target placement and authorization during planning and invocation. Initially elaborate finite graphs and static structural children; dynamic cue data is allowed only within existing operator contracts. Live structural edits require a new revision and stop/redeploy until migration semantics exist.

| Package family | Responsibility |
|---|---|
| std::time, std::state, std::asset | Timers, sequences, state machines, assets |
| fugue::timeline, fugue::verify | Tracks, interpolation, temporal monitors |
| fugue::spatial, fugue::ui | Geometry, scene descriptors, panels |
| fugue::audio, fugue::video | Media operators and native backends |
| fugue::inventory, fugue::network | Device schemas, discovery and topology |
| show::control, show::theatre | Cues, scripts, scores and rehearsal |
| show::venue, show::lighting | Venue composition, fixture patches and calibration |

Package names are illustrative namespaces, not a commitment to one crate per package. Prefer Fugue implementations of cue state machines, sequencing and UI composition; Rust implements drivers, codecs, transports, rendering and simulation infrastructure.

Editor projections are registered against versioned types. A projection describes editable fields, stable IDs, validation and semantic edit operations. Cuestra can present cue list, timeline, script, scene, panel, dataflow and source views of related structures. Edits are atomic against a base revision, validated before commit, and support undo at the authoring layer. Arbitrary computed structures may be read-only projections; never promise lossless source round-tripping. Keep Cuestra's main React/TypeScript application separate from the optional Fugue UI library.

## 22. Deterministic testing and replay

Extend the existing virtual clock executor rather than implement a second interpreter. Inject clock, transport, external inputs, random sources and scheduling through SDK interfaces. Use a deterministic priority queue ordered by tag and stable identity; settle each tag and microsteps before point assertions. Temporal monitors observe committed transactions and schedule deadline checks without altering production effects. Fail on unresolved progress or budget exhaustion. Explicitly distinguish sampled predicates from continuous guarantees.

Candidate modules: fugue-sim (virtual nodes/network/devices), fugue-test (discovery, fixtures, runner), fugue-monitor (temporal assertions), fugue-trace (record/replay), fugue-mock (standard adapters). Begin as modules in existing crates; split when justified. Test fixtures pin graph, package and venue revisions, seed and initial state. Network simulation models reliable delivery, retransmission and expiry separately from packet loss. Simulate clock drift, partitions, device faults and reconnect. Record accepted/executed/presented timestamps separately. Media capture uses bounded buffers and explicit tolerances; HIL tests measure actual output and require explicit authorization.

CLI proposals: `fugue test --filter opening --seed 42 --report junit`, `fugue test --trace traces/`, `fugue viz --replay traces/opening.ftrace`. Failure reports include source/graph ID, tag, expected/actual, node, seed and trace reference. Property-based scenarios use finite generated input sequences and shrink failures. The visualizer can scrub traces, show event histories, dependencies, spatial overlays and media previews. No replay guarantee for uncaptured nondeterministic inputs or incompatible native operators.

Acceptance: deterministic repeated traces; inclusive temporal boundaries; missed transient violations detected; mock command counts; partition recovery and stale-state handling; no real I/O from default tests; bounded media capture; HIL timing reported separately. Implement basic tests alongside milestone 2, not after the UI.

## 23. Reactive UI implementation

Use generic structural descriptors for component trees, stable IDs, property bindings, layout and event ports. First renderer: browser DOM, with a lightweight TypeScript runtime (SolidJS is a candidate, not a language dependency). Serve authenticated panel descriptions and snapshot/delta subscriptions over a browser-compatible transport such as WebSocket; bridge to the existing node protocol. Do not require browser QUIC support or compile arbitrary generated JavaScript. Evaluate only a restricted typed local expression subset. Native Bevy UI is optional later; SceneView uses the spatial renderer or a separately negotiated preview.

Keep per-mount UI state and authenticated session state separate from program state. Input events carry instance ID, revision, command ID and authorization context. Validate target permissions, payload, epoch and expiry at the server/runtime. Coalesce high-rate fader updates only when declared safe; never coalesce GO-like discrete events. Distinguish pending, accepted, executed and confirmed values. On reconnect resnapshot and discard expired commands. Bound subscriber queues; UI must not stall real-time processing. Provide accessible DOM controls, keyboard/touch support, layout primitives and theme tokens. MVP widgets: Row, Column, Grid, Text, Button, Slider, Toggle, Indicator. Later meters, cue lists, timeline, waveform and scene views.

Headless mount tests verify event wiring, local state isolation, permission rejection and disconnect behavior; browser tests cover layout/accessibility. Proposed commands: `fugue ui preview`, `fugue run --serve-ui`. Candidate packages fugue-ui, fugue-ui-web and fugue-ui-test share schemas and registry rather than a second core IR.

## 24. Script, cue and timeline tooling

Downstage 1.0 (`.ds`) is the canonical script format and replaces Fountain. The `downstage-rs` crates own parsing, validation, formatting, import and rendering, while Fugue projects canonical `.ds` into flat script elements with stable IDs, source spans, speaker, text, hierarchy and play context. Store annotations separately from original text and respect licensing; imported text is data, never executable source. Reconcile revisions using stable content IDs first, then contextual matching; ambiguous changes require review. Scores reference anchors and typed cue/action IDs, not page numbers. Manual GO remains independent of script position. Timeline libraries define seek/event crossing, interpolation, loop and cancellation semantics. Cue lists define ordering, groups, auto-follow and re-trigger policies as library state machines. The integration contract is in [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) §17.1; script assets in show graphs and HTML/EPUB export are deferred, and PDF is out of scope.

Prepare upcoming modules and assets using explicit readiness requests; avoid implicit stop at scene boundaries. Rehearsal uses authored entry presets, compatible snapshots or simulation replay, followed by explicit reconciliation with actual hardware. Never replay historical physical effects. Branching narratives use state machines. Optional speech/music following provides estimated position and confidence for scrolling and preparation, advisory by default. Test cue references, orphaned anchors, entry state, repeated GO, cancellation and cross-scene persistence.

## 25. Venue inventory and resource binding

Maintain independently versioned production, package, venue, deployment and test scenario artifacts. A venue contains stable IDs, endpoints, network scope, node capabilities, device profiles, geometry, patching, routing and calibration. Store credentials as secret references. A deployment pins venue and production digests, resolves typed capability parameters and specifies placement, routing and overrides. Semantic roles can propose bindings; require approval for ambiguous matches. Explicit overlays represent rentals or alternate configurations. Keep observed discovery data separate from configured inventory; do not silently rewrite bindings or authorize discovered devices.

Implement discovery adapters incrementally (Fugue agents and mDNS first; Art-Net, RDM/RDMnet, NMOS, SNMP/LLDP and vendor APIs later). Discovery is scoped and authorized. Validate IP conflicts in network scope, DMX footprints, audio channels, formats, geometry/calibration and node/clock readiness. Preflight reports structural errors separately from live reachability and measured performance. Device IDs are independent of IP addresses; prefer authenticated persistent identity where supported.

Add resource reservation during PREPARE/ARM, with exclusive ownership or explicit arbitration. Use lease epochs/fencing at controllable gateways; for legacy devices that cannot fence stale senders, require operational isolation and fail closed on uncertain ownership. Release resources on stop according to policy; do not assume lease expiry stops physical effects. A virtual venue instantiates mock adapters from the same schemas and denies real network/device access. Calibration and desired/measured state remain distinct. Cuestra can maintain organisation-scoped venues independently of productions and share approved revisions with visiting teams.

Acceptance: bind one production to two different venue configurations without source changes; reject incompatible capabilities, duplicate patch ranges and conflicting ownership; flag discovered mismatches; simulate without physical I/O; preserve revision pins through inventory changes.

## 26. LLM tooling and evaluation

The compiler and simulator are the authority, not the LLM. Generate versioned language reference, grammar, registry JSON and tested examples from compiler/package sources where practical. Start with in-context documentation; retrieval only when needed. Expose structured diagnostics (code, severity, span, graph ID, expected/actual, suggested edits and applicability), canonical formatter and partial inspection. Shared tooling APIs serve CLI, LSP, MCP and Cuestra. Candidate modules fugue-tooling, fugue-mcp and fugue-bench; optional model orchestration remains outside the runtime.

Agent workflow: inspect pinned draft, operator registry and authorized venue context; propose behavioral contract; generate source or semantic graph edits; compile/type-check; validate deployment; simulate and run independent acceptance/regression tests; present diff, preview and unresolved assumptions for approval. Bound repair iterations and resource use. MCP tools expose registry search/describe, inspect show/scene/venue, check, format, draft edits, simulate, test and trace inspection. No live arm/start/device commands by default. Treat imported scripts and package documentation as untrusted data, not agent instructions. Redact secrets and restrict venue/network context to authorized fields.

Grammar-constrained decoding and JSON-schema edits are optional optimizations, not semantic verification. Fine-tuning is deferred. FugueBench should contain version-pinned prompts, initial programs, registry/venue context and independent hidden tests for reactive, temporal, media, distributed, spatial and modification tasks. Measure first-pass compilation, test pass rate, regressions, repair count, latency and token cost. Separate syntactic, semantic, deployment, behavioral, measured operational and intent validity. Generated tests alone do not prove user intent or safety.

## 27. Additional unresolved decisions for v0.3

Formalize generic construction and action capture semantics, user-defined algebraic types, generic parameters and capability interfaces before freezing grammar. Decide canonical structural schema encoding and editor transaction/source mapping. Specify temporal monitor boundaries and continuous sampling contracts, session/command acknowledgement semantics, resource fencing for legacy equipment, script anchor reconciliation and rehearsal state restoration. Benchmark renderer and simulation fidelity. These are proposed designs; no compiler, runtime, dependency audit or hardware validation has been performed. Prioritize the core executor and deterministic tests before domain libraries, then use library implementation as a test of core expressiveness.
