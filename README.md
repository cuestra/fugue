# Fugue

A Rust-native runtime for distributed, time-aware, heterogeneous dataflow:
show control, installations, audio, video, device orchestration. The design and
the language are drafted in `docs/`.

This repository is at **milestone 2 of `docs/DESIGN.md` §18**: graph IR,
validation, a typed Rust builder, a manual operator registry, a local
logical-time executor, and recorded-cause replay. It demonstrates the diamond
consistency case, delayed feedback, scheduled actions under virtual time, and a
run replayed to the same tags, commits, effects and diagnostics. No transport,
no media, no GPU.

## Layout

```
crates/fugue-ir        canonical graph IR, tags, wire values, validation
crates/fugue-sdk       operator contracts, registry, typed graph builder
crates/fugue-runtime   local executor: tags, staging, clocks, effects, trace replay
docs/LANGUAGE_SPEC.md  language draft (0.3)
docs/DESIGN.md         technical design draft (0.3)
docs/SEMANTICS.md      executor semantics: the decisions the drafts leave open
```

Dependency direction is one way: `fugue-ir` ← `fugue-sdk` ← `fugue-runtime`.
The IR is data, so a graph authored here can be shipped to a node that has no
SDK code at all; operators are resolved by `(kind, version)` at deployment.

## Try it

```sh
cargo test          # 26 integration tests and 2 doctests: conformance, validation, semantics, effects, replay
cargo run -p ...    # nothing to run yet: no CLI until milestone 6
```

The shortest way to see the shape of the API is
`crates/fugue-runtime/tests/diamond.rs`: it builds `x → (a = 2x, b = x + 1) → c
= a + b`, runs it under virtual time, and asserts that `c` commits `31` and `61`
and never the mixed-version `51` that a naive evaluator would publish.

`crates/fugue-runtime/tests/trace.rs` shows the recording boundary: enable
recording, drive the executor, keep the `Trace`, and replay it into a fresh
executor. Replay compares tags, commits, effects and diagnostics, including a
write that arrives after its instant has already committed and a tag whose
operator faulted.

## What is deliberately absent

`docs/SEMANTICS.md` §10 lists the slice-1 limits and the reasons for them —
scalar-only slots, one producer per input, delays that mean one tag locally, no
consistency regions. §11 is the record of the seven contradictions implementing
the drafts turned up, how LANGUAGE_SPEC 0.3 resolved each, and how that was
checked; the spec's own §13 lists what stays open. §12 defines what a trace
records, why replay uses the applied tag rather than re-scheduling inputs, and
what a trace deliberately does not capture.

