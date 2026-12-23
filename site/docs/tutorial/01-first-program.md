---
title: Run your first program
slug: /tutorial/first-program/
sidebar_label: Run your first program
sidebar_position: 1
---

# Run your first program

In this tutorial you build a **presence-triggered thunder cue** from a clean
checkout of the Fugue repository. By the end, a sensor crossing a threshold
plays a one-shot thunder sound, leaving pauses it, and a second entry restarts
it from the beginning.

All commands run from the repository root.

:::info[No prebuilt binaries yet]

Prebuilt `fugue` CLI binaries do not exist yet. The CLI is built from this
source checkout with Cargo, so every command in the tutorial starts with
`cargo run -q -p fugue-lang --bin fugue --`. The first invocation compiles the
crates; later invocations reuse the build.

:::

## Build the CLI

The repository requires Rust 1.97.1 or newer. Build the `fugue` binary once:

```bash
cargo build -p fugue-lang --bin fugue
```

Then ask it for its version:

```bash
cargo run -q -p fugue-lang --bin fugue -- --version
```

```text
fugue 0.1.0
```

`cargo build` leaves the binary at `target/debug/fugue`. You can call that
binary directly once it exists, but the tutorial keeps the `cargo run` form so
every command works from a clean checkout.

## A note on virtual time

Fugue separates logical time from wall-clock time. Timers, sequences, handlers
and tests execute on the runtime's logical-time model.

- `fugue run FILE` runs in real time by default, sleeping between scheduled
  events.
- `fugue run FILE --virtual` advances logical time through the whole schedule
  immediately, without sleeping or opening audio or other devices.
- `fugue test FILE` runs every virtual-time test against a fresh graph and
  virtual clock.

The tutorial uses `--virtual` so every chapter produces the same report on any
machine.

## Write the first program

A clean checkout already contains the completed project and a checkpoint of
the source at the end of each chapter, under
`examples/tutorial/presence-thunder/`. The code below is read directly from the
chapter 1 checkpoint `01-first-program.fugue`, and the commands run that file.
If you are typing your own copy, create a file in the same directory (so
relative asset paths resolve later) and substitute its path in the commands.

```fugue file="examples/tutorial/presence-thunder/01-first-program.fugue" title="01-first-program.fugue"
```

This is the smallest useful graph: one node `foh`, one host-driven signal
input `level`, and one pure operator instance `demo.clamp` whose output is
`clamped`. The next chapter explains each piece.

## Check and run it

`check` parses, resolves, lowers and validates the graph. A valid file prints
nothing and exits with code 0:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/01-first-program.fugue
```

Now run it in virtual time:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/01-first-program.fugue --virtual
```

```text
graph: fugue
commits: 1
schedules: 0
last tag: epoch0@0ns.0
outputs:
  level.out = 0
  clamped.out = 0
effects: none
```

The report lists the committed value of each output at the end of the run.
There are no timers or events yet, so the graph commits once at logical time
zero. `clamped.out` is `0`, matching the initial `level` value.

You have a working CLI and first program. Continue to
[Signals, nodes and pure operators](/tutorial/signals-nodes-operators/).
