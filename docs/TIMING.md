# Fugue — Clocks, Lifecycle and Timing

**Status:** milestone 5.1–5.7 implemented. **Scope:** a show/local clock service,
absolute executor time, prepared/armed scheduled audio, PREPARE/ARM/START/STOP
lifecycle, start timing reports and a two-process coordinated-playback demo.
`docs/MILESTONE_5.md` is the plan and decision record. No PTP daemon or hardware
clock synchronization is implemented.

## 1. Code map

| Path | Role |
|---|---|
| `crates/fugue-clock/src/lib.rs` | `ClockService`, system/monotonic/synthetic sources, mapping, health, admission |
| `crates/fugue-runtime/src/executor.rs` | `advance_to`, `advance_by`, next clock deadline |
| `crates/fugue-media/src/audio/player.rs` | decoded/prepared/armed/scheduled player |
| `crates/fugue-dist/src/lifecycle.rs` | lifecycle states, handlers, reports |
| `crates/fugue-dist/src/protocol.rs` | lifecycle frames and clock reports |
| `crates/fugue-dist/src/host.rs` | coordinator/node lifecycle APIs and timer loop |
| `crates/fugue-demo/src/scheduled.rs` | media-backed lifecycle handler |
| `crates/fugue-demo/src/bin/fugue-audio-node.rs` | child scheduled-audio process |
| `crates/fugue-demo/tests/two_process_timing.rs` | coordinated-playback test |

Dependencies:

```
fugue-ir ← fugue-clock
fugue-clock ← fugue-dist, fugue-media
fugue-media + fugue-clock + fugue-dist ← fugue-demo
```

The clock crate has no runtime, transport or media dependency.

## 2. Clock service

`ClockService` maps a shared show timeline to a local monotonic clock. It reports
`now_show_ns`, `now_local_ns`, `local_for_show`, `show_for_local`, an offset, an
uncertainty and a `ClockHealth`.

Sources:

* `SystemShowClock` — `SystemTime` in nanoseconds, a same-host development
  baseline with a nominal 1 ms uncertainty;
* `MonotonicClock` — process-local `Instant`, used for local deadlines;
* `SyntheticClock` — deterministic advance, drift in ppm, bounded seeded jitter,
  steps and explicit invalidation.

`ClockService::sample` compares the observed show time with the prediction from
the local anchor. A disagreement beyond the tolerance is a step: the mapping
becomes `Invalid`, pending starts are rejected and the caller must re-anchor
(`reanchor`) or re-arm. It is never silently corrected.

`LeadBudget` contains delivery, preparation, clock-uncertainty and scheduling
components. `ClockService::admit(T, budget)` admits a scheduled start only when
`T - now` covers the budget plus mapping uncertainty. These are measured
operating budgets, not hard real-time guarantees.

## 3. Runtime time

`Executor::advance_by(delta)` is now implemented in terms of
`Executor::advance_to(absolute_ns)`. The executor still has no wall clock,
threads or sleeps; it receives absolute logical instants. `next_clock_deadline_ns`
returns the first periodic clock instant strictly after the current instant, so
a host can map it to a local deadline.

Clock-triggered operators are now accepted in multi-node plans. Each node runs
its local clock-triggered operators against its mapped ticks. Cross-node clocked
edges are still rejected: M5 does not define cross-domain conversion or
resampling.

## 4. Media player lifecycle

`AudioPlayer` moves through:

```
Decoded → Prepared → Armed → Running → Stopped
```

* `load` verifies/decodes through the asset store;
* `prepare` completes device-independent setup;
* `arm` pins the asset and requires a healthy clock when scheduling;
* `schedule(clock, T, budget)` admits the start and stores the local deadline;
* `start_due(now_show, now_local)` reports actual start, lateness and
  uncertainty, or `None` before the instant;
* `stop` cancels and unpins.

No device callback fetches or decodes an asset. Missing or corrupt assets fail
before arm. The CPAL backend remains optional and manual.

## 5. Lifecycle protocol

Protocol version 2 adds:

```text
Prepare { epoch, revision }
Prepared { epoch, revision, clock }
Arm { epoch }
Armed { epoch, clock }
Start { epoch, at_show_ns }
Started { epoch, requested_show_ns, actual_show_ns, local_ns, uncertainty_ns, clock }
Stop { epoch, reason }
Stopped { epoch }
LifecycleError { epoch, stage, reason }
```

The `ClockReport` carries health, offset and uncertainty. Encoded frames are
bounded by the existing wire limit; unknown frame kinds, clock health values and
stages are rejected.

`CoordinatorHost` exposes `prepare()`, `arm()`, `start_at(T)`, `stop(reason)`,
`lifecycle_state()`, `start_report()`, `prepared_clock()` and `armed_clock()`.
`set_local_lifecycle` installs a local node handler. `NodeHost` accepts a
handler through `set_lifecycle_handler` and handles lifecycle frames before tag
dispatch. A scheduled Start is a deadline in the receive loop, so Stop and
faults remain live while waiting.

States are ordered:

```text
Idle → Preparing → Prepared → Arming → Armed → Starting → Running → Stopped
```

A lifecycle failure faults the deployment for this slice. The coordinator keeps
the local start report when the remote start fails and makes a best-effort local
and remote stop; multi-node partial-start aggregation remains deferred.

The existing tag `start()` path remains for M3/M4 tests. A successful lifecycle
start can be followed by tag zero; the scheduled media start is independent of
tag sequencing.

## 6. Timing reports

`StartReport` records:

```text
requested_show_ns, actual_show_ns, local_ns, late_ns, uncertainty_ns
```

`DeploymentStartReport` combines local and remote reports, computes absolute
`skew_ns` (actual remote minus actual local), and exposes maximum lateness and
uncertainty. The coordinator stores the successful report; the node host stores
its own start report.

The demo uses a 300 ms requested lead with `SystemShowClock` and
`MonotonicClock`. It asserts both nodes start at or after their requested
instant and that measured skew is below 100 ms. The design's 5 ms target remains
an engineering target measured on a documented healthy LAN; it is not a CI
assertion or a measured guarantee. Run the test with `--nocapture` if a future
version adds distribution printing.

## 7. Two-process demo

`crates/fugue-demo/tests/two_process_timing.rs` runs:

1. Generate a short 48 kHz WAV, store it, decode it and prove the offline output
   is non-silent.
2. Build the shared fixture and start a coordinator on A plus child audio node B.
3. Both processes open the same local asset store and prepare/arm a
   `ScheduledAudioLifecycle`.
4. Parent runs `prepare`, `arm`, then `start_at(T)` over QUIC/mTLS.
5. Both nodes map T to local monotonic deadlines, start their local players and
   report actual show times.
6. Test checks lifecycle state, requested/actual bounds, skew and no fault, then
   stops and verifies clean child shutdown.

Run it with:

```sh
cargo test -p fugue-lang-demo --test two_process_timing -- --nocapture
```

The M4 audio/lighting demo remains a separate test. No CI test opens an audio
device.

## 8. Resource bounds

* Lifecycle frames use the existing 64 KiB wire bound and fixed small payloads.
* Only one lifecycle transition and one pending start per node.
* The start timer is one deadline in the host loop; the receive path is not
  blocked.
* Clock sources and mapping state are bounded fixed-size values.
* Assets obey the existing store limits; the armed player holds one pinned
  asset and one decoded buffer.
* Timing reports are one local and one remote record, not an unbounded stream.

## 9. How to verify

```sh
cargo test -p fugue-lang-clock
cargo test -p fugue-lang-runtime
cargo test -p fugue-lang-media
cargo test -p fugue-lang-dist
cargo test -p fugue-lang-demo --test two_process_timing -- --nocapture
cargo test --workspace
```

Current coverage includes clock mapping/drift/step/admission, absolute executor
time, player arm/schedule/step rejection, lifecycle transitions and wire frames,
a real two-process lifecycle handshake, timing aggregation and the coordinated
playback run.

## 10. Deferred and open

* PTP/PTP daemon integration, hardware timestamping and production clock
  synchronization; no hard real-time guarantee is claimed.
* Multi-node partial-start aggregation and per-node best-effort stop policy.
* Hot edits, state migration, coordinator failover and regional faulting.
* Cross-node clocked edges and automatic clock-domain conversion.
* Graph/plan transport and remote asset transfer; M5 uses shared fixture and
  local paths.
* Audio-device latency compensation, sample-position alignment, resampling and
  sample-accurate distributed audio.
* Video/display clocks, spatial operators and the CLI (milestone 6).
* Heartbeats and broad telemetry beyond start reports.
* Production PKI and QUIC reconnect/resume.
