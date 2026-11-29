# Fugue lighting package

This source package introduces the first calibrated fixture vocabulary:

* `lighting::FixtureProfile`, `Mode` and `Channel` records for elaboration-time
  profile data;
* `lighting::Patch`, `FixturePatch` and `PanTiltLimits` records for a rig;
* `lighting::SacnFixture`, a source module whose parameters are profile/universe/
  address/mode and whose pan, tilt and intensity are ordinary signal inputs.

`SacnFixture` lowers to the native `lighting.sacn_fixture` effect. The native
operator emits a semantic `lighting.fixture` effect; the CLI resolves the GDTF
profile under the source directory's `assets/` root or `--asset-root` and
encodes one multi-channel sACN frame. The runtime never creates graph topology
from profile or patch data. `fugue check` validates every `lighting::Patch`
footprint, profile mode, address range and pan/tilt limit.

Load the package while it is outside the standard-library search root:

```sh
fugue check examples/lighting-fixture.fugue --package-root lib
fugue check examples/lighting-hybrid.fugue --package-root lib
fugue sim examples/lighting-hybrid.fugue --package-root lib \
  --asset-root examples/assets --sacn 127.0.0.1:5568
```

The example profile is `examples/assets/fixtures/spot.gdtf`. This package is the
source vocabulary for the fixture adapter; `fugue-lighting` owns the native
profile/validation/encoding code and `fugue-gdtf` owns the minimal GDTF reader.
