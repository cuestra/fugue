# Fugue venue package

This source package describes configured venues, production roles and
deployment bindings:

* `venue::Venue`, `Node`, `Device`, `Route` and `Limits` — configured inventory;
* `venue::Production`, `Role`, `Binding` and `Deployment` — logical production
  requirements and resource bindings.

Simple role-bound lights use the same inventory records as fixtures: a
`venue::Device` with `kind: "light"` and a GDTF profile carrying dimmer or RGB
channels, plus matching capabilities such as `lighting.dimmer` or
`lighting.rgb`. Existing `kind: "fixture"` moving fixtures and patch validation
are unchanged. `lighting::DimmableLight` and `lighting::RgbLight` reference the
logical role ID; the host resolves the device's profile, mode, universe and
address from `--venue`/`--deployment`.

Records contain stable IDs rather than the live observed inventory. Device
profiles are typed `Asset<Gdtf>` values. A deployment pins production and venue
versions and supplies explicit bindings. Fugue selects assignments and release
policy. Rust retains native patch checks, leases and fencing. Observed snapshots are separate `Observed`
records and never modify configured inventory.

Import the package and declare structures:

```fugue
import venue;

structure house: venue::Venue = venue::Venue {
    id: "house-a";
    version: "1";
    nodes: [];
    devices: [];
    routes: [];
};
```

## Policy interface

* `validate_inventory(Venue, Production) -> List<Diagnostic>` checks inventory
  and logical roles in declaration order.
* `resolve(Production, Venue, Option<Deployment>, List<String>) -> Result<Resolution, List<Diagnostic>>`
  selects devices and checks required graph bindings. A successful resolution
  contains role/resource IDs and a release policy. Omitting a deployment allows
  matching by ID. An explicit deployment disables that fallback.
* `compare_observed(Venue, Observed) -> List<Diagnostic>` compares configured
  and observed device IDs, endpoints, kinds and capability sets.

The first two are convenience compositions for pure callers. The host invokes
`validate_venue`, `validate_roles`, `plan_bindings`, `check_assignments` and
`finish_resolution` separately so each pass gets its own evaluation budget.
Customize the stage functions or their helpers to affect CLI behaviour.
The comparison export runs directly. See the [measurements](../../../docs/MILESTONE_12.md).

## Rust and CLI loading

`VenuePolicy::load()` checks the bundled sources. The existing free Rust
functions use a cached bundled policy. `VenuePolicy::from_registry(&registry)`
checks the loaded venue package's export signatures and boundary records.
Construct a fresh policy after a registry update. The CLI uses the production
registry for preflight, simulation and execution. Only load trusted policy
packages for a deployment. The loader checks types, not the intent of rules.

Native code checks asset kinds before evaluation and validates each returned
ID, completeness, uniqueness and release value. Use the existing diagnostic
codes with custom messages. Unsupported codes, bad signatures, malformed
answers and budget failures produce `E_VENUE_POLICY`. No Rust policy fallback
is available. Rust still handles GDTF loading and patch validation.
`preflight_and_resolve` returns a checked deployment or ordered diagnostics
without reserving any hardware.

## Example house policy

From the repository root, copy the package into a project directory.

```sh
mkdir -p house
cp -R lib/fugue/venue house/venue
cat examples/venue-policy.fugue >> house/venue/validation.fugue
```

In the copy, replace the final expression of `validate_venue` with

```fugue
nodes + devices + routes + list.flat_map(venue.devices, house_check)
```

Use a separate lockfile for this package selection.

```sh
fugue lock examples/lighting-bound.fugue --package venue=house/venue --lockfile house/fugue.lock
fugue preflight examples/lighting-bound.fugue --venue examples/venue-a.fugue \
  --asset-root examples/assets --package venue=house/venue --lockfile house/fugue.lock --json
```

The stock package accepts this inventory. The house rule reports
`E_VENUE_CAPABILITY` because `front_spot` lacks the declared `lighting.dimmer`
capability. The check does not send device commands.
