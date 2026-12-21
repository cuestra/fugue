# Fugue rehearsal package

`rehearsal::EntryPreset` records production/venue revision pins, cue and
timeline positions, declared signal values and whether restoration is
virtual-only. `rehearsal::Reconciliation` describes a live comparison result.
The native `fugue-rehearsal` crate checks compatibility and restores virtual
state without replaying physical effects.
