---
title: Program structure and deployment
slug: /reference/program-structure/
sidebar_label: Program structure
sidebar_position: 3
---

# Program structure and deployment

A Fugue source file is a sequence of declarations that elaborate a finite,
typed graph. This page covers the top-level structure, nodes and placement,
connections, clocks, assets and `deploy` blocks. Expressions, modules and
handlers have their own pages.

## Source files

Source is UTF-8 text. Only `//` line comments are supported; there is no block
comment syntax. Bindings, connections and most declarations end with `;`.
Identifiers start with an ASCII letter or `_` and continue with ASCII letters,
digits or `_`.

| Declaration | Purpose |
| --- | --- |
| `import` / `use` | Load a source package or shorten module and record names |
| `node` | Declare a placement target |
| `signal` / `event` | Bind a typed signal or event input/source |
| `let` | Bind an operator, module or constructor instance, or an elaboration value |
| `asset` | Declare a typed asset with a locator |
| `clock` | Declare a logical clock |
| `record` / `enum` | Declare elaboration-record and enum types |
| `const` | Declare an immutable elaboration-time constant |
| `fn` | Declare a first-order pure function |
| `module` | Declare a reusable graph template |
| `structure` | Declare a typed structural descriptor |
| `on` | Attach a handler to an event |
| `deploy` | Refine placement and edge policy |
| `test` | Declare a pure or virtual-time test |

A minimal single-node program:

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);
```

- `signal level: Signal<F64> = 0.0;` creates a host-driven input. `@foh`
  places it on the `foh` node.
- `let clamped = demo.clamp(level);` instantiates the pure `demo.clamp`
  operator under the binding name `clamped`. Its output is read as
  `clamped.out`; its input port is `clamped.x`.
- Placements are optional for a single-node program. When present, a placement
  must name a declared `node`; an unknown node is a diagnostic.

## Nodes and placement

`node name;` declares a placement target. Prefix a binding with `@name` to
place it, or use `deploy { place ...; }` to place an existing instance.
Operators without an explicit placement use the deployment default (or the
single local node in `fugue run`). A placement prefix is also accepted on a
connection statement in the grammar, but the current lowering does not apply
it; place the binding or use `deploy { place ...; }` instead.

```fugue
node control;
node stage;

@control signal level: Signal<F64> = 0.0;
@stage let clamped = demo.clamp(level);

deploy {
    edge clamped.x <- level {
        consistency: latest;
        timeout: 500ms;
    }
}
```

Here the source `level` lives on `control`, the `clamped` operator lives on
`stage`, and the edge is explicitly a `latest` edge with a `500ms` deadline.
`fugue inspect` and `fugue build` show the plan; the local `fugue run` executor
does not enforce placement.

## Connections

A connection has the form `target <- source;`, where `target` is a writable
endpoint: an operator input such as `instance.port`, or a module output port
being wired inside a module. `<-` is a connection, not assignment.

- Every input has one producer. Connecting a second producer to the same input
  is `E_MULTIPLE_PRODUCERS`.
- A call such as `let clamped = demo.clamp(level);` is shorthand for an
  instance plus the connection to its first positional input.
- The target of a connection must resolve to a writable input port or sink;
  unknown ports are diagnosed.
- Placement is applied from binding declarations and `deploy { place ...; }`;
  a placement prefix on a connection statement is parsed but not applied by
  the current lowering.

This is not a valid second producer:

```text
clamped.x <- level;
clamped.x <- other;
```

The checker reports `E_MULTIPLE_PRODUCERS`; use an explicit merge or a
different input instead.

## Clocks

A clock declaration lowers to a `ClockDecl`:

```fugue
node foh;
clock show = monotonic(period: 20ms);

@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);

deploy {
    place clamped on foh;
    edge clamped.x <- level {
        consistency: latest;
        timeout: 500ms;
        clock: show;
    }
}
```

- The clock expression is `domain(period: DURATION)`, where `period` uses a
  supported duration unit (`ms` or `s` in lowered source). The domain name is a
  string in the graph.
- `edge ... { clock: show; }` attaches the clock to that edge. Clocked
  cross-node edges are not part of the current distributed planning profile;
  keep the clocked edge on one node.

## Assets

Declare an asset before passing it to an operator:

```fugue
node foh;

asset thunder: Audio = "assets/thunder.wav";
let sound = audio.player(asset: thunder);
```

- `asset name: Kind = "locator";` adds an entry to the compiled asset list.
- `Audio` is built into the language/CLI. `Gdtf` is registered by the lighting
  host package; other kinds need a native module registering that kind.
  Unknown kinds report `E_UNSUPPORTED_ASSET_KIND`; duplicate asset names report
  `E_DUPLICATE_ASSET`.
- The locator is kind-specific and opaque to the compiler. For graph audio,
  the runtime resolves relative paths from the source file directory or
  `--asset-root`; other kinds resolve their locators in their host adapter.
- Assets are immutable content references. They are not implicit signal
  payloads; pass them as operator/module parameters.

## `deploy` blocks

A `deploy` block refines the graph without introducing new bindings.

| Statement | Effect |
| --- | --- |
| `place target on node;` | Sets the placement of an existing binding or instance |
| `edge target <- source { ... }` | Refines an existing connection's policy |
| `bind` / `observe` | Not yet supported in text; reports `E_UNSUPPORTED_DEPLOY` |

Supported edge properties inside `edge ... { ... }`:

- `consistency: consistent;` or `consistency: latest;`
- `timeout: DURATION;` (`ms` or `s` in lowered source)
- `clock: CLOCK;` naming a declared clock

`fallback` is accepted by the parser but is not lowered in this version; it
emits an `E_UNSUPPORTED_EDGE_PROPERTY` warning. Any other edge property is
diagnosed as unsupported.

## Compilation pipeline

The text frontend runs in this order:

```text
source
  -> lexer and source map
  -> parser and AST
  -> resolver and type/unit checks
  -> v1 graph lowering
  -> core graph validation
  -> package validators
  -> CompileOutput { graph, assets, schedules, diagnostics }
```

Lowering never introduces a graph when an error diagnostic is present.
Warnings are collected and can fail a check only with `--deny-warnings`.
