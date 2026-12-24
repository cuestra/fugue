---
title: Language status
slug: /reference/status/
sidebar_label: Language status
sidebar_position: 2
---

# Language status

Fugue is an early, evolving language and runtime. This page records the boundary
between the implemented source language and the broader design drafts so other
pages can describe one consistent surface.

:::caution[Draft documents are not the reference]

The source repository's internal design drafts describe a wider proposed
language. Their examples are design material, not a guarantee that the current
compiler accepts a construct. The public reference documents only behaviour
implemented in the compiler and CLI.

:::

## Implemented

| Area | What works today |
| --- | --- |
| Source and diagnostics | UTF-8 source, `//` line comments, span-preserving lexer and recursive-descent parser, resolver, graph lowering, IR validation, formatter and LSP |
| Types and values | `Bool`, `I64`, `F64`, `String`, `Unit`, `Duration`, `Signal<T>` and `Event<T>` over supported scalars |
| Reactive graph | Nodes and placement, signal bindings, connections, pure operator calls, scalar `F64` arithmetic, `demo.*` and `math.*` operators, clocks and edge policies |
| Composition | Modules with parameters, ports, private state and handlers; records with defaults; enums and exhaustive `match` (including scalar literal patterns); top-level `const` values; compile-time lists and `expand`; action values; structural descriptors |
| Events and effects | `demo.changes`, `time::after`, `time::every`, `host::event`, payload and unit handlers, guarded actions, typed effect actions and host-input writes |
| Packages | Imports and `use` aliases, source package directories, `fugue.toml`, semver dependencies, `fugue.lock`, package validators, native modules and Cargo-backed hosts |
| Timing and tests | `time::Sequence`, `time::Step`, scheduled actions, pure tests, timed virtual tests, effect assertions and temporal assertions |
| Tooling | `check`, `test`, `run`, `sim`, `fmt`, `lock`, `packages`, `registry`, `inspect`, `build`, `preflight`, `viz`, `ui preview`, `lsp`, `host new`, bundles, nodes and deployment commands |

The current CLI reports `fugue 0.1.1`. Package manifests carry their own
`language` field (for example `0.4` and `0.5`), which is metadata about the
package; this reference tracks the implementation rather than a single draft
number.

## Not yet supported

These constructs either produce an explicit `E_UNSUPPORTED_*` diagnostic,
produce another compiler error, or are absent from the CLI. They are listed so
that draft syntax is not assumed to work.

| Area | Current behaviour |
| --- | --- |
| `scene` keyword | Parsed and diagnosed as `E_UNSUPPORTED_LOWERING`; spatial scenes are ordinary `spatial::Scene` structures instead |
| `deploy` bindings | `deploy { bind ...; observe ...; }` parses but reports `E_UNSUPPORTED_DEPLOY` |
| Edge fallback | `fallback` on a `deploy` edge parses but is not lowered; it emits an `E_UNSUPPORTED_EDGE_PROPERTY` warning |
| Connection placement | A `@node` prefix on a connection statement is parsed but ignored by lowering; place the binding or use `deploy { place ...; }` |
| Delayed edges | No delayed-edge property in the text grammar; delayed edges exist in the Rust builder/IR only |
| Output/capture constructs | `output(...)`, capture and export lowering are not implemented; graph exports remain empty |
| Unit algebra | Only time durations in `ms` and `s` lower in source; units such as `dB`, `m` and `deg` report `E_UNSUPPORTED_UNIT` |
| Comparison expressions in signals | Comparisons and boolean expressions are pure/handler/test expressions; they are not lowered as signal operators (`E_UNSUPPORTED_EXPRESSION`) |
| Runtime records and collections | Records, lists, actions and option/result/map values cannot be signal or event payloads; lists are elaboration-time values, not runtime collections |
| Recursion and generics | Pure-function recursion and user-defined generic types are rejected or unsupported; modules and `expand` are the composition facilities |
| Dynamic topology | Runtime values cannot create nodes, operators, edges or module instances; lists and expansion are compile-time |
| Audio streams and video | Graph audio uses `audio.player` assets; full stream/DSP graphs, mixing, automation, resampling and video are not implemented |
| Distributed extensions | Spatial bind/observe, camera framing, full GDTF/MVR interchange and the deferred distributed transport features remain outside this profile |
| Downstage script commands | The `fugue script import`, `check`, `parse` and `fmt` commands and `.ds` asset binding are contracted for milestone 20 but are not yet implemented in the current CLI |
| Packaging and serialization | Canonical graph artifact serialization, native package artifact registries and production binary packaging are not implemented |

## How the compiler handles unsupported source

The parser accepts the core surface, including some constructs that lowering
does not support. The checker never silently accepts a construct it cannot
lower faithfully:

- A lexical error (`E_LEX`) stops lexing immediately.
- Syntax errors (`E_PARSE`) are collected with recovery for editor features;
  files with syntax errors are not lowered.
- Valid syntax outside the implemented subset fails in resolution or lowering
  with a specific diagnostic, usually an `E_UNSUPPORTED_*` code.
- Core IR validation always runs after lowering. Package validators run after
  core validation and cannot suppress core errors.
- Any error prevents a graph from being returned for execution.
- Warnings do not fail `fugue check` unless `--deny-warnings` is passed.

## Draft boundaries worth knowing

- Package APIs such as `presence::Presence`, `lighting::*`, `ui::Panel` and
  `venue::*` are ordinary source packages plus native host operators. They are
  implemented libraries, not new core keywords.
- `structure` declarations are semantic graph metadata and validation inputs;
  they are not executable operators.
- Only the `Audio` asset kind is built into the core language/CLI registry along
  with the lighting package's `Gdtf` kind. Other asset kinds need a native host
  module that registers them.
- Install the CLI with `cargo install fugue-lang` (Rust 1.97.1 or newer). The
  installed binary includes the bundled source packages; add
  `--features cpal-backend` to the install command for real audio output.

See [Diagnostics and CLI](/reference/diagnostics-cli/) for diagnostic codes,
JSON shapes and the command surface.
