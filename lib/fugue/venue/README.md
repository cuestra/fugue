# Fugue venue package

This source package describes configured venues, production roles and
deployment bindings:

* `venue::Venue`, `Node`, `Device`, `Route` and `Limits` — configured inventory;
* `venue::Production`, `Role`, `Binding` and `Deployment` — logical production
  requirements and resource bindings.

Records contain stable IDs rather than the live observed inventory. Device
profiles are typed `Asset<Gdtf>` values. A deployment pins production and venue
versions and supplies explicit bindings; resolution, observed-snapshot
comparison, preflight, exclusive lease/fencing and release policies live in the
`fugue-venue` library and CLI. Observed snapshots are separate `Observed`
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
