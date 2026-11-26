# Fugue — Distributed Control

**Status:** milestone 3.1–3.7 implemented for the two-node control profile.
**Scope:** explicit placement, a sequenced two-phase control transaction, latest
edges, virtual-time failure injection, and an authenticated QUIC carrier. This
document describes what the code does; `docs/MILESTONE_3.md` records the plan and
the decisions, and `docs/DESIGN.md` §8–§9 is the longer-term design.

The slice deliberately stops short of regional faulting, coordinator failover,
distributed clocks, media and graph/plan transport. §10 lists every deferred
item.

## 1. Code map

| Path | Role |
|---|---|
| `crates/fugue-dist/src/plan.rs` | split a validated graph into `NodePlan`s; `DeploymentPlan::revision` |
| `crates/fugue-dist/src/protocol.rs` | `PeerId`, `Envelope`, `Frame` |
| `crates/fugue-dist/src/wire.rs` | bounded frame/envelope codec |
| `crates/fugue-dist/src/link.rs` | `Link`, deterministic `MemoryNetwork`, fault script |
| `crates/fugue-dist/src/coordinator.rs` | tag assignment, deadlines, Ready/Commit/Abort |
| `crates/fugue-dist/src/node.rs` | provisional markers, early-progress buffer, latest cache |
| `crates/fugue-dist/src/quic.rs` | QUIC + mutual TLS + `Hello` handshake |
| `crates/fugue-dist/src/host.rs` | `CoordinatorHost` and `NodeHost` process loops |
| `crates/fugue-dist/src/sim.rs` | virtual-clock in-process driver |
| `crates/fugue-dist/src/trace.rs` | `SimTrace`: replayable two-node scenario |
| `crates/fugue-dist/src/bin/fugue-node-slice.rs` | child-process test harness |
| `crates/fugue-dist/src/fixture.rs` | shared A/B diamond for the two-process test |
| `crates/fugue-runtime` | resumable tags used by each node |

Dependency direction: `fugue-ir` ← `fugue-sdk` ← `fugue-runtime`, and
`fugue-ir` ← `fugue-dist`. The transport state machines are sync; only the QUIC
carrier and host loops are async.

## 2. Roles and plans

* **Coordinator** — admits host transactions, assigns tags, sends Begin, collects
  Ready, sends Commit and collects Committed. It carries no signal values.
* **Node runtime** — owns one `Executor` and one `NodePlan`; executes local
  operators, exchanges provisional values with peers, and commits or aborts on
  the coordinator's decision.
* **Transport** — the memory link for deterministic tests, or the authenticated
  QUIC carrier for real processes.

The planner requires explicit placement in a multi-node graph. Each cross-node
edge is removed from the local subgraph and recorded as an `IncomingEdge` on the
destination and an `OutgoingEdge` on the source. The destination gets a synthetic
externally driven source (`__remote_in:<edge>`) wired to the original port.

A cross-node consistent edge must declare a positive `timeout`. Cross-node
delayed edges and clock-triggered operators are rejected; those belong to later
milestones. Consistent edges may use `Fault` or `Backpressure` queues; dropping a
consistent version is rejected at planning time.

`DeploymentPlan::revision()` is a stable FNV fingerprint of the semantic plan.
The two-process handshake compares it; it is not cryptographic and will be
replaced by a canonical artifact digest.

## 3. Tags and the control transaction

A tag is `(epoch, logical_ns, microstep)`. The coordinator assigns one tag per
host transaction and allows at most one tag in flight. Transactions submitted at
the same logical instant get increasing microsteps.

The transaction is a two-phase commit:

```
Coordinator            Node A                 Node B
    | Begin(T, writes)    |                      |
    |-------------------->|                      |
    |-------------------->|                      |
    |                     | apply writes/eval    |
    |                     |-- Provisional(x) --->|
    |                     |                      | apply/eval
    |                     |<-- Provisional(b) ---|
    |                     | apply b, eval c      |
    |<---- Ready(T) ------|                      |
    |<-------------------------------- Ready(T) --|
    |---- Commit(T) ----->|                      |
    |------------------------------------------->|
    |                     | commit, effects      | commit, effects
    |<---- Committed(T) --|                      |
    |<-------------------------------- Committed -|
```

Why two phases: a node graph can need values in both directions (A→B and B→A)
while the operator graph is acyclic. Sending only after commit would deadlock;
sending before commit without a commit barrier could publish a value the
producer never committed. Provisional values break the deadlock; the
coordinator's Commit is the single decision point.

Every node participates in every tag, even with no local write, so every
outgoing consistent edge has an explicit marker. A marker is `Value`, `NoChange`
or `Absent`, never silence. A node is Ready only when every marked incoming edge
has delivered a marker, every dirty operator has run, and every outgoing marker
has been sent.

The executor blocks the **transitive downstream closure** of an unresolved
remote source, not only an operator with a direct remote input. Otherwise a
local write could make a downstream operator run with an old value, stage an
output or effect, and run again when the remote marker arrives.

The initial tag uses the same protocol (`begin_initial` on each node), so the
graph's declared initial state is a real two-phase transaction rather than a
local special case.

## 4. Latest edges

Latest edges are outside the barrier:

* The producer sends `Latest { tag, edge, sequence, value }` after commit.
* The receiver keeps a depth-1 cache ordered by `(tag, sequence)`; older or equal
  updates are dropped, intermediate values coalesce.
* At the next `Begin`, the receiver samples the cache into the synthetic local
  source. A changed sample is a local write; an unchanged one is `NoChange`.
* A sample becomes visible and counts as sampled only when the tag commits. An
  aborted tag retries the same value on the next tag.
* `LatestStatus` exposes the sampled value, producer tag, sample tag and
  staleness (`sample.logical_ns - producer.logical_ns`). `latest_cached` exposes
  the newest frame even before it is sampled.

A latest update that arrives during a tag is therefore visible to the next tag,
not the current one. Latest producers are not awaited by Ready.

## 5. Deadlines and faults

The coordinator derives a tag deadline from the largest consistent-edge timeout
(default 1 s when none is declared). In `Sim`, a virtual clock advances to the
next frame or deadline, whichever is first. Expiry or a node fault broadcasts
`Abort` and stops the epoch.

Fault granularity is the whole epoch. This is conservative but never silently
downgrades consistency. A post-commit partition can leave one node committed
and another not; the coordinator reports the partial commit and stops. Effects
already performed are not rolled back.

The memory carrier supports:

* delay;
* duplicate delivery;
* reorder (every Nth frame held back);
* permanent drop;
* partition (frames held) and heal (held frames released);
* a bounded inbox with `Fault`, `DropNewest`, `DropOldest` and `Backpressure`.

Duplicate `Begin`, `Commit`, `Ready`, `Committed`, `Provisional` and `Abort` are
idempotent. A provisional marker that arrives before its Begin is buffered to a
fixed bound and applied when the Begin arrives. A stale tag is ignored.

## 6. Wire and QUIC

Frames are length-prefixed, versioned and bounded at 64 KiB. The wire codec
rejects bad magic, bad version, truncation, trailing bytes, oversized frames,
bad UTF-8 and unknown value/peer/frame tags. Envelopes add `from`/`to` routing.

The QUIC carrier uses `quinn` + `tokio` + `rustls`, one bidirectional stream per
process pair. The two-process test generates a CA and per-process certificates
with `rcgen` and uses mutual TLS. After the connection opens, both sides exchange:

```
Hello { protocol, epoch, node, revision }
```

before any control frame. The peer node, epoch and plan revision must match.
A client certificate signed by another CA is rejected during the handshake.
Frames are also checked against the authenticated peer: the child may send only
node-B frames; the parent accepts only node-B frames.

The parent process runs the coordinator and node A; the child runs node B via
`fugue-node-slice`. Both build the same fixture and compare its revision. Graph
and plan transport is not implemented yet.

A dropped QUIC connection currently faults the epoch. Resending a pending tag's
markers and latest snapshot across a reconnect is deferred; the memory carrier's
hold/heal path covers the semantics until a sent-frame log exists.

## 7. Replay

`fugue-runtime::Trace` replays local causes. For the distributed harness,
`SimTrace` records the commands and fault-script changes that drove a run.
Replaying it builds a fresh `Sim` over the deterministic memory link:

* tag assignment, delivery order and fault handling are deterministic;
* both nodes' commit lists and exported histories must match;
* duplicate/reorder and partition/heal scenarios replay the same way.

`crates/fugue-dist/tests/replay.rs` covers the plain diamond, a
duplicate/reorder run and a partition/heal run.

## 8. Resource bounds

* One pending tag per node; one marker per outgoing consistent edge per tag.
* Latest cache depth 1 per edge; early-provisional buffer bounded at 1024.
* Transport inbox bounded by capacity; all four overflow policies are tested.
* Frame/envelope size bound; graph, node and edge counts bounded by the plan.
* Deduplication is tag/edge based; duplicate control frames are idempotent.

Per-edge `QueuePolicy.depth` is not yet lowered onto the QUIC carrier; the
bounded transport inbox stands in.

## 9. How to verify

```sh
cargo test -p fugue-dist
```

The important suites:

| Test | What it establishes |
|---|---|
| `tests/plan.rs` | diamond split, synthetic sources, diagnostics |
| `tests/wire.rs` | every frame/envelope round-trips; malformed bytes rejected |
| `tests/distributed.rs` | in-process diamond, node fault, stale markers |
| `tests/latest.rs` | coalescing, sample-at-Begin, staleness, commit-only visibility |
| `tests/failure.rs` | deadlines, duplicate/reorder/drop, partition/heal, queue policies, wrong epochs |
| `tests/two_process.rs` | real parent/child QUIC + mTLS diamond, unauthorized client, link-drop fault |
| `tests/replay.rs` | scenario replay reproduces both nodes |

`fugue-runtime/tests/resumable.rs` covers the executor primitives underneath.

## 10. Deferred and open

* **QUIC link-drop resume** — a drop faults; resending pending markers and a
  latest snapshot needs a sent-frame log.
* **Per-edge queue lowering** — the transport inbox is bounded, but the IR's
  `QueuePolicy` is not yet mapped onto the carrier.
* **Graph/plan transport** — both processes build the shared fixture; a signed,
  revision-pinned plan belongs with the deployment lifecycle.
* **Coordinator failover** — a coordinator crash stops the epoch.
* **Regional faulting** — whole-epoch abort is the slice contract.
* **In-flight window > 1** — tags are sequential.
* **Distributed clocks and cross-node delayed edges** — rejected by the planner.
* **Latest over QUIC datagrams** — latest currently uses the reliable stream.
* **Remote effects** — effects remain local to the node that queued them.
* **Production PKI** — the test uses a generated CA; no rotation or revocation.
