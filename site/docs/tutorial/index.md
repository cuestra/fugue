---
title: Tutorial
slug: /tutorial/
sidebar_label: Tutorial
---

# Tutorial

The tutorial will build a **presence-triggered thunder cue** from a clean
source checkout. It is a hands-on path through the implemented language:

1. Run your first program and build the `fugue` CLI from source.
2. Write signals, nodes and pure operators.
3. Turn a sensor level into presence events and handle them.
4. Schedule and cancel cues with `time::Sequence`.
5. Play a one-shot thunder asset when someone enters.
6. Prove the timing with deterministic virtual-time tests.

Every chapter will end with a runnable project and the exact command to check
or run it.

:::info[Early preview]

The tutorial is being written. Prebuilt CLI binaries are not available yet, so
the first chapter starts by building `fugue` from a source checkout.

:::

While the tutorial chapters are in progress, see the [language reference](/reference/)
for the implemented language subset or the [cookbook](/cookbook/) for
task-focused recipes.

## Reference project

The completed project lives at `examples/tutorial/presence-thunder/`. It uses
the `presence`, `time` and `audio.player` pieces from the chapters and adds
four virtual-time tests.

Run it from the repository root:

```bash
cargo run -q -p fugue-cli --bin fugue -- test examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-cli --bin fugue -- run examples/tutorial/presence-thunder/presence_thunder.fugue --virtual
```

The show logic below is read directly from the canonical project file:

```fugue file="examples/tutorial/presence-thunder/presence_thunder.fugue" lines="13-46"
```
