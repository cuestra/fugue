---
title: Tutorial
slug: /tutorial/
sidebar_label: Tutorial
sidebar_position: 0
---

# Build a presence-triggered thunder cue

This tutorial builds a **presence-triggered thunder cue** from a clean source
checkout. It is a hands-on path through the implemented language: a sensor
level makes a room present, entering plays a one-shot sound, leaving pauses
it, and a second entry restarts it from the beginning.

Every chapter ends at a runnable checkpoint, with the exact command and expected
output. All source code blocks are transcluded from the canonical files under
`examples/tutorial/presence-thunder/`.

:::info[No prebuilt binaries yet]

Prebuilt `fugue` CLI binaries do not exist yet. The first chapter builds the CLI
from source, and all tutorial commands use
`cargo run -q -p fugue-lang --bin fugue --` from the repository root.

:::

## Chapters

1. [Run your first program](/tutorial/first-program/) — build the CLI from a
   source checkout, write a first graph and run it in virtual time.
2. [Signals, nodes and pure operators](/tutorial/signals-nodes-operators/) —
   place bindings on a node, declare host-driven signals and lift a pure
   operator over a signal.
3. [Events, handlers and presence](/tutorial/events-handlers-presence/) — turn
   a sensor level into `enter`/`leave` events with `presence::Presence` and
   react in handlers.
4. [Time and sequences](/tutorial/time-sequences/) — use timers,
   `time::Sequence`, `time::Step` and cancellation to script the sensor.
5. [Play a one-shot sound](/tutorial/one-shot-sound/) — declare an asset, drive
   `audio.player` with gain and play inputs, and restart on every entry with
   `play()`.
6. [Test it with virtual time](/tutorial/virtual-time-tests/) — add timed
   behavioural tests, effect-count assertions and virtual-time checks.
7. [Next steps](/tutorial/next-steps/) — venue binding, preflight, bundle
   verification and deployment links.

For exact syntax and semantics, use the [language reference](/reference/):
start with [Language status](/reference/status/),
[Types and values](/reference/types/),
[Expressions and calls](/reference/expressions/),
[Events, handlers, actions and state](/reference/events-handlers/),
[Modules, records, lists and enums](/reference/modules-records/),
[Packages, validators and native modules](/reference/packages/),
[Time, sequences and testing](/reference/time-testing/),
[Program structure and deployment](/reference/program-structure/) and
[Diagnostics and CLI](/reference/diagnostics-cli/). Task-focused recipes are in
the [cookbook](/cookbook/).

## Reference project

The completed project lives at `examples/tutorial/presence-thunder/`. Its
`presence_thunder.fugue` is the finished show and its four virtual-time tests,
and `assets/thunder.wav` is the cue used by `audio.player`.

Run it from the repository root:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-lang --bin fugue -- test examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/presence_thunder.fugue --virtual
```

The tests report:

```text
4 passed, 0 failed
```

The show logic below is read directly from the canonical project file:

```fugue file="examples/tutorial/presence-thunder/presence_thunder.fugue" lines="13-46"
```

The source-of-truth files also include the `time::Sequence` script and the four
tests; chapters 4 and 6 walk through them.
