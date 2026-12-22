# Fugue rehearsal package

`rehearsal::EntryPreset` records production and venue revision pins, cue and
timeline positions, declared signal values and whether restoration is
virtual-only. `rehearsal::Reconciliation`, `Diagnostic`, `Difference`,
`VirtualState` and `LiveReport` describe compatibility, restoration and live
reconciliation results.

The package exports three pure functions:

* `compatibility_errors(preset, production, production_version, venue, venue_version) -> List<Diagnostic>`
* `restore_virtual(preset, production, production_version, venue, venue_version) -> Result<VirtualState, List<Diagnostic>>`
* `reconcile_live(preset, production, production_version, venue, venue_version, current) -> LiveReport`

Compatibility checks production before venue and returns both errors when both
pins differ. `restore_virtual` checks compatibility before the virtual-only
requirement, keeps the last value for duplicate requested ports, and never
replays historical actions or issues device commands. `reconcile_live` is a
read-only comparison: equal values and unrelated observed ports are omitted,
missing observations remain `None` rather than observed zero, and duplicate
requested ports keep the last differing entry even when a later duplicate
matches. Results are sorted by port when adapted to the Rust `BTreeMap` types.

## Loading and failure handling

`fugue-cli`'s `packages::load` resolves `fugue.toml`, `fugue.lock` and all
source packages into a `PackageRegistry`. A host then constructs
`FuguePolicy::from_registry(&registry, "rehearsal")` (or `FuguePolicy::load()`
for the bundled source). Construction type-checks the package and verifies the
three export signatures before returning a policy. A missing package, package
type error, incompatible export signature, malformed host value or budget
failure returns an error to the caller; the adapter never falls back silently
to Rust policy. Evaluation errors are reported as `E_REHEARSAL_EVAL` with the
pure-function code, function name and source span in the message.

`FuguePolicy::restore_virtual_into` validates the complete state before
applying it to a `FreshVirtualAdapter`. A fresh adapter accepts state once and
contains only a signal map, so no physical adapter or effect endpoint is
reachable. `FuguePolicy::reconcile_live` is read-only and does not touch
adapters or the observed map.

The public free functions `compatibility`, `restore_virtual` and
`reconcile_live` delegate to the bundled Fugue policy for compatibility with
existing hosts. `reconcile_live_checked` exposes the fallible form. The old
Rust implementation remains public as `oracle` solely as a rollout parity test
oracle.

## Limits and measured costs

Default evaluator limits are 100,000 steps, call depth 64, 10,000 collection
or map elements and 8,388,608 allocated value bytes. With those defaults the
supported rehearsal envelope is up to 106 requested signals when every port
differs; 107 signals in that worst case exceeds the byte budget and returns
`E_PURE_BUDGET`. Empty presets, an 8-signal typical preset and the 106-signal
envelope are covered by tests.

Measured on Linux in a release build (`cargo test -p fugue-rehearsal --release`),
averaged over 1,000 runs for cold loading and empty/typical calls, and 20 runs
for the 106-signal envelope:

| Case | Input size | Average time |
|---|---|---|
| Cold `FuguePolicy::load()` (parse, check, signature validation) | empty preset package | 273 µs |
| Warm restore, empty preset | 0 signals | 21 µs |
| Warm live reconciliation, empty preset | 0 signals | 18 µs |
| Warm restore, typical preset | 8 signals | 120 µs |
| Warm live reconciliation, typical preset | 8 signals, all differing | 205 µs |
| Warm restore, maximum supported preset | 106 signals | 8.7 ms |
| Warm live reconciliation, maximum supported preset | 106 signals, all differing | 18.0 ms |

Restoration and live comparison retain the Rust `BTreeMap`/`Vec` public types
and diagnostics; comparison against the `oracle` module covers the full
acceptance matrix. The source package body participates in cache invalidation:
registering a replacement package source changes `PackageRegistry::revision()`
and produces the new result after `FunctionEnv::sync` or creating a new policy.
