---
title: Language reference
slug: /reference/
sidebar_label: Language reference
---

# Language reference

This reference documents the **implemented Fugue source language and CLI** in
the current checkout (`fugue 0.1.1`). It is intentionally narrower than the 0.3
design draft: it describes what the compiler and runtime accept today.

:::note[Implemented behaviour only]

Every syntax example in a fenced `fugue` block on these pages is accepted by the
current compiler unless it is explicitly labelled as not yet supported.
Draft-only syntax is shown as inline code or described in prose, so it cannot be
mistaken for shipped syntax.

:::

## Reference pages

- [Language status](/reference/status/) — implemented subset, draft boundaries
  and unsupported constructs
- [Program structure and deployment](/reference/program-structure/) — source
  files, nodes, placement, connections, clocks, assets and `deploy`
- [Types and values](/reference/types/) — scalars, `Signal`, `Event`, assets
  and elaboration-only values
- [Expressions and calls](/reference/expressions/) — operators, precedence,
  pipelines, named arguments, member calls and pure functions
- [Events, handlers, actions and state](/reference/events-handlers/) — event
  sources, handlers, guards, actions and state cells
- [Modules, records, lists and enums](/reference/modules-records/) — module
  composition, constructors, records, enums, expansion and structures
- [Packages, validators and native modules](/reference/packages/) — imports,
  manifests, locks, bundled packages, package validators and Cargo hosts
- [Time, sequences and testing](/reference/time-testing/) — timers, scheduled
  actions, virtual-time tests and temporal assertions
- [Diagnostics and CLI](/reference/diagnostics-cli/) — diagnostics, JSON
  output, commands and exit codes

## The smallest program

This complete program has one declared node, one host-driven signal input and
one pure operator instance:

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);
```

`fugue check` accepts it with no output. `demo.clamp` comes from the built-in
`demo` registry; `fugue registry` lists the operators, actions and asset kinds
available in the current host.

## How to read the reference

- **Implemented** and **Not yet supported** callouts separate current behaviour
  from deferred work.
- Code block titles or preceding prose name the construct being demonstrated.
- Expressions, types and commands are written as inline `code` when they are
  syntax fragments rather than complete programs.
- Host-specific operators such as `demo.*`, `math.*` and `audio.player` are
  part of the CLI's built-in registry, not reserved keywords.

The hands-on path is the [tutorial](/tutorial/), and task-focused examples are
in the [cookbook](/cookbook/).
