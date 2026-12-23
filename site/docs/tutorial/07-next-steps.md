---
title: Next steps
slug: /tutorial/next-steps/
sidebar_label: Next steps
sidebar_position: 7
---

# Next steps

You have a complete, checked and tested presence-triggered thunder cue at
`examples/tutorial/presence-thunder/presence_thunder.fugue`. This chapter
points from the single-node show to venue binding, preflight, bundling and
deployment.

## The finished project

Check and test it once more from the repository root:

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/presence_thunder.fugue
cargo run -q -p fugue-lang --bin fugue -- test examples/tutorial/presence-thunder/presence_thunder.fugue
```

```text
test entering plays thunder and leaving waits for the hold ... ok
test repeating a high reading does not retrigger thunder ... ok
test returning within the hold cancels the leave ... ok
test re-entering after leaving plays thunder again ... ok
4 passed, 0 failed
```

`fugue inspect` shows the compiled graph summary and deployment-plan revision:

```bash
cargo run -q -p fugue-lang --bin fugue -- inspect examples/tutorial/presence-thunder/presence_thunder.fugue
```

```text
graph: fugue
nodes: foh
clocks:
operators: 10
modules: 0
assets: 1
  sensor  fugue.core.source@0.1.0  foh
  sound_gain  fugue.core.source@0.1.0  foh
  sound_enabled  fugue.core.source@0.1.0  foh
  room__detector  presence.detector@0.1.0  <unplaced>
  __const1  fugue.core.constant@0.1.0  <unplaced>
  __const2  fugue.core.constant@0.1.0  <unplaced>
  __const3  fugue.core.constant@0.1.0  <unplaced>
  thunder_sound  audio.player@0.1.0  foh
  start  fugue.core.source@0.1.0  <unplaced>
  stop  fugue.core.source@0.1.0  <unplaced>
edges: 6
handlers: 7
inputs: 5
structures: 0
schedules: 2
exports: 0
revision: 12267242144272715275
```

## Venue binding and preflight

The thunder cue uses one node and no hardware addresses. A larger installation
usually separates the show from the room:

- The show names logical roles and fixtures, using packages such as `venue` and
  `lighting` plus `structure` descriptors for the production and venue.
- A venue document supplies the devices, profiles, addresses, pins and routes
  for one room. The same show source can target a hardware-free simulated venue
  and a physical venue.
- `fugue preflight FILE --venue FILE` validates the production against a venue
  and optional deployment or observed snapshot without opening devices. Missing
  roles, incompatible capabilities, duplicate addresses and route problems fail
  before activation.

Placement, assets, clocks and `deploy` blocks are covered in
[Program structure and deployment](/reference/program-structure/). Package
manifests, bundled packages and validators are in
[Packages, validators and native modules](/reference/packages/), and the
preflight command flags are in
[Diagnostics and CLI](/reference/diagnostics-cli/). The repository's
`examples/haunted-room.fugue` with its simulated and Raspberry Pi venue files
is a worked multi-role example to read next.

## Bundle and deploy

Deployment is implemented for one-node bundles. From the repository root you
can build a deterministic bundle for the tutorial project and verify it without
a node:

```bash
cargo run -q -p fugue-lang --bin fugue -- bundle build examples/tutorial/presence-thunder/presence_thunder.fugue --out /tmp/presence-thunder.bundle
```

```text
path: /tmp/presence-thunder.bundle
bundle: presence_thunder 0.0.0
digest: blake3:7ff9cede522f60bf1660312fbbaf802d250533e9375e62d759f4c13c4b707995
node: foh
```

```bash
cargo run -q -p fugue-lang --bin fugue -- bundle verify /tmp/presence-thunder.bundle
```

```text
bundle: presence_thunder 0.0.0
digest: blake3:7ff9cede522f60bf1660312fbbaf802d250533e9375e62d759f4c13c4b707995
node: foh
```

A bundle packages source, packages, assets, venue or deployment documents, the
lock file, native requirements and validators. To run it on a node, start a
node with `fugue node serve --config FILE`, then deploy with
`fugue deploy ADDR --node NAME --bundle BUNDLE` and the node's TLS
configuration. `fugue status`, `fugue stop` and `fugue rollback` manage the
running bundle. These commands require a configured node and TLS files; bundle
signing and production binary packaging are not implemented yet. See
[Diagnostics and CLI](/reference/diagnostics-cli/) for the command surface and
exit codes, and [Language status](/reference/status/) for the current
boundaries.

## Where to go next

- Read the full [language reference](/reference/) for the implemented
  language: types, expressions, modules, handlers, packages and testing.
- Browse the [cookbook](/cookbook/) for task-focused recipes.
- Explore the other programs under `examples/` in the checkout, especially the
  venue, lighting and deployment examples once you are ready to leave a single
  node.

You have finished the tutorial: a sensor level becomes a checked, tested
presence-triggered one-shot sound.
