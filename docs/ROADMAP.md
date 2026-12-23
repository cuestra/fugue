# Roadmap: Fugue and Rust

**Status — proposed.** Milestones [11](MILESTONE_11.md) and
[12](MILESTONE_12.md) moved rehearsal and venue policy from Rust into Fugue.
This roadmap continues that work and makes Rust interop a supported part of
the language, so packages can build on the Cargo ecosystem.

Each milestone gets its own plan document when it starts.

## 1. Direction

**Show logic is written in Fugue. Capabilities come from Rust.**

| Fugue | Rust |
|---|---|
| Cue, timeline and sequence behaviour | Executor, clocks, distribution and transports |
| Domain rules: venue, rehearsal, scores, panels, patches | Compiler, evaluator, core graph validation and planning |
| House rules that users can replace without rebuilding | Drivers, codecs, file formats, audio and rendering |
| Composition of native operators | Anything a good crate already does |

Put code in Fugue when a show or venue author might want to read or change it.
Keep it in Rust when it needs I/O, authority, real-time guarantees, heavy
computation or an existing crate.

**The compiler stays in Rust.** Self-compilation is not a goal, and neither is
replacing the core graph validator or planner. Rust must enforce those
invariants regardless, so a Fugue copy would only duplicate them.

## 2. Starting point

Native operators already work well: a Rust crate registers typed operators,
actions and asset kinds through `fugue-lang-core`, and source programs use them.
The rest of the boundary has gaps, confirmed against the current code:

| Gap | Consequence | Milestone |
|---|---|---|
| Handlers accept only constants or the event payload | A module cannot count or track the current cue | 13 |
| Pure calls on signals are rejected | Rules on live values need a native operator | 13 |
| Each Fugue policy has its own handwritten Rust conversions | Every migration adds adapter code; field mistakes appear at run time | 14 |
| Pure functions cannot call Rust | A crate's function is usable only as a graph operator | 14 |
| Unqualified numbers are always `F64`; `list.length(x) + 1` is a type error | Counting and indexing are impractical | 15 |
| No enums or `match`; `string.trim` is the only string built-in | Variants need tag strings; text rules are awkward | 15 |
| No Fugue test runner | Package authors must test through Rust | 15 |
| The CLI builds a fixed operator registry | Using another crate means editing `fugue-cli` | 16 |
| Fugue packages cannot declare native code | Source and Rust halves can be mismatched | 16 |
| Domain validators are hard-coded in the CLI | A package cannot add its own checks | 17 |

## 3. Rules

1. **Language work needs a consumer.** Ship each feature with a package that
   uses it. Prefer calling a crate to growing the language.
2. **Freeze, compare, switch, delete.** Migrated rules must match Rust results,
   diagnostic codes, order and messages. Keep the old version as a test-only
   oracle for at most one further milestone.
3. **Fail closed.** Missing packages, signature mismatches, native failures and
   exhausted budgets are errors. Never fall back silently.
4. **Rust keeps authority.** A Fugue result cannot grant permission, open a
   device or bypass a lease.
5. **Static linking first.** Cargo builds and links native code. Dynamic
   plugins and WASM isolation remain later options for untrusted code.

Progress is measured by handwritten Rust policy and adapter code removed, not
by lines of Fugue added.

## 4. Milestones

### 13 — Stateful behaviour in Fugue

**Plan:** [MILESTONE_13.md](MILESTONE_13.md). **Status — implemented.**

**Goal:** an operator can run a cue list whose logic is entirely in a package.

* Specify the order of state reads, updates and simultaneous GO/cancel events.
* Allow handlers to call pure functions over committed state and the payload.
* Allow structured state, and selection from a finite set of authorized actions.
* Lift scalar pure functions over signals.
* Rewrite `cue::Player` with current cue, next, back, jump and cancel. Share
  its scheduling with `std/time` and `timeline`, which now repeat the same code.

**Done when:** the player runs from the `--serve-ui` panel, replay produces the
same tags and effects, and same-tag GO/cancel has specified, tested results.
A failed or over-budget call commits no state and queues no actions.

**Main risk:** this puts the evaluator inside reactive transactions, which
milestones 11 and 12 avoided. Give it a small limit profile and measure the
worst case. Pure Fugue calls stay out of audio callbacks.

### 14 — A typed boundary between Rust and Fugue

**Plan:** [MILESTONE_14.md](MILESTONE_14.md). **Status — implemented.**

**Goal:** calls in either direction are typed, checked early and need no
handwritten conversion.

Rust calling Fugue:

* Derive conversions between Rust types and Fugue records.
* Provide typed handles for package exports. Check names and signatures when
  the package loads, not on each call.
* Report the field path when a value does not match.

Fugue calling Rust:

* Register native pure functions with a name, version and typed signature.
* Type-check calls to them like any other function, with source spans.
* Convert `Result` errors to Fugue diagnostics, and contain panics where the
  build supports unwinding.

The API could look like this; names are illustrative:

```rust
#[derive(FugueValue)]
struct Role { id: String, kind: String, requirements: Vec<String> }

let check = package.function::<(Venue, Production), Vec<Diagnostic>>("validate_inventory")?;
registry.register_pure("script::stable_id", "1.0", stable_id)?;
```

Native functions have a contract that Rust cannot prove: they must be
deterministic, perform no I/O and have bounded cost. The evaluator cannot
interrupt them, so charge a declared cost, limit argument and result sizes, and
exclude them from reactive handlers unless explicitly marked suitable.

**Consumers:** replace the venue and rehearsal adapters. Expose one function
from an existing crates.io crate to prove the second direction.

**Done when:** both handwritten adapters are gone with parity tests unchanged,
a mismatched signature fails at load, and a native error points to the calling
Fugue source.

### 15 — A practical language for libraries

**Plan:** [MILESTONE_15.md](MILESTONE_15.md). **Status — implemented.**

**Goal:** rules read naturally and can be tested without writing Rust.

* Integer literals and explicit numeric conversion.
* Enums with payloads and exhaustive `match`, mapped to Rust enums by the
  milestone 14 derive.
* A small string set: length, join, prefix/suffix, ordering and number
  formatting. Parsing and Unicode-heavy work should call Rust.
* `fugue test` for pure functions, with source spans on failure.
* Split `pure.rs` into types, checker, evaluator and built-ins first; it is over
  3,600 lines including tests.

**Consumer:** script score validation and revision reconciliation, using enums
for matched, orphaned and ambiguous results. The script parser and ID hash stay
in Rust (Downstage replaces the original Fountain parser in milestone 20).

**Done when:** script results match on all fixtures and the package has its own
Fugue tests.

### 16 — Packages backed by Cargo

**Plan:** [MILESTONE_16.md](MILESTONE_16.md). **Status — implemented.**

**Goal:** a user can add a Rust crate to a Fugue project without changing this
repository.

* Turn `fugue-cli` into a reusable host: a small project binary supplies its
  native modules and gets the standard commands.
* Define one registration entry point for operators, actions, asset kinds and
  pure functions. Move the built-in modules onto it.
* Let `fugue.toml` declare the native modules and versions a package requires.
* Generate a starter project containing both halves of a package.
* Record native module versions and interface digests in `fugue.lock`.

Cargo resolves, builds and locks Rust dependencies. Fugue checks only that the
linked modules satisfy what its packages declare. It should not become a second
Rust package manager. A later `fugue` command may generate the host crate and
invoke Cargo automatically.

A manifest might contain:

```toml
[native]
dmx-tools = { crate = "fugue-dmx-tools", version = "0.2" }
```

**Consumer:** an example outside the workspace that wraps a third-party crate
and contributes an operator, a pure function and Fugue source.

**Done when:** that example builds with ordinary Cargo and works with `check`,
`run`, `test` and the language server. A missing or incompatible module gives a
clear error before execution. Distributed nodes reject incompatible versions.

### 17 — Domain rules in packages

**Status — implemented.** Scene, UI panel and lighting patch/asset validation
policies now live in source packages, run through manifest-declared validators
with typed descriptors and a read-only graph summary. Rust keeps GDTF file
access, parsing and channel encoding, and the legacy Rust validators remain only
as test-only migration oracles.

**Goal:** packages own their rules, and users can replace them.

* Pass structural descriptors and a read-only graph summary to pure functions.
* Let packages register validators, replacing the CLI's hard-coded domain calls.
* Move UI panel rules, scene rules and lighting patch policy into Fugue.
* Keep GDTF parsing, channel encoding and file access in Rust, exposed through
  the milestone 14 boundary where rules need their results.

**Done when:** those rules give identical reports from packages, a user package
can add a house rule without rebuilding the host, and core Rust validation
still runs whatever a package reports.

### 18 — Deploy a show to one node

**Contract:** [DISTRIBUTED.md](DISTRIBUTED.md) §§11–16. **Guide:**
[DEPLOYMENT.md](DEPLOYMENT.md). **Status — implemented.**

**Goal:** send a checked show to a node, which keeps running it on its own.

* Make every graph that can run also plan, and cover all of it in the revision.
* Pack a show with its packages and assets into a verified bundle.
* Run it on a long-lived node that survives crashes and lost connections.
* Switch shows from one command, and restore the old one if the new one fails.

**Done when:** a show using `state`, packages and assets deploys to a separate
node process and keeps running after the sender disconnects, and a failed
deployment leaves or restores the previous show.

Shows across several nodes, clock synchronisation, device leases and live edits
are not included.

### 19 — Source-linked diagnostics and recovery

**Contract:** [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) §20 and
[CLI.md](CLI.md) §4. **Status — implemented.**

**Goal:** diagnostics point at the source that caused them, and a broken edit
reports all syntax problems without losing the rest of the file.

* Extend source spans with end positions and populate source metadata through
  compiler lowering, package files, edges, handlers, structures, declarations
  and assets.
* Resolve compiler, core-validation, planner and runtime diagnostics to source
  locations in text, JSON and LSP without changing stable codes, messages or
  ordering.
* Add optional `check::Diagnostic.target` targeting and source locations for
  validator, manifest, lock and package failures.
* Recover at item, member, statement, action, test, match and constructor
  boundaries; report multiple syntax errors, skip semantic lowering on invalid
  syntax, and keep partial AST editor features working.

**Done when:** malformed edits show multiple ranged diagnostics with symbols
intact, and compiler, planner, runtime, validator and package failures identify
their originating file and line in CLI text, JSON and LSP. Existing stable
codes, messages, ordering and exit codes remain unchanged.

### 20 — Downstage script integration

**Contract:** [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) §17.1 and
[CLI.md](CLI.md) §10. **Status — in progress (20.1 contracted).**

**Goal:** replace the native Fountain adapter with `downstage-rs` so Downstage
1.0 is the supported script format, with a stable Fugue anchor projection and
import/CLI tooling.

* Publish and consume tagged `downstage-syntax`, `downstage-script`,
  `downstage-render` and `downstage-import` crates from crates.io; keep import
  dependencies isolated from runtime and deployment crates.
* Project canonical `.ds` into flat `script::Element` records with mapped kinds,
  parent links, play context, 1-based locations and deterministic stable IDs;
  extend `Element` and `Diagnostic` with defaulted source fields.
* Preserve Downstage `DS*` diagnostics and `IMPORT_*` findings in the
  milestone-19 diagnostic envelope; `.ds` spans supply locations while import
  locators remain provenance.
* Add `fugue script import|check|parse|fmt`, expose pure parsing/validation to
  Fugue packages through the `downstage` native module, and freeze fixtures for
  valid, multi-play, prose, diagnostic and import cases.
* Remove Fountain from active code/docs and record deferred `.ds` script assets
  / show-graph score binding, Downstage M2 HTML/EPUB export and out-of-scope PDF.

**Done when:** frozen Downstage fixtures parse, import and check with exact
locations, package tests can parse a fixture through the native API, existing
score validation/reconciliation passes, and full workspace checks are green.

## 5. Deliberately not scheduled

| Feature | Reconsider when |
|---|---|
| Recursion in pure functions | A shipped rule must walk data of unknown depth |
| User-defined generics or closures | Repeated code remains after milestone 17 |
| Bytecode or native code generation | Measured evaluation cost blocks a real use |
| Dynamic plugins or WASM | Users need untrusted or separately distributed native code |
| A Fugue parser, checker or compiler in Fugue | Not planned |

## 6. Order

```text
13 stateful behaviour

14 typed boundary --> 15 library language --> 17 domain rules
        |
        +-----------> 16 Cargo-backed packages --> 18 deployment

19 source-linked diagnostics and recovery

20 Downstage script integration (after 19)
```

Milestone 13 is first for its user value; 14 does not depend on it. Milestones
15 and 16 can proceed in either order. If adding third-party crates is more
urgent than interactive cues, start with 14 and 16.

Hardware testing can run alongside. Deployment builds on 16, because nodes must
agree on native module versions.

## 7. Risks

| Risk | Response |
|---|---|
| Native functions break determinism or replay | Explicit contract, version pinning and repeated-call tests |
| A native call blocks live updates | Exclude from reactive handlers by default; measure those allowed |
| Two package systems become confusing | Cargo owns Rust; `fugue.toml` declares requirements only |
| SDK changes break external crates | Version the module interface; test the external example in CI |
| Custom hosts fragment the CLI | One shared host library and command set |
| Fugue grows into a second general-purpose language | Prefer crates; require a consumer for every feature |

## 8. First steps

1. Add CI for tests, clippy and formatting.
2. Begin [MILESTONE_13](MILESTONE_13.md) with step 13.1: freeze fixtures and agree the state and event-ordering semantics.
3. Prototype the milestone 14 derive on the venue types, since it affects how
   structured state should convert in 13.
4. Move the public rehearsal `oracle` to test-only code, as venue already does.
