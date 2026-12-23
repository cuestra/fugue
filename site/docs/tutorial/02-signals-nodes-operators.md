---
title: Signals, nodes and pure operators
slug: /tutorial/signals-nodes-operators/
sidebar_label: Signals, nodes and pure operators
sidebar_position: 2
---

# Signals, nodes and pure operators

The first program introduced three building blocks: a node, a signal and a
pure operator. This chapter looks at each one and turns the program into the
sensor input the show will use.

## Nodes and placement

The declaration `node foh;` names a placement target. The `@foh` prefix on a
binding places that signal or operator on the node. Placement is optional in a
single-node program, but naming your control node keeps the graph ready for
deployment and matches the deployment-plan model described in
[Program structure and deployment](/reference/program-structure/).

## Signals

A signal binding needs an explicit type annotation, as in
`signal sensor: Signal<F64> = 0.0;`. `Signal<F64>` holds a latest committed
`F64` value. When a signal is initialized with a literal, it is a host-driven
input: the host can seed it with `--input NAME=VALUE` or write it with
`.emit(...)` from a handler. A signal update replaces the value; equal values
still commit, and an event is only produced when you ask for one with a source
such as `demo.changes`.

Signals can hold the scalar types (`Bool`, `I64`, `F64`, `String`, `Unit` and
`Duration`), not records, lists or assets. See
[Types and values](/reference/types/) for the full list.

## Pure operators

The call `let safe_level = demo.clamp(sensor);` creates a `demo.clamp` operator
instance from the built-in demo registry. A call creates an
operator instance under the binding name and wires positional arguments to its
inputs; `let safe_level = demo.clamp(sensor);` is shorthand for an instance plus
a connection from `sensor` to the operator's input. You read its output as
`safe_level.out`.

Pure operators lift pointwise over signals: when an input changes, the operator
produces a new output for that tag. `demo.clamp` clamps an `F64` into the
inclusive range `0.0` to `1.0`. Scalar `F64` arithmetic in signal initializers
lowers to built-in `math.*` operators, but comparisons and boolean expressions
are not lowered as signal operators in the current language profile. See
[Expressions and calls](/reference/expressions/) and
[Language status](/reference/status/) for the exact boundary.

Use `fugue registry` to list the operators, actions and asset kinds available
in the current host:

```bash
cargo run -q -p fugue-lang --bin fugue -- registry
```

## Update the program

For the show, rename the input to `sensor` and clamp it as `safe_level`. The
finished show will use `presence::Presence` to do its own thresholding; the
clamp stays in this chapter's checkpoint so you can see an operator output in
the run report.

```fugue file="examples/tutorial/presence-thunder/02-signals-and-operators.fugue" title="02-signals-and-operators.fugue"
```

Check it (no output means success):

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/02-signals-and-operators.fugue
```

Run it in virtual time:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/02-signals-and-operators.fugue --virtual
```

```text
graph: fugue
commits: 1
schedules: 0
last tag: epoch0@0ns.0
outputs:
  sensor.out = 0
  safe_level.out = 0
effects: none
```

Pass a larger input value to see the pure operator run:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/02-signals-and-operators.fugue --virtual --input sensor=2.0
```

```text
graph: fugue
commits: 2
schedules: 0
last tag: epoch0@0ns.1
outputs:
  sensor.out = 2
  safe_level.out = 1
effects: none
```

The seeded input commits, then `safe_level` clamps `2.0` to `1.0`.

Next, turn the level into events with
[Events, handlers and presence](/tutorial/events-handlers-presence/).
