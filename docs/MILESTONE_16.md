# Milestone 16 — Packages backed by Cargo

**Status — implemented.** This is the fourth milestone of the
[roadmap](ROADMAP.md). It lets a project add a Rust crate of operators, actions,
asset kinds or native pure functions to a Fugue project without editing
`fugue-cli`. Cargo owns resolving, compiling and locking Rust dependencies;
Fugue validates and records the native modules linked into a host.

**Not in this milestone:** dynamic plugins, WASM/native ABI isolation, loading
untrusted native code, replacing Cargo with a Fugue package manager, automatic
FFI/Rust API import, hot reload/live native module replacement, Cargo artifact
publication to a Fugue registry, or milestone 17 domain validators. Static
linking first remains the security and deployment model.

## 1. Goals

The milestone must demonstrate:

* a reusable host library and a small host binary that accepts the standard
  `fugue` command arguments while registering project-native modules;
* one native-module registration entry point covering operators, actions,
  asset kinds and native pure functions, with module identity, version and
  interface digest;
* `fugue.toml` declaring required native modules and versions, and a host
  validating those requirements against linked modules before compilation or
  execution;
* a generated or external Cargo host project that depends on `fugue-host` and a
  native crate, builds with ordinary Cargo and runs `check`, `run`, `test` and
  `lsp` without modifying this repository;
* `fugue.lock` recording native module requirements (name, version, interface
  digest and Cargo crate identity) with exact verification under `--locked`;
* graph, replay and distributed preparation failing closed when a node lacks a
  required module or links an incompatible version/interface;
* existing built-in `fugue` commands (demo/spatial/sim/lighting/semver modules)
  preserving their behavior and tests.

## 2. Starting point

| Today | Consequence for this milestone |
|---|---|
| `fugue-cli` builds one fixed `builtin_registry` in `src/main.rs` and has no custom-registry path; `--registry` only accepts `demo` | A new Rust crate cannot be added without editing this repository |
| Operator, action, asset-kind and pure-function registration are separate calls across crates | There is no single module descriptor or provenance to validate against |
| `fugue-cli` has a tiny library (`packages`, `semver_native`) while command execution lives in the binary | A host project cannot reuse the CLI command surface without copying or patching it |
| `fugue.toml` has `[package]`, `[exports]` and source `[dependencies]`; no native requirements | Package resolution cannot express or check required Rust modules |
| `fugue.lock` records source packages only, with a version-1 schema | Native module versions and interface digests are not pinned or verified |
| `Graph.native_requirements` records native pure functions only | Operator/asset/action module compatibility is not carried through deployment planning |
| `fugue-cli --features cpal-backend` and optional viz/media crates affect the single binary | Host extraction needs feature boundaries so projects do not pull optional backends unexpectedly |

## 3. Design

### 3.1 Native module boundary

Add a host-side module descriptor and registration entry point, shared by
`fugue-sdk`, `fugue-host` and `fugue-cli`:

```rust
pub trait NativeModule: Send + Sync {
    fn descriptor(&self) -> NativeModuleDescriptor;
    fn register(self, registry: &mut Registry) -> Result<(), ModuleError>;
}
```

A descriptor has a stable module name, semantic version, optional Cargo crate
identity (informational provenance), provided operator kinds/versions,
actions, asset kinds, native pure function names/versions/signatures, and a
computed interface digest over all provided contracts. A module may provide
several namespaces (for example lighting operators and asset kinds), but every
provided name must be unique across the linked module set. Registration is
trusted static code; it is not a sandbox.

Existing built-ins become modules: demo fixture operators, spatial math, sim
operators, lighting operators/actions/asset kinds, and the `semver` native pure
example. The built-in `fugue` binary composes the same set as before. The public
`Registry` APIs remain usable directly; module registration records provenance
on descriptors for validation and reporting.

### 3.2 Reusable host library and thin CLI

Extract the command/package/registry wiring from `fugue-cli/src/main.rs` into a
library API (either a new `fugue-host` crate or a clean library surface in
`fugue-cli`, with the plan preferring a dedicated crate):

```rust
pub struct Host { modules: Vec<Box<dyn NativeModule>>, features: HostFeatures }
impl Host {
    pub fn new() -> Self;
    pub fn with_module(self, module: impl NativeModule + 'static) -> Self;
    pub fn run(self, args: impl IntoIterator<Item = String>) -> ExitCode;
}
```

`fugue-host` owns argument parsing, package discovery, compilation, execution,
simulation, UI/preview, LSP and test commands, while optional display/audio
backends are Cargo features. The `fugue` binary becomes a small wrapper that
registers the built-in modules and calls `Host::run`. This preserves every
existing CLI exit code, JSON summary and test while allowing a project binary:

```rust
fn main() -> std::process::ExitCode {
    fugue_host::Host::new()
        .with_module(fugue_semver_native::module())
        .run(std::env::args().skip(1))
}
```

The host binary is the linked artifact; `fugue-host` does not spawn Cargo at
runtime in this milestone.

### 3.3 Package native requirements

Source package manifests may declare required native modules:

```toml
[package]
name = "lighting"
version = "0.1.0"

[exports]
modules = ["profile", "patch", "fixture"]

[native]
lighting = { crate = "fugue-lighting", version = "^0.1" }
```

`[native]` requirements are checked against the host's registered module
descriptors during package resolution, before compilation or execution. Missing
modules, version mismatches and interface-digest mismatches fail closed with
stable diagnostics naming the package, requirement and available modules.
Packages without `[native]` remain valid and unchanged. Native pure functions
required by checked functions must belong to a registered module; a graph
requirement that names an unregistered function remains rejected as in
milestone 14.

### 3.4 Cargo host project and scaffolding

Add a host project generator, for example `fugue-host` command `host new DIR`
(or `fugue host new DIR` on the existing binary), producing:

* a Cargo project depending on `fugue-host` and the project's native crates
  (path dependencies or crates.io versions);
* a `src/main.rs` registering those modules through `Host::with_module`;
* a `fugue.toml`/source-package layout declaring `[native]` requirements;

The generated project is built with ordinary `cargo build` and produces a
project binary accepting the standard `fugue` arguments. The repository example
is outside the workspace (or has its own empty `[workspace]`) so it proves
ordinary Cargo resolution. Cargo builds and locks Rust crates; `fugue.lock`
only validates the native contracts the source packages require.

### 3.5 Lockfile native pinning

Extend `fugue.lock` with native module entries, for example:

```toml
version = 2

[[package]]
name = "lighting"
version = "0.1.0"
source = "lib/fugue/lighting"

[[native]]
name = "lighting"
version = "0.1.0"
interface_digest = "0x…"
crate = "fugue-lighting"
```

`fugue lock` resolves host-linked native modules and records exact versions,
digests and crate provenance; `--locked` requires an exact match and fails on
drift. Version-1 lockfiles continue to load when no native requirements exist
and are promoted on the next write. The lock does not attempt to resolve Cargo
crate versions; Cargo's lockfile remains authoritative for Rust dependencies.

### 3.6 Graph and distributed compatibility

Add module/interface requirements to graph artifacts or deployment plans so
every node can validate the linked native module set before execution. Replay
and `Executor::new` already verify pure native requirements; extend planning so
remote node slices require provider modules for operator kinds, actions, asset
kinds and native pure functions. A node with a missing module or a different
version/interface digest is rejected before any tag runs. The existing
`E_HANDLER_CROSS_NODE` and unsupported-placement rules remain unchanged.

### 3.7 Example native package

Move the existing `semver` wrapper out of `fugue-cli` into a small native module
crate (`fugue-semver-native`) that registers `semver::parse` through the module
descriptor. Add an external Cargo host project depending on `fugue-host` and
that crate, with a source package declaring `[native] semver = ...`, and verify
the host binary runs `check`, `run`, `test` and `lsp` against the example.
Keep the built-in `fugue` binary registering the same module for its existing
`examples/native-semver.fugue` test, or migrate that example to the host
project with a documented command.

## 4. Work breakdown and exit criteria

Work in order. Each step leaves existing built-in CLI behavior and tests usable.

| Step | Work | Evidence required before moving on |
|---|---|---|
| 16.1 | Specify the module descriptor/registration contract, `[native]` manifest syntax, lock schema, diagnostics and feature boundaries in CLI.md/CORE.md/LANGUAGE_SPEC.md. Record current built-in registry composition and CLI behavior. | Existing CLI/package tests pass unchanged; duplicate/missing/mismatch error codes are agreed. |
| 16.2 | Add `NativeModule`/`NativeModuleDescriptor` and interface hashing to the SDK/registry, including provenance and duplicate-provider checks. Migrate demo, spatial, sim, lighting and semver registration onto module descriptors. | Built-in registry composition is identical; duplicate module/provider diagnostics and digest stability tests pass. |
| 16.3 | Extract reusable host command wiring into `fugue-host`; make the `fugue` binary a built-in module wrapper. Keep optional media/viz features behind Cargo features. | All existing CLI integration tests pass through the extracted host; `fugue --help`, exit codes and JSON unchanged. |
| 16.4 | Parse `[native]` requirements in package manifests, validate them against host modules before compile/run/test/LSP, and add fail-closed diagnostics. Preserve manifests without `[native]`. | A package with a missing/wrong-version/wrong-digest module fails before execution with names; a matching linked module succeeds. |
| 16.5 | Implement host project generation and the public project-binary pattern (`Host::with_module`). Document `cargo build` output and standard arguments. | Generated project builds with ordinary Cargo and runs a trivial command without editing this repo. |
| 16.6 | Extend `fugue.lock` with native entries, `fugue lock` writing and `--locked` verification; retain version-1 compatibility. | Exact lock passes; changed version/digest fails; old lock without native entries loads and promotes correctly. |
| 16.7 | Carry module requirements into graph/deployment plans and validate node native modules; extend replay/local executor and distributed plan rejection tests. | Missing/mismatched module on a node is rejected before execution; compatible node runs and replays identically. |
| 16.8 | Move semver to `fugue-semver-native`; add the external Cargo example project with source package `[native]` and run host `check/run/test/lsp`. | Example builds with plain Cargo; docs show commands; repository CLI remains green and immutable for the example. |
| 16.9 | Add an external-project verification job/script, measure startup/build and module-lookup costs, update docs, package guides and milestone record. | Workspace tests, clippy, formatting and example verification pass; missing-feature and compatibility limits documented. |

## 5. Execution contract

* Cargo is the only resolver/builder/locker for Rust crates. `fugue-host` links
  static modules supplied by the project binary; it neither downloads nor
  compiles crates itself.
* Module names and provided interfaces are globally unique in a host; duplicate
  operators/actions/asset kinds/native pure functions fail registration with
  both providers named. Interface digests are deterministic and stable over
  port schemas, execution classes, actions, asset kinds and native signatures.
* Package `[native]` validation runs before graph elaboration, native
  evaluation or device access. Missing modules, version mismatches and digest
  mismatches never silently fall back to built-in or Rust implementations.
* `fugue.lock` pins native contracts, not Cargo dependency versions. `--locked`
  fails on any native entry drift; Cargo's own lock remains authoritative for
  crate source/tree resolution.
* Native modules are trusted code with the same determinism/budget contracts as
  milestone 14 native pure functions. Host-only vs reactive-safe pure functions
  remain caller-declared metadata.
* Distributed nodes validate provider modules and interface digests before
  running; an incompatible node is rejected at preparation, not at first use.
* Existing source manifests without `[native]` and existing version-1 lockfiles
  remain readable; no new required field is introduced for projects that use
  only source packages and built-in modules.

## 6. Acceptance matrix

| Input | Expected outcome |
|---|---|
| Existing `fugue` commands with built-in modules | Same outputs, exit codes, registries and tests as before extraction. |
| Package requiring missing native module | Fails before compile/run with `E_NATIVE_MODULE_MISSING`, package and requirement names. |
| Linked module version/interface mismatch | Fails with version/digest diagnostic; no operator or function runs. |
| Two modules provide same operator/native/asset/action | Registration fails naming both modules and the duplicate interface. |
| Project host binary with module dependency | Plain `cargo build` produces binary; `check`, `run`, `test`, `lsp` work without editing this repo. |
| `fugue lock` and `--locked` | Native entries contain exact version/digest/crate; drift fails; version-1 lock compatibility passes. |
| Distributed node with missing/mismatched module | Preparation fails closed; compatible node graph replays identically. |
| External semver host example | Source package declares `[native] semver`; valid version parses and invalid version returns typed diagnostic through host binary. |
| Workspace regression | Existing control/runtime/compiler/venue/rehearsal/native/CLI/UI/distributed/audio tests remain green. |

## 7. Verification and costs

Add SDK tests for descriptor/digest stability and duplicate providers; host
tests for command extraction parity, `[native]` failures and lock compatibility;
Cargo example tests (run via a script or isolated workspace) that build and
invoke the host binary; and distributed/replay tests for module mismatch.
Ensure optional `cpal-backend`/viz features don't accidentally become mandatory
for a minimal host; test the minimal feature set and the full `fugue` build.

Measure host startup/module registration time, package-resolution overhead per
`[native]` requirement, and binary-size impact of the extracted library versus
the monolithic CLI. Record external example build behavior and toolchain
versions. Wall-clock limits stay out of CI; digest/lock and missing-module
failures are deterministic assertions.

## 8. Follow-on and non-goals

Milestone 17 moves UI/scene/lighting validators into packages using this host
module boundary and typed values. Later work can add Cargo-assisted `fugue host
new`/build workflows, native module artifact attestation, dynamic/WASM
isolation and deployment-bundled binaries.

Keep out of scope: a new Rust package manager, automatic wrapping of arbitrary
Rust functions/structs, live swapping of native modules, ABI-stable plugin
traits, network fetching during `fugue run`, and exposing host-secret state to
Fugue packages.

### First steps

1. Specify module descriptor/interface hashing and `[native]`/lock formats;
   freeze current `fugue-cli` outputs as parity fixtures.
2. Extract `fugue-host` and migrate built-in registrations before adding
   package manifest requirements.
3. Build the minimal external Cargo host around the moved `semver` module, then
   add lockfile and distributed validation.

## 9. Implementation record

| Step | Delivered |
|---|---|
| 16.1 | Native host/module/manifest/lock specification in CLI.md and CORE.md |
| 16.2 | `NativeModule`/`NativeModuleDescriptor`, interface digests, registry provenance and semver module registration |
| 16.3–16.6 | Extracted reusable `fugue-host` command runner/library and thin `fugue` binary; project `Host::with_module` API; `[native]` manifest parsing/validation before compilation; native `fugue.lock` entries (`lock_version = 2` when present, version-1 compatibility retained) and `--locked` checks |
| 16.5 | `fugue host new DIR [--host-path PATH] [--module CRATE=MODULE]` project scaffolding |
| 16.7 | Graph `native_modules` requirements, deployment revision hashing and executor fail-closed module-set checks |
| 16.8 | External `examples/fugue-semver-native` module and `examples/native-host` Cargo project with native package manifest |
| 16.9 | Workspace verification and milestone record |

### Notes and limits

The built-in `fugue` binary remains a wrapper over `fugue-host`, preserving its command surface and tests. Native module requirements are validated against linked modules before package compilation; lock entries record exact version/interface digest/crate provenance and version-1 locks remain readable. Graph artifacts record the linked native module set and execution rejects a mismatched registry. External example projects build with their own Cargo workspaces using path dependencies to this repository; the generator defaults to a relative `crates/fugue-host` path and supports explicit paths/modules. Hot loading, dynamic plugins, WASM isolation and Cargo invocation from `fugue run` remain deferred. The existing built-in semver wrapper remains registered for the built-in CLI example while the external example uses its own `semver_ext` module.
