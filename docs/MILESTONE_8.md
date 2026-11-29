# Milestone 8 — Calibrated fixtures, authorized inputs and hybrid visualization

**Status:** implemented 8.1–8.9 for the minimal profile below. **Target:**
DESIGN.md §18.8 — calibrated GDTF fixture binding, authorized interactive inputs
and hybrid visualization; demonstrate the same desired state driving a virtual
fixture and sACN hardware. The implemented subset is recorded in
`docs/LIGHTING.md`; full GDTF/MVR and physical feedback remain deferred.

**Primary decision:** fixture semantics and patches are Fugue values. Rust
provides the GDTF parser, the sACN encoder and the virtual fixture response. The
runtime remains authoritative; a renderer or fixture adapter is a subscriber
and an effect sink, never a producer of committed state.

## 1. Goals

The milestone must demonstrate:

* a `lib/fugue/lighting` package containing profile/patch records and a source-level
  fixture module;
* patch validation for universe/address ranges, channel footprints, overlapping
  fixtures, profile compatibility and pan/tilt limits;
* a minimal GDTF importer that maps pan, tilt and intensity channels from a
  fixture profile without inventing unsupported channels;
* one desired pan/tilt/intensity state driving both:
  * a `sim.moving_head` virtual fixture with measured feedback, and
  * an sACN fixture adapter with a loopback test receiver;
* an explicit authorization gate for interactive host inputs;
* a viewer/simulator distinction between desired and measured state.

**Not in this milestone**

* full GDTF or MVR round-tripping, fixture geometry import and complex channel
  functions beyond the minimal profile subset;
* photometric calibration, actual fixture feedback, safety certification or
  hard real-time guarantees;
* a complete venue inventory, discovery, ownership leases or multi-venue
  preflight (milestone 9);
* a general interactive UI editor; the first input path is an authorized host
  command/test source;
* running physical hardware in CI.

## 2. What stays in Fugue

| Responsibility | Implementation |
|---|---|
| Fixture profile and patch records | `lib/fugue/lighting` Fugue records/lists |
| Semantic fixture module and desired-property mapping | `lib/fugue/lighting` Fugue modules |
| Source example with virtual and sACN adapters | `.fugue` example |
| Patch structure and fixture identity | Fugue `structure` values |
| Desired pan/tilt/intensity math | existing `lib/fugue/spatial` and scalar/action features |
| GDTF parsing and channel mapping | `fugue-gdtf` Rust crate |
| sACN fixture adapter and frame encoding | `fugue-lighting` and `fugue-io` crates |
| Virtual fixture response | `fugue-sim` Rust crate |
| Authorization enforcement and host input gate | runtime/CLI boundary |
| Viewer desired/measured presentation | `fugue-viz` |

The source package owns semantics. The native adapter receives a finite,
validated profile and patch; it does not accept arbitrary runtime channel maps.

## 3. Source package shape

Add `lib/fugue/lighting`:

```text
lib/fugue/lighting/
  fugue.toml
  profile.fugue    # FixtureProfile, Mode, Channel records
  patch.fugue      # FixturePatch, Patch records
  fixture.fugue    # source module used by productions
  README.md
```

Illustrative patch document:

```fugue
import lighting;

asset spot: Gdtf = "fixtures/spot.gdtf";
asset wash: Gdtf = "fixtures/wash.gdtf";

structure rig: lighting::Patch = lighting::Patch {
    fixtures: [
        lighting::FixturePatch {
            id: "spot";
            profile: spot;
            universe: 1;
            address: 101;
            mode: "Standard";
        },
        lighting::FixturePatch {
            id: "wash";
            profile: wash;
            universe: 1;
            address: 140;
            mode: "Standard";
        },
    ];
};
```

The fixture module keeps source semantics explicit:

```fugue
import lighting;

asset spot: Gdtf = "fixtures/spot.gdtf";

let virtual = sim.moving_head(
    desired_pan: aim.yaw,
    desired_tilt: aim.pitch,
);

let physical = lighting::Fixture {
    profile: spot;
    universe: 1;
    address: 101;
    pan: aim.yaw;
    tilt: aim.pitch;
    intensity: level;
};
```

`Fixture` is a source module whose parameters are elaboration constants and
whose desired properties are ordinary signal inputs. It lowers to a native
`lighting.sacn_fixture` effect plan. The native operator receives profile and
patch values as constant inputs; it does not create graph topology.

## 4. Language and core gaps

### 4.1 Fixture/profile values

Keep profiles and patches as elaboration-time records and `structure`
declarations. Runtime records are not introduced for this milestone. Desired
properties remain scalar signals, matching the spatial bundle convention.

### 4.2 Operator configuration inputs

`lighting.sacn_fixture` takes the typed `Gdtf` asset as a native operator asset
parameter, and universe/address/mode as constant signal inputs plus pan/tilt/
intensity signals. The generic SDK supports `Asset<Kind>` parameters so a third
party can register a new asset kind without changing the compiler's asset-kind
list. The asset locator is opaque to the source model.

### 4.3 Authorized host inputs

Add an optional capability attribute to host-driven signal/event declarations:

```fugue
signal target_x: Signal<F64> = 0.0 capability "lighting.control";
```

The proposal is intentionally small:

* `Graph` inputs carry a required capability string (or none).
* `Executor`/CLI host writes are admitted only when the caller presents that
  capability; tests use an explicit host-capability set.
* `fugue viz` remains read-only and never acquires a write capability.
* Missing authorization produces a stable diagnostic, not a silent write.

The exact syntax can be finalized during 8.4; capability propagation through
modules and deploy bindings must be documented before implementation.

## 5. Crates and adapters

| Crate | Contents |
|---|---|
| `fugue-gdtf` | minimal ZIP/XML reader, profile model, channel offsets and pan/tilt/dimmer mapping |
| `fugue-lighting` | source-package support, patch validator and native fixture adapter |
| `fugue-io` | multi-channel sACN frame construction; existing sender remains the transport |
| `fugue-sim` | virtual fixture desired/measured response and hybrid scenario support |
| `fugue-viz` | desired/measured and virtual/physical presentation |
| `fugue-cli` | GDTF/patch options, authorized `--input`, `sim --sacn` loopback path |

`fugue-gdtf` and `fugue-lighting` must not expand the runtime's trusted core.
They are package/library code with explicit capabilities.

## 6. GDTF profile subset

The first importer handles:

* `.gdtf` ZIP with `Description.xml`;
* one fixture type and one named DMX mode;
* coarse pan, coarse tilt and dimmer channels;
* optional fine pan/tilt channels when present;
* channel offsets, footprint bounds and simple min/max values;
* stable fixture/profile IDs and source names.

It rejects:

* unsupported channel functions or missing required semantic channels;
* overlapping offsets or a footprint outside one universe;
* duplicate mode/channel names;
* malformed archives, unsafe paths and external references;
* profiles requiring capabilities not declared by the deployment.

Unsupported GDTF features are reported explicitly. A profile is not silently
reduced to a different fixture.

## 7. Patch validation

`fugue-lighting` validates the `lighting::Patch` structure:

* unique fixture IDs;
* profile exists and parses;
* selected mode exists;
* universe is in the sACN range;
* address is within a universe and the profile footprint fits;
* no overlapping DMX ranges between fixtures;
* pan/tilt limits are ordered and compatible with the profile;
* desired/measured property names are distinct;
* patch changes are revision-pinned.

`fugue check` reports these diagnostics with source spans where possible. The
compiler remains domain-agnostic; the lighting validator is invoked after
generic graph validation.

## 8. Hybrid execution

The graph may contain both adapters:

```text
aim.yaw/pitch ──→ sim.moving_head ──→ measured virtual pose
             └──→ lighting.sacn_fixture ──→ sACN effects
```

`fugue sim` accepts the same `--sacn` sink as `run`, while never opening a
physical device by default. A loopback sACN receiver verifies:

* expected universe and channel offsets;
* intensity scaling and clamp behavior;
* pan/tilt conversion and fine-channel ordering;
* virtual measured response remains distinct from transmitted desired values.

The hybrid test runs in virtual time. Real-time pacing and hardware-in-the-loop
timing remain separate, explicitly authorized tests.

## 9. Authorization and security

* A host write to an input with a required capability needs an explicit grant.
* `fugue viz` cannot write; it only receives snapshots.
* Virtual adapters deny physical I/O by default.
* sACN sending requires an explicit endpoint/capability; no credentials or
  network addresses are embedded in portable graph artifacts.
* Unauthorized, stale or malformed commands are rejected with diagnostics.
* No safety-rated interlock, pyrotechnic or life-safety claim is made.

## 10. Work breakdown

| Step | Deliverable | Exit test | Status |
|---|---|---|---|
| 8.0 | This plan and fixture/patch decisions | Reader can reproduce scope and gaps | done |
| 8.1 | `lib/fugue/lighting` profile/patch records and source fixture module | source patch and fixture module type-check | done |
| 8.2 | Minimal GDTF importer and profile validation | a sample `.gdtf` maps pan/tilt/dimmer; unsupported profiles fail closed | done |
| 8.3 | Patch validator and CLI `check` diagnostics | overlap/range/footprint/limit failures are reported | done |
| 8.4 | Authorized host inputs | unauthorized input writes fail; authorized writes commit | done |
| 8.5 | sACN fixture adapter and loopback test | same desired state drives virtual fixture and sACN receiver | done |
| 8.6 | Hybrid visualization and desired/measured presentation | viewer labels virtual/physical and desired/measured state | done |
| 8.7 | Examples, lockfile, docs and closeout | one command reproduces the hybrid demo; deferrals documented | done |
| 8.8.1 | Profile physical-range validation | patch pan/tilt limits outside GDTF travel are rejected | done |
| 8.8.2 | Capability propagation through modules | module input requirements reach the host source, including pure upstream operators | done |
| 8.8.3 | Snapshot sequence and stale labels | live sequence gaps increment the HUD gap count and mark state stale | done |
| 8.8.4 | Real-time fixture pacing test | a bounded real-time run emits a later sACN update after its scheduled delay | done |
| 8.8.5 | Hardening documentation and closeout | limits, capability propagation and stale sequence behavior are documented | done |
| 8.9 | Generic asset kinds and typed GDTF assets | native modules register asset kinds; `asset spot: Gdtf` and `Asset<Gdtf>` work in source; `SacnFixture` is renamed `Fixture` | done |

8.1 and 8.2 were the critical path. Capability syntax now covers top-level
signal/event bindings and module input ports; propagation through deployment
bindings is still deferred. 8.5 uses the validated patch/profile model. Asset
locators are opaque, so a future GDTF API can resolve `gdtf:<rid>` without
changing `lib/fugue/lighting`.

## 11. Acceptance mapping

| DESIGN.md §18.8 area | M8 evidence |
|---|---|
| Calibrated fixture binding | GDTF profile maps to validated patch channels; limits and footprint checked |
| Same desired state | one aim/intensity source feeds virtual and sACN adapters |
| Virtual feedback | virtual fixture exposes measured pose separately from desired pose |
| sACN hardware path | loopback receiver sees exact universe/channel updates |
| Authorized input | capability-gated host write succeeds with grant and fails without it |
| Hybrid visualization | viewer labels virtual/physical and desired/measured values |
| Security | default simulation denies physical I/O; unauthorized host writes fail |

## 12. Risks and open decisions

* **GDTF complexity**: implement a narrow, tested subset and fail closed on
  unsupported functions; do not claim full GDTF compatibility.
* **Channel mapping**: fine/coarse ordering and 16-bit pan/tilt must be specified
  and tested against a fixture profile, not guessed from channel names.
* **Authorization placement**: capability checks at the host boundary, not in
  renderers or adapters; define how capabilities propagate through modules.
* **Effect payload compatibility**: extend the existing `sacn` effect sink
  without breaking single-channel demos.
* **Hardware availability**: CI uses loopback or a mock receiver; physical
  fixture validation is a separately documented HIL test.
* **Safety boundaries**: simulation and visualization remain non-safety-rated.

## 13. Deferred

* Full GDTF/MVR interchange, GDTF API rid resolution and venue geometry.
* Fixture discovery, ownership leases, conflict arbitration and multi-venue
  inventory (milestone 9).
* Photometric calibration, measured feedback and hardware-in-loop timing.
* Interactive editor UI and arbitrary command authorization UX.
* Spatial media, video/projection and advanced fixture channel functions.
