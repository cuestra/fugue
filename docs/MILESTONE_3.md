# Milestone 3 — Distributed control

**Status:** 3.1–3.7 implemented; milestones 1–3 are complete for the two-node
control profile. **Target:** DESIGN.md §18.3 — "Two-process transport, explicit
placement, latest edges and sequenced consistent transactions. Demonstrate
failure injection." **Decisions taken:** QUIC for the two-process carrier,
peer-to-peer values with explicit progress, and whole-epoch faulting on a missed
consistent deadline. QUIC link-drop resend/resume is the one deferred transport
item (see §10).

This document fixes the slice's semantics and ordering before code exists. It
is deliberately narrower than DESIGN.md §8–§9: the point is to prove one
consistent transaction profile end to end, not to build the final distributed
runtime.

## 1. Goal and non-goals

The slice must show, with two real processes:

* a graph split by explicit placement into per-node plans;
* a host input sequenced into a logical tag, executed on two nodes, with a
  cross-node consistent join that publishes `31` then `61` and never `51`;
* a latest edge that coalesces intermediate values and is resampled at a tag
  boundary before it reaches a consistent consumer;
* failure injection: delay, duplication, drop, disconnect/reconnect, a missed
  deadline, queue saturation, malformed frames, wrong epoch and an unauthorized
  peer. A missed consistent deadline faults the whole epoch and never publishes
  a mixed version.

**Not in this milestone**

* regional faulting, peer commit without a coordinator, or coordinator failover;
* distributed clocks, clock mapping or scheduled start (milestone 5);
* cross-node delayed edges (the one-tag delay rule is local for now);
* graph/plan serialization and deployment lifecycle (PREPARE/ARM/START);
* media, assets, remote effects, live edits, state migration;
* production PKI: the test uses a generated CA and mutual TLS, not rotation or
  revocation.

Single-node execution stays on the existing local path. Distributed mode is
selected when the graph declares more than one node.

**Layout.** A new `fugue-dist` crate holds the planner, revision fingerprint,
frame codec, `Link` trait, coordinator, node runtime and QUIC carrier; it will
depend on `fugue-ir`, `fugue-sdk` and `fugue-runtime` as those steps land.
`fugue-runtime` gains only the resumable-tag primitives, so local execution
keeps no networking or async dependency. The two-process test binary lives in
`fugue-dist` and builds its node plan from the same fixture as the parent.

## 2. Roles

* **Coordinator** — admits host transactions, assigns `(epoch, logical_ns,
  microstep)` tags, runs the two-phase commit for each tag, enforces deadlines,
  and reports a fault. It carries no signal values.
* **Node runtime** — owns one `Executor` and one `NodePlan`. It evaluates the
  local subgraph for a tag, exchanges provisional values and progress with
  peers, and commits or aborts when the coordinator decides.
* **Link** — a reliable, ordered, framed connection between two nodes, or
  between the coordinator and a node. The QUIC carrier implements it; a
  deterministic in-memory carrier implements the same trait for tests and fault
  injection.

The coordinator may run in the same process as one node (the two-process test
does this: parent = coordinator + node A, child = node B). It is still a
separate logical role.

## 3. Placement and node plans

`Graph.nodes` and `OperatorInstance.placement` already exist. The planner
turns a validated graph into one `NodePlan` per node:

```
NodePlan {
    node,
    graph,                 // local subgraph + synthetic remote sources
    incoming: [IncomingEdge], // remote, source node, synthetic local endpoint
    outgoing: [OutgoingEdge], // remote, target node
}
```

* If more than one node is declared, every operator must be placed.
  Unplaced is `E_UNPLACED_OPERATOR`; a placement naming an undeclared node is
  already `E_UNKNOWN_NODE`.
* A cross-node edge is removed from the local subgraph. On the destination a
  synthetic, externally driven source with a deterministic id
  (`__remote_in:<edge>`) is inserted and wired to the original target port.
  On the source the node runtime reads the producer endpoint directly; no
  synthetic sink or export is needed.
* A cross-node consistent edge requires an explicit `timeout`; otherwise
  `E_CONSISTENT_EDGE_NO_TIMEOUT`.
* A cross-node delayed edge is rejected (`E_CROSS_NODE_DELAY`). Delayed edges
  inside one node keep their current one-tag meaning.
* A clock-triggered operator in a multi-node plan is rejected
  (`E_DISTRIBUTED_CLOCK`) until milestone 5. Local clocks remain available in
  single-node mode.
* A cross-node latest edge is split at a resampling boundary: the synthetic
  target source is written only at a tag boundary, from the node's latest
  cache, so the downstream graph sees tag-aligned values. No separate
  user-visible operator is required in this slice; the planner-inserted source
  *is* the boundary. Requiring the author to name it is a later language
  change, recorded in §10.
* Consistent cross-node queues may use `Fault` or `Backpressure`; dropping a
  consistent version is rejected (`E_UNSAFE_CONSISTENT_QUEUE`), as is a
  zero-depth queue (`E_INVALID_QUEUE_DEPTH`). Latest edges may use any declared
  policy and also coalesce in a depth-1 cache. The planner also reserves the
  `__remote_in:` id prefix (`E_REMOTE_ID_COLLISION`).
* `Edge` gains `timeout: Option<Duration>`, matching §3.4 and the IR fragment in
  DESIGN.md §4. `fallback` and `disconnect` policies are deferred; the default
  is fault.

## 4. Tags and the transaction protocol

The coordinator admits one host transaction at a time and assigns one tag. A
transaction may write several inputs; all writes at one tag are applied before
evaluation and one commit publishes them. Transactions submitted at the same
logical instant get increasing microsteps, so arrival order is explicit. A tag
is global: every node participates in every tag, even when it has no local
write, so that every outgoing consistent edge carries explicit progress.
Affected-set pruning is a later optimization.

**Why two-phase commit.** A node-level graph can have edges in both directions
(A sends `x` to B, B sends `b` to A) even though the operator graph is acyclic.
If a node sent values only after committing, A would wait for B's `b` while B
waits for A's `x`: a deadlock. If it sent values before commit and then faulted,
a consumer could commit a value the producer never did. The slice therefore
separates *evaluation* from *commit*:

```
Coordinator            Node A                 Node B
    | Begin(T, writes)    |                      |
    |-------------------->|                      |
    |-------------------->|                      |
    |                     | apply writes         |
    |                     | evaluate local ops   |
    |                     |-- Provisional(x) --->|
    |                     |                      | apply x
    |                     |                      | evaluate b
    |                     |<-- Provisional(b) ---|
    |                     | apply b, evaluate c  |
    |<---- Ready(T) ------|                      |
    |<-------------------------------- Ready(T) --|
    |                     |                      |
    |---- Commit(T) ----->|                      |
    |------------------------------------------->|
    |                     | commit, effects      | commit, effects
    |<---- Committed(T) --|                      |
    |<-------------------------------- Committed -|
```

1. **Begin** carries the tag and the host writes. Every node applies the writes
   for its own inputs, seeds the initial tag if this is tag 0, and evaluates
   every local operator whose inputs are already available.
2. **Provisional** carries one marker per outgoing consistent edge:
   `Value(v)`, `NoChange`, or `Absent`. It is sent as soon as the producer has
   been evaluated, before the tag commits. A node that is not dirty still sends
   a marker for every outgoing consistent edge. This is the explicit progress
   information §5 requires; silence is never progress.
3. A receiving node applies provisional markers to its synthetic sources and
   evaluates newly runnable operators in dependency order. Provisional values
   are safe to use because the coordinator sends Commit only after every node is
   Ready; a fault discovered after a provisional value has been used prevents
   commit. A post-commit partition is the separate partial-commit case described
   below. Evaluation is blocked for the *transitive* downstream closure of an
   unresolved remote source, not only for an operator with a direct remote
   input: otherwise a local write could make a downstream operator run with an
   old value, stage an effect, and run again when the remote marker arrives.
4. **Ready** means: every dirty operator has been evaluated, a marker has
   arrived for every incoming consistent edge (not only the edges the dirty set
   touches), and every outgoing marker has been sent. Waiting conservatively on
   all incoming edges avoids a dirty-set pre-pass and is bounded by the node's
   edge count.
5. The coordinator sends **Commit** only after every participant is Ready.
   Nodes commit staged writes, publish observations, queue effects and send
   **Committed**. No effect is performed before commit.
6. On a fault, an operator error, a malformed message or a deadline, the
   coordinator sends **Abort**. Every node discards its staged tag and clears
   per-tag state. The epoch stops; no later tag runs. Abort is only valid before
   Commit; a failure after Commit is the partial-commit case below, not a
   rollback.

The acceptance graph uses exactly the bidirectional shape: node A owns the host
input `x`, `a = 2x` and `c = a + b`; node B owns `b = x + 1`. The consistent
edges are `x` (A→B) and `b` (B→A). A separate latest edge exercises coalescing
and resampling.

Tags are strictly sequential in this slice (`max_in_flight = 1`). This is a
global control-rate barrier, which §8 permits; a global barrier at audio rate
is not involved. Pipelining a bounded window is a later change, not a protocol
change.

The initial commit is tag 0 and uses the same protocol and the same resumable
evaluation: nodes seed declared initial outputs, exchange provisional initial
values, evaluate what becomes runnable, and commit together. This avoids a
second "settle" tag and keeps the first user transaction at a clean boundary.

### Progress and absence

`Value` and `NoChange` are distinct from `Absent`:

* **Absent** — the producer has never held a value. Sent until the first value.
* **NoChange** — the producer has a value and this tag did not replace it.
* **Value(v)** — this tag replaced the value, including with an equal value.

A consumer that receives `NoChange` keeps its prior committed value; a consumer
that receives `Absent` reads absence. This mirrors `SEMANTICS.md` §4 on the
wire and is why the remote marker type is not just `Option<Value>`.

### Deadlines and faults

Each consistent cross-node edge declares a timeout. The coordinator arms the
tag deadline to the largest required edge timeout (with a deployment default
when there is none); expiry broadcasts `Abort { epoch, tag, reason }` and every
node stops. An explicit `Blocked(edge)` early-failure report is a later
refinement; the 3.5 slice relies on the deadline.

Whole-epoch faulting is the chosen M3 granularity. It is a conservative
superset of §8's "fault the affected region": no downstream operator can
silently combine a missing version, and failures are loud. Regional faulting
needs region analysis and is explicitly deferred.

A node that receives `Commit` commits even if another node never does (message
loss or partition). That is a partial commit; the coordinator reports it and
stops the epoch. Earlier tags stay committed and performed effects are not
rolled back (DESIGN.md §7). No later tag can build on the partial state. This
limitation is inherent to a non-recoverable two-phase commit and is recorded
here rather than hidden. It does not publish a mixed version: every value the
committed node used belongs to the same tag. What is lost under partition is
cross-node atomic durability, not tag alignment.

## 5. Latest edges

Latest edges do not enter the two-phase transaction:

* After a producer's tag commits, the node sends `Latest { tag, edge, seq,
  value }`. Updates are fire-and-forget and are not acknowledged.
* The receiver keeps a depth-1 cache per edge. An update with an older tag or
  sequence is dropped; a newer one replaces the cache. Intermediate values
  coalesce.
* At the next **Begin**, the node samples each incoming latest edge into its
  synthetic source. If the cached value changed since the previous sample, the
  sample is a local write at that tag; if not, it is `NoChange`. The downstream
  graph therefore sees a tag-aligned value and a consistent join cannot observe
  a mixed version.
* Staleness is `T.logical_ns - latest.tag.logical_ns`, exposed as telemetry on
  the synthetic source. It is not part of the value type.
* A latest update that arrives while a tag is pending is sampled at the next
  tag, not during the pending one. This keeps a tag deterministic under message
  timing.
* Latest edges are not part of `Ready`; a missing latest update never blocks a
  consistent transaction. It ages instead.

The queue policy on a latest edge bounds the transport inbox before coalescing.
The cache itself is depth 1 by definition.

## 6. Wire protocol and QUIC

Frames are length-prefixed, versioned and bounded (64 KiB in this slice):

```
magic | protocol version | frame kind | epoch | payload
```

Kinds: `Hello`, `Begin`, `Provisional`, `Ready`, `Commit`, `Committed`,
`Abort`, `Fault`, `Latest`, `Snapshot`, `Bye`. Every data frame carries the
epoch and the edge or tag it belongs to; `Provisional`/`Latest` also carry a
per-edge sequence. Unknown frame kinds, unknown epochs, a revision mismatch and
a frame over the bound are rejected and close the connection.

**QUIC carrier.** `quinn` + `tokio` + `rustls`, one bidirectional control
stream per peer. The two-process test generates a CA and per-process
certificates with `rcgen`, uses mutual TLS, and exchanges `Hello { protocol,
epoch, node, revision }` before control frames. A client certificate not signed
by the configured CA is rejected during the handshake. Loopback only in this
milestone.

**Control channel.** The coordinator needs a link to every node for
`Begin`/`Ready`/`Commit`/`Fault`, separate from the peer links that carry
signal values. Both use the same frame codec. A process pair may multiplex peer
and control frames on one QUIC connection, distinguished by frame kind; the
two-process test uses one connection between the parent and the child for both
A↔B values and coordinator↔B control. The coordinator↔A control path is local
in that test because A shares the parent process.

**Memory carrier.** The same `Link` trait with a deterministic virtual clock,
scripted delay/duplicate/drop/reorder and partition/heal. This is where the
failure matrix is exercised; QUIC is exercised for the real process boundary,
handshake, disconnect/reconnect and the happy-path diamond.

**Reconnect.** A *link* drop and a *process* restart are different. The 3.5
memory carrier holds frames while a peer is partitioned and releases them on
heal, provided the tag deadline has not expired; duplicates are idempotent. The
3.6 QUIC carrier authenticates a new connection with `Hello` and the plan
revision, but a dropped QUIC connection currently faults the epoch: no pending
markers or latest snapshot are resent. Resuming a pending tag across a QUIC
reconnect needs a sent-frame log and is deferred (§10). A restarted process has
lost its staged tag and operator state, so it cannot rejoin the running epoch;
it either starts a new epoch or is rejected.

## 7. Resource bounds

* One pending tag per node; one marker per outgoing consistent edge per tag.
* The 3.5 bounded transport inbox stands in for per-edge queues:
  `MemoryNetwork::set_capacity` and `Overflow::{Fault, DropNewest, DropOldest,
  Backpressure}` are exercised by the failure tests. Lowering the IR's
  `QueuePolicy` onto the QUIC carrier is still open.
* Latest cache depth 1 per edge.
* Early provisional markers that arrive before their Begin are buffered to a
  fixed bound (1024); exceeding it faults the node.
* Deduplication by `(epoch, edge, tag, sequence)`; duplicate Ready/Commit and
  provisional markers are idempotent.
* Frame size bound, graph/node/edge counts bounded by the plan.
* A saturated queue with `Fault` faults the epoch; `Backpressure` rejects the
  send; the drop policies keep memory bounded. The tests exercise all four.

## 8. Work breakdown

Each step is independently testable. Do not start the next until the previous
one is green.

| Step | Deliverable | Exit test |
|---|---|---|
| 3.1 IR and planner **done** | `Edge.timeout`; `plan` module in a new `fugue-dist` crate; synthetic remote sources; placement/queue/clock/cross-node-delay diagnostics | Split the diamond into A/B plans; every operator on exactly one node; each cross-node edge becomes one incoming + one outgoing record; bad plans rejected with stable codes |
| 3.2 Resumable executor **done** | `begin`/`begin_initial`, transactional writes, `apply_remote`, `run_ready`, `is_ready`, `is_settled`, `staged`, `commit`, `abort`; transitive blocking of unresolved remote sources; local path still uses the same machinery | A fake remote input blocks a tag, is delivered, then commits; a downstream operator never runs early or queues an effect twice; abort discards staged values and queues no effects; all existing tests unchanged |
| 3.3 Wire + memory link + coordinator **done** | Frame codec, `Link`, deterministic FIFO `MemoryLink`, `Coordinator` and `NodeRuntime`; tag 0 two-phase commit | In-process A/B diamond yields `31`/`61`, never `51`; bidirectional edges do not deadlock; one node's fault aborts the other; duplicate/old markers are ignored |
| 3.4 Latest path **done** | Latest cache, sequence ordering, sampling at Begin, staleness, resample boundary | 100 updates coalesce to the last; old/duplicate dropped; a consistent consumer sees one sampled version; a late update waits for the next tag |
| 3.5 Deadlines and failure matrix **done** | Virtual clock, tag deadlines, Fault/Abort, transport queue bounds and all four overflow policies, delay/duplicate/reorder/drop, partition/heal reconnect, early-provisional buffering, malformed/oversized wire rejection, wrong-epoch handling | Missing progress faults the epoch and publishes no join value; a partition healed before the deadline completes the tag; each overflow policy is exercised; a marker that arrives before Begin is applied when Begin arrives |
| 3.6 QUIC and two processes **done** (link-drop resume deferred) | `quinn` carrier, mutual TLS with a test CA, Hello node/revision handshake, `fugue-node-slice` child binary, coordinator+A parent host | Parent (coordinator + A) and child (B) run the diamond over QUIC; an unauthorized client certificate is rejected; a dropped link faults rather than publishing. Resending pending markers across a reconnect remains |
| 3.7 Docs and integration **done** | `docs/DISTRIBUTED.md`, README, SEMANTICS §14; `SimTrace` scenario replay | A reader can reproduce the profile and knows every deferred item; a trace of a two-node run replayed over the memory link reproduces both histories |

Steps 3.1–3.3 are the critical path. Step 3.2 is the highest-risk change
because it turns `execute_tag` from a single pass into a resumable state
machine; keep the local `emit`/`advance_by` path on the same primitives so
there is one semantics, not two.

The 3.3 memory link is a deterministic FIFO. Scripted delay/duplicate/drop,
queue saturation, deadlines and reconnect belong to the 3.5 failure matrix.

## 9. Acceptance mapping

| DESIGN.md §17 area | M3 test |
|---|---|
| Distribution | Delay, duplicate, drop, disconnect and reconnect over `MemoryLink`; missing progress faults and never publishes `51` |
| Local semantics | Existing diamond and trace tests still pass; a distributed diamond commits the same values as the local one |
| Resource bounds | Saturate a consistent and a latest inbox; verify fault/backpressure/drop and bounded memory |
| Security | Unauthorized certificate or node identity, wrong epoch, wrong revision, malformed and oversized frames are rejected |
| Two-process | Parent coordinator + node A, child node B over QUIC loopback, including reconnect and a clean fault |

## 10. Deferred and open

* **Graph/plan transport.** The two-process worker builds its plan from the same
  fixture as the parent. Shipping a signed, revision-pinned `NodePlan` belongs
  with the deployment lifecycle, not this slice.
* **Coordinator failover.** A coordinator crash stops the epoch. No election or
  log replication.
* **QUIC link-drop resend.** A dropped connection faults the epoch. Resuming a
  pending tag needs a sent-frame log, coordinator Begin/Commit retransmission,
  node provisional/Ready retransmission and a latest snapshot; the memory
  carrier's hold/heal covers the semantics until then.
* **Per-edge queue lowering.** The transport inbox is bounded, but the IR's
  per-edge `QueuePolicy.depth` is not yet mapped onto the QUIC carrier.
* **In-flight window > 1.** The protocol is sequential per tag. Pipelining needs
  out-of-order pending-tag state and is deliberately out of scope.
* **Regional faulting.** Whole-epoch fault is the M3 contract. A later change
  needs region analysis and per-region executor state.
* **Distributed clocks and delayed cross-node edges.** Rejected by the planner
  until milestone 5.
* **Latest over QUIC datagrams.** The slice keeps latest on the reliable stream
  so ordering and dedup are exercised first; datagrams are an optimization.
* **Explicit latest resampling.** LANGUAGE_SPEC §7 requires an explicit
  resampling boundary before a latest edge enters a consistent region. M3
  inserts the boundary in the planner; making the author declare a resampling
  operator is a later language change.
* **Effects across nodes.** Effects stay local to the node that queued them.
  There is no remote effect routing or exactly-once claim.
* **Revision digest.** A stable non-cryptographic fingerprint over the
  semantic plan fields is enough for mismatch detection here; BLAKE3 and a
  canonical binary graph encoding come with the deployment artifact.
