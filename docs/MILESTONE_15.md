# Milestone 15 — A practical language for libraries

**Status — implemented.** This is the third milestone of the
[roadmap](ROADMAP.md). It adds the small language features library rules
actually need — integers, enums with `match`, a minimal string set and a
source-level test runner — then proves them by moving script validation and
revision reconciliation into `lib/fugue/script`.

**Not in this milestone:** recursion, user-defined generics, closures,
record defaults/optional fields, full Unicode text segmentation, parsing or
formatting crates in Fugue, dynamic native plugins, Cargo-backed host packages
(milestone 16) and self compilation. Native text or parsing work remains in
Rust through the milestone 14 boundary.

## 1. Goals

The milestone must demonstrate:

* integer literals and explicit numeric conversions with checked arithmetic
  diagnostics;
* enums with payloads, construction, pattern matching and exhaustiveness
  checking, represented in pure values and in graph-carried checked functions;
* a small, deterministic string set: length, join, prefix/suffix checks,
  ordering and integer/floating-point formatting;
* Rust `#[derive(FugueValue)]` support for Fugue enums alongside named structs,
  preserving typed exports and native pure signatures;
* `fugue test` evaluating pure test declarations without creating a graph or
  running the executor, with names, spans and failures that point into source;
* `fugue-script` validation and revision reconciliation implemented in the
  `script` package, using enums for match results, while the Fountain parser
  and stable-ID hash stay Rust;
* full parity with the frozen Rust script fixtures and package-owned Fugue
  tests for the moved rules.

## 2. Starting point

| Today | Consequence for this milestone |
|---|---|
| All numeric literals are `F64`; `I64` values arise only from list/map lengths and elaboration indices | Counts, line numbers and integer comparisons require awkward `F64` workarounds |
| Arithmetic overflow/division diagnostics exist for `I64`, but there is no integer literal or explicit conversion | Library code cannot construct or convert integer values naturally |
| Pure types cover records but not enums or `match` | Script match results need tag strings and separate lists; exhaustive cases are not checked |
| `string.trim` is the only string built-in; ordering comparisons require matching numeric types | Rules cannot inspect prefixes/suffixes, join messages or format numbers deterministically |
| `fugue-pure/src/lib.rs` is 3,362 lines mixing checking, evaluation, built-ins and host APIs | Language additions would grow an already difficult module |
| `fugue-script` keeps `validate_score` and `reconcile` in Rust; `script.fugue` only declares records | Script rules are not replaceable by package authors and cannot use Fugue tests |
| There is no `fugue test` command or test declaration syntax | Package rules are tested only through Rust harnesses |

## 3. Design

### 3.1 Refactor before extending

Split `fugue-pure` into focused modules without changing its public API or
behavior: value/type definitions (already partly in `fugue-ir::pure`),
registry/environment, checker, evaluator, built-ins, native invocation and
typed values/exports. Keep re-exports in `fugue-pure` so existing compiler,
runtime, venue and rehearsal call sites need no changes. The refactor is a
separate commit with the existing pure tests as evidence.

### 3.2 Integer literals and conversions

Numeric syntax follows the decimal shape: a literal with a decimal point or
time unit stays `F64`/`Duration`; an integer-shaped literal without a unit is
`I64`. Existing source that relied on an integer-shaped token where `F64` is
required receives an explicit type diagnostic and is updated to add `.0` or an
explicit conversion. No implicit `I64`/`F64` coercion is introduced.

Explicit conversion built-ins are part of a small `number` namespace, for
example `number.from_f64(F64) -> I64` and `number.to_f64(I64) -> F64`.
`number.from_f64` rejects non-integral, non-finite or out-of-range values with
`E_PURE_ARITHMETIC`; `number.to_f64` is exact for values above `2^53` only in
the documented deterministic rounding sense (or returns an explicit precision
error if the value cannot be represented exactly; choose one rule and test it).
Integer literals, arithmetic, comparisons and `list.length` values all use the
same checked `I64` rules already exercised for overflow and division by zero.

### 3.3 Enums and exhaustive `match`

Top-level and package source may declare:

```fugue
enum MatchResult {
    Matched { new_id: String },
    Ambiguous,
    Orphaned,
}
```

Variants are unit or named-field variants initially; tuple variants and
generic enums are rejected with stable diagnostics. Values are constructed with
`MatchResult::Matched { new_id: "..." }`. `match` is an expression:

```fugue
match outcome {
    MatchResult::Matched { new_id } => new_id,
    MatchResult::Ambiguous => "",
    MatchResult::Orphaned => "",
}
```

Arm patterns bind named fields without mutation; only the selected arm
evaluates. The checker requires every variant to be covered, reports duplicate
or unreachable arms, rejects mismatched variant types and reports missing
variants with `E_PURE_MATCH` and source spans. A wildcard arm may be allowed
only when it covers the remaining variants and is tested as exhaustive.

Enums participate in package exports, handler expressions, lifted functions
and native signatures through new pure IR type/value variants. Their
constructor/variant order and package identity are stable; graph artifacts and
deployment revisions include enum definitions referenced by checked functions.

### 3.4 Minimal strings

Add a deliberately small, deterministic set of built-ins:

* `string.length(String) -> I64` — UTF-8 byte length, matching source spans;
  no slicing is added in this milestone;
* `string.is_empty(String) -> Bool`;
* `string.starts_with(String, String) -> Bool` and `string.ends_with(...)`;
* `string.join(List<String>, String) -> String`;
* `string.from_i64(I64) -> String` and `string.from_f64(F64) -> String` with a
  defined, locale-independent shortest/decimal rule and explicit NaN/infinity
  test cases;
* ordering comparisons `<`, `<=`, `>`, `>=` on `String` using UTF-8 byte order
  (equality already works); no Unicode normalization or grapheme operations.

Parsing, Unicode-aware segmentation, regex and formatting libraries stay in
Rust and are callable through milestone 14 native pure functions when needed.
All string built-ins charge evaluator cost by bytes visited and respect
collection/byte budgets.

### 3.5 Rust boundary support for new types

Extend `FugueValue`/derive to Rust enums with unit and named-field variants,
mapping variant names to Fugue enum values. Conversion validates unknown or
missing variants and reports paths such as `result.Matched.new_id`. Typed
export resolution and native signatures use the new pure enum type. Existing
record/native behavior and generated code remain unchanged; conversion tests
cover round-trips, unknown variant, missing field and nested enum paths.

### 3.6 `fugue test`

A source file or package may declare pure tests alongside functions:

```fugue
test "empty score is valid" {
    let script = Script { id: "s"; revision: "1"; elements: []; };
    let score = Score { id: "q"; anchors: []; };
    list.is_empty(validate_score(script, score))
}
```

A test has a string name, optional pure `let` bindings and a final pure `Bool`
expression using the same block grammar as pure functions. Tests are checked by
the same pure checker and evaluated by the bounded evaluator; they cannot
create graphs, access clocks/state/effects or call host-only native functions.
Test declarations are stripped from graph lowering exactly like function
declarations.

`fugue test FILE...` (also accepting directories/package discovery flags)
loads source packages, compiles and checks declarations, then runs all tests in
the requested source/package files. Options include `--filter NAME`, `--json`
and the existing package/lock/source options. A failed test prints its name,
file/span and either the false assertion expression or the pure error code and
message; a panic/fault is not converted into a pass. Exit code is zero only
when every selected test passes; compilation errors report all analyzer
diagnostics before running any test. `--list` is optional if cheap.

### 3.7 Script package migration

The native `fugue-script` crate keeps Fountain parsing, content-derived stable
IDs and Rust public API types; `lib/fugue/script` owns the domain rules:

* `validate_score(Script, Score) -> List<Diagnostic>` preserves duplicate
  anchor, empty cue, orphan anchor order and exact messages;
* `reconcile(old: Script, new: Script) -> Reconciliation` computes matched,
  ambiguous and orphaned results using `MatchResult` enum values and stable
  source order;
* Rust host wrappers convert typed package results to the existing
  `Reconciliation { matched, ambiguous, orphaned }` and `ScriptDiagnostic`
  shapes; the old Rust implementation stays as a test-only oracle until parity
  is proven.

Boundary alignment: `Element.line` becomes `I64` in the package (Rust `u32`
converts with range validation), `Script.revision` is aligned between package
and Rust (remove the unused package field or add it to the Rust type as a
documented public change), and `Reconciliation` uses package enums/records for
its entries while preserving the public Rust result ordering. The Fountain
parser and ID hash remain Rust, including non-ASCII fixture coverage.

## 4. Work breakdown and exit criteria

Work in order. Each step leaves existing source packages and examples usable
and keeps the workspace tests green.

| Step | Work | Evidence required before moving on |
|---|---|---|
| 15.1 | Specify integer literal/conversion rules, enum/match grammar and errors, string built-ins, test declarations and `fugue test` behavior in LANGUAGE_SPEC.md, SEMANTICS.md and CORE.md. Freeze `fugue-script` fixtures (valid/invalid scores, match cases, order, messages). | Frozen script fixtures and existing pure suites pass unchanged; new diagnostic codes and migration rule are agreed. |
| 15.2 | Split `fugue-pure` into environment/checker/evaluator/built-ins/native/value/export modules behind the current public re-exports. No language behavior changes. | `cargo test -p fugue-pure -p fugue-compiler` passes unchanged; clippy/format clean. |
| 15.3 | Add integer literals, `number` explicit conversions, checked arithmetic/comparison spans and conversion failures. Update affected source examples/tests for the literal rule. | Integer fixtures cover boundary values, overflow, division by zero, non-finite/truncated conversions and type errors with spans. |
| 15.4 | Add enum declarations, constructors, ordered handling of variants, pattern destructuring, exhaustive `match` checking/evaluation and pure IR/value/serialization support. Update formatter/parser/checker diagnostics. | Match fixtures cover nested enum fields, unit/named variants, unselected arm non-evaluation, missing/duplicate arms and wrong variant types; enum values survive package exports and graph functions. |
| 15.5 | Implement string built-ins, byte ordering, length/prefix/suffix/join and deterministic number formatting with budget charging and edge cases. | String fixtures cover UTF-8 byte length/order, non-ASCII text without normalization, empty/join cases, NaN/infinity/min/max formatting and budget boundaries. |
| 15.6 | Extend `FugueValue` derive and pure checker/exports/native signatures for enums; add unknown-variant/missing-field conversion errors and update document/example coverage. | Rust enum ↔ Fugue enum round-trips; typed venue/rehearsal tests remain green; invalid enum values fail with paths; native semver/host-only tests remain green. |
| 15.7 | Add `test` declarations to parser/AST/checker plus `fugue test` CLI command, filtering/reporting and exit codes; ensure tests cannot enter graph lowering or use host-only native calls. | `fugue test` runs package tests, reports span/name on false/error, `--filter` works, no graph/executor is created, and compile/usage exit codes match CLI conventions. |
| 15.8 | Move script score validation and reconciliation into `lib/fugue/script`; add typed `FugueValue` boundary for script types, align `Element.line`/`Script`/`Reconciliation`, and keep Fountain parser/ID hash Rust with a test-only oracle. | Full Rust/Fugue parity tests pass on all script fixtures; package owns rules; public Rust API remains compatible (or documented break); tests run via `fugue test` too. |
| 15.9 | Add release timing/budget regressions, finish docs, update package guide/README and record implementation costs and deliberate limits. | Workspace tests, clippy and formatting pass; docs describe syntax/errors/command and deferrals; measured pure/script timings recorded. |

## 5. Execution contract

* No implicit numeric conversion; integer operations use checked arithmetic and
  return diagnostics with source spans. String ordering and length semantics are
  deterministic and documented.
* Enums have stable variant identities and exhaustive `match`; condition and
  selected arm evaluate once, unselected arms evaluate nothing. Every branch is
  type-checked even when not selected.
* Strings are immutable values; built-ins never mutate input or consult locale,
  environment, clocks or I/O. All traversals charge evaluator work and obey
  collection/byte limits.
* Tests run on a fresh bounded evaluator with no graph, executor, clock,
  effects, capabilities or host fallback. A failed or errored test never
  silently passes; compilation diagnostics run before test execution.
* `fugue-script` keeps stable IDs from the native Fountain parser/hash and
  preserves diagnostic code/message/order and reconciliation ordering through
  the typed boundary. No Rust fallback runs after a package/schema/evaluation
  failure.
* Existing generic host behavior from milestone 14 remains unchanged for
  records, enums and native signatures; old source using `1` as an `F64` must
  be migrated explicitly or documented as a source-breaking change.

## 6. Acceptance matrix

| Input | Expected outcome |
|---|---|
| Integer literal in `I64` context and `F64` context | `I64` literal constructs an integer; using it as `F64` is a span diagnostic until `.0` or explicit conversion is used. |
| Integer overflow, divide-by-zero, bad `number` conversion | `E_PURE_ARITHMETIC` with function/span and no partial value. |
| Enum construction/export/match | Values preserve variant names and fields across handler/lift/package boundaries; every arm participates in checking, only selected arm evaluates. |
| Non-exhaustive, duplicate or wrong-variant match | `E_PURE_MATCH`/type diagnostics with spans; valid wildcard requirement is tested. |
| String built-ins and ordering | UTF-8 byte semantics, deterministic formatting, correct budget charging, no Unicode normalization. |
| Rust enum conversion | Round-trip for unit/named variants; unknown variant, missing field and nested invalid values report paths. |
| `fugue test` pass/fail/error/filter | Pass exits 0; false assertion or pure error reports name/span and exits non-zero; compile failure reports diagnostics first; graphs/effects are never created. |
| Script parity fixtures | Validation diagnostics and reconciliation sets/order match the frozen Rust oracle, including duplicate anchors, missing/ambiguous matches, non-ASCII text and duplicate elements. |
| Workspace regression | Existing stage/queue/venue/rehearsal/native/CLI/UI/distributed/audio tests remain green. |

## 7. Verification and costs

Run the focused suites while working (`cargo test -p fugue-pure`,
`-p fugue-compiler`, `-p fugue-script`, `-p fugue-cli`) and
`cargo test --workspace` before switching `fugue-script`. Add Rust tests for
every new parser/checker diagnostic and evaluator edge, a fixture corpus for
Fugue tests, and a headless script parity suite. Keep the existing native
`semver`, handler and venue/rehearsal parity tests green.

Measure pure evaluation of integer/string/enum cases and script validation/
reconciliation separately from host conversion. Record fixture sizes and
budgets (including cold package loading) and use deterministic step/byte
ceilings in CI; wall-clock timings are reported separately. Keep the previous
`fugue-script` implementation as a test oracle during rollout and remove or
feature-gate it only after parity.

## 8. Follow-on and non-goals

Milestone 16 uses typed/native packages to let external Cargo projects supply
modules without editing `fugue-cli`; milestone 17 moves domain validators into
replaceable packages. Possible later language work: recursion under budgets,
generic enums/functions, pattern guards and richer tests.

Deliberately out of scope: general-purpose language features, Unicode
segmentation, regex/parsing engines in Fugue, dynamic plugins/WASM, async/native
I/O, automatic Rust API import and compiler self-hosting.

### First steps

1. Add the specification and frozen script fixtures; identify the narrowest
   compatibility update for numeric literals.
2. Split `fugue-pure` before any new language code lands.
3. Add integer literals/conversions, then enums/match, then strings, keeping
   each feature paired with a library consumer.

## 9. Implementation record

| Step | Delivered |
|---|---|
| 15.1 | LANGUAGE_SPEC §14.4 and SEMANTICS §17; frozen pure/script expectations |
| 15.2 | Extracted value, native and expression-walk modules from the pure runtime; public re-exports preserved |
| 15.3 | Integer-shaped literals become `I64`; `number.from_f64`/`number.to_f64` with checked arithmetic diagnostics |
| 15.4 | Named-field/unit enums, constructors, pattern binding and exhaustive `match` checking/evaluation |
| 15.5 | UTF-8 string literals, byte length/order, prefix/suffix, join and deterministic `i64`/`f64` formatting |
| 15.6 | `#[derive(FugueValue)]` enum support with variant/field conversion paths |
| 15.7 | `test "name" { ... }` declarations and `fugue test` with filter, failure spans and exit codes |
| 15.8 | Script validation/reconciliation moved into `lib/fugue/script` with `MatchResult` enums and typed Rust wrappers |
| 15.9 | Documentation, package tests and workspace verification |

### Notes and deliberate limits

The pure runtime was split into `value.rs`, `native.rs`, `walk.rs` and the evaluator/checker module; checker/evaluator separation remains follow-up.
`fugue test` evaluates files and stdin (directory traversal and `--list` remain follow-up). Script `Element.line` is `I64` and Rust `u32` converts with range checking; the unused package `Script.revision` field was removed. The Rust wrapper keeps the public `Reconciliation`/`ScriptDiagnostic` API and panic-on-missing-bundled-package behavior; existing Rust tests and package `test` declarations both pass. Existing `F64` examples/source that used integer-shaped values were migrated to `.0` (lighting fixture fields and effect-action level); `Element.line` and package script tests use `I64`. String built-ins use UTF-8 byte semantics and Rust decimal formatting with explicit NaN/infinity spellings. Enum derive supports unit and named-field variants only.
