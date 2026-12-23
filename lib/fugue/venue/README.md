# Fugue venue package

This source package describes configured venues, production roles and
deployment bindings:

* `venue::Venue`, `Node`, `Device`, `Route` and `Limits` — configured inventory;
* `venue::Production`, `Role`, `Binding` and `Deployment` — logical production
  requirements and resource bindings.

## Device kinds and hardware metadata

`venue::Device` is shared by all configured hardware, not only GDTF fixtures.
All hardware settings live in the venue or deployment documents, never in show
source.

* `fixture` — moving fixture: requires a `Gdtf` profile, DMX mode, universe,
  address and pan/tilt `Limits`.
* `light` — simple/dimmable/RGB light. With a `Gdtf` profile it needs mode,
  universe and address (pan/tilt limits are optional). A non-GDTF light needs a
  `pin` or `hardware_address` instead.
* `sensor` — GPIO/presence sensor: needs a `pin` or `hardware_address`; GDTF and
  DMX fields are not required and must not be declared.
* `speaker` (or `audio_output`) — audio output: needs a `hardware_address` such
  as an ALSA PCM address; GDTF, DMX and GPIO fields are not required.

Common fields are `id`, `kind`, `endpoint`, `capabilities`, `pin` (GPIO line,
for example `gpiochip0:17`) and `hardware_address` (for example `alsa:hw:1,0`).
Fixture-only fields (`profile`, `mode`, `universe`, `address`, `limits`) are
optional and default to absent, so existing fixture venue documents stay valid.
Show source only names logical roles such as `sensor`, `wash`, `lightning` and
`speaker`; `lighting::DimmableLight` and `lighting::RgbLight` reference the
logical role ID, and the host resolves profiles, modes, universes and addresses
from the selected venue.

Validation reports specific diagnostics for missing roles/devices
(`E_VENUE_UNBOUND`, `E_VENUE_BINDING`), incompatible capabilities
(`E_VENUE_CAPABILITY`), duplicate IDs (`E_VENUE_DUPLICATE_ID`), duplicate or
conflicting pins (`E_VENUE_PIN_CONFLICT`), duplicate hardware or DMX addresses
(`E_VENUE_ADDRESS_CONFLICT`), invalid kind-specific configuration
(`E_VENUE_DEVICE_CONFIG`), missing/invalid GDTF profiles (`E_VENUE_PROFILE`,
`E_LIGHTING_PROFILE`) and DMX footprint conflicts (`E_LIGHTING_OVERLAP`).
Non-fixture devices are never required to supply a GDTF profile or DMX fields.

Records contain stable IDs rather than the live observed inventory. A
deployment pins production and venue versions and supplies explicit bindings.
Fugue selects assignments and release policy. Rust retains GDTF parsing, native
patch checks, leases and fencing. Observed snapshots are separate `Observed`
records and never modify configured inventory.

Import the package and declare structures:

```fugue
import venue;

structure house: venue::Venue = venue::Venue {
    id: "house-a";
    version: "1";
    nodes: [];
    devices: [
        venue::Device {
            id: "room_sensor";
            kind: "sensor";
            endpoint: "pi.gpio";
            pin: "gpiochip0:17";
            capabilities: ["presence.sensor", "gpio.input"];
        },
        venue::Device {
            id: "room_speaker";
            kind: "speaker";
            endpoint: "pi.alsa";
            hardware_address: "alsa:hw:1,0";
            capabilities: ["audio.output"];
        },
    ];
    routes: [];
};
```

## Simulated and Raspberry Pi haunted-room venues

The shared show source `examples/haunted-room.fugue` names the logical roles
`sensor`, `wash`, `lightning` and `speaker`. The same source preflights against
both venue documents:

```sh
fugue preflight examples/haunted-room.fugue \
  --venue examples/venue-haunted-room-simulated.fugue \
  --asset-root examples/assets --package-root lib
fugue preflight examples/haunted-room.fugue \
  --venue examples/venue-haunted-room-pi.fugue \
  --asset-root examples/assets --package-root lib
```

The simulated venue uses simulation pin/address metadata and GDTF sACN simple
lights; the Pi venue uses `gpiochip0:17`, `alsa:hw:1,0` and distinct DMX
addresses. Removing the sensor device fails preflight with `E_VENUE_UNBOUND`
naming the `sensor` role; reusing a GPIO pin fails with `E_VENUE_PIN_CONFLICT`
before a show is activated.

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
is available. Rust still handles GDTF loading and patch validation, including
simple-light profile/channel checks. `preflight_and_resolve` returns a checked
deployment or ordered diagnostics without reserving any hardware.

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
