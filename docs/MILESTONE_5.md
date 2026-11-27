# Milestone 5 — Clocks, lifecycle and coordinated playback

**Status:** 5.1–5.7 implemented. **Target:** DESIGN.md §18.5 — "Clock mapping,
prepare/arm/start protocol and timing instrumentation. Demonstrate coordinated
playback on two nodes." The implemented profile and measured behavior are in
`docs/TIMING.md`. **Decisions taken:** a shared show-clock abstraction with
system/monotonic adapters and an injected synthetic clock; a lifecycle layered on
the existing tag coordinator rather than replacing it; shared-fixture plans and
local assets for the two-process demo. No PTP daemon or hardware clock sync is
implemented in this milestone.

Milestone 5 closes the gap between "the control graph works" and "two nodes can
start media together and report how well they did." It keeps logical tags as the
control ordering mechanism. Wall-clock scheduling maps onto a show timeline and
drives local ticks; it does not make audio samples part of the control executor.

## 1. Goal and non-goals

The slice must show:

* a clock service that exposes a show clock, maps it to a local monotonic clock,
  reports uncertainty and health, and invalidates mappings on clock steps;
* a scheduled start with an explicit lead-time admission check;
* an `AudioPlayer` lifecycle that verifies, decodes, prepares, arms and starts a
  scheduled asset without fetching or decoding in a real-time callback;
* lifecycle messages `PREPARE`, `ARM`, `START(T)`, `STOP` with per-node
  acknowledgements and partial-start reporting;
* timing instrumentation that records requested and actual start times, clock
  uncertainty and cross-node skew;
* a two-process run where both nodes start playback at the same show timestamp
  and the test reports the observed skew.

**Not in this milestone**

* PTP, NTP, a clock daemon or hardware timestamping; the system clock adapter is
  a development baseline, and PTP integration is a later adapter behind the same
  interface;
* sample-accurate distributed audio or audio-device latency compensation;
* cross-node clocked edges and automatic clock-domain conversion; local
  clock-triggered operators are lifted, but a clocked edge crossing a node
  boundary remains rejected;
* graph/plan serialization and transfer; both processes keep using the shared
  fixture and revision handshake;
* remote asset transfer; the demo shares a local asset path;
* hot edits, live migration, coordinator failover or regional faulting;
* video/display presentation, spatial operators and the CLI (milestone 6);
* CI audio hardware; CPAL remains a manual, feature-gated adapter.

## 2. Crates and layout

| Crate | Contents |
|---|---|
| `fugue-clock` (new) | clock domains, show/local mapping, uncertainty/health, synthetic and system sources, admission |
| `fugue-runtime` | absolute-time `Executor::advance_to`, clock-tick integration, no wall-clock policy |
| `fugue-media` | `AudioPlayer` states, prepared/armed assets, scheduled playback, start reports |
| `fugue-dist` | lifecycle frames/state, `CoordinatorHost`/`NodeHost` prepare/arm/start/stop, timing aggregation |
| `fugue-demo` | two-node scheduled-playback fixture and integration test |
| `docs/TIMING.md` | implemented clock/lifecycle profile and measured results |

Dependency direction:

```
fugue-ir ← fugue-clock
fugue-ir ← fugue-sdk ← fugue-runtime ← fugue-dist
fugue-ir ← fugue-sdk ← fugue-media
fugue-clock ← fugue-media
fugue-clock ← fugue-dist
fugue-media + fugue-clock + fugue-dist ← fugue-demo
```

`fugue-clock` must remain free of runtime, transport and media dependencies. It
only needs `fugue-ir` (`ClockId`, `Duration`) and the standard clock types.

## 3. Clock model

### 3.1 Domains and sources

A graph already declares `ClockDecl { id, kind, period, domain }`. Milestone 5
gives `kind` and `domain` runtime meaning:

* `show` — the shared timeline in which `START(T)` and scheduled actions are
  expressed;
* `monotonic` — a local non-decreasing clock used for sleeping;
* `system` — a wall-clock adapter used to establish a show origin in the
  two-process demo;
* `synthetic` — an injected clock for deterministic tests.

Unknown clock kinds are rejected during preparation, not silently ignored. A
periodless show clock is allowed for timestamps and scheduling, but cannot
trigger a clock-triggered operator.

`ClockService` owns one show/local mapping per node:

```text
show timeline ── map ──► local monotonic deadline
       ▲                         │
       └──── sample/anchor ──────┘
```

It reports:

* `now_show()` and `now_local()`;
* `local_for_show(T)` and `show_for_local(t)`;
* offset, rate ratio, uncertainty and `ClockHealth`;
* a start-admission result.

A mapping is established by `anchor`/`sample`; sufficiently large disagreement
between predicted and observed progress is a clock step, not a quiet correction.
A step marks the mapping `Invalid`, cancels pending starts and requires an
explicit re-arm. A degraded mapping may still run if the deployment policy
allows it, but the start report carries the uncertainty.

### 3.2 Synthetic clock

`SyntheticClock` supports deterministic:

* normal monotonic advance;
* drift in parts per million;
* jitter (bounded, seeded);
* a step forward or backward.

Tests use it for mapping round-trips, drift over long windows, uncertainty
growth, step invalidation, lead-time admission and tick boundaries. No test
sleeps on wall-clock time to establish clock semantics.

### 3.3 Admission

A scheduled start is admitted only when the requested show instant is far enough
ahead:

```text
lead >= delivery + preparation + clock_uncertainty + scheduling_margin
```

`LeadBudget` components are explicit and configurable; the defaults are measured
operating budgets, not worst-case guarantees. A rejected admission returns a
structured reason and does not schedule work. The report carries the requested
instant, admitted instant, lead and uncertainty.

No PTP implementation is claimed. A system-clock adapter can establish an origin
for the same-host demo; production clock synchronization is deferred.

## 4. Runtime time and ticks

The executor remains the deterministic per-node state machine. Today it has
`advance_by(delta)` and derives periodic clock ticks from graph declarations in
virtual time. Milestone 5 adds:

* `Executor::advance_to(absolute_ns)`, with `advance_by` implemented in terms of
  it;
* a host-side clock driver that computes the next show tick and maps it to a
  local deadline;
* tick injection at the mapped show instant, preserving current microstep and
  priority rules.

The executor still has no wall-clock sleeps, threads or I/O. The host owns the
clock source and waits; the executor receives absolute logical instants.

### 4.1 Distributed clock-triggered operators

The planner currently rejects every clock-triggered operator in a multi-node
graph (`E_DISTRIBUTED_CLOCK`). M5 lifts that rejection for operators whose
declared clock can be resolved through the node's show mapping. Each node runs
its local clock-triggered operators against its own mapped ticks.

A cross-node **clocked edge** remains rejected (`E_CROSS_NODE_CLOCK`). The edge's
clock field names a domain, but M5 does not define conversion or resampling
across domains. This keeps clocked values local while allowing local schedulers
to coexist with distributed control.

Tests cover a local clock-triggered operator, two nodes receiving ticks from the
same synthetic show timeline, and a rejected cross-node clocked edge.

## 5. Media preparation and playback

### 5.1 Player states

`fugue-media` makes the lifecycle explicit:

```text
Cached → Verified → Decoded → Prepared → Armed → Running → Stopped/Faulted
```

* **Verified**: the asset store has checked the digest.
* **Decoded**: `DecodedAudio` exists and is bounded.
* **Prepared**: format/limits are checked and any device-independent setup is
  complete.
* **Armed**: required assets are pinned, the player is configured, and the clock
  mapping is healthy enough to schedule.
* **Running**: the scheduled show instant has been reached; the player reports
  its actual start.

`AudioPlayer` (or `ScheduledPlayer`) exposes `load`, `prepare`, `arm`,
`start_at(show_ns)`, `poll`, `stop` and a `StartReport`. It never fetches or
decodes assets from a device callback; the callback receives an already prepared
buffer/Arc.

Missing, corrupt or unpinned required assets fail preparation or arm with a
structured error. A player cannot arm if its clock mapping is invalid.

### 5.2 Scheduled playback without a device

The M5 demo uses the offline path: at the admitted local deadline the player
records its actual start, renders/consumes a block and reports RMS/peak. CPAL is
not required for CI. The same prepared player can feed the manual CPAL adapter
later; device latency compensation and sample-position alignment are deferred.

Tests cover:

* missing/corrupt asset prevents arm;
* pin/quota interaction on arm;
* a scheduled start at a synthetic T with exact logical timing;
* a late admission rejection;
* a clock step invalidating an armed player;
* no allocation or asset access in the device-renderer core (existing M4 test).

## 6. Deployment lifecycle

### 6.1 Protocol

The control protocol gains lifecycle frames, versioned independently of the tag
frames. Existing tag frames (`Begin`, `Provisional`, `Ready`, `Commit`,
`Committed`, `Abort`, `Fault`, `Latest`, `Hello`) remain.

Proposed shapes:

```text
Prepare { epoch, revision }
Prepared { epoch, revision, clock }
Arm { epoch }
Armed { epoch, clock }
Start { epoch, at_show_ns }
Started { epoch, requested_show_ns, actual_show_ns, uncertainty_ns, clock }
Stop { epoch, reason }
Stopped { epoch }
LifecycleError { epoch, stage, reason }
```

`clock` carries the node's clock health/offset/uncertainty snapshot. The wire
codec gets new bounded frame kinds and a protocol version bump; unknown stages
and oversized payloads are rejected. The plan/revision is still the shared
fixture; `Prepare` checks the revision rather than transporting a plan artifact.

### 6.2 State machine

```text
Idle → Preparing → Prepared → Arming → Armed → Starting → Running
  └────────────── error/partial ─────────────► Faulted/Stopped
```

The coordinator sends each command only in the preceding state, waits for every
node's acknowledgement, and reports the first structured error. A two-phase
readiness protocol cannot make physical starts atomic across a partition; if
some nodes start and others do not, the coordinator reports a partial start and
issues a best-effort `Stop` according to policy.

No hot edit is accepted while prepared/armed/running. A stop plus a new epoch is
the deployment boundary.

### 6.3 Host APIs

`CoordinatorHost` gains:

* `prepare()` — send `Prepare`, collect `Prepared` reports;
* `arm()` — send `Arm`, collect `Armed` reports and clock health;
* `start_at(at_show_ns)` — admit the request locally, send `Start`, collect
  `Started` reports and compute skew;
* `stop(reason)` — cancel pending work, collect `Stopped`;
* `lifecycle_state()`, `start_report()` and `timing()` accessors.

The existing low-level `start()` remains for the M3/M4 tag tests. The new normal
path is `prepare`/`arm`/`start_at`; after a successful start it begins tag zero
for the control graph as before, while media players use the scheduled show
instant `T`. `NodeHost` handles lifecycle frames before tag dispatch and schedules
its local player without blocking the receive loop; a `tokio::select!` between
peer frames and the local deadline is the intended shape.

Node resources are host hooks, because the IR does not yet carry asset
references. `fugue-demo` supplies a local `AudioPlayer`; a later plan-artifact
format will make this generic.

## 7. Timing instrumentation

Each start produces a `StartReport`:

```text
node, requested_show_ns, actual_show_ns, local_ns,
offset_ns, uncertainty_ns, lead_ns, late_ns, clock_health
```

The coordinator aggregates the reports and computes:

* per-node requested-versus-actual lateness;
* cross-node skew from actual start instants;
* clock uncertainty at start;
* partial-start status (the coordinator retains the local report when the remote
  start fails).

The host exposes a bounded timing snapshot. It does not stream unbounded
telemetry. The M5 demo prints/records the observed values; the design's 5 ms
skew target remains an engineering target measured on a documented healthy LAN,
not a hard CI assertion. Deterministic synthetic-clock tests assert exact
admission/mapping; the real two-process test asserts both nodes start and reports
the measured skew.

## 8. Two-process coordinated playback demo

The demo extends `fugue-demo` with a second window/player rather than replacing
the M4 audio/lighting test.

```
test process (parent)                         child process
  coordinator                                  node B
  node A: ScheduledPlayer                      ScheduledPlayer
  shared WAV asset (local path)                shared WAV asset (local path)
  QUIC PREPARE/ARM/START(T)/STOP               │
  timing reports ◄─────────────────────────────┘
```

Flow:

1. Both processes construct the same fixture/revision and open the same local
   asset path. Each decodes the WAV and prepares an `AudioPlayer`.
2. Parent sends `Prepare`; both nodes validate revision, bounds, asset digest and
   clock mapping.
3. Parent sends `Arm`; players pin the asset and report clock health.
4. Parent chooses `T = now_show + lead` and sends `Start`; both nodes admit or
   reject against the lead budget.
5. Each node schedules the local deadline, reports `Started` with requested and
   actual show times, and renders a short block offline.
6. Parent aggregates reports, asserts both started, no lifecycle fault, the audio
   blocks are non-silent, and reports the observed skew; then sends `Stop`.
7. Child exits cleanly after `Stopped` and connection close.

The deterministic companion test uses a synthetic clock on both “nodes” in one
process and asserts exact requested/actual values and a step-rearm path.

Do not make the two-process test depend on a device or on a hard 5 ms bound.
Record the host, load, clock source and measured distribution in
`docs/TIMING.md`.

## 9. Work breakdown

Each step is independently testable.

| Step | Deliverable | Exit test |
|---|---|---|
| 5.1 `fugue-clock` | domains, show/local mapping, uncertainty, health, synthetic/system sources, admission — **done** | Mapping round-trips; drift, jitter and a step invalidate/reject correctly |
| 5.2 Absolute executor time | `advance_to`, host tick driver, local clock-triggered operators in multi-node plans — **done** | A synthetic tick advances the correct tags; cross-node clocked edges still rejected |
| 5.3 Media player lifecycle | Verified/Decoded/Prepared/Armed player, scheduled start, start reports — **done** | Missing asset prevents arm; synthetic scheduled start is exact; late/step rejection |
| 5.4 Lifecycle protocol | Prepare/Arm/Start/Stop frames, state machines, host APIs, protocol version bump — **done** | In-process lifecycle transitions, duplicate/out-of-order rejection, two-process handshake |
| 5.5 Timing aggregation | per-node start reports and cross-node skew — **done** | Requested/actual/uncertainty/skew are exposed and bounded |
| 5.6 Two-process demo | prepared playback on A and B, shared fixture/asset, QUIC lifecycle — **done** | Both nodes start, audio non-silent, no fault, clean stop; measured skew recorded |
| 5.7 Docs | `docs/TIMING.md`, README and MILESTONE_5 status — **done** | Reader can reproduce the demo and knows every deferral |

The implementation was built in this order: clock service, absolute time and
local clock triggers, media player lifecycle, protocol/host lifecycle, timing
aggregation, two-process demo, documentation.

## 10. Acceptance mapping

| DESIGN.md area | M5 evidence |
|---|---|
| Clock | Synthetic drift/jitter/step tests; mapping uncertainty and invalid/re-arm behavior |
| Scheduling | Explicit lead budgets; late-start rejection; requested versus actual reports |
| Lifecycle | PREPARE/ARM/START/STOP transitions, acknowledgements, partial-start reporting |
| Assets | Missing/corrupt asset prevents arm; armed asset pinned and predecoded |
| Timing | Per-node start reports, clock uncertainty and cross-node skew |
| Two nodes | Both processes prepare, arm and start scheduled playback; clean shutdown |
| Bounds | Bounded lifecycle frames, timing snapshots, clock samples and scheduled work |

## 11. Deferred and open

* PTP/PTP daemon integration, hardware timestamping and production clock
  synchronization; the system adapter is the M5 baseline.
* Audio device latency compensation, sample-position alignment, resampling and
  sample-accurate distributed audio.
* Cross-node clocked edges and automatic clock-domain conversion.
* Graph/plan transport and remote asset transfer; M5 uses the shared fixture and
  a local asset path.
* Hot edits, live state migration, coordinator failover and regional faulting.
* Per-output hold/fade/silence policies on stop; M5 reports the stop and leaves
  the device/output policy to the host.
* Heartbeats and broad observability beyond the bounded start/timing report.
* Production PKI and QUIC reconnect/resume (still the M3 deferrals).
* Video/display clocks, spatial media and the CLI (milestone 6).
* Hardware-in-loop timing and any hard real-time claim.

## 12. Risks

* **Clock steps during a start** can invalidate an armed player. The service must
  invalidate/report and require re-arm rather than silently changing a committed
  schedule.
* **Two-process timing tests are inherently noisy.** Keep semantic tests on the
  synthetic clock; publish measured real-process results with a generous bound.
* **Lifecycle races** between Start, Stop and tag zero need an explicit state
  machine and duplicate/out-of-order tests.
* **Blocking the receive loop** while waiting for a start would prevent Stop and
  faults. Schedule deadlines in the host loop and keep the receive path live.
* **Asset readiness is host-hook level** until IR asset references and plan
  transport exist. Do not claim generic asset preparation yet.
* **Protocol growth** changes the wire version; old peers must be rejected
  explicitly rather than misreading new frames.
