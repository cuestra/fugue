# Fugue source libraries

This directory is the single root for the repository's Fugue source packages:

* `check/` — read-only validation context (`Descriptor`, `GraphSummary`,
  `Diagnostic`) shared by package validators;
* `std/` — foundational signal and time vocabulary;
* `std/time/` — the `time::Sequence` package;
* `spatial/` — scene records, transforms, aim, fixture semantics and the scene
  validator (`spatial::validate_scene`);
* `lighting/` — fixture profiles, patches, typed GDTF records, the lighting
  patch/asset validators, the fixture adapter, and role-bound
  `DimmableLight`/`RgbLight` modules;
* `presence/` — `Presence` sensor-to-enter/leave events with initial state and
  deterministic hold time;
* `ui/` — panel/layout/widget descriptors and the UI panel validator;
* `cue/`, `timeline/`, `script/`, `rehearsal/`, `venue/` — show, timeline,
  script, rehearsal and venue policy packages. `venue/` models GDTF fixtures,
  simple lights, GPIO/presence sensors and audio speakers with hardware
  metadata confined to venue/deployment documents.

Each package has its own `fugue.toml` manifest, name and version. Manifests may
declare `[[validators]]` entries; the host discovers them and runs them in
deterministic order after core Rust graph validation. Users can add house rules
in another package or override a built-in package with `--package`. GDTF file
access, parsing and channel encoding remain in Rust; validators receive only
immutable typed records.

The loader discovers manifested package directories beneath `lib/fugue` and the
CLI embeds the bundled packages, so they resolve without a repository checkout.
`--package-root` can point at additional package directories. The repository
`fugue.lock` records the resolved source paths.
