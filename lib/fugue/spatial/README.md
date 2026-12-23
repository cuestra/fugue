# Fugue spatial package

This source package provides the first spatial vocabulary for Fugue:

* `spatial::Vec3`, `Property`, `Object` and `Scene` elaboration records;
  `Object.geometry` optionally names a glTF/GLB asset for the Bevy viewport
  (resolved under the source directory's `assets/` root by default);
* `spatial::Transform2D`, a rigid local-to-parent transform;
* `spatial::Aim2D` and `spatial::Aim3D`, written with scalar arithmetic and
  native math primitives;
* `PanTiltLimits` and `MovingHead` configuration records.

The canonical convention is right-handed, metres, +Z up. Angles at module
boundaries are radians. Scene records are elaboration-only: dynamic properties
are scalar signal ports referenced by name, not runtime records.

Load the package explicitly while it is outside the standard-library search
root:

```sh
fugue check examples/spatial-transform.fugue --package-root lib
fugue inspect examples/spatial-scene.fugue --package-root lib
fugue sim examples/spatial-aim.fugue --virtual
fugue viz examples/spatial-scene.fugue --output /tmp/stage.svg
```

The package is pinned by the repository `fugue.lock`. `spatial::validation`
provides the `spatial.scene` validator declared in its manifest. It rejects
empty/duplicate IDs, missing parents, parent cycles, duplicate properties and
property ports that do not resolve in the read-only `check::GraphSummary`.
`fugue-lang-library` keeps snapshot capture and a test-only Rust oracle; it is no
longer the production validation path.
