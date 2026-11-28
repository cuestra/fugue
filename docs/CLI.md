# Fugue text frontend and CLI

This document records the implemented milestone-6 profile: how source is
compiled, which language subset the v1 lowering accepts, what the `fugue`
binary does, and what remains deliberately absent. The plan and acceptance
mapping are in `docs/MILESTONE_6.md`.

## 1. Pipeline

```text
source
  -> SourceMap + lexer
  -> AST + recursive-descent parser
  -> resolver and type/unit checks
  -> v1 graph lowering
  -> fugue_ir::validate
  -> CompileOutput { source_map, graph, diagnostics }
```

`fugue-compiler` depends on `fugue-ir` and `fugue-sdk`; it does not depend on
the runtime, transport, media or clock crates. `fugue-cli` is the only crate in
the frontend path that owns process I/O and exit codes.

The parser keeps byte spans on declarations, expressions, statements and edge
properties. `SourceMap` turns a byte offset into a line and column when a
diagnostic is rendered.

## 2. Commands

```text
fugue check FILE [--deny-warnings] [--registry demo]
fugue inspect FILE [--registry demo]
fugue build FILE [--json] [--registry demo]
fugue --version
fugue help
```

`FILE` may be `-` to read stdin. `--registry demo` selects the built-in demo
registry; it is also the default. Dynamic native-module loading is not part of
this slice.

### `check`

Parses, resolves, lowers and validates the source, then prints diagnostics.
Warnings do not fail the command unless `--deny-warnings` is given.

```sh
cat > /tmp/level.fugue <<'EOF'
node foh;
@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);
EOF
fugue check /tmp/level.fugue
# exit 0, no output
```

A diagnostic includes a stable code, location and caret:

```text
error[E_UNKNOWN_OPERATOR]: cannot resolve operator `missing.op`: no registered operator has kind `missing.op`
  --> show.fugue:2:9
   |
 2 | let y = missing.op(x);
   |         ^^^^^^^^^^
```

### `inspect`

Prints the graph name, nodes, clocks, operators (with placement), edges, inputs,
exports and the deployment-plan revision when the graph plans.

```text
graph: fugue
nodes: foh
clocks:
operators: 2
  level  fugue.core.source@0.1.0  foh
  clamped  demo.clamp@0.1.0  foh
edges: 1
inputs: 1
exports: 0
revision: 16095322325205572699
```

### `build`

Prints a deterministic summary and the revision. `--json` emits a summary
object (`name`, `revision`, `nodes`, `operators`, `edges`). It is deliberately
not presented as a canonical graph artifact: canonical IR serialization is
deferred.

```json
{"name":"fugue","revision":16095322325205572699,"nodes":1,"operators":2,"edges":1}
```

### Exit codes

| Code | Meaning |
|---|---|
| `0` | source and graph are valid (warnings allowed unless denied) |
| `1` | source, lowering or graph-validation errors |
| `2` | usage or I/O error, including an unknown registry |

## 3. v1 source subset

The parser accepts the core LANGUAGE_SPEC 0.3 surface, including constructs it
does not lower. The checker never silently accepts a construct it cannot lower
faithfully.

| Construct | v1 behavior |
|---|---|
| `import` | becomes a `ModuleRequirement` with version `0.3`; module availability is not dynamically loaded |
| `node`, `@node` placement | lowered; placement must name a declared node |
| `clock ... = domain(period: 20ms)` | lowered as `ClockDecl`; `ms` and `s` supported; clock domain is a string in v1 |
| `signal name: Signal<T> = literal` | lowered as the host-driven `fugue.core.source`, matching `GraphBuilder::declare_input` |
| `signal ... = call` / `signal ... = pipeline` | lowered under the binding name; declared schema is checked |
| `let name = call` | lowered as an operator instance under the binding name; an effect operator with no output is allowed but exposes no signal handle |
| `let name = pipeline` | lowered left-to-right; the terminal operator uses the binding name |
| direct calls | positional and named arguments map to descriptor input ports |
| member calls such as `p.play()` | the receiver is inserted as the first positional argument |
| `a |> f |> g` | `g(f(a))`; values are fed as the first positional argument |
| `target <- source` | target must be `instance.port` and name an existing input; one producer per input |
| `deploy { place ... }` | equivalent to builder placement APIs |
| `deploy { edge ... }` | refines an existing connection; `consistency`, `timeout` and `clock` are lowered |
| `deploy { edge ... fallback ... }` | parsed, warning, not lowered |
| `asset` | parsed; `E_UNSUPPORTED_ASSET` |
| `event` | parsed; `E_UNSUPPORTED_EVENT` |
| `on`, `sequence`, `scene` | parsed as unsupported declarations; `E_UNSUPPORTED_LOWERING` |
| `deploy { bind; observe; }` | `E_UNSUPPORTED_DEPLOY` |
| units other than `ms`/`s` | `E_UNSUPPORTED_UNIT` |
| `output(...)`, capture and export | not lowered; exports remain empty in v1 |
| delayed edges | builder-only; the v1 text grammar has no delay edge property |

Scalar types supported by the v1 checker are `Bool`, `I64`, `F64`, `String`,
`Unit` and `Duration`, plus `Signal<T>` over them. `Signal` bindings require an
explicit type. Other schemas parse but produce `E_UNSUPPORTED_TYPE`.

Top-level syntax errors are collected and the parser resumes at the next
semicolon, balanced block or declaration. A lexical error stops immediately, and
recovery inside every nested production is not complete. Unsupported valid
syntax is different: it parses, then lowering emits an `E_UNSUPPORTED_*`
diagnostic.

## 4. Diagnostic families

The compiler emits stable frontend codes and merges `fugue_ir::validate` codes
after lowering:

* `E_LEX` — invalid token, string or number;
* `E_PARSE` — unexpected token, missing terminator or brace;
* `E_DUPLICATE_*` — duplicate binding, node, clock, operator or argument;
* `E_UNKNOWN_*` — unknown operator, port, symbol, node or edge;
* `E_TYPE_*`, `E_ARGUMENT_ORDER`, `E_MULTIPLE_PRODUCERS` — resolution/type and
  graph-shape errors;
* `E_UNSUPPORTED_*` — valid grammar whose lowering is outside v1;
* existing IR validator codes such as `E_CYCLE` and `E_UNKNOWN_PORT`.

Any error prevents `CompileOutput.graph` from being returned. The CLI renders
all collected frontend/validator diagnostics before printing summary output.

## 5. Frontend equivalence

`crates/fugue-compiler/tests/equivalence.rs` builds the same graph through the
text compiler and `GraphBuilder`, then compares the semantic `Graph` and the
deployment-plan revision. The fixtures cover:

* a scalar diamond with explicit source/operator placement;
* a clock declaration and `deploy { edge ... }` refinement of consistency,
  timeout and clock;
* a textual/Rust revision comparison.

`crates/fugue-compiler/tests/pipelines.rs` separately covers left-associative
pipelines, named arguments around a piped value, member-call receiver insertion,
and the positional-before-named argument rule. `tests/compiler.rs` covers
unsupported constructs and resolution diagnostics.

## 6. Reproduction

```sh
cargo test -p fugue-compiler
cargo test -p fugue-cli
cargo test --workspace
```

The CLI integration tests use the built binary through
`CARGO_BIN_EXE_fugue` and cover valid check/inspect/build, invalid source with a
span, warnings with and without `--deny-warnings`, and usage errors.

## 7. Deferred

* Native module discovery/loading and module package formats; the compiler API
  accepts a `Registry` and the CLI exposes only the built-in `demo` registry.
* Full unit/dimension algebra; only `Duration`/time literals in `ms`/`s` are
  lowered. `dB`, `m`, `deg` and other dimensioned literals are rejected.
* Assets, media operators, events, handlers, sequences and scheduled commands
  in the lowering path.
* Scene/spatial declarations, bind/observe, GDTF/MVR (milestone 7).
* Explicit output/capture bindings, export inference and textual delayed edges.
* `fugue run`, `fugue deploy`, a live REPL/editor/formatter/language server.
* Canonical graph artifact serialization; `build --json` is a summary.
* Complete parser error recovery.
* `OperatorInstance::source` metadata population; diagnostic spans are already
  preserved and rendered.
* Production CLI packaging, shell installation and credential handling.
