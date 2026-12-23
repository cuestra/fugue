---
title: Bind simple lights to a venue
slug: /cookbook/bind-simple-lights-to-a-venue/
sidebar_label: Bind lights to a venue
sidebar_position: 5
---

# Bind simple lights to a venue

## Problem

Control a dimmer and an RGB light by logical role without putting fixture
profiles, DMX addresses or universes in the show, then validate the show against
a venue inventory and simulate the resolved effects.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `lighting` and `venue` source packages, and the fixture profiles
  and assets under `examples/assets/` from the repository clone.

## Source

The role-bound show is `examples/simple-lights.fugue`:

```fugue file="examples/simple-lights.fugue"
```

The venue inventory is `examples/venue-room.fugue`:

```fugue file="examples/venue-room.fugue"
```

## Command

```sh
fugue check examples/simple-lights.fugue
fugue preflight examples/simple-lights.fugue \
  --venue examples/venue-room.fugue --asset-root examples/assets
fugue sim examples/simple-lights.fugue \
  --venue examples/venue-room.fugue --asset-root examples/assets
```

## Expected output

`check` prints nothing and exits with status `0`.

`preflight` confirms that every role can be bound to a compatible venue device:

```text
preflight: ok
```

`sim` resolves both logical bindings and records their effects:

```text
graph: fugue
commits: 1
schedules: 0
last tag: epoch0@0ns.0
outputs:
  wash_level.out = 0.25
  red.out = 0.8
  green.out = 0.2
  blue.out = 0.4
  __const1.out = "wash"
  __const2.out = "glow"
effects:
  glow__output [lighting.rgb] epoch0@0ns.0 binding="glow" red=0.8 green=0.2 blue=0.4
  wash__output [lighting.dimmable] epoch0@0ns.0 binding="wash" level=0.25
```

## Why it works

- The show declares `lighting::DimmableLight { binding: "wash"; ... }` and
  `lighting::RgbLight { binding: "glow"; ... }`. Each binding names a logical
  production role; the show has no DMX address, universe or fixture profile.
- `structure show: venue::Production` declares those roles and the capabilities
  they require, such as `dmx.sacn`, `lighting.dimmer` and `lighting.rgb`.
- `venue-room.fugue` declares the physical devices, their GDTF profiles, modes,
  sACN addresses and routes between the `control` and `stage` nodes.
- `preflight` checks that the production roles, venue devices, capabilities,
  routes and patches line up before anything runs. `sim` then resolves the
  role bindings and emits the virtual effects with the logical binding names.

See [Modules, records, lists and enums](/reference/modules-records/) for
structures and records, [Packages, validators and native modules](/reference/packages/)
for the bundled `lighting` and `venue` packages, and
[Diagnostics and CLI](/reference/diagnostics-cli/) for `preflight` and `sim`.

## Variations

- For a fixture with pan/tilt, use `examples/lighting-bound.fugue` with
  `examples/venue-a.fugue` and the explicit role binding in
  `examples/deployment-a.fugue`. The deployment cookbook recipe builds and
  ships that show.
- `examples/haunted-room.fugue` is one shared show source for two venues:
  `examples/venue-haunted-room-simulated.fugue` (hardware-free) and
  `examples/venue-haunted-room-pi.fugue` (GPIO sensor, ALSA speaker and sACN
  lights). Preflight the same source against either venue to check hardware
  compatibility.
- To transmit resolved sACN frames to a loopback sink or console, add `--sacn
  HOST:PORT` to `run` or `sim`.

## Limits

- `simple-lights.fugue` uses role-bound dimmable and RGB abstractions only; it
  does not expose pan, tilt or raw fixture modes. Use `lighting::BoundFixture`
  when those are needed.
- Venue and production documents are input to checking, preflight and
  simulation; the show cannot change venue addresses at runtime.
- `sim` uses virtual devices and emits sACN only when `--sacn` is given. It
  does not open physical DMX or audio hardware.
- Preflight is not a safety system; it checks the configured documents and
  assets, not whether a real fixture is powered or reachable.

## Related

- [Language reference: modules, records, lists and enums](/reference/modules-records/)
- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: program structure and deployment](/reference/program-structure/)
- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- Source: `examples/simple-lights.fugue`, `examples/venue-room.fugue`,
  `examples/lighting-bound.fugue`, `examples/venue-a.fugue`,
  `examples/deployment-a.fugue`, `examples/haunted-room.fugue`
