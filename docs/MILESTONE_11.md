# Milestone 11 — Implementing rehearsal policy in Fugue

**Status — implemented.** This builds on [milestone 10](MILESTONE_10.md) under
[DESIGN §21](DESIGN.md#21-library-first-architecture-and-authoring).
The first deliverable is a production-and-venue compatibility check written
in Fugue and called by a Rust host. The final demonstration restores a virtual
preset and computes a read-only live difference report through the same package.

## 1 Boundary and first example

Originally [preset.fugue](../lib/fugue/rehearsal/preset.fugue) declared only
records and [fugue-rehearsal](../crates/fugue-rehearsal/src/lib.rs) owned the
decisions.
Move compatibility, construction of desired virtual state and calculation of
differences into the package. Rust supplies immutable snapshots, enforces
authorization and applies validated state only to fresh virtual adapters.
A report never grants permission to write. Keep the existing public Rust API
working during migration.

The first function is written as:

```fugue
fn matches_production(
    preset: EntryPreset,
    id: String,
    version: String
) -> Bool {
    preset.production == id && preset.production_version == version
}
```

The host resolves a package export once and passes typed values on each call.
A test must change the function body in a fixture package and observe a changed
result without rebuilding Rust. This rules out a hard-coded rehearsal builtin.

## 2 Work breakdown and exit criteria

Work in order. Each step leaves the existing source packages usable.

| Step | Work | Evidence required before moving on |
|---|---|---|
| 11.1 | Freeze the Rust behaviour. Add shared input/output fixtures and specify function syntax, name lookup, evaluation order and errors in LANGUAGE_SPEC.md. | Existing Rust helpers pass the matrix below. Record any deliberate changes separately. |
| 11.2 | Extend fugue-compiler with package-level pure functions, typed parameters and returns, field access, local bindings, calls and expression-valued conditionals. Update formatting and source diagnostics. | Imported example round-trips. Wrong argument types, mismatched branches, recursive calls and effect access fail with spans. |
| 11.3 | Lower checked bodies to a typed value representation. Implement one bounded evaluator used by elaboration and a typed host invocation API. | The example agrees in both contexts. Changing the package body changes the result. Invalid host values and exhausted budgets return errors without partial output. |
| 11.4 | Add immutable list traversal, keyed lookup, optional values and typed success/error results. Start with first-order named functions and built-in collection operations. | A package can collect both compatibility errors, distinguish a missing port from zero and construct a deterministic list of differences. |
| 11.5 | Implement compatibility, virtual restoration and live reconciliation in lib/fugue/rehearsal. Add a Rust adapter for existing public types and diagnostics. | Run both implementations on identical fixtures and compare full results. A host integration test invokes all three exports through the package loader. |
| 11.6 | Switch the supported host path to Fugue after parity. Document package loading, failure handling and limits. Keep the old implementation as a test oracle during rollout. | Demonstrate a virtual restore and a read-only comparison with zero physical writes. Run workspace regressions and record evaluation costs. |

## 3 Execution contract

* Evaluate arguments left to right. Evaluate only the selected conditional
  branch. Reject direct and mutual recursion initially. Function bodies cannot
  access state, logical or wall clocks, randomness, device handles or effects.
* Reuse compiler types and package resolution. Include imported function bodies
  in cache invalidation. Keep pure values separate from graph construction.
  Traversing a list cannot add operators or schedule actions.
* Bound evaluation steps, call depth, collection sizes and allocated bytes.
  Charge work inside collection operations. Test each limit at and beyond its
  boundary. Report the function and source span on failure.
* Evaluate rehearsal requests off the real-time executor thread. Validate the
  complete result before applying any virtual state. Missing packages, schema
  mismatches and evaluation failures must surface to the caller. Never fall
  back silently to the Rust policy.
* Preserve the current version-string comparison for parity. Stronger digest
  pinning remains a separate deployment change. Preserve the public diagnostic
  codes, ordering and messages, including both errors when both pins differ.

## 4 Acceptance matrix

| Input | Expected outcome |
|---|---|
| Matching pins, virtual-only preset | Fresh state contains the preset ID, cue, timeline position and requested signals. No historical actions run. |
| Production mismatch, venue mismatch, or both | Report production before venue when both differ. Restore fails. Live report is incompatible with no differences. |
| Matching pins, live preset | Virtual restore returns E_REHEARSAL_LIVE_PRESET. Live comparison remains read-only. |
| Incompatible live preset | Compatibility errors take precedence over the virtual-only check. |
| Empty, equal, changed and missing signals | Equal values are omitted. Missing observations remain distinct from observed zero. Ignore unrelated observed ports. |
| Duplicate requested ports | Restore keeps the last value. Live comparison keeps the last differing entry per port, even if a later entry matches. Preserve sorted port order at the host boundary. |
| Repeated invocation, malformed input or budget failure | Identical valid inputs yield identical results. Errors leave prior state untouched. No device commands are issued. |

Begin with `cargo test -p fugue-rehearsal`. Add compiler tests alongside each
language change and run `cargo test --workspace` before switching the host.
Measure cold package loading separately from repeated calls on empty, typical
and maximum supported presets. Record input sizes, limits and timings.

## 5 Follow-on work

Use venue capability and patch checks as the next independent consumer.
Before moving to interactive cue playback, specify structured state updates,
simultaneous GO/cancel ordering and selection among finite authorized actions.
Then evaluate generic modules against the repeated scheduling logic in
std/time, cue and timeline. Reactive lifting, user-defined generic types,
general recursion, native code generation and compiler self-hosting are
outside the acceptance criteria for this milestone.


## 6. Implementation record

Pure functions are parsed and type-checked by `fugue-compiler::pure`, with a
typed checked-expression representation and one bounded evaluator shared by
graph elaboration and host invocation. Collection, map, option and result built-ins are immutable and
separate from graph operators. `FunctionEnv::sync` compares exact source snapshots across the registry,
including dependencies. Revision counters alone cannot identify source content.

`lib/fugue/rehearsal/preset.fugue` implements compatibility, virtual
restoration and live reconciliation. `fugue_rehearsal::FuguePolicy` checks the
package exports and adapts the existing Rust types and diagnostic messages;
`fugue_rehearsal::oracle` retains the old implementation for full-result parity
tests. The host integration test loads the package through
`fugue_cli::packages::load` and invokes all three exports.

## 7. Evaluator hardening and elaboration

| Step | Delivered | Regression check |
|---|---|---|
| 11.7 | Checked integer arithmetic with source diagnostics | Zero division, overflow including minimum integer negation, debug and release |
| 11.8 | Exact source comparison on registry sync | Equal revision counters with different dependency bodies |
| 11.9 | Shared immutable arguments and local bindings | Reading a shared map twice under a single payload budget |
| 11.10 | Ordered map construction, insertion, values and filtered mapping | Last requested value on restore, last differing value on comparison |
| 11.11 | Statically resolved helper paths and branch-local bindings | Formatter round trip, invalid callback and out-of-scope local |
| 11.12 | Shared host evaluator for scalar graph constants | Host parity, aliases, module parameters, no extra operators, dynamic input rejection |
| 11.13 | Shared checked bodies, reference comparisons and release timings | Mixed cases up to 1,000 signals under proportional work and byte limits |

The default limits cover 1,000 distinct short port names with every value
differing. Long names, larger maps and different policies can consume the
budget sooner. CI checks deterministic results and budget growth without a
wall-clock threshold. The ordered index uses tree lookups, so measured scaling
is not a strict linear complexity guarantee. See the
[rehearsal measurements](../lib/fugue/rehearsal/README.md#limits-and-measured-costs).
