# Fugue — Distributed Control

**Status:** milestone 3.1–3.7 implemented for the two-node control profile.
**Scope:** explicit placement, a sequenced two-phase control transaction, latest
edges, virtual-time failure injection, and an authenticated QUIC carrier. This
document describes what the code does; `docs/MILESTONE_3.md` records the plan and
the decisions, and `docs/DESIGN.md` §8–§9 is the longer-term design.

The slice deliberately stops short of regional faulting, coordinator failover,
distributed clocks, media and graph/plan transport. §10 lists every deferred
item. Sections 11–16 specify single-node deployment (bundles, node states and
crash recovery, trust and authorization, release policies, protocol/commands
and stable error codes), implemented in milestone 18. §§1–10 describe the
control slice. The commands are in [`docs/CLI.md`](CLI.md) §9, and
[`docs/DEPLOYMENT.md`](DEPLOYMENT.md) is the step-by-step guide.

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
| `crates/fugue-dist/src/delivery.rs` | deployment sessions: identity, permissions, upload, stages (§13, §15) |
| `crates/fugue-bundle` | bundle manifest, verification and container (§11) |
| `crates/fugue-host/src/bundle.rs` | building a bundle; compiling and checking one on a node (§11.4) |
| `crates/fugue-host/src/node.rs` | installed bundles, journal, switching and recovery (§11.5, §12) |
| `crates/fugue-host/src/show.rs` | running one show in real time and releasing its outputs (§14) |
| `crates/fugue-dist/src/host.rs` | `CoordinatorHost` and `NodeHost` process loops |
| `crates/fugue-dist/src/sim.rs` | virtual-clock in-process driver |
| `crates/fugue-dist/src/trace.rs` | `SimTrace`: replayable two-node scenario |
| `crates/fugue-dist/src/bin/fugue-node-slice.rs` | child-process test harness |
| `crates/fugue-dist/src/fixture.rs` | shared A/B diamond for the two-process test |
| `crates/fugue-runtime` | resumable tags used by each node |

Dependency direction: `fugue-lang-core` ← `fugue-lang-core` ← `fugue-lang-core`, and
`fugue-lang-core` ← `fugue-lang-core`. The transport state machines are sync; only the QUIC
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
cargo test -p fugue-lang-core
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

Deployment (§§11–16):

| Test | What it establishes |
|---|---|
| `fugue-bundle/tests/format.rs` | stable identity; truncation, alteration, unsafe paths and limits rejected |
| `fugue-host/tests/bundle.rs` | same bundle from any folder; same revision without the project; each compatibility code; `stop` and `hold` |
| `fugue-host/tests/long_run.rs` | memory stays flat over 24 hours of show time |
| `fugue-cli/tests/deploy.rs` | real sender and node processes: every failure in the 18.7 table |

`fugue-runtime/tests/resumable.rs` covers the executor primitives underneath.

## 10. Deferred and open

* **QUIC link-drop resume** — a drop faults; resending pending markers and a
  latest snapshot needs a sent-frame log.
* **Per-edge queue lowering** — the transport inbox is bounded, but the IR's
  `QueuePolicy` is not yet mapped onto the carrier.
* **Multi-node plan transport** — a deployed show runs on one node (§11). The
  two-node control slice still builds a shared fixture on both sides.
* **Coordinator failover** — a coordinator crash stops the epoch.
* **Regional faulting** — whole-epoch abort is the slice contract.
* **In-flight window > 1** — tags are sequential.
* **Distributed clocks and cross-node delayed edges** — rejected by the planner.
* **Latest over QUIC datagrams** — latest currently uses the reliable stream.
* **Remote effects** — effects remain local to the node that queued them.
* **Production PKI** — the test uses a generated CA; no rotation or revocation.

## 11. Deployment bundles

**Status:** implemented. The fugue
repository owns this format, the node runtime and the deployment commands.
fugue-platform adds signing (FUG-34), pairing, Studio approval and Pi
packaging. Milestone 18 ships source and compiles it on the node; canonical
graph serialization is deferred, so a bundle carries source, packages, assets,
venues, bindings, native requirements, runtime version and hashes, **not** a
compiled graph.

Milestone 18 limits: one target node per bundle (the schema leaves room for
more), no multi-node shows, no clock sync, no device leases and no live edits.
Certificates are configured by hand (§13). Switching shows has a short gap and
the new show starts from its initial state.

### 11.1 Contents and manifest

A bundle is a project snapshot carrying everything needed to compile and
preflight the show on the node:

* the root show source and any non-package source files it imports;
* every discovered source package, including bundled standard packages, with
  its `fugue.toml` and `.fugue` module files;
* every referenced asset file (audio, GDTF profiles, geometry and so on);
* the venue document(s) and deployment/binding document(s);
* `fugue.lock` when any package or native requirement is present;
* a manifest at the fixed relative path `fugue-bundle.json`.

A bundle must not contain a compiled graph or canonical plan, private keys,
certificates, secrets or node runtime state. Absolute paths outside the
bundle are locators, not content; referenced assets must be bundled or the
bundle is rejected or fails preparation.

The manifest is UTF-8 JSON. Required fields:

| Field | Type | Rule |
|---|---|---|
| `manifest_version` | integer | `1` in this version |
| `name` | string | non-empty bundle/project name |
| `version` | string | non-empty semantic version; display/version identity, not content identity |
| `runtime` | string | semver requirement satisfied by the node runtime (`fugue --version`) |
| `entry` | path | root show source; must be an `entries` path with role `source` |
| `asset_root` | path | optional; default `assets`, relative to bundle root |
| `nodes` | array | non-empty; sorted by `name`, unique names. v1 requires exactly one object |
| `packages` | array | sorted by `name`; `{name, version, path}`; empty array allowed |
| `native` | array | sorted by `name`; `{name, version, interface_digest, crate?}`; empty array allowed |
| `validators` | array | sorted by `(package, name, function, order)`; empty array allowed |
| `entries` | array | every payload file except the manifest; sorted by `path` |
| `content_hash` | string | 64 lowercase hex characters; §11.3 |
| `signature` | object | optional, reserved for FUG-34; excluded from `content_hash` |

Each `nodes` object has `{name, venue?, binding?}`. `venue` and `binding` are
optional paths to entries with role `venue` and `binding`; a `binding` object
is the existing deployment document that carries role bindings and the
`release` policy. The node name is
the one the show is placed on: a show that declares `node foh;` can only go to
a node configured as `foh`. A show that declares no node can go to any one
node, `default` unless the build names another. v1 requires one node with a
unique name; a future manifest
version can allow more nodes using the same array shape without changing the
bundle model.

Each `packages` object must match the bundled package's `fugue.toml` name and
version and point to its directory. `native` records the exact module names,
versions and interface digests required by those packages (the same values
`fugue.lock` v2 records; digests are the 16-character lowercase hex interface
digest). A build lists every module its host links, not only those a package
asks for, because a show can use a native operator without any package naming
its module. A node may link more modules than the bundle lists. `validators` records the validator declarations from the bundled
package manifests: `{package, name, function, schema?, asset?, order}`. The
node verifies this list against the bundled manifests and that every declared
function resolves with the expected signature; validators run in deterministic
order and cannot suppress core validation.

Each `entries` object is `{path, role, size, blake3}`:

| Role | Contents |
|---|---|
| `source` | show source files, including `entry` |
| `package` | package manifest, lock-relevant files and module sources |
| `asset` | asset bytes |
| `venue` | venue source document |
| `binding` | deployment/binding source document |
| `lock` | `fugue.lock` |

Every payload file in the bundle must appear exactly once in `entries`; an
unlisted file, duplicate path or missing declared file is rejected. An
unlisted file is a path/layout failure; a declared entry absent from the
container or truncated is an incomplete-bundle failure.

### 11.2 Determinism, paths and limits

Builds are deterministic: the same manifest inputs and file bytes produce the
same manifest ordering and `content_hash`. There is no timestamp, build user,
host path or random ID in the manifest.

Path rules apply to every manifest path and entry path:

* relative, `/` separators, valid UTF-8, no leading or trailing `/`;
* no empty segment, `.` or `..`, no backslash, NUL or control character;
* at most 512 bytes total, each segment at most 255 bytes;
* regular files only: no symlinks, hardlinks, directories, devices or FIFOs;
* no payload path equal to `fugue-bundle.json`;
* no two paths that collide after ASCII case folding (safe on case-insensitive
  node filesystems).

The logical bundle is a root tree and may be represented as a directory or an
archive. `fugue bundle build` writes one file (`.fgb` by convention): the bytes
`FUGB`, a container version, the manifest length (both little-endian `u32`),
the manifest, and then each entry's bytes in manifest order. It has no names or
metadata of its own. Nodes store the directory form. Whatever container is used, verification reads only manifest-declared
entries and rejects extra files, links and traversal. If an archive is used,
its entries are sorted by path and metadata is fixed (zero timestamps, files
mode `0644`, no user/group names); container metadata is not part of identity.

Limits apply to the logical uncompressed bundle:

| Limit | Value |
|---|---|
| manifest size | 1 MiB (1,048,576 bytes) |
| payload entries | 4096 files |
| single payload file | 256 MiB |
| total payload bytes | 1 GiB |
| nodes in v1 | exactly 1 |
| deployment frame/envelope | existing `MAX_FRAME` 64 KiB / `MAX_ENVELOPE` 64 KiB + 512 |

Bundle payloads are streamed in chunks that fit the existing wire bounds; no
single deployment frame contains a whole asset or manifest over the frame
limit. Exceeding any limit rejects the bundle before install.

### 11.3 Content hash, identity and signature reservation

* Each entry's `blake3` is the BLAKE3 digest of its file bytes, lowercase hex.
* `content_hash` is BLAKE3 over the **canonical manifest bytes**: the manifest
  object serialized as UTF-8 JSON with object keys sorted lexicographically at
  every level, arrays in the required order above, no insignificant whitespace,
  with `content_hash` and `signature` removed before hashing. This commits to
  every path, role, size, entry digest and compatibility requirement; the
  entry digests commit to every payload byte.
* `bundle_id` is `blake3:<content_hash>` (the 64-character `content_hash` with
  a `blake3:` prefix). `name@version` is display metadata only. Two bundles
  with the same content have the same ID; the same `name@version` with
  different content has a different ID. Node storage and idempotent retries key
  on the digest, never on `name@version` alone.
* Signature reservation: `signature` is an optional top-level object excluded
  from `content_hash`. FUG-34 defines its algorithms and keys; the signed
  message is the canonical manifest bytes or `content_hash`. In milestone 18
  the build emits no signature, a node with no signing policy accepts absence
  and rejects a present unsupported/invalid signature with
  `E_BUNDLE_SIGNATURE`; a node policy requiring a signature rejects absence
  with `E_BUNDLE_SIGNATURE`.

### 11.4 Compatibility and preparation

Preparation is side-effect limited: it compiles, validates and prepares
caches without writing physical outputs or changing the active show. It fails
closed, in this order, with the code in §16:

1. runtime version satisfies `runtime` (`E_BUNDLE_RUNTIME`);
2. linked native modules contain every `native` name with matching version
   (`E_BUNDLE_NATIVE_VERSION`) and interface digest
   (`E_BUNDLE_NATIVE_DIGEST`), or fail `E_BUNDLE_NATIVE_MISSING`;
3. bundled packages and `fugue.lock` resolve exactly from bundle paths with no
   host-local package substitution (`E_BUNDLE_PACKAGE`);
4. package validator declarations match `validators`, required functions are
   present with matching signatures, and validators run without failure
   (`E_BUNDLE_VALIDATOR`); the underlying compiler/validator diagnostic is
   preserved in details;
5. bundled source and packages compile and pass core graph validation on the
   node (`E_BUNDLE_COMPILE`);
6. bundled assets verify and prepare (`E_BUNDLE_ASSET`). This runs before the
   validators of step 4, some of which read assets, so a bad file is reported
   as a bad file;
7. bundled venue/binding documents pass preflight on the node
   (`E_BUNDLE_PREFLIGHT`).

There is no fallback to host-local source packages or Rust validator rules.
Native modules are still trusted statically linked code; milestone 18 does
not sandbox them.

### 11.5 Install layout and atomic storage

A node owns one data root; implementation details of filenames are internal,
but the durable contract is:

```text
<data-root>/
  staging/<txn-id>/          partial receive/verify; never active; removed on restart
  bundles/<content_hash>/    immutable verified bundle tree (manifest + payload)
  prepared/<content_hash>/   optional compiled/prepared caches, keyed by digest
                            and runtime/native set; safe to discard and rebuild
  state/node.json            atomic durable pointers and transaction journal
```

Node state tracks `current`, `previous` and `last_good` bundle identities:

* `current` — installed bundle that is active or last active; may be `null` on
  a fresh node;
* `previous` — bundle that was `current` before the last successful switch, if
  any; target for explicit rollback;
* `last_good` — most recent bundle that successfully started and ran.

Installation never mutates an existing `bundles/<content_hash>` directory.
Verified bytes are written to a temporary path, synced and renamed atomically;
a reinstall of the same digest verifies the existing tree or reports storage
failure. `state/node.json` updates use temp-write + fsync + atomic rename with
parent directory sync, and include the transaction journal described in §12.
Only `current`, `previous`, `last_good` and an in-flight transaction are
pinned; unreferenced old bundle directories may be garbage-collected.

## 12. Node states and crash recovery

### 12.1 State model

Node status reports two independent fields:

* **runtime**: `idle` (no current bundle), `running` (current bundle
  executing), `stopped` (a current bundle is installed but not executing), or
  `faulted` (recovery/rollback failed or stored state is corrupt; operator
  action required);
* **transaction**: `none`, or one in-flight deployment transaction with kind
  `deploy`, `stop` or `rollback` and stage `receiving`, `verifying`,
  `preparing`, `switching`, `stopping` or `rolling_back`.

Only one transaction may be active; concurrent show-changing commands are
rejected with `E_DEPLOY_BUSY` while read-only `status` is always allowed. The
runtime can stay `running` on the existing show while a new bundle is being
received, verified or prepared. The short physical gap occurs only inside
`switching`.

### 12.2 Transitions

| From | Event | Guard/stage | To | Commit/effect |
|---|---|---|---|---|
| `idle`, `stopped`, `running` | deploy request | transaction `none`; authorized | runtime unchanged, transaction `deploy/receiving` | create staging; existing show untouched |
| transaction `receiving` | upload complete | manifest/entry set complete | `deploy/verifying` | staging synced; no pointer change |
| transaction `verifying` | verify passes | manifest, paths, limits, hashes, signature | `deploy/preparing` | install immutable `bundles/<digest>`; no pointer change |
| transaction `verifying` | verify fails | any `E_BUNDLE_*` | transaction `none`, runtime unchanged | discard staging; report code; existing show untouched |
| transaction `preparing` | prepare passes | compatibility, compile, assets, preflight | `deploy/switching` | prepared bundle ready |
| transaction `preparing` | prepare fails | any `E_BUNDLE_*` | transaction `none`, runtime unchanged | discard prepared temp; existing show untouched |
| `running` + `deploy/switching` | begin switch | old `current` exists | transaction `switching`, stop old per old policy | old graph stopped; outputs Stop/Hold applied (§14) |
| `deploy/switching` | new starts | new prepared; start from initial state | runtime `running`, transaction `none`; `current=new`, `previous=old current`, `last_good=new` | commit marker written; report success |
| `deploy/switching` | start fails | new fail/start error | stop new per new policy; auto-restore previous | if restored: runtime `running` previous, health degraded, code `E_DEPLOY_START`; if restore fails: `faulted` + `E_DEPLOY_ROLLBACK` |
| `running` | stop command | authorized | runtime `stopped`, transaction `stop/stopping` then `none` | stop graph; apply policy of `current`; release local resources; keep pointers |
| `stopped`/`idle` | stop command | authorized | unchanged | idempotent success; no new outputs |
| `faulted` | deploy or stop request | stored state is readable | as from `stopped` | an operator's way out: a good deployment, or a stop, clears the fault |
| `running`, `stopped`, `faulted` | rollback command | transaction `none`; `previous` exists and differs from `current` | runtime unchanged until switch point; transaction `rollback/rolling_back` | stop current per its policy, start `previous` from initial state; on success `current=previous`, `previous=old current`, `last_good=current` |
| `running`, `stopped`, `faulted` | rollback command | no previous target | unchanged | `E_DEPLOY_NO_ROLLBACK` |
| any transaction | unexpected error | — | as stage failure | fail closed; code in §16; active show preserved whenever the failure was before switching |

When switching from `stopped` or `idle`, there is no running old show to stop;
the node starts the new bundle from its initial state (a stopped `current`'s
teardown policy was already applied when it stopped). Rollback from `faulted`
applies the active bundle's release policy best-effort before starting the
target.

"Started" means the show took its devices, committed its initial state,
delivered the resulting effects and then ran for the settle time (`settle_ms`,
2 seconds by default) without a fault. The commit marker is written after that.

Starting a rollback target follows the same rule as a deployment: if it fails
and the show it replaced can be restarted, the result is `E_DEPLOY_START` with
that show running. The node is `faulted` only when neither runs.

An active show runtime fault (not a deployment command) stops the graph, applies
the active bundle's release policy, and follows the same failure/restore rule
as a failed start, recording `E_DEPLOY_RUNTIME`. After such a fallback, and
after one at restart, `current` is the restored bundle and `previous` is empty,
so that two failing shows cannot keep replacing each other. With no previous
show the runtime is `stopped`, and the next restart tries `current` again.
An unreachable sACN or OSC receiver is logged and is not a show fault. Rollback always starts the
target from its initial state; state is not transferred between shows.

### 12.3 Crash-restart recovery

The node journals the transaction intent, stage and target digest before each
stage's side effects, and writes the switch commit marker only after the new
show has started. On boot, the node loads `state/node.json`, discards
`staging/` and incomplete temporary paths, verifies the referenced bundle
directories, and resolves the journal:

| Crash point | Durable state | Restart action | Result |
|---|---|---|---|
| during receive | incomplete staging, no validated target | discard staging; resume prior runtime intent | active/current unchanged; status records `E_NODE_CRASH` with stage |
| during verify | staging intact, not installed | discard staging; resume prior runtime intent | active/current unchanged |
| during prepare | immutable bundle may exist, no switch | discard prepared temp; resume prior runtime intent | active/current unchanged; unused bundle may remain for GC |
| during switch before old stopped | old still current | abort new; restart old from initial state if prior intent was running | old running or stopped; no pointer change |
| during switch after old stopped, before old restart/commit | journal says deploy target not committed | apply new bundle's policy best-effort, discard new as current, restore old from initial state if prior intent running | old running; if old cannot start: `faulted` + `E_DEPLOY_ROLLBACK` |
| during switch after new started, before commit marker | journal has no commit marker | treat new as uncommitted: apply new policy best-effort, restore old from initial state | old running/stopped; new never becomes `current`/`last_good` |
| during switch after commit marker, before response | `current=new`, `previous=old`, `last_good=new` | start `current` (new) from initial state | new running; if start fails, apply new policy and auto-restore `previous`; failure of both -> `faulted` + `E_DEPLOY_ROLLBACK` |
| during run | `current` committed and runtime intent running | start `current` from initial state (no state carry) | running with restart counted; if start fails follow failed-start rule with `E_DEPLOY_START` |
| during stop before stop commit | runtime intent still running | restart `current` from initial state | running |
| during stop after stop commit | runtime intent stopped | apply `current` release policy best-effort, do not start show | stopped; release failure recorded `E_DEPLOY_RELEASE` |
| during rollback before commit | journal target `previous`, not committed | keep old `current`/`previous`; restart old from initial state if it was running, otherwise remain stopped | old active/stopped; no pointer swap |
| during rollback after commit | `current=target`, `previous=old` | start `current` target from initial state | running target; if start fails follow failed-start rule with `E_DEPLOY_ROLLBACK` |

On restart, if stored pointers are corrupt or a referenced bundle fails
verification, the node fails closed with `E_DEPLOY_STORAGE` and reports
`faulted` rather than silently resetting the show. Crash recovery cannot
guarantee physical device effects or exactly-once effects; it guarantees only
the committed bundle/pointer state and best-effort policy application.

To apply `stop` after a crash, a node keeps a list of the sACN universes a
`stop` show is driving in `state/outputs.json`, and blacks those out on boot.
If `state/node.json` itself cannot be read, the node reports `faulted`, refuses
every change with `E_DEPLOY_STORAGE` and leaves the file for an operator.

### 12.4 Status and health

`status` is read-only and requires the `status` permission. Its JSON report
contains at least: `node`, `runtime`, `transaction` (`null` or `{id, kind,
stage, target}`), `current`, `previous`, `last_good` (each `null` or `{name,
version, digest}`), `release`, `health`, `restart_count` and `last_error` (`null`
or `{code, message, stage}`). `health` is `ok` for a normal `idle`, `running`
or `stopped` node; `degraded` when a show is available but a non-fatal failure
or recovered rollback remains recorded; `faulted` when runtime is `faulted` or
stored state is unusable. `last_error` keeps the last stable code from §16
until cleared by a later successful transition or explicit status policy.

## 13. Trust, identity and authorization

### 13.1 Certificate-to-identity binding

Deployment transport uses mutually authenticated TLS (QUIC, as in §6). In this
version certificates and trust mappings are configured by hand; private keys
stay on their host and are never placed in a bundle. The node configuration
(TOML, path chosen by `fugue node serve --config FILE`) supplies:

```toml
node = "node-a"
listen = "0.0.0.0:9443"
data_root = "/var/lib/fugue"
ca = "tls/ca.pem"
cert = "tls/node-a.pem"
key = "tls/node-a-key.pem"

# Optional:
connect = "studio.example:9444"      # also, or instead of `listen`: dial a controller
sacn = "239.255.0.1:5568"            # where sACN output goes
osc = "192.0.2.10:9000"              # where effects go as OSC
settle_ms = 2000                     # see §12.2

[[peer]]
spki_sha256 = "<64 lowercase hex>"   # SHA-256 of the peer leaf certificate SPKI
identity = "studio-controller"
roles = ["controller"]
nodes = ["node-a"]                  # node names this identity may address
```

The mapping from the peer leaf certificate's Subject Public Key Info SHA-256 to
`{identity, roles, nodes}` in the local trust configuration is the
authoritative identity. Certificate subject/SAN/DNS names and the QUIC dial
name (`localhost` in the current harness) are locators, not identity. The node
requires the client leaf certificate to be signed by the configured CA, within
its validity window against the system clock, and present in `[[peer]]`; the
controller verifies the server certificate against the configured CA and the
expected node's SPKI fingerprint (`--expect-spki`). Incomplete, unknown,
expired or not-yet-valid certificates are rejected during the TLS handshake
with `E_DEPLOY_TLS`.

A certificate the CA signed but no `[[peer]]` lists passes TLS and is refused
right after it with `E_DEPLOY_IDENTITY`, before the node names itself.

Either side may open the connection. With `connect`, the node dials the
controller and keeps retrying, which works from behind NAT; the controller runs
its command with `--listen`. The same checks apply in both directions, and the
controller always opens the stream.

After TLS, deployment `Hello` only checks protocol version and target node.
The claimed node/principal must match the certificate's configured identity
and allowed `nodes` scope; any claim of another node name, unknown identity,
or frame `from`/target outside the binding is rejected before any bundle data
or state change with `E_DEPLOY_IDENTITY`. This replaces the current control
harness behavior where any CA-trusted certificate can claim a node name and
the client dials `localhost`: existing control tests remain for the control
slice, while the deployment node enforces the binding above.

Certificate assumptions/limits: static files provisioned out of band; no
rotation, revocation/OCSP/CRL, pairing, Studio approval, hardware attestation or
automatic CA management in this version. Changing trust mappings requires a
node restart. Certificate validity depends on the host system clock; there is
no show-clock synchronization in milestone 18.

### 13.2 Roles and permissions

Permissions are explicit and checked before a command changes state or accepts
bundle bytes:

| Permission | Allows |
|---|---|
| `deploy` | upload, verify, prepare, switch/deploy a bundle |
| `stop` | stop the active show |
| `rollback` | roll back to `previous` |
| `status` | read node status, health and bundle identities |

Configured roles map to permissions; presets are:

| Role | Permissions |
|---|---|
| `controller` | `deploy`, `stop`, `rollback`, `status` |
| `operator` | `stop`, `rollback`, `status` |
| `observer` | `status` |

A request from an authenticated identity that lacks the required permission is
rejected with `E_DEPLOY_FORBIDDEN` before any staging, install or state change;
the sender receives the code and the connection may remain open for permitted
commands. Unknown/untrusted certificates fail at TLS (`E_DEPLOY_TLS`);
misnamed or out-of-scope identities fail at session setup (`E_DEPLOY_IDENTITY`).
A misnamed node must not be able to upload, stop, roll back or read status.

### 13.3 Separation from show-control framing

Deployment commands use a distinct authenticated deployment session/protocol
namespace (`fugue-deploy/1`, separate from the existing `fugue/1` control
stream and `Frame` family). Show-control frames (`Begin`, `Provisional`,
`Ready`, `Commit`, `Committed`, `Abort`, `Fault`, `Latest`, and the existing
show lifecycle frames) cannot upload, verify, prepare, switch or roll back
installed bundles. Deployment frames cannot inject tag writes, latest values or
provisional markers, and do not change a running show's tag epoch except
through a committed stop/switch/rollback transition. A frame in the wrong
namespace, with a malformed or oversized envelope, or with an unsupported
deployment protocol version is rejected with `E_DEPLOY_PROTOCOL`. Deployment
transport obeys the existing bounded frame/envelope codec; bulk bundle bytes
are chunked across frames as in §11.2.

Unlike the current `NodeHost` control harness, which exits when its peer
disconnects, the deployment node stays running when a deployment controller
disconnects: an active show continues under its committed state and an
in-flight transaction resolves by the journal rules in §12.3.

## 14. Release policies

The resolved deployment's `release` setting (`stop` or `hold`, default `stop`,
carried by the existing `fugue_venue::ReleasePolicy` and deployment document)
controls what a node does to physical outputs when it tears down a bound show.
The policy of the bundle being torn down applies; the policy of a starting or
restored show governs that show's later teardown. Both policies stop graph
updates, cancel pending schedules/timers and discard uncommitted effects.

* **`stop`** — for every bound output the bundle may have driven, issue the
  adapter's safe/stop command before completing the transition: audio stops and
  is silenced; lighting/DMX outputs go to their configured safe/blackout state
  (intensity zero). Then release local resources. If a release command fails,
  record `E_DEPLOY_RELEASE` (health degraded) and continue best effort.
* **`hold`** — do not synthesize a safe/zero/blackout command and do not change
  outputs; leave each device at its last committed commanded values. Stop the
  graph and release local resources. If a device powers down, resets or has an
  independent fail-safe, held values are not guaranteed.

| Event | `stop` | `hold` |
|---|---|---|
| `stop` command | stop graph; send safe/stop outputs; Stopped | stop graph; leave last values; Stopped |
| switch to new bundle | old outputs safe-stopped before the short gap; new show starts from initial state | old last values remain through the gap until new show writes; new starts from initial state |
| failure / failed start / runtime fault | apply failed/active bundle's policy; safe-stop its outputs, then auto-restore previous if available | apply failed/active bundle's policy; leave its last values, then auto-restore previous if available |
| explicit rollback | stop/tear down current per its policy; start target from initial state | leave current's last values, start target from initial state |
| rollback failure | failed target's policy applied best-effort; node `faulted` | failed target's policy applied best-effort; node `faulted` |
| crash (during transition or run) | no code runs at the crash instant; devices retain whatever they had or their own fail-safe. On restart, apply safe/stop outputs best-effort before stopping/restarting | no code runs at the crash instant; on restart do not synthesize a safe/zero command; leave outputs as found |

What the built-in outputs do on `stop`: every sACN universe the show wrote is
sent with all channels at zero, which also sends moving lights to the zero end
of their pan and tilt range. Audio stops under both policies. OSC has no
general "off" message, so nothing is sent. sACN is sent when a value changes
and is not repeated in between, so a receiver that times out silent sources may
drop a `hold` look, or a static one.

Milestone 18 has no inter-node device leases; release applies to physical
output state and local resource handles. These policies are software,
best-effort semantics only. They are **not** a safety-rated interlock and do
not guarantee that a device is dark, silent or de-energized after a crash,
network failure, power loss or adapter failure. Hold can leave lighting,
audio or other outputs active; Stop can fail if an adapter/network fails.

## 15. Deployment protocol and commands

### 15.1 Deployment session expectations

The deployment session is separate from show control (§13.3). Messages are
conceptual protocol frames. On the wire each request uses one bidirectional
stream of `length:u32 kind:u8 body` frames of at most 64 KiB, where kind 0 is a
JSON message and kind 1 a chunk (`offset:u64` then bytes). Every request carries a
`txn_id` (except read-only `Status`), and every error response carries
`{code, stage, message}` using §16.

| Message | Direction | Purpose / result |
|---|---|---|
| `DeployHello { protocol, target_node }` | both | check deployment protocol version and target node; certificate binding is authoritative |
| `BundleBegin { txn_id, digest, manifest_bytes, entry_count, total_bytes }` | controller → node | start staging; reject limits early |
| `BundleChunk { txn_id, offset, bytes }` | controller → node | bounded chunk within frame/envelope limits; node writes staging |
| `BundleEnd { txn_id }` | controller → node | finish upload; node verifies completeness then `Verify`/`Prepare` proceed |
| `Verify { txn_id }` | controller → node | check manifest/version/paths/limits/hashes/signature; returns digest or code |
| `Prepare { txn_id }` | controller → node | compatibility/compile/assets/preflight; returns prepared or code |
| `Switch { txn_id, digest }` | controller → node | stop old per policy, activate new, start from initial state; result includes `current`, `previous`, `runtime` |
| `Stop { txn_id, reason? }` | controller → node | stop active show per policy; returns stopped |
| `Rollback { txn_id }` | controller → node | switch back to `previous` from initial state; returns new current |
| `Status {}` | controller → node | read-only report; no state change |
| `StatusReport { ... }` | node → controller | fields in §12.4 |
| `DeployError { code, stage, message, details? }` | either | stable failure code; state outcome in §16 |

`fugue deploy` performs receive → verify → prepare → switch as one command, but
each phase is separately observable and a failure before switching leaves the
existing show untouched. Retrying a disconnected transaction with the same
`txn_id` and digest is idempotent: if the switch committed, the node reports the
committed state; if not, it resolves the journal first (or returns
`E_DEPLOY_BUSY` while still working). Physical effects are not exactly-once.

The controller asks for each phase, so a node that has lost its controller
never starts a switch. A lost connection is noticed within about 10 seconds;
until then other changes, including `stop`, get `E_DEPLOY_BUSY`. An upload that
stalls for 10 seconds or takes over an hour is dropped.

### 15.2 Command expectations

The CLI commands are defined in [`docs/CLI.md`](CLI.md) §9:

| Command | Permission | Node work | Sender observes on success |
|---|---|---|---|
| `fugue bundle build` | local | build deterministic bundle and manifest | path and `{name, version, digest}`; exit 0 |
| `fugue bundle verify` | local | verify manifest, paths, limits, hashes, signature reservation | verified identity; exit 0 |
| `fugue node serve` | local | run deployment node from hand-configured TLS/trust settings | long-running service |
| `fugue deploy` | `deploy` | upload, verify, prepare, switch; new starts initial | `{ok:true, node, bundle, previous, runtime:"running"}` and exit 0 |
| `fugue stop` | `stop` | stop show and apply `current` policy | `{ok:true, runtime:"stopped"}` and exit 0 |
| `fugue rollback` | `rollback` | switch to `previous`, start initial | `{ok:true, bundle:<new current>, runtime:"running"}` and exit 0 |
| `fugue status` | `status` | read-only status/health | status report in §12.4 and exit 0 |

On failure, commands print `error[CODE]: message` (or JSON
`{"ok":false,"code":"...","stage":"...","message":"..."}`) and exit 1 for a
remote/operation failure; CLI usage, local I/O or invalid node configuration
metadata exits 2. `deploy` reports the stable code and the resulting node state;
after a switch disconnect the controller must query `status` to resolve whether
new is running, old was restored, or the node is faulted.

## 16. Deployment error codes

One code per failure class. Every command reports the code in text and JSON.
`docs/CLI.md` §9 maps the same codes to CLI results.

| Code | Failure class | Expected result |
|---|---|---|
| `E_BUNDLE_MANIFEST` | missing/malformed manifest, bad field/type/value, invalid node count or package/validator metadata | reject before install; sender gets code; existing show/pointers unchanged |
| `E_BUNDLE_VERSION` | unsupported `manifest_version` or bundle feature | reject before install; no state change |
| `E_BUNDLE_PATH` | unsafe/absolute/traversing/link path, duplicate or case-colliding path, reserved path, unlisted/extra file | reject before extraction/install; no state change |
| `E_BUNDLE_LIMIT` | manifest/file/total size or entry count exceeds §11.2 | reject before/while staging; discard staging; active unchanged |
| `E_BUNDLE_INCOMPLETE` | declared entry missing, truncated or container incomplete | reject verify/prepare; discard staging; active unchanged |
| `E_BUNDLE_HASH` | entry BLAKE3 or manifest `content_hash` mismatch or malformed digest | reject altered/corrupt bundle; discard staging; active unchanged |
| `E_BUNDLE_SIGNATURE` | signature present but unsupported/invalid, or required signature absent | reject before install/prepare; no state change; FUG-34 defines schemes |
| `E_BUNDLE_RUNTIME` | node runtime version does not satisfy `runtime` | prepare fails; active unchanged |
| `E_BUNDLE_NATIVE_MISSING` | bundle requires a native module the node has not linked | prepare fails; active unchanged |
| `E_BUNDLE_NATIVE_VERSION` | linked native module version incompatible | prepare fails; active unchanged |
| `E_BUNDLE_NATIVE_DIGEST` | linked native module interface digest differs from manifest/lock | prepare fails; active unchanged |
| `E_BUNDLE_PACKAGE` | bundled package/lock missing, stale, unresolvable or dependency/version mismatch | prepare fails; active unchanged; no host-local substitution |
| `E_BUNDLE_VALIDATOR` | required validator declaration missing/mismatched, missing function/signature, or validator run/policy failure | prepare fails closed; active unchanged |
| `E_BUNDLE_COMPILE` | bundled source/packages fail compile or core graph validation on node | prepare fails; active unchanged; underlying diagnostic preserved |
| `E_BUNDLE_PREFLIGHT` | bundled venue/binding preflight fails (roles, devices, patches, bindings, release) | prepare fails; active unchanged |
| `E_BUNDLE_ASSET` | bundled asset unreadable/invalid during preparation (bytes digested but decode/prepare fails) | prepare fails; active unchanged |
| `E_DEPLOY_TLS` | missing/untrusted/expired/not-yet-valid certificate or TLS handshake failure | no deployment session; no data/commands accepted; sender observes TLS failure |
| `E_DEPLOY_IDENTITY` | authenticated certificate unmapped, misnamed node/principal, wrong target or frame sender outside its binding/scope | close session before data/state change; sender rejected |
| `E_DEPLOY_FORBIDDEN` | authenticated identity lacks permission for deploy/stop/rollback/status | reject command before state change; sender gets code |
| `E_DEPLOY_PROTOCOL` | unsupported deployment protocol version, malformed/oversized frame, wrong stream namespace or invalid sequence | reject request/frame; close session if framing compromised; no state change |
| `E_DEPLOY_BUSY` | another show-changing transaction is in progress or command is not valid in current state | reject new command; in-flight transaction continues; sender gets code |
| `E_DEPLOY_NO_ROLLBACK` | rollback requested with no `previous` bundle distinct from `current` | reject; runtime/pointers unchanged; sender gets code |
| `E_DEPLOY_DISCONNECT` | connection lost before/outside an identified transaction or during status | sender gets connection error; node state unchanged; no transaction started |
| `E_DEPLOY_DISCONNECT_RECEIVE` | controller disconnects during upload/receive | discard partial staging (or on restart); active/current/previous unchanged; sender sees connection failure; retry allowed |
| `E_DEPLOY_DISCONNECT_VERIFY` | controller disconnects during checking/verify | abandon verify, discard staging; active unchanged; sender sees connection failure; retry allowed |
| `E_DEPLOY_DISCONNECT_PREPARE` | controller disconnects during prepare | abandon prepare/temp caches; active unchanged; sender sees connection failure; retry allowed |
| `E_DEPLOY_DISCONNECT_SWITCH` | controller disconnects during switch | journal resolves deterministically (§12.3); sender sees connection failure and must query status; result is new running, previous restored, or faulted |
| `E_DEPLOY_DISCONNECT_STOP` | controller disconnects during stop | stop continues/reconciles per journal; status reports stopped/faulted; sender sees connection failure |
| `E_DEPLOY_DISCONNECT_ROLLBACK` | controller disconnects during rollback | rollback continues/reconciles per journal; status reports target running or faulted; sender sees connection failure |
| `E_DEPLOY_START` | new/target bundle fails to start after switch/prepare (activation, initial effect, resource/device start) | apply failed bundle policy; do not commit as current/last_good; auto-restore previous/last-good if any; sender gets code; if no previous runtime stopped/idle; if restore fails `E_DEPLOY_ROLLBACK` |
| `E_DEPLOY_ROLLBACK` | failed restore/rollback of previous/last-good or unrecoverable committed start | node `faulted`; release policy applied best-effort; pointers retained for retry/intervention; sender gets code |
| `E_DEPLOY_RUNTIME` | active show faults at runtime (executor/graph/device fatal error) | stop graph, apply active policy, attempt restore previous per failure rules; status records code |
| `E_DEPLOY_RELEASE` | safe/stop output command failed during stop/switch/failure/restart | transition continues best-effort to target state; code reported and health degraded; no safety guarantee |
| `E_DEPLOY_STORAGE` | state/bundle storage I/O failure or corrupt persisted pointer/bundle | fail closed; preserve last usable pointer if possible, otherwise `faulted`; never silently reset; sender gets code |
| `E_NODE_CRASH` | node process terminated/restarted unexpectedly | on restart perform §12.3 recovery; status reports code and crash stage; sender sees disconnect and resolves via status; no exactly-once effects |

### 18.7 failure coverage

Every failure named in milestone 18.7 has an explicit outcome and code:

| 18.7 failure | Code(s) | Outcome |
|---|---|---|
| disconnect during upload | `E_DEPLOY_DISCONNECT_RECEIVE` | discard staging; active unchanged |
| disconnect during checking | `E_DEPLOY_DISCONNECT_VERIFY` | abandon verify; active unchanged |
| disconnect during switching | `E_DEPLOY_DISCONNECT_SWITCH` | journal resolves; new running, old restored, or faulted; sender queries status |
| altered bundle | `E_BUNDLE_HASH` | reject; active unchanged |
| incomplete bundle | `E_BUNDLE_INCOMPLETE` | reject; active unchanged |
| incompatible bundle | `E_BUNDLE_VERSION`, `E_BUNDLE_MANIFEST`, `E_BUNDLE_LIMIT`, `E_BUNDLE_PATH`, `E_BUNDLE_RUNTIME`, `E_BUNDLE_PACKAGE`, `E_BUNDLE_VALIDATOR`, `E_BUNDLE_COMPILE`, `E_BUNDLE_PREFLIGHT`, `E_BUNDLE_ASSET`, `E_BUNDLE_SIGNATURE` | reject before switch; active unchanged |
| missing native module | `E_BUNDLE_NATIVE_MISSING` | prepare fails; active unchanged |
| mismatched native module | `E_BUNDLE_NATIVE_VERSION`, `E_BUNDLE_NATIVE_DIGEST` | prepare fails; active unchanged |
| unauthorized sender | `E_DEPLOY_TLS`, `E_DEPLOY_IDENTITY`, `E_DEPLOY_FORBIDDEN` | reject connection/command before state change |
| failed start | `E_DEPLOY_START` (+ `E_DEPLOY_ROLLBACK` if restore fails) | release failed bundle per policy; restore previous if any; otherwise stopped/faulted |
| failed restore | `E_DEPLOY_ROLLBACK` | faulted; best-effort release; pointers retained |
| node crash at each switch stage | `E_NODE_CRASH` with stage | §12.3 recovery for receive/verify/prepare/switch-various/run/stop/rollback; no pointer lies; restart from initial state |
| invalid manifest / hash / limits | `E_BUNDLE_MANIFEST`, `E_BUNDLE_VERSION`, `E_BUNDLE_LIMIT`, `E_BUNDLE_HASH`, `E_BUNDLE_SIGNATURE` | reject before install; active unchanged |
