# Lighting fixtures, patches and sACN output

This document records the implemented fixture profile and simple light
abstractions. The source package is `lib/fugue/lighting`; native profile parsing
lives in `fugue-lang-library`, and channel encoding plus patch validation live in
`fugue-lang-library`. The runtime and compiler remain independent of GDTF, DMX and
fixture libraries.

## 1. Source values

`lib/fugue/lighting` provides elaboration-time records:

* `FixtureProfile`, `Mode` and `Channel` for calibrated profile data;
* `Patch`, `FixturePatch` and `PanTiltLimits` for a rig;
* `Fixture`, a module whose parameters are a typed `Asset<Gdtf>`, universe,
  address and mode, and whose pan, tilt and intensity values are ordinary
  signal inputs;
* `DimmableLight`, a role-bound module with only `binding: String` and a
  `level: Signal<F64>` input;
* `RgbLight`, a role-bound module with only `binding: String` and `red`,
  `green` and `blue` signal inputs;
* `BoundFixture`, the existing role-bound moving-fixture module that still
  carries `pan`, `tilt` and `intensity`.

`Gdtf` is a native asset kind registered by `fugue-lang-library`. A third-party
native module can register its own kind with `Registry::register_asset_kind`;
the compiler then accepts `asset name: Kind = "locator";` and `Asset<Kind>`
values. The locator is opaque to the compiler, so a future GDTF rid can use
`gdtf:<rid>` without changing the source model.

A patch is a generic structural descriptor, so it participates in the graph
revision but is not executable:

```fugue
asset spot: Gdtf = "fixtures/spot.gdtf";

structure rig: lighting::Patch = lighting::Patch {
    fixtures: [
        lighting::FixturePatch {
            id: "spot";
            profile: spot;
            universe: 1.0;
            address: 101.0;
            mode: "Standard";
            limits: lighting::PanTiltLimits {
                min_pan: 0.0;
                max_pan: 9.42477796076938;
                min_tilt: 0.0;
                max_tilt: 4.71238898038469;
            };
        },
    ];
};
```

Simple show logic names logical roles rather than fixtures, pan/tilt or DMX
addresses:

```fugue
import lighting;

signal level: Signal<F64> = 0.25;
signal red: Signal<F64> = 0.8;
signal green: Signal<F64> = 0.2;
signal blue: Signal<F64> = 0.4;

let wash = lighting::DimmableLight {
    binding: "wash";
    level: level;
};

let glow = lighting::RgbLight {
    binding: "glow";
    red: red;
    green: green;
    blue: blue;
};
```

The selected venue and deployment bind `wash` and `glow` to concrete
devices. The host resolves each role to that device's profile, mode, universe
and address; the profile's dimmer or red/green/blue channels are encoded into
one sACN frame. `DimmableLight` and `RgbLight` work with the extended
`venue::Device` shape: use a device `kind` such as `"light"` and matching
capabilities (`lighting.dimmer`, `lighting.rgb`) for simple lights. A
GDTF-backed light needs a profile, mode, universe and address but no pan/tilt
limits; a non-GDTF simple light uses `pin` or `hardware_address` metadata
instead. Non-fixture venue devices (sensors and speakers) never need GDTF or
DMX fields. Existing `kind: "fixture"` moving fixtures, patches and
`BoundFixture` paths are unchanged. See `examples/simple-lights.fugue`,
`examples/venue-room.fugue`, and the shared haunted-room show
`examples/haunted-room.fugue` with `venue-haunted-room-simulated.fugue` and
`venue-haunted-room-pi.fugue`.

A source module can drive the same desired state into a virtual fixture and an
sACN adapter:

```fugue
let virtual = sim.moving_head(
    desired_pan: aim.yaw,
    desired_tilt: 0.0
);

let physical = lighting::Fixture {
    profile: spot;
    universe: 1.0;
    address: 101.0;
    mode: "Standard";
    pan: aim.yaw;
    tilt: 0.0;
    intensity: level;
};
```

## 2. GDTF subset

`fugue-lang-library` reads `Description.xml` from a `.gdtf` ZIP archive. It supports
stored and DEFLATE entries and rejects encrypted, multi-disk and Zip64 archives.
It parses one fixture type, named DMX modes, coarse/fine pan and tilt, dimmer,
red/green/blue color channels and channel offsets. Unsupported channels remain
explicit `Other` channels. A mode is valid when it is either a moving-fixture
mode with pan, tilt and dimmer, or a color mode with red, green and blue (with
pan/tilt/dimmer optional). A dimmer-only mode without color channels still fails
the moving-fixture requirement, preserving the existing parser contract.
Duplicate modes, duplicate offsets, empty names and footprints outside 1..=512
are rejected.

The example profiles are `examples/assets/fixtures/spot.gdtf` with `Standard`
(pan, pan-fine, tilt, tilt-fine, dimmer) and `Basic` modes, and
`examples/assets/fixtures/rgb.gdtf` with an `RGB` mode (red, green, blue).
Color attributes are recognized as `Red`/`Green`/`Blue` (case-insensitive and
common `ColorAdd_R`/`RGB.Red` spellings). The parser does not claim complete
GDTF or MVR compatibility.

## 3. Patch validation

`fugue check` validates every `lighting::Patch` after generic graph validation.
Profiles resolve relative to the source file's `assets/` directory or
`--asset-root DIR`. The validator reports:

* duplicate fixture IDs;
* missing/unreadable profiles and unknown modes;
* missing pan/tilt/dimmer semantics;
* universes outside 1..=63,999;
* addresses outside 1..=512 and footprints crossing the universe end;
* overlapping fixture footprints in one universe;
* reversed or non-finite pan/tilt limits;
* patch pan/tilt limits outside the selected GDTF mode's physical travel.

The validator uses the selected mode's footprint. A patch conflict is a hard
error and prevents `check`, `build`, `inspect`, `run`, `sim` and `viz`.

## 4. sACN adapter

`lighting.sacn_fixture` is an effect operator. It emits a semantic effect:

```text
label: lighting.fixture
profile, mode, universe, address, pan, tilt, intensity
```

The CLI resolves the profile and calls `fugue_lighting::encode::encode_fixture`.
Pan/tilt are radians and intensity is normalized. The encoder uses the coarse
channel's GDTF physical range, clamps to that range, and writes a single 16-bit
value as coarse/fine bytes when a fine channel exists. Dimmer with no stated
range defaults to 0..=1; pan defaults to -π..π and tilt to -π/2..π/2.
All channels for one fixture update are sent in one E1.31 packet; a frame is
never built by sending separate zeroed single-channel packets.

The role-bound simple light effects use their own semantic labels:

```text
lighting.dimmable  binding, level
lighting.rgb       binding, red, green, blue
```

`lighting.dimmable` requires the resolved device mode to have a dimmer channel
and emits only that channel (coarse/fine width follows the profile).
`lighting.rgb` requires red, green and blue channels and emits those channels
in one frame. The host resolves the role through `--venue`/`--deployment`
exactly like `lighting.bound_fixture`; without a venue the run fails before
sending. `fugue_lighting::encode::encode_dimmer` and
`fugue_lighting::encode::encode_rgb` are the reusable encoders.

`sacn` remains the original single-channel effect label. The fixture adapter
uses `lighting.fixture` so existing audio/lighting examples are unchanged.

## 5. Hybrid execution

`fugue sim` accepts `--sacn HOST:PORT`. It runs in virtual time and only opens
an sACN socket when that option is present. The same aim/intensity values feed:

* `sim.moving_head`, which exposes measured pan/tilt with a slew limit, and
* `lighting::Fixture`, which transmits desired pan/tilt/intensity.

`examples/lighting-hybrid.fugue` demonstrates both adapters and a scene with
`virtual_head` and `physical_head` objects. SVG/HTML exports and the Bevy HUD
show object role labels and every desired/measured property value. Live scene
snapshots carry a monotonic sequence; a sequence gap increments the HUD gap
counter and marks the displayed state stale until the next contiguous snapshot.
The Bevy window itself is not exercised in CI.

## 6. Authorization

Host-driven signals and events may declare a required capability:

```fugue
signal level: Signal<F64> = 0.75 capability "lighting.control";
```

A module input port may also require a capability:

```fugue
module FixtureControl {
    input level: Signal<F64> capability "lighting.control";
    output result: Signal<F64>;
    result <- level;
}
```

The compiler records the capability on the source operator. Module requirements
walk upstream through pure operators to every host-driven source, so the host
must grant the capability at the actual write boundary. Constants need no host
grant. `fugue run` and `fugue sim` reject `--input` writes without a matching
`--capability NAME`; the CLI prints the required capability. `fugue viz` is
read-only and has no write path. Capabilities are host-boundary checks, not a
safety interlock.

## 7. Deferred

Full GDTF/MVR, fixture feedback, discovery and leases, calibrated photometrics,
real hardware in CI, safety-rated behavior and advanced channel functions are
not part of this milestone.
