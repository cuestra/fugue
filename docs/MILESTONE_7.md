# Milestone 7 — Spatial schemas, Fugue transforms and headless simulation

**Status:** implemented 7.1–7.10. The viewport is a Bevy-backed read-only
window with live scene feeds, glTF geometry loading, camera fitting, a grid and
geometry status indicators, plus SVG/HTML export for headless use. **Target:**
DESIGN.md §18.7 — spatial schemas, transform operators and headless simulation;
a read-only viewport; a tracked marker driving a virtual moving head.

**Primary decision:** spatial is a library, not a new execution core. Scene
values, transform formulas and aim behaviour should live in Fugue packages. The
core gains only generic capabilities that any domain package can use: scalar
arithmetic expression lowering and typed structural descriptors. Native code is
reserved for numeric primitives, validation of package schemas, virtual-device
response, GLTF loading and rendering.

## 1. Goals

The milestone must demonstrate:

* a scene declared in Fugue with stable object IDs, a parent hierarchy and
  property-to-port bindings;
* nested rigid transforms and a `look_at`/aim calculation written in a Fugue
  package and checked against known reference poses;
* a tracked marker driving a virtual moving head under virtual time, with
  desired and measured orientation kept distinct;
* scene descriptors included in the graph revision and available to a
  read-only observer without requiring a GPU;
* a deterministic simulation test that replays the same scenario twice and
  compares ordered control outputs.

**Not in this milestone**

* physical fixture output, GDTF/MVR import, DMX patching, calibration and
  hardware-in-the-loop tests (milestone 8);
* runtime records, runtime scene mutation, reparenting or dynamic object
  creation;
* photorealistic rendering, photometric/acoustic fidelity, physics or
  projector calibration;
* full glTF round-tripping; the first renderer only consumes verified geometry;
* a general-purpose ECS, UI or script engine.

## 2. What stays in Fugue

The intended division is:

| Responsibility | Implementation |
|---|---|
| Scene records and default values | `lib/fugue/spatial` Fugue records/lists |
| Vector, pose, transform and aim formulas | `lib/fugue/spatial` Fugue modules |
| Moving-head semantic properties and limits | `lib/fugue/spatial` Fugue modules/records |
| Example productions and simulation scenarios | `.fugue` examples |
| Scene hierarchy and property maps | Fugue `structure` declarations |
| Scalar arithmetic | core compiler lowering to pure operators |
| `sin`, `cos`, `atan2`, `sqrt`, `abs`, `clamp` | native pure operators |
| Scene validation and snapshotting | `fugue-scene` Rust library |
| Virtual fixture response and scenario driver | `fugue-sim` Rust library |
| GLTF loading and rendering | Bevy-backed `fugue-viz` crate; object geometry paths load through Bevy glTF/WorldAssetRoot |

The zero-copy escape hatch is **not** a large native spatial math library. A
missing primitive should first be added as a small pure operator, not as a
whole domain implementation in Rust.

## 3. Language features

### 3.1 Scalar arithmetic expressions

Today expressions such as `target - origin` are parsed but rejected by v1
lowering. Add pure scalar expression lowering for:

* binary `+`, `-`, `*`, `/`;
* unary `-`;
* expression-valued `let` and `signal` bindings;
* constant folding when all operands are elaboration constants.

Lowering generates ordinary pure operator instances (`fugue.core.add`,
`fugue.core.mul`, etc.) with stable generated IDs, or folds constants into a
single value. No runtime evaluation path is added to the executor. The first
release supports `F64` arithmetic; integer and duration arithmetic need
separate rules and diagnostics.

This is what allows a spatial formula to remain readable Fugue:

```fugue
let dx = target_x - origin_x;
let distance = math.sqrt(dx * dx + dy * dy);
signal yaw: Signal<F64> = math.atan2(dy, dx);
```

### 3.2 Native numeric primitives

Register pure `math.*` operators for `sin`, `cos`, `atan2`, `sqrt`, `abs` and
`clamp`. They are ordinary registry operators with typed `F64` ports and no
clock, state or effects. They are exposed to source code through normal operator
resolution; no compiler special-casing is required.

Angles are radians at the operator boundary. Scene records that accept degrees
must perform an explicit conversion in Fugue. Degenerate `atan2(0, 0)` and
`sqrt(negative)` policy must be documented and tested; the initial profile
returns zero for the former and an operator diagnostic or explicit absence for
the latter, decided before implementation.

### 3.3 Typed structural descriptors

Add a source declaration distinct from executable bindings:

```fugue
structure venue: spatial::Scene = spatial::Scene {
    objects: [
        spatial::Object {
            id: "stage";
            schema: "spatial.group@1";
            parent: "";
            position: spatial::Vec3 { x: 0.0; y: 0.0; z: 0.0; };
            properties: [];
        },
        spatial::Object {
            id: "spot";
            schema: "lighting.moving_head@1";
            parent: "stage";
            position: spatial::Vec3 { x: 0.0; y: -4.0; z: 6.0; };
            properties: [
                spatial::Property { name: "pan"; port: "aim.pan"; },
                spatial::Property { name: "tilt"; port: "aim.tilt"; },
            ];
        },
    ];
};
```

`structure` is elaboration-only and type-checks against the record named by its
type. It lowers to a new `Graph.structures` entry:

```rust
pub struct Structure {
    pub id: String,
    pub schema: String,
    pub value: StructureValue,
}

pub enum StructureValue {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
    Record(BTreeMap<String, StructureValue>),
    List(Vec<StructureValue>),
}
```

The schema identifier is stable and package-versioned; the source type path is
used for checking. Semantic structure values participate in the deployment
revision digest. Presentational metadata and viewport camera state do not. The
compiler/CLI retains non-semantic source spans for structure diagnostics; those
spans do not enter the revision digest.

This is deliberately **not** a runtime record feature. A property that must
change at runtime is an ordinary scalar signal/port referenced by the
descriptor. `Signal<Vec3>` and runtime object creation remain deferred.

### 3.4 Optional/default record fields

The scene descriptor needs optional parent and property fields. Add record
field defaults or an explicit `empty`/`None` representation before finalising
the scene schema. The first implementation may require all fields explicitly;
if so, parent is the empty string and property lists are empty. Do not make
optionality implicit in the middle of lowering.

## 4. Source package shape

Add a source package at `lib/fugue/spatial`:

```text
lib/fugue/spatial/
  fugue.toml
  math.fugue       # Vec2/Vec3, angle and transform helpers
  scene.fugue      # Object, Property, Scene records
  aim.fugue        # look_at, Aim2D/Aim3D modules
  fixture.fugue    # moving-head semantic controls and limits
  README.md
```

The package declares its version and dependencies in its manifest and is pinned
by `fugue.lock`. The example source imports `spatial` and refers only to
`spatial::...` records/modules.

The first transform slice can use explicit scalar bundles:

```fugue
module Aim2D {
    input origin_x: Signal<F64>;
    input origin_y: Signal<F64>;
    input target_x: Signal<F64>;
    input target_y: Signal<F64>;
    output yaw: Signal<F64>;

    let dx = target_x - origin_x;
    let dy = target_y - origin_y;
    signal yaw: Signal<F64> = math.atan2(dy, dx);
}
```

Three-dimensional poses use component signals (`x`, `y`, `z`, `qx`, `qy`, `qz`,
`qw`) or a documented yaw/pitch convention. A later runtime-record feature can
replace the bundle without changing the scene descriptor model. The first
acceptance slice should use the smallest pose model needed for a moving-head
aim; do not add runtime records merely to make the syntax prettier.

## 5. Architecture and crates

| Crate/package | Contents |
|---|---|
| `fugue-ir` | `Structure`, `StructureValue`, graph/plan revision integration, schema bump |
| `fugue-compiler` | arithmetic lowering, `structure` parsing/checking, structural value lowering |
| `fugue-spatial` | native math primitives, spatial schema table, scene model helpers and validator entry points |
| `fugue-scene` | scene validation, revision-pinned snapshots, property delta model |
| `fugue-sim` | virtual moving head, scenario driver and deterministic trace assertions |
| `fugue-viz` | Bevy-backed read-only viewport; no runtime authority |
| `fugue-cli` | `fugue sim` and `fugue viz` integration |
| `lib/fugue/spatial` | Fugue records, transforms, aim and fixture semantics |

`fugue-spatial` and `fugue-scene` may start as modules in one crate and split
when the APIs settle. The compiler and runtime must not depend on a renderer.

Dependency direction remains one-way:

```text
fugue-ir ← fugue-sdk ← fugue-compiler
fugue-ir ← fugue-sdk ← fugue-runtime
fugue-ir ← fugue-spatial ← fugue-scene ← fugue-sim ← fugue-cli
fugue-viz depends on scene snapshots, never the reverse
```

## 6. Scene validation

Validation belongs to the package/library layer, not the core compiler:

* IDs are non-empty and unique.
* Every non-root parent exists; the parent graph is acyclic.
* Every object schema is known to the spatial package's schema table.
* Property names are unique per object.
* Each non-constant property port resolves to an output with a compatible
  schema.
* A property has at most one producer; desired and measured properties are
  separate names.
* Position/orientation values use the canonical metres/right-handed/+Z-up
  convention; imported frames are converted explicitly.
* A missing or stale tracking input never silently becomes a valid pose.
* The structure value is included in the revision digest, but viewport camera
  and editor layout are not.

`fugue check` should report scene validation diagnostics with source spans when
the structure declaration is in source. The compiler keeps those spans in
non-semantic metadata attached to the structural value. `fugue packages` and
`fugue registry` continue to expose package and operator metadata; a later
`fugue scene` command can print the validated structure.

## 7. Headless simulation

The first vertical slice should be deliberately small:

```text
marker x/y signals
    → Fugue Aim2D (math.atan2 and arithmetic)
    → virtual moving-head desired pan/tilt
    → fugue-sim response with limits/delay
    → measured pan/tilt and a scene snapshot
```

`fugue-sim` supplies a stateful virtual fixture operator and drives an ordinary
`Executor` with virtual time. It records desired/measured values separately and
must not open a device or a GPU. A scenario runner may use the existing trace
format; no second event loop is introduced.

Proposed CLI shape:

```sh
fugue sim examples/spatial-aim.fugue --scenario tracking --json
fugue sim examples/spatial-aim.fugue --advance 2s --virtual
```

The exact command is provisional. If the existing `fugue run` can exercise the
same graph and expose the measured values, prefer it and add only a small
scenario wrapper rather than a second execution path.

## 8. Viewport

Only after the headless slice passes:

* derive a read-only `SceneSnapshot` from `Graph.structures`;
* sync scene objects into stable Bevy entities by object ID;
* open a Bevy window for interactive preview;
* export deterministic SVG/HTML for headless analysis;
* keep camera/editor state out of the semantic revision;
* never require a GPU in CI tests or on headless nodes.

Bevy is a hard dependency of `fugue-viz`, not of the runtime or compiler. The
viewer uses a geometric preview rather than a photometric simulator. Object
geometry paths load through Bevy's glTF asset loader; presentation
interpolation, camera framing and stale-state labels remain follow-up work. A
slow or disconnected viewer must not block control or audio.

## 9. Implemented subset

The repository now contains:

* `7.1` scalar arithmetic lowering and `math.*` primitives;
* `7.2` generic `structure` declarations and `Graph.structures`;
* `7.3` `lib/fugue/spatial` records, `Transform2D`, `Aim2D` and `Aim3D`;
* `7.4` `fugue-scene` validation and CLI/LSP diagnostics;
* `7.5` `fugue-sim` virtual moving head and `fugue sim`;
* `7.6` Bevy-backed read-only `fugue viz`, with SVG/HTML export;
* `7.7` examples, package lock entries and documentation;
* `7.8` live scene property snapshots and a Bevy feed channel;
* `7.9` optional glTF geometry components and Bevy asset loading;
* `7.10` 3D camera fitting, grid/axes and geometry status indicators.

The viewport is intentionally not a GPU renderer. It is a deterministic
read-only geometric preview that proves the snapshot boundary works.

## 10. Work breakdown

| Step | Deliverable | Exit test | Status |
|---|---|---|---|
| 7.0 | This plan and language/API decisions | Reader can reproduce scope and gaps | done |
| 7.1 | Scalar arithmetic expressions and `math.*` primitives | arithmetic graph lowers; constant folding; invalid operands diagnose | done |
| 7.2 | `structure` declarations and IR `StructureValue` | source scene lowers to graph metadata; revision changes with semantic values | done |
| 7.3 | `lib/fugue/spatial` records, transforms and aim modules | known reference poses; nested transforms; cyclic hierarchy rejected | done |
| 7.4 | Scene validator and CLI integration | unique IDs, parents, property ports and schema checks pass/fail predictably | done |
| 7.5 | `fugue-sim` virtual moving head and deterministic scenario | marker drives head twice with identical ordered outputs; no device I/O | done |
| 7.6 | Bevy-backed read-only viewport and SVG/HTML export | Bevy system tests pass; viewer observes but cannot write | done |
| 7.7 | Docs, examples and lockfile closeout | one command reproduces the demo and every deferral is documented | done |
| 7.8 | Live property snapshots and Bevy feed | scene values update after executor commits; Bevy feed system tested | done |
| 7.9 | glTF geometry loading | non-empty geometry is mapped to Bevy `WorldAssetRoot`; missing assets do not block control | done |
| 7.10 | Viewport framing and diagnostics | camera fits scene bounds; grid/axes render; missing/loaded/failed geometry is visible | done |

7.1 and 7.2 are the critical path. 7.3 can start with arithmetic-only modules
while structural descriptors are being implemented, but the headless demo
requires both.

## 11. Acceptance mapping

| DESIGN.md §16.6 area | M7 evidence |
|---|---|
| Transform math | Fugue `spatial` transforms agree with reference poses; cycles and frame mismatches rejected |
| Reactivity | marker update drives aim, virtual fixture and scene property snapshots from the same committed tag |
| Replication | scene property snapshots can be fed live; sequence-numbered delta/staleness protocol remains deferred |
| Isolation | headless simulation and validation run without GPU; viewer cannot stall executor |
| Simulation | replay the scenario twice and compare ordered desired/measured outputs |
| Hardware | deferred to milestone 8; virtual adapters cannot access physical devices by default |
| Security | simulation denies physical capabilities; viewer is read-only |

## 12. Risks and open decisions

* **Arithmetic graph growth**: formula-heavy Fugue can create many tiny
  operators. Constant-fold first, measure graph size, and only then consider
  fused numeric operators.
* **Quaternion/3D convention**: choose one canonical forward/up and rotation
  order before exposing `look_at`; document it in the package README and test
  degenerate cases.
* **Structural schema identity**: package versioning and schema strings must be
  stable enough for scene revisions and validator compatibility.
* **Source spans for structures**: diagnostics must point at the offending
  object/property, not only the `structure` declaration.
* **Renderer scope**: Bevy is a hard dependency of `fugue-viz` but must not
  become a runtime/compiler dependency or a CI GPU requirement.
* **Runtime records**: do not introduce `Signal<Record>` for convenience. Use
  scalar bundles until a separate runtime-record design is justified.

## 13. Deferred

* GDTF/MVR import, DMX patch validation, calibration and hardware bindings.
* Runtime scene mutation, reparenting, dynamic object creation and live edits.
* General 3D/glTF round-tripping, skinning, animation and spatial media.
* Photometric, acoustic, occlusion and physics simulation fidelity.
* A universal scene UI editor; the viewport is read-only.
