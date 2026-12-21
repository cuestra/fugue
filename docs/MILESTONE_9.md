# Milestone 9 — Venue inventory, typed bindings, ownership and preflight

**Status:** implemented 9.1–9.9 for the initial venue/binding/preflight slice. **Target:** DESIGN.md §18.9 and §25 —
one production bound to independently versioned venue configurations, with
validated capabilities, resource ownership, a virtual venue, preflight and
read-only projections. Add cue-list and timeline libraries without turning
them into core runtime features.

**Primary decision:** venues, productions, deployments, cue lists and timelines
are Fugue data and state machines. A deployment resolves logical bindings to
configured resources and grants capabilities; native adapters perform I/O and
report readiness. Venue resolution and leases live in a deployment library
outside the runtime executor, so one compiled production graph can be bound to
different venues without source changes. Observed discovery never rewrites the
configured venue and never authorizes control by itself.

**Implemented slice:** the source packages, `fugue-venue` resolution/preflight,
file-based observed snapshots, exclusive lease/fencing library, virtual-venue
simulation path, cue/timeline event scheduling and read-only structure
projections are implemented. Live network discovery, physical gateway fencing,
timeline seek/loop evaluators and browser editing remain deferred below.

## 1. Goals

The milestone must demonstrate:

* a `lib/fugue/venue` package describing stable venue resources, nodes,
  endpoints, devices, routes, capabilities, calibration and patch bindings;
* a production that refers to logical fixture/resource roles rather than
  hard-coded addresses, and binds to two different venue configurations without
  editing the production;
* structural preflight that rejects incompatible capabilities, duplicate patch
  ranges, invalid routes, missing profiles and conflicting resource ownership;
* a virtual venue that instantiates mock adapters from the same schemas and
  denies physical network/device I/O by default;
* explicit resource reservation with lease epochs/fencing, stale-owner
  rejection and release policy;
* cue-list and timeline packages for ordering, groups, auto-follow,
  re-triggering, seek, event crossing, interpolation and cancellation;
* a read-only projection of venue, scene and cue structures for CLI and editor
  clients.

**Not in this milestone**

* live network discovery stacks such as mDNS, Art-Net, RDM/RDMnet, NMOS or
  SNMP/LLDP;
* a production secret store, credential rotation or organization RBAC;
* physical hardware-in-the-loop timing, safety certification or hard real-time
  guarantees;
* a browser UI, script-anchor reconciliation, rehearsal presets or live graph
  editing (milestone 10);
* full GDTF/MVR interchange, fixture geometry import or photometric calibration;
* automatic approval of ambiguous semantic bindings;
* dynamic runtime creation of venue resources or executable graph topology.

## 2. What stays in Fugue

| Responsibility | Implementation |
|---|---|
| Venue, node, endpoint, device, route and capability records | `lib/fugue/venue` |
| Production role requirements and fixture bindings | `lib/fugue/venue` records and `lighting::BoundFixture` |
| Cue list and timeline state machines | `lib/fugue/cue` and `lib/fugue/timeline` |
| Scene/venue/cue descriptors and revision pins | Fugue `structure` values |
| Desired fixture properties | existing `lib/fugue/lighting` and scalar signals |
| Venue resolution, preflight and lease management | `fugue-venue` Rust crate |
| Virtual venue adapters | `fugue-venue` and existing `fugue-sim` adapters |
| GDTF profile parsing and fixture encoding | existing `fugue-gdtf` and `fugue-lighting` |
| Physical sACN/OSC/audio adapters | existing `fugue-io`/media adapters with capability checks |
| CLI preflight and deployment options | `fugue-cli` |
| Read-only projections | `fugue-scene`, `fugue-venue` and LSP/inspect |

The core compiler and executor do not gain venue-specific syntax. Binding
references are generic logical resource requirements; how a venue satisfies
them is a deployment concern.

## 3. Source packages and documents

Add the venue, cue and timeline packages under `lib/fugue`:

```text
lib/fugue/venue/
  fugue.toml
  inventory.fugue   # Venue, Node, Endpoint, Device, Route, Capability
  binding.fugue     # Production, Binding, Patch, SecretRef, Overlay
  README.md
lib/fugue/cue/
  fugue.toml
  cue.fugue         # Cue, CueList, CueGroup, AutoFollow, Retrigger
  README.md
lib/fugue/timeline/
  fugue.toml
  timeline.fugue    # Track, Keyframe, Transport, Loop, EventCrossing
  README.md
```

An illustrative venue record:

```fugue
import lighting;
import venue;

structure house: venue::Venue = venue::Venue {
    id: "house-a";
    version: "1";
    nodes: [
        venue::Node { id: "control"; capabilities: ["control", "sacn"] },
        venue::Node { id: "stage"; capabilities: ["dmx.sacn"] },
    ];
    devices: [
        venue::Device {
            id: "front-spot";
            kind: "fixture";
            endpoint: "stage.dmx-1";
            profile: spot;
            mode: "Standard";
            universe: 1.0;
            address: 101.0;
            limits: lighting::PanTiltLimits {
                min_pan: 0.0;
                max_pan: 9.42477796076938;
                min_tilt: 0.0;
                max_tilt: 4.71238898038469;
            };
        },
    ];
    routes: [
        venue::Route { from: "control"; to: "stage"; protocol: "sacn" },
    ];
};
```

A production binds logical roles, not floor addresses:

```fugue
import lighting;
import venue;

let physical = lighting::BoundFixture {
    binding: "front_spot";
    pan: aim.yaw;
    tilt: 0.0;
    intensity: level;
};

structure show: venue::Production = venue::Production {
    id: "key-light-show";
    roles: [
        venue::Role {
            id: "front_spot";
            kind: "fixture";
            requirements: ["dmx.sacn", "lighting.pan-tilt"];
        },
    ];
};
```

A deployment selects a production and venue and pins their revisions:

```fugue
structure deployment: venue::Deployment = venue::Deployment {
    production: "key-light-show";
    venue: "house-a";
    bindings: [
        venue::Binding {
            role: "front_spot";
            resource: "front-spot";
            capabilities: ["dmx.sacn"];
        },
    ];
    release: "stop";
};
```

The repository `fugue.lock` will record resolved package versions; deployment
artifacts separately pin production and venue digests. Secrets are references,
never literal values in portable graph artifacts.

## 4. Binding and preflight model

### 4.1 Logical bindings

`lighting::BoundFixture` is the first production-facing binding adapter. It
emits a semantic binding effect carrying:

```text
binding id, pan, tilt, intensity
```

The actual profile, mode, universe and address come from the resolved venue
resource. The existing direct `lighting::Fixture(profile: asset, ...)` form
remains available for standalone fixtures and examples.

The binding mechanism is generic: a native adapter declares resource kind and
capability requirements, source packages refer to stable logical role IDs, and
`fugue-venue` resolves roles against configured resources. The compiler does
not need to know about lighting, venues or GDTF.

### 4.2 Configured and observed inventory

Configured venue records are authoritative. Observed inventory is separate data
produced by an authorized discovery adapter or supplied as a test fixture. The
first implementation uses an in-memory/file snapshot adapter; network discovery
protocols are deferred.

Preflight compares observed snapshots with configured records and reports:

* missing observed resources;
* unexpected/unknown devices;
* conflicting addresses or network endpoints;
* incompatible protocol, profile or capability versions;
* observed resources that differ from the configured identity.

Observed data never edits the venue and never authorizes a binding. Structural
errors and live reachability/performance are reported separately.

### 4.3 Preflight validation

`fugue preflight PRODUCTION --venue VENUE [--deployment DEPLOYMENT]` validates:

* unique venue, node, device, route, production-role and binding IDs;
* every production role has exactly one approved binding (or an explicit
  unresolved diagnostic);
* resource kind, protocol and capability compatibility;
* lighting patch profiles, modes, footprints, ranges, overlaps and pan/tilt
  limits using the existing `fugue-lighting` validator;
* route protocols and node capability requirements;
* required clock/transport/format readiness for the selected adapters;
* secret references resolve to configured deployment secret names, without
  printing values;
* conflicting resource ownership and unresolved ambiguity;
* revision pins and stale deployment artifacts.

The command has stable diagnostic codes and `--json` output. It does not open
physical devices in structural mode. A separate explicit live preflight may
probe authorized endpoints and reports reachability/measured results separately.

## 5. Resource ownership and leases

The deployment layer adds reservation to the PREPARE/ARM boundary:

* resources declare whether they are exclusive or shareable and their
  arbitration policy;
* acquiring an exclusive resource produces a lease token containing the
  deployment revision, owner identity, epoch and expiry;
* duplicate owners for the same exclusive resource fail before ARM;
* controllable gateways carry the lease epoch/fence in their output protocol;
* stale-owner writes are rejected by the venue gateway or adapter;
* legacy resources without fencing require operational isolation and fail
  closed when ownership is uncertain;
* STOP releases leases according to the deployment `release` policy; lease
  expiry does not assert that physical effects have stopped.

The initial implementation models leases in `fugue-venue` and tests them with
the virtual venue. Physical gateway fencing remains a separately documented
hardware-in-the-loop profile.

## 6. Virtual venue and acceptance scenario

`fugue sim PRODUCTION --venue VENUE --virtual` runs with a virtual venue:

* the same production, venue, binding and cue/timeline documents are used;
* native virtual adapters are selected from venue resource records;
* no UDP socket, audio device, serial port or hardware discovery is opened;
* physical adapters are denied by default and require an explicit physical
  deployment grant;
* the executor remains deterministic in virtual time and the ordered control
  output can be replayed twice.

Acceptance scenario: one production containing a fixture role, a cue list and a
timeline runs against two venue documents with different fixture addresses and
profiles. Both preflight and virtual simulation pass without changing the
production source. A third venue with a duplicate footprint, unsupported
capability or conflicting lease fails preflight with distinct diagnostics.

## 7. Cue lists and timelines

### 7.1 Cue lists

`lib/fugue/cue` defines `Cue`, `CueList`, `CueGroup`, auto-follow, trigger and
re-trigger policies as Fugue state machines. It supports manual GO, explicit
action plans, cancellation, group ordering, repeated GO and cross-scene
persistence. Cue actions use the existing typed `Action` mechanism; they do not
execute native closures.

### 7.2 Timelines

`lib/fugue/timeline` defines tracks, keyframes, transport position, looping,
seek, event crossing and cancellation. Timeline evaluation runs on an explicit
clock/timestep and emits semantic actions/properties; UI presentation is not
part of the timeline state. Seek and replay are deterministic for a recorded
input trace.

These packages use existing signals, events, state and actions. If a needed
language feature is missing, it should be a small generic addition (for example
a finite list/state helper), not a cue or timeline keyword in the compiler.

## 8. Read-only editor projections

Add deterministic read-only projections for venue, production, scene and cue
structures:

* `fugue inspect --json` exposes stable IDs, kinds, roles, bindings and
  revision pins for configured documents;
* LSP document symbols include venue/cue/timeline records and structures;
* projections never expose secret values;
* projection data is derived from the compiled graph/structures, not a second
  source of truth;
* structural edits remain source edits and require recompilation/revisioning.

A browser or interactive editor is deferred to milestone 10.

## 9. Language and core gaps

The milestone deliberately keeps venue logic outside the runtime core. The
main gaps to close are:

1. **Logical resource binding references** — a generic way for a source
   construct to name a resource role, with kind and capability requirements,
   without resolving a hardware address at compilation time. The first adapter
   is `lighting::BoundFixture`; the IR representation should be generic.
2. **Deployment binding resolution** — load production, venue and deployment
   structures after separate compilation, validate stable IDs and produce a
   revision-pinned binding plan. No runtime graph mutation is required.
3. **Resource metadata and lease records** — typed generic descriptors for
   exclusive/shareable resources and fencing capability, exposed by the venue
   library and consumed by the deployment layer.
4. **Structured preflight diagnostics** — stable codes, structure/role/resource
   IDs and source locations where available, with structural and live results
   kept separate.
5. **Observed inventory input** — a bounded snapshot format and explicit
   comparison against configured records; no implicit discovery authorization.
6. **Read-only structure projections** — a stable projection API shared by
   `inspect` and LSP, excluding secrets and presentation-only state.

No new venue, cue or timeline keywords are planned for the core grammar. Optional
syntactic sugar for binding records can be added only after the semantic model
is tested.

## 10. Crates and adapters

| Crate | Contents |
|---|---|
| `fugue-venue` | venue/production/deployment records, binding resolution, preflight, leases, virtual venue facade |
| `fugue-lighting` | `BoundFixture` effect path and fixture/patch validation reuse |
| `fugue-sim` | virtual fixture behavior and venue-selected mock adapters |
| `fugue-io` | existing sACN/OSC transports behind explicit capability grants |
| `fugue-scene` | read-only scene projection helpers |
| `fugue-cli` | `preflight`, `--venue`, `--deployment`, observed input and JSON output |
| `fugue-sdk` | generic resource-kind/capability descriptors if not already covered by asset/operator registration |
| `fugue-viz` | read-only venue/scene projection display; no write path |

`fugue-venue` must not become a dependency of `fugue-runtime` or
`fugue-compiler`. It sits at the deployment boundary and consumes compiled
graphs and native registries.

## 11. Work breakdown

| Step | Deliverable | Exit test | Status |
|---|---|---|---|
| 9.0 | This plan and venue/deployment decisions | reader can reproduce scope and gaps | planned |
| 9.1 | `lib/fugue/venue` inventory and production records | source venue/production records type-check and validate | done |
| 9.2 | Logical binding references and deployment resolution | same production resolves against two venue documents | done |
| 9.3 | `fugue preflight` structural validation and `--json` | duplicate patch, incompatible capability, route and limit failures are reported separately | done |
| 9.4 | Observed inventory snapshot and mismatch diagnostics | observed mismatch is reported without modifying the venue | done |
| 9.5 | Resource leases, fencing and release policy | conflicting owner is rejected; stale fence is rejected | done |
| 9.6 | Virtual venue and two-venue acceptance scenario | simulation uses the same documents and opens no physical I/O | done |
| 9.7 | `lib/fugue/cue` and `lib/fugue/timeline` | GO, auto-follow, cancellation and event crossings replay deterministically; seek/loop evaluators deferred | done |
| 9.8 | Read-only `inspect`/LSP projections | venue/cue structure IDs and bindings are visible with secrets redacted | done |
| 9.9 | Examples, lockfile, docs and closeout | one command reproduces the two-venue preflight and virtual demo | done |

9.1, 9.2 and 9.3 are the critical path. 9.7 is independent once the production
binding model is stable. 9.9 must record all deferred discovery and physical
hardware profiles.

## 12. Acceptance mapping

| DESIGN.md §18.9 / §25 area | M9 evidence |
|---|---|
| Independently versioned venue documents | venue package records and deployment revision pins |
| Typed bindings | logical roles and capability-checked bindings resolve without source edits |
| One production, two venues | same source production runs with two venue configurations |
| Preflight | structural validation reports capability, patch, route and range failures |
| Discovered mismatches | observed snapshot comparison reports mismatches without mutating venue |
| Resource ownership | exclusive lease conflict and stale fence are rejected |
| Virtual venue | virtual adapters selected from the same venue records; physical I/O denied |
| Cue lists | GO, groups, auto-follow, re-trigger and cancellation tests |
| Timelines | seek, loop, interpolation and event-crossing tests |
| Read-only projections | inspect/LSP exposes stable structure data and redacts secrets |
| Revision pins | modifying a venue or production changes its digest and invalidates a stale binding |

## 13. Risks and open decisions

* **Binding representation**: logical resource roles must stay generic and
  avoid leaking venue-specific syntax into the compiler. Validate with at least
  one non-lighting resource kind before freezing.
* **Ambiguous bindings**: semantic-role matching may propose candidates but
  requires explicit approval; never auto-bind an ambiguous environment.
* **Ownership by legacy devices**: gateways that cannot fence stale writers may
  require network isolation; a software lease alone is not proof that a device
  stopped executing.
* **Secret handling**: references must be validated without reading values into
  logs, graphs, diagnostics or projections.
* **Observed inventory trust**: snapshots are untrusted data; identities and
  endpoint conflicts need explicit validation and must not confer authority.
* **Cue/timeline scope**: define event ordering, missed-key crossing, pause/seek
  and stop behavior before adding UI or media features.
* **Hardware availability**: CI uses virtual adapters and loopback/mock
  receivers; physical venue validation is separately documented and explicitly
  authorized.
* **Safety boundary**: this milestone provides no safety-rated interlock,
  pyrotechnic control or life-safety guarantee.

## 14. Deferred

* mDNS, Art-Net, RDM/RDMnet, NMOS, SNMP/LLDP and vendor discovery adapters.
* Full venue overlays, rentals, organization-scoped sharing and external
  credential stores.
* Browser UI, script anchors, rehearsal presets and live graph editing
  (milestone 10).
* Hardware-in-the-loop timing, physical gateway fencing and fault-injection
  validation on real devices.
* Full GDTF/MVR interchange, fixture geometry and photometric calibration.
* Timeline seek/loop evaluators; the initial timeline package handles finite
  event crossings and cancellation only.
* Wiring resource leases into a physical gateway fencing protocol and
  hardware-in-the-loop venue tests; the lease manager and virtual tests exist.
* Automated semantic binding approval or AI-driven venue edits.
