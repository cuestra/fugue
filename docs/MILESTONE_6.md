# Milestone 6 — Text frontend, CLI and diagnostics

**Status:** implemented 6.1–6.6, with post-closeout local `fugue run`,
sequence-scheduling, sACN/OSC effect sinks, direct CPAL audio output, a
graph-driven single-player audio extension, a canonical `fugue fmt`, and a
first core module/constructor/event/action/stdlib-time slice. The source time
package now provides `time::Sequence` in `lib/fugue/std/time`. **Target:**
DESIGN.md §18.6 — "Text parser, CLI and diagnostics. Verify textual and Rust
frontends produce equivalent IR."
The implemented source subset, CLI commands and deferrals are in `docs/CLI.md`.
The implemented graph-driven audio A.1–A.6 profile is in `docs/AUDIO_GRAPH.md`.
The core module/constructor/action/time subset is in `docs/CORE.md`.
**Decisions taken:** a hand-written span-preserving lexer and recursive-descent
parser in a new `fugue-compiler` crate; a separate resolver/elaborator that lowers
a documented v1 subset into the existing canonical IR; a new `fugue-cli` crate
with `check`, `inspect` and `build`; and an equivalence test that compares the
textual and Rust-built graphs semantically. Parser coverage is broader than
lowering coverage: unsupported constructs produce stable diagnostics rather than
silent degradation.

## 1. Goal and non-goals

The slice must show:

* one source format that can be lexed, parsed, resolved, type-checked and lowered
  to the same `Graph` the Rust SDK builder produces;
* source spans and stable diagnostic codes from lexing through validation;
* a usable CLI for checking a source file, inspecting the resulting graph and
  emitting a stable build summary;
* an explicit, documented v1 language subset with unsupported constructs
  rejected predictably.

**Not in this milestone**

* loading native operator modules from shared libraries or network artifacts;
  the CLI uses a built-in registry and the compiler API accepts a `Registry`;
* full unit/dimension algebra beyond `Duration`/time in the v1 lowering;
* assets beyond the Audio/player subset, video/media operators, non-constant
  general handler expressions, most sequence actions, scenes, bind/observe and
  the spatial profile in the lowering path; their syntax may parse, but they
  produce `E_UNSUPPORTED_*` diagnostics until the relevant IR exists;
* a full live/REPL editor; the minimal diagnostics/formatting LSP and VS Code
  client are post-closeout extensions;
* distributed deployment commands (`fugue deploy`, remote prepare/arm/start)
  beyond what the milestone-5 host APIs already provide;
* freezing LANGUAGE_SPEC 0.3 or claiming every open grammar issue is solved.

The source grammar is implemented against LANGUAGE_SPEC 0.3. The compiler is
allowed to accept a smaller semantic subset, but it must not accept a construct
it cannot lower faithfully.

## 2. Crates and layout

| Crate | Contents |
|---|---|
| `fugue-compiler` (new) | source map, lexer, AST, parser, resolver, type/unit checks, IR lowering, diagnostics |
| `fugue-cli` (new) | `fugue` binary, argument parsing, file/stdin loading, diagnostic rendering, build/inspect |
| `fugue-ir` | unchanged IR; compiler diagnostics carry source spans in the frontend wrapper |
| `fugue-sdk` | registry and typed builder remain the semantic comparison target |
| `fugue-runtime` | unchanged local execution |
| tests/fixtures | textual examples and Rust-built equivalence fixture |

Dependency direction:

```
fugue-ir ← fugue-sdk ← fugue-compiler
fugue-ir ← fugue-sdk ← fugue-runtime
fugue-ir ← fugue-dist ← fugue-demo
fugue-compiler + fugue-dist + fugue-demo ← fugue-cli
```

`fugue-compiler` must not depend on `fugue-runtime`, transport or media. The CLI
is the only crate that owns process-level I/O and exit codes.

## 3. Frontend pipeline

```text
source
  → source map + lexer
  → AST + parser
  → name/type/unit resolution
  → graph lowering
  → existing IR validation
  → CompileOutput { graph, diagnostics, schedules }
```

### 3.1 Lexer and source map

The lexer is hand-written and tracks:

* byte offset for every token, with line and column derived from the source map;
* comments (`//`), strings with escapes, decimal integers/floats and unit
  suffixes attached without whitespace (`200ms`);
* identifiers, keywords, punctuation and operators, including `<-`, `|>`, `::`
  and `@`.

The source map owns the file name and source text so diagnostics can render the
offending line and caret. No parser dependency is selected for the first slice;
span precision and error recovery are the priority.

### 3.2 AST and parser

The parser is recursive descent with explicit precedence levels matching
LANGUAGE_SPEC §3.1:

* postfix call/member access;
* unary;
* multiplicative, additive;
* comparison/equality (non-chaining);
* conjunction/disjunction;
* pipeline, left-associative;
* `target <- source` as a statement, never an expression operator.

It parses the core declarations (imports, assets, clocks, nodes, placements,
bindings, connections, handlers, sequences, deploy blocks and scene blocks) even
though only a subset is lowered. The AST preserves:

* identifiers and qualified paths;
* receiver/member/call structure so `.` can be classified during resolution;
* placement annotations;
* source spans on declarations, expressions, statements and edge properties;
* named and positional arguments separately;
* syntactic units attached to numeric literals.

Top-level syntax errors are recorded with spans and the parser resumes at the
next semicolon, balanced block or declaration, so independent declarations can
still be checked. Recovery inside every nested production and lexical recovery
remain deferred (see §10). Valid but unsupported declarations are parsed as
unsupported nodes and become `E_UNSUPPORTED_*` diagnostics during lowering.

### 3.3 Resolver and checks

Resolution runs with the module/operator table in scope because `.` is not
classified syntactically (§3.2):

* modules resolve against declared imports and the supplied `Registry`;
* operator instances resolve to a descriptor, its ports and initial state;
* bindings resolve in source order; duplicate names are errors;
* `p.play(...)` inserts the receiver as the first positional argument;
* `mix |> audio.rms(window: 20ms)` becomes `audio.rms(mix, window: 20ms)`;
* `show.now()` is classified as a clock read/effect and is rejected by the v1
  lowering if the clock-read operator is not registered;
* placement names must refer to declared nodes;
* a connection target must be a writable input/sink and each input has one
  producer;
* `deploy { edge ... }` may only refine an existing connection, never create one.

The v1 type checker supports scalar `Bool`, `I64`, `F64`, `String`, `Unit` and
`Duration`, and `Signal<T>` over those scalars. Time literals with `ms`/`s`
lower to `Duration`; other units parse but produce `E_UNSUPPORTED_UNIT` until
the IR has a dimensioned type representation. Inspect/validate errors from
`fugue_ir::validate` are merged with frontend diagnostics.

### 3.4 Lowering

The lowerer writes the canonical `Graph` directly. Frontend diagnostics carry
source spans; `OperatorInstance::source` remains unset in v1 because it is
non-semantic metadata and equality is checked without it. The lowerer uses the
same descriptor ports and execution classes as the Rust builder:

* import declarations become `ModuleRequirement`s;
* declared nodes become `Graph.nodes`;
* clock declarations become `ClockDecl`s;
* bindings instantiate operators or externally driven source ports;
* `signal` bindings with a literal become a host-driven source with the literal
  as initial state, matching `GraphBuilder::declare_input`;
* `let` bindings become operator instances; member/operator calls connect their
  receiver/arguments. An effect operator with no output is allowed as a `let`
  binding and exposes no signal handle;
* connections become `Edge`s with the declared consistency, timeout and clock;
  queue policy remains at its default because text edge properties for queues
  are not in the v1 grammar;
* `deploy { place ... }` is equivalent to the builder's placement APIs;
* a sequence clause's `<input>.emit(literal)` action becomes a deterministic
  future host write in `CompileOutput.schedules`; `fugue run` advances to the
  last cue unless `--advance` is given;
* the v1 text form has no export declaration, so it does not infer `Graph.exports`;
  a connection target must name an existing `instance.port` input. Explicit
  output/capture declarations and export inference remain deferred.

The lowering is deliberately deterministic: declaration order, edge order,
operator IDs and generated IDs are specified so the graph is stable. The
canonical graph's revision fingerprint is the primary equivalence check; source
spans and other non-semantic metadata are excluded.

## 4. v1 source subset

The first lowering target is the control graph that the current IR can express:

| Construct | v1 behavior |
|---|---|
| `import` | module requirement; source packages resolved from `fugue.toml`, `--package-root`, `--package NAME=FILE\|DIR`, or native packages |
| `use package::{Module as Alias};` | resolves imported module constructors under local aliases |
| `node` / `@node` placement | lowered |
| `clock` with `ms`/`s` period | lowered |
| `let` / `signal` with scalar/`Signal` types | lowered for supported scalar/time types |
| `event name: Event<T> = operator(...)` | lowered as an event source; `time::every(period)` is periodic and `time::after(delay)` is one-shot |
| `on event[(payload)] { <host-input>.emit(value); }` | lowered to `Graph.handlers`; the action value may be a literal or the payload |
| `on event { <operator>.<action>(...); }` | lowered to a typed effect-action plan declared by the operator descriptor |
| `record Name { ... }`, `Action`, `List<T>` | elaboration-time records and finite lists; action values can be named and reused |
| `time::Sequence` / `time::Step` | source `lib/fugue/std/time` `Sequence` uses `List<Step>`, `expand`, and `start`/`stop` events; each start schedules the steps relative to that event |
| calls, member calls, pipelines | resolved and lowered |
| connections / `deploy { place; edge }` | lowered |
| `asset name: Audio = ...` | lowered into `CompileOutput.assets`; other kinds unsupported |
| `audio.player(asset: NAME)` | lowered as one effect-driven player with gain/play inputs |
| `module` | parameterized modules expand input/output ports, body `let`/`signal`/`state`/handler declarations and stable IDs |
| `expand (index, item) in list` | elaboration-time unroll of a finite `List<Step>` with typed `at`/`action` fields and scoped IDs |
| `action { ... }` | lowered to scheduled input writes or effect plans |
| other constructors/action targets, general state expressions, placement propagation | parsed; lowering deferred |
| `deploy { bind; observe; }` | parsed; spatial lowering deferred |
| `scene` / spatial objects | parsed; lowering deferred |
| units other than time | parsed; `E_UNSUPPORTED_UNIT` |
| `Option`/`Result`/stream/asset schemas | parsed; unsupported lowering |

Every unsupported construct reports a stable `E_UNSUPPORTED_*`/`E_UNSUPPORTED_TYPE`
diagnostic at its span. The checker never drops an unsupported construct silently.

## 5. Diagnostics

Add source-span support to the diagnostic path. The existing IR `Diagnostic`
gains an optional `SourceSpan` (or a compiler wrapper carries it) while preserving
stable codes and operator/edge attachments. A span includes:

```text
file, start_line, start_column, end_line, end_column
```

Compiler diagnostic families:

* `E_LEX_*` — invalid token/string/number;
* `E_PARSE_*` — unexpected token, missing terminator/brace;
* `E_DUPLICATE_*` — duplicate binding, module, node or port;
* `E_UNKNOWN_*` — unknown module, operator, port, clock or node;
* `E_TYPE_*` — incompatible types/arguments/pipeline sources;
* `E_UNSUPPORTED_*` — valid grammar whose lowering is not in v1;
* existing validator codes (`E_CYCLE`, `E_MULTIPLE_PRODUCERS`, `E_UNKNOWN_PORT`,
  etc.) when the lowered graph is validated.

CLI rendering is:

```text
error[E_UNKNOWN_OPERATOR]: cannot resolve operator `audio.rms`: no registered operator has kind `audio.rms`
  --> show.fugue:12:18
   |
12 | let energy = mix |> audio.rms(window: 20ms);
   |                    ^^^^^^^^^
```

Warnings preserve their severity and do not fail `fugue check` unless
`--deny-warnings` is requested.

## 6. CLI

The `fugue` binary is a thin host around `fugue-compiler`:

* `fugue check FILE` — parse, resolve, lower and validate; print diagnostics;
  exit non-zero on errors. Supports stdin with `-`.
* `fugue inspect FILE` — print graph name, revision, nodes, clocks, operators,
  edges, exported ports and validation summary.
* `fugue build FILE [--json]` — build the graph and emit a deterministic summary;
  the JSON option is a summary once IR serialization lands. If serialization is
  not present, `build` emits the revision plus a stable textual summary.
* `fugue run FILE [--input NAME=VALUE]... [--advance DURATION] [--virtual]
  [--sacn HOST:PORT] [--osc HOST:PORT] [--json]` — prepare the graph in the local
  executor, seed inputs, schedule sequences, run in real time (or `--virtual`),
  and print output values/effects. `--sacn` and `--osc` transmit effect records
  to configured UDP sinks; graph `audio.player` nodes verify assets and drive a
  CPAL output in a `cpal-backend` build. `--audio` is a sidecar fallback. Placement
  is not enforced in this single-executor probe.
* `fugue --version` / `fugue help`.

The CLI accepts `--registry demo` (or an equivalent built-in registry flag) for
the examples; dynamic native module loading is deferred. `fugue deploy` remains
deferred; the runtime and milestone-5 host APIs remain available to Rust hosts.

Exit codes:

* `0` valid/check/run successful;
* `1` source, graph or runtime errors;
* `2` usage/IO error.

No CLI command may write partial output before diagnostics are resolved.

## 7. Frontend equivalence

The central acceptance test builds two graphs:

1. a textual fixture using the v1 subset;
2. the same graph through `GraphBuilder`/`Registry` in Rust.

It compares:

* semantic `Graph` fields (excluding source spans and non-semantic labels);
* `DeploymentPlan::revision()` after the same placement;
* validation diagnostics;
* the CLI `inspect` revision.

Fixtures cover the diamond, a clock declaration, explicit placement, edge policy
refinement, pipeline/member-call elaboration and edge policy diagnostics. A
separate test verifies that an unsupported construct (for example a scene or a
dB literal) produces the expected diagnostic and no graph. There is no textual
delay-edge property in the v1 grammar; delayed edges remain a Rust-builder-only
construction.

## 8. Work breakdown

Each step is independently testable.

| Step | Deliverable | Exit test | Status |
|---|---|---|---|
| 6.1 Lexer, source map, AST | span-preserving tokens, literals/units, parser scaffolding | LANGUAGE_SPEC opening example tokenizes/parses; malformed input has spans | done |
| 6.2 Parser and precedence | recursive-descent grammar, member/call/pipeline and `<-` rules | Precedence, association, non-chaining and connection rules pass | done |
| 6.3 Resolver and checks | module/operator/binding/type/unit resolution against a registry | Duplicate/unknown/type/pipeline/placement diagnostics | done |
| 6.4 Lowering | v1 scalar/control graph to canonical IR | Text and Rust graphs have equal semantic fields and revision | done |
| 6.5 CLI | `check`, `inspect`, `build`, stable exit codes and diagnostic rendering | CLI integration tests on valid/invalid fixtures | done |
| 6.6 Docs and closeout | `docs/CLI.md`, parser subset, README/MILESTONE_6 status | Reader can reproduce checks and knows every deferral | done |
| 6.7 Local run (post-closeout) | `fugue run`, real-time default, `--virtual`, input writes, output/effect report | `fugue run` examples pass; real-time pacing and inputs are covered by CLI tests | done |
| 6.8 Sequence scheduling (post-closeout) | `sequence` `at` clauses with `<input>.emit(literal)`, automatic run-to-final-cue | 11-second sequence lowers and runs in virtual time | done |
| 6.9 Hardware effect sinks (post-closeout) | `--sacn` and `--osc` sinks, effect routing and loopback tests | sACN/OSC packets arrive at local receivers | done |
| 6.10 CPAL audio output (post-closeout) | `--audio` file playback on the default CPAL device, gain, duration extension | feature-gated build; manual CPAL run produces callbacks and source position | done |
| 6.11 Graph-driven audio A.1–A.5 | assets, `audio.player`, audio engine, run wiring, sequence control | `examples/audio-player.fugue` runs with asset/gain/play; no-device tests pass | done |

6.1–6.3 are the critical path. 6.5 can start once the `CompileOutput` API is
stable.

## 9. Acceptance mapping

| DESIGN.md area | M6 evidence |
|---|---|
| Text frontend | LANGUAGE_SPEC examples tokenize/parse; v1 fixtures lower to IR |
| Types and units | Scalar/time checks; unsupported dimensions diagnostic |
| Diagnostics | Stable codes, spans, line/caret rendering, exit codes |
| CLI | `check`, `inspect`, `build`, `run` on valid and invalid inputs |
| Frontend equivalence | Textual and Rust fixtures yield identical semantic graph/revision |
| Compatibility | Existing IR, SDK, executor and distributed tests remain green |

### Implemented evidence

* `crates/fugue-compiler/tests/parser.rs`, `precedence.rs` and `pipelines.rs`
  cover tokens/units, the LANGUAGE_SPEC opening example, precedence and
  association, non-chaining comparisons, pipelines and member calls.
* `crates/fugue-compiler/tests/compiler.rs` covers duplicate/unknown/type/
  unit/placement/unsupported diagnostics.
* `crates/fugue-compiler/tests/equivalence.rs` compares the text and Rust
  graphs and revisions, including a clock and refined edge policy.
* `crates/fugue-compiler/tests/format.rs` covers canonical formatting,
  idempotence, malformed-source rejection and graph equivalence.
* `crates/fugue-cli/tests/cli.rs` covers check, fmt, inspect, build, local run,
  real-time pacing, inputs, virtual-time advance, an 11-second sequence,
  scheduled effect actions, sACN and OSC loopback sinks, JSON summaries, spans,
  warning policy, payload-bearing events, timer events, typed effect actions,
  one-shot timers, stateful modules, typed compile-time lists, records and
  action values and exit codes.
* The closeout run is 220 integration tests and 2 doctests, with
  `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings`
  clean.

## 10. Deferred and open

* Native package manifests, registry-backed artifact discovery and multiple
  active versions of one source-package name.
* Full unit/dimension algebra and dimensioned wire schemas; v1 supports
  dimensionless scalars and `Duration`/time only.
* Assets, media operators, non-constant general handler expressions, general
  state expressions and dynamic sequence actions in textual lowering.
* Scene/spatial declarations, bind/observe and GDTF/MVR (milestone 7).
* `fugue deploy`, full audio stream/DSP graphs, canonical Graph assets (A.7),
  module state/placement propagation and live REPL/editor workflows beyond the
  minimal LSP.
* Canonical artifact serialization; `fugue build --json` emits a deterministic
  summary (`name`, revision, counts), not a canonical graph artifact.
* Complete error recovery for every malformed grammar production and recovery
  after lexical errors; top-level declaration recovery is implemented.
* `OperatorInstance::source` population; frontend diagnostics already carry
  byte spans and the CLI renders line/caret locations.
* The open items in LANGUAGE_SPEC §13 and SEMANTICS §11.
* Production CLI packaging, shell installation and credential handling.

## 11. Risks

* **Grammar vs lowering scope** can surprise users. Make the v1 subset and
  `E_UNSUPPORTED_*` behavior explicit in `docs/CLI.md` and CLI output.
* **Receiver classification** must happen after parsing with the module table;
  trying to decide `.` in the parser will mis-handle module, operator, clock and
  scene receivers.
* **Stable graph ordering** is required for equivalence. Specify declaration/
  edge/operator ID ordering and compare revision, not debug formatting.
* **Diagnostic span drift** is easy when lowering invents nodes. Propagate the
  originating AST span through every generated IR element or compiler error.
* **Unit scope** is the largest semantic gap; do not silently erase `dB`, `m`,
  `deg` or other dimensions to `F64`.
* **CLI artifact claims**: if serialization is not complete, do not present a
  debug dump as a canonical artifact.
