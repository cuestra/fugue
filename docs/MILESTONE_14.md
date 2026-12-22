# Milestone 14 — A typed boundary between Rust and Fugue

**Status — implemented.** This is the second milestone of the
[roadmap](ROADMAP.md). It makes calls in both directions typed and checked
before execution, so Rust hosts need generated conversions instead of
handwritten encoders and Fugue packages can call bounded pure Rust functions.

**Not in this milestone:** integer literals, enums, `match`, extra string
built-ins and `fugue test` (milestone 15); Cargo-backed host projects and
package manifests for native modules (milestone 16); dynamic plugins, WASM
isolation, native code generation or asynchronous/native I/O calls. Self
compilation is still not a goal.

## 1. Goals

The milestone must demonstrate:

* Rust-to-Fugue and Fugue-to-Rust conversions generated from Rust types, with
  nested records and collections and field-path error reporting;
* typed handles for source package exports: names and signatures are checked
  once when the package is resolved, and calls pass and return ordinary Rust
  values;
* the venue and rehearsal adapters replaced by those handles, with parity
  tests unchanged and their handwritten `Encode`/decode code removed;
* registration of native pure Rust functions with a stable identity, version,
  interface digest, declared cost and resource bounds;
* compiler resolution and type-checking of native pure calls, including source
  spans and graph-carried native requirements;
* bounded, deterministic native evaluation with explicit failure and panic
  handling, and native calls excluded from reactive paths unless explicitly
  marked suitable;
* one function from an existing crates.io crate exposed to Fugue and exercised
  from a small host example.

## 2. Starting point

The runtime and compiler now share pure values and evaluation in
`fugue-ir::pure` and `fugue-pure`, and handlers/lifted operators can call checked
Fugue functions. The remaining boundary gaps are:

| Today | Consequence for this milestone |
|---|---|
| Venue and rehearsal Rust code hand-builds `PureValue` records, lists and maps, and hand-decodes returned values | Every migrated policy adds adapter code and field-name mistakes surface only at run time |
| `FunctionEnv::check_export` validates signatures against package records but returns raw `CheckedFunction` and `PureValue` | Hosts still write tuple/index decoding and lose field paths |
| Package records are validated partly by name strings (`from_registry` checks each record and export manually) | A typed handle cannot be derived from the Rust signature and checked once |
| Only Fugue-source functions are callable from pure expressions and handlers | A useful Rust crate function must be wrapped as a graph operator with explicit input/output ports |
| `Graph.pure_functions` carries checked Fugue source functions and source digests | There is no graph requirement or identity for a native function implementation |
| Pure expressions have step/byte budgets, but native calls cannot be interrupted mid-call | A native function needs declared costs, argument/result bounds and an explicit reactive policy |
| Rust panics or wrong native results have no defined diagnostic path back to Fugue source | Hosts would risk partial state or opaque failures |


## 2.1 Baseline for migration

Before implementation, the handwritten policy adapters are:

* `crates/fugue-venue/src/policy.rs`: 374 lines, including `Encode` impls,
  `record!` declarations and `decode` functions;
* `crates/fugue-rehearsal/src/lib.rs`: 1,237 lines, including encode/decode
  helpers, the public policy wrapper and parity tests.

Existing venue and rehearsal parity/budget tests are the frozen oracle for
full results and diagnostic ordering. The shared pure representation added by
milestone 13 is `fugue-ir::pure` plus `fugue-pure` (`FunctionEnv`, checked
expressions and bounded evaluation).

## 3. Design

### 3.1 Typed values and generated conversions

Introduce a value-conversion trait used by hosts and derives. Scalars map
directly to the existing pure value types: `Unit`, `Bool`, `i64`, `f64`,
`String` and `Duration`. Collections map to immutable Fugue values:
`Vec<T>` to `List<T>`, `Option<T>` to `Option<T>`, `BTreeMap<String, T>` to
`Map<T>` and `Result<T, E>` to `Result<T, E>`. `AssetRef`/typed asset kinds map
to `Asset<Kind>`.

Records use a derive over Rust structs with named fields. The generated
implementation converts both ways and reports a path such as
`venues[2].devices[1].requirements[3]` when a shape or type does not match.
The record name is associated with the Rust type; the package loader checks
that a matching Fugue record exists. Enums are mapped to tagged records only
when milestone 15 adds language enums.

Conversions are strict: no numeric coercion between `i64` and `f64`, no
missing-field default, no extra-field drop, and no leaking of Rust references
or host handles into pure values. The trait can be implemented manually for
types that need custom validation. The derive is a small proc-macro crate; it
does not depend on runtime execution.

Illustrative boundary:

```rust
#[derive(FugueValue)]
struct Role {
    id: String,
    kind: String,
    requirements: Vec<String>,
}
```

### 3.2 Typed source-package exports

A host resolves an exported function once and keeps a typed handle. Resolution
checks the package exists, the export exists, and the parameter/return types
match the Rust function signature represented by the handle. Calling the handle
converts arguments, runs the existing bounded evaluator, verifies the complete
result, and converts it back to Rust values. All conversion and evaluation
failures return an error naming the export and source span; no partial result
or fallback implementation is used.

The callback-style API may own the `FunctionEnv` or borrow it mutably; host
callers must not hold two mutable evaluation contexts for one environment.
Repeated calls reuse checked bodies and the existing source-snapshot cache
invalidation. `FunctionEnv::sync` remains the way a host notices that a package
source changed.

Illustrative call site:

```rust
let validate = policy
    .export::<(Venue, Production), Vec<Diagnostic>>("validate_inventory")?;
let diagnostics = validate.call(&mut policy.env, venue, production)?;
```

The venue adapter's `Encode`/`record!` code and record decoding, and the
rehearsal adapter's encode/decode helpers, are replaced. `VenuePolicy` keeps
its public Rust methods locally as delegating wrappers so existing callers
stay compatible. Parity tests compare against the frozen Rust oracle for full
results, including diagnostic code, order and message text. The rehearsal
oracle moves behind test-only compilation if it is no longer needed publicly.

### 3.3 Native pure functions

A native module registers pure functions alongside operators through a
descriptor. A descriptor declares:

* a qualified name and version, for example `semver::parse` version `1.0.0`;
* a typed signature over the same scalar/record/collection value types;
* an interface digest or exact signature identity recorded in graph artifacts;
* a cost declaration and argument/result size/collection bounds, with a hard
  maximum charged before and checked after the call;
* an error mapping contract (`Result` values or host function errors) and a
  reaction profile: host-only by default, opt-in reactive-safe only when the
  wrapper is known to complete within a bounded cost and do no I/O.

The native function must be deterministic and side-effect free. Rust cannot
prove this, so registration is a trusted package boundary just like operator
registration. The wrapper isolates I/O, clocks and mutable state; only values
cross the boundary. Functions should be small wrappers over crates.io
functions with bounded inputs, not arbitrary code that happens to be pure.

Registration validates signature compatibility and rejects duplicate
identities. The compiler resolves a call in an expression or handler against
the registered native functions, converts/types the arguments exactly as for
Fugue functions, and stores the native requirement in the graph. Evaluation
checks the requirement is available at the same version and digest before
running, faults with a native diagnostic on error or panic, and never returns
partial output.

Panic containment uses `catch_unwind` where the build supports unwinding. A
build panic strategy that aborts cannot be contained and must be documented as
unsupported for native pure calls. Native calls are charged the declared
worst-case cost before invocation; input and output bounds are checked before
and after. Host-only native functions are rejected in handler expressions and
lifted operators unless marked reactive-safe.

Illustrative registration:

```rust
registry.register_pure(
    NativeDescriptor::new("semver::parse", "1.0.0", semver::Version::parse)
        .cost(256)
        .max_bytes(4096)
        .host_only(),
)?;
```

The first external proof uses a pure function from an existing crates.io crate,
initially `semver` version parsing into a small record or `Result` diagnostic.
The function is deterministic and needs no I/O or global state.

### 3.4 Graph artifacts, replay and distribution

`Graph` records native requirements as `(name, version, interface digest,
reactive profile)` in addition to its checked source functions. The deployment
revision includes those requirements. `Executor::new` and trace replay fail
closed before executing if a required native function is absent or its
interface differs. Distributed planning rejects a node graph whose native
requirements are incompatible; no remote implementation is guessed.

Fugue source functions continue to carry checked bodies and source digests.
Native requirements carry the registered interface identity and version;
source-level changes inside a native Rust crate are captured by its registered
interface/version rather than by source text, until milestone 16 adds Cargo
package identity.

## 4. Work breakdown and exit criteria

Work in order. Each step leaves existing examples and package APIs usable.

| Step | Work | Evidence required before moving on |
|---|---|---|
| 14.1 | Specify the conversion/export/native-function contracts and diagnostic codes in LANGUAGE_SPEC.md, SEMANTICS.md and CORE.md. Freeze venue/rehearsal parity fixtures and record current adapter sizes. | Existing venue/rehearsal parity tests pass unchanged; error path, signature mismatch, panic and budget behavior are agreed. |
| 14.2 | Add the value conversion trait, scalar/collection implementations and `FugueValue` derive over records. Include strict validation and field-path errors. | Round-trips cover nested records, lists, options, maps and results; malformed host values and extra/missing fields fail with paths; derive round-trips in formatter/compiler tests where relevant. |
| 14.3 | Add checked typed export handles to package loading and call APIs. Return typed Rust values and preserve existing pure error spans. | Missing export, wrong parameter/return type and malformed results fail at load or call with names; a typed export calls a changed package body without rebuilding Rust. |
| 14.4 | Migrate venue and rehearsal adapters to typed handles; delete handwritten encoders/decoders and make the rehearsal oracle test-only. | Full parity tests pass; public Rust APIs keep their behavior; adapter line counts and cold/warm timings are recorded. |
| 14.5 | Add native pure descriptors, registration validation, interface digests and graph native requirements. Extend IR call targets and evaluator requirements. | Registration rejects duplicate/bad signatures; graph round-trip and deployment revision include requirements; absent/mismatched requirements fail before run/replay. |
| 14.6 | Implement compiler resolution and type-checking for native pure calls in package functions, handler expressions and lifted operators, including source spans and reactive-profile checks. | Positional/named argument rules match Fugue calls; wrong arity/types and host-only calls in reactive code fail with spans; native calls in package bodies resolve across package imports. |
| 14.7 | Implement bounded native evaluation: declared cost charging, input/output bounds, error mapping, panic containment and tag-fault semantics. Add the crates.io `semver` example. | Errors and panics name the native function and call span with no partial state/output; budget and size boundary tests pass; host-only/reactive policy is enforced. |
| 14.8 | Add the small host example and verification suite; record release timings and byte/cost ceilings. Update roadmap, CORE, CLI and package documentation. | Example builds and runs through `fugue check/run`; workspace tests, clippy and formatting pass; native overhead and adapter removals are documented. |

## 5. Execution contract

* Conversion is total or returns a diagnostic; no silent type coercion,
  truncation, missing-field substitution or unknown-field dropping.
* A host resolves package exports once per package snapshot. Changed package
  source invalidates checked bodies and typed signatures through
  `FunctionEnv::sync`/package revision; a stale handle is rejected.
* Native registration is trusted and static. The wrapper must not perform I/O,
  read wall/logical clocks, mutate external state, capture host handles or use
  nondeterministic data. The host that registers it owns that contract.
* Native cost is declared and charged before invocation; input collection and
  byte ceilings are enforced before the call and output ceilings after. A
  declared cost cannot be raised by package code. A native call that panics or
  returns a wrong shape is a fault that discards its handler/operator tag, just
  like a Fugue pure error.
* Native calls stay off audio callbacks and are refused in reactive handlers or
  lifted operators unless registered reactive-safe. Reactive-safe wrappers must
  still be bounded by the reactive limit profile.
* Replay and distributed preparation fail closed on missing or mismatched
  native requirements. No package or native fallback runs implicitly.

## 6. Acceptance matrix

| Input | Expected outcome |
|---|---|
| Nested Rust record and collections | Round-trip preserves all scalar values and ordering; errors include the exact nested field/index path. |
| Wrong export name or signature | Package/export resolution fails before any call; the error names expected versus actual signature. |
| Venue/rehearsal parity cases | Results, diagnostic order, messages and failures match the frozen references; no handwritten encoder/decoder runs. |
| Native function absent, wrong version or changed interface digest | Preparation, replay or deployment rejects the graph before evaluation and identifies the requirement. |
| Native function returns an error or panics | The handler/operator tag discards all state, writes, effects and schedules; diagnostic includes native name and Fugue call span; executor stays usable. |
| Native function exceeds declared cost or bounds | Fails at the boundary before or after invocation without partial output; calls at and beyond each limit are tested. |
| Native call in a handler/lifted operator | Rejected unless registered reactive-safe; host-only native call works from a policy export. |
| Distributed/replay graph with different native requirement | Rejected deterministically; compatible graph replays with identical commits/effects/diagnostics. |
| `semver` crates.io example | A Fugue package calls the registered parser, accepts a valid version and returns a typed diagnostic for invalid input. |

## 7. Verification and costs

Add compiler tests for native signatures, reactive-profile checks and spans;
runtime tests for native requirement checks, faults, bounds and replay; adapter
tests proving typed handles match the frozen venue and rehearsal oracles; and
CLI/host example tests for the external crate wrapper. Keep existing pure
function, handler, lift and distributed suites green.

Measure cold package/function resolution separately from warm typed calls.
Compare typed venue/rehearsal calls against the pre-migration Rust adapter
timings and record the adapter lines removed. Measure native call overhead and
the cost of `catch_unwind`/value conversion on the `semver` fixture. Record
tested limits and fixture sizes; wall-clock thresholds stay out of CI, while
cost and size boundary assertions are deterministic.

## 8. Follow-on and non-goals

Milestone 15 adds integer literals, enums and `match`, string helpers and
`fugue test`, which will let typed records/enums and native signatures become
more expressive. Milestone 16 uses the native descriptor and conversion
boundary to let external Cargo projects contribute native modules without
editing `fugue-cli`.

Keep out of this milestone: general FFI, async/native I/O, dynamic plugins or
WASM, automatic Rust API import, mutable references, custom allocators and
arbitrary trait objects. Native functions are small trusted pure wrappers, not
a new runtime extension mechanism.

### First steps

1. Add the typed-value/export specification and frozen adapter fixtures.
2. Prototype `#[derive(FugueValue)]` on `venue::Venue`/`Production` and replace
   one venue call path before touching rehearsal.
3. Add native pure signature resolution and a host-only `semver` wrapper, then
   decide from measurements whether any example needs reactive-safe status.

## 9. Implementation record

| Step | Delivered |
|---|---|
| 14.1 | Boundary specification in LANGUAGE_SPEC.md §14.3 and SEMANTICS.md §16; baseline adapter sizes and frozen venue/rehearsal parity fixtures |
| 14.2 | `FugueValue` trait, scalar/collection/result conversions, strict path errors and `#[derive(FugueValue)]` in `fugue-derive` |
| 14.3 | Typed `ExportHandle` resolution and calls with load-time signature checks, result conversion and stale-handle rejection |
| 14.4 | Venue and rehearsal policies migrated to typed handles; handwritten `Encode`/`record!` encoders and deep decoders removed; rehearsal oracle gated behind test/oracle feature |
| 14.5 | Native pure descriptors, registry registration, interface digests, graph native requirements and executor requirement checks |
| 14.6 | Native call resolution/type-checking, graph requirement collection, source spans and host-only reactive rejection |
| 14.7 | Cost charging, input/result bounds, error/panic faults, and the crates.io `semver` native example through `fugue run` |
| 14.8 | Native timing harness, release measurements, verification and documentation |

### Boundary notes

Strict conversions reject missing/extra record fields, wrong variants and
out-of-range `u16` host values; record names compare by package-qualified or
short name. The venue Rust `u16` universe/address fields convert through an
explicit range-checked `FugueValue` implementation because the package schema is
`F64`. Native registration currently keeps one active version per function name;
duplicate names are rejected. Native calls default to host-only; the `semver`
example is explicitly registered reactive-safe because it is bounded and pure.

`Graph.native_requirements` are included in deployment revision hashing.
`Executor::new` and replay compare them by name, version, signature, digest,
cost, bounds and reaction profile before execution. Native errors map to
`E_NATIVE`, panics to `E_NATIVE_PANIC`, type mismatches to `E_NATIVE_TYPE` and
cost/size overflow to `E_NATIVE_BUDGET` or `E_PURE_BUDGET`; all discard the
handler/operator tag without partial output.

### Verification and measured costs

`cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo fmt --all --check` pass. New coverage includes derived conversion
paths, typed export signature/stale/value failures, native registry duplicate
and graph requirement checks, compiler native arity/reactive-policy tests,
native error/panic/type/budget boundaries, and the `native-semver.fugue` CLI
example.

Code size after migration:

* `crates/fugue-venue/src/policy.rs`: 374 → 399 lines; all handwritten `Encode`
  impls, `record!` macros and nested decode helpers were removed, replaced by
  typed record structs and export handles (more declarations, less manual value
  manipulation).
* `crates/fugue-rehearsal/src/lib.rs`: 1,237 → 1,109 lines, including removal of
  `preset_value`, record decoders and manual signature checks.

Release timings on one Linux host:

* Native pure call dispatch (simple String echo, including `catch_unwind`,
  bounds, budget charge and value checks): 10,000 calls in 2.43 ms, **0.24 µs
  per call**.
* Rehearsal cold package load 347 µs; 1,000-signal restore 1.70 ms and live
  reconciliation 4.27 ms.
* Venue cold load 1.63 ms; 1,000-role validation 12.8 ms, resolution 67.9 ms,
  comparison 27.9 ms. These remain bounded-evaluator costs with typed boundary
  conversion included on the host side; wall-clock numbers vary by machine.

Deferred from the plan: generic Rust structs in the derive, enum mapping (waits
for milestone 15), multiple active native versions per name, dynamic/WASM native
loading, and Cargo-provided native module manifests (milestone 16).
