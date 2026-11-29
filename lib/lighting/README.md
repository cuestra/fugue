# Fugue lighting package

This source package introduces the first calibrated fixture vocabulary:

* `lighting::FixtureProfile`, `Mode` and `Channel` records for elaboration-time
  profile data;
* `lighting::Patch`, `FixturePatch` and `PanTiltLimits` records for a rig;
* `lighting::SacnFixture`, a source module whose parameters are profile/universe/
  address/mode and whose pan, tilt and intensity are ordinary signal inputs.

`SacnFixture` lowers to the native `lighting.sacn_fixture` effect. The native
operator emits a semantic `lighting.fixture` effect; the CLI resolves the GDTF
profile and encodes sACN frames. The runtime never creates graph topology from
profile or patch data.

Load the package while it is outside the standard-library search root:

```sh
fugue check examples/lighting-fixture.fugue --package-root lib
```
