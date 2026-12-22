# Milestone 12 — Venue policy in Fugue

**Status — implemented.** The source package owns inventory rules, deployment
compatibility, assignment selection and comparison with observed snapshots.
Rust extracts typed inputs, validates returned identities and preserves the
existing deployment API. Native lighting preflight checks GDTF files, modes,
footprints and overlaps. Resolution acquires no leases and never opens devices.

## Implementation record

| Step | Delivered |
|---|---|
| 12.1 | Frozen Rust reference and reusable venue fixtures |
| 12.2 | Typed ordered collection callbacks, grouping, membership and trimming |
| 12.3 | Read-only typed asset metadata and host validation |
| 12.4 | Node, device, route and production role validation |
| 12.5 | Implicit and explicit binding, capability and revision checks, release selection |
| 12.6 | Read-only observed inventory comparison with capability set equality |
| 12.7 | Combined preflight and resolution for simulation and execution |
| 12.8 | Registry and bundled loaders, schema checks and fail-closed diagnostics |
| 12.9 | Differential tests, deterministic budget regressions and release timings |
| 12.10 | Production cutover, CLI policy customization example and documentation |

## Execution and compatibility

The Rust adapter runs five bounded calls in order. It validates the venue and
production roles, plans assignments, checks assignment conflicts, then finishes
resolution with the graph's required binding IDs. Each call uses standard
evaluator limits. A single direct call to the convenience Fugue function
`resolve` shares a single budget across all stages and can exhaust it on
larger inventories. The host checks the complete answer before exposing any
deployment. Observations use one independent read-only call.

Keep validation in deployment preparation, outside reactive transactions.
The [package guide](../lib/fugue/venue/README.md) describes the interfaces,
failure boundary and a [custom house rule](../examples/venue-policy.fugue).
The Rust reference is compiled only in tests. Native leases, physical fencing,
live discovery and migration to digest pins remain separate concerns.

## Verification and measured costs

Run `cargo test -p fugue-venue` for parity and budget assertions. The CLI
suite checks two venue documents, patch conflicts, observed mismatches,
virtual simulation and a package override that changes the preflight result
without rebuilding Rust. Run the timing harness separately.

```sh
cargo test -p fugue-venue --release venue_timings -- --ignored --nocapture
```

One Linux release run averaged 816 µs for bundled policy loading. Each cell
below averages 20 iterations. Resolution includes inventory validation.
The Rust reference column combines resolution and observation comparison.
The benchmark excludes native lighting validation and file I/O.

| Devices and roles | Validation | Resolution | Comparison | Rust reference combined |
|---:|---:|---:|---:|---:|
| 0 | 7 µs | 21 µs | 3 µs | 0.56 µs |
| 8 | 99 µs | 391 µs | 113 µs | 16 µs |
| 100 | 0.99 ms | 4.39 ms | 1.30 ms | 0.19 ms |
| 500 | 5.03 ms | 23.28 ms | 9.43 ms | 1.35 ms |
| 1,000 | 14.68 ms | 66.23 ms | 18.16 ms | 3.69 ms |

The test uses short identifiers, one required capability per role, one node,
no routes and matching observations. Its proportional per-call ceilings are
1,000 + 95 steps per device and 16,384 + 6,500 bytes per device. These are
regression checks for that fixture. More complex inventories can exhaust the
standard budgets sooner. Wall-clock times are host dependent.
