---
title: Build an operator control panel
slug: /cookbook/build-an-operator-control-panel/
sidebar_label: Build an operator panel
sidebar_position: 6
---

# Build an operator control panel

## Problem

Describe an operator panel as a Fugue `ui::Panel` structure, preview its layout,
and serve a live panel whose widgets read signals and send capability-gated
commands.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `ui` package and `examples/ui-control.fugue` from the repository
  clone. No browser is required for `ui preview`; a browser is needed to
  interact with the served panel.

## Source

The complete runnable panel is `examples/ui-control.fugue`:

```fugue file="examples/ui-control.fugue"
```

## Command

Render a static HTML preview:

```sh
fugue ui preview examples/ui-control.fugue \
  --output /tmp/ui-control.html
```

Serve the live panel on loopback and exit after ten seconds:

```sh
fugue run examples/ui-control.fugue \
  --serve-ui --capability lighting.control --advance 10s \
  --ui-bind 127.0.0.1:8787
```

## Expected output

`ui preview` writes the HTML file and reports its path:

```text
ui: /tmp/ui-control.html
```

The live command prints a loopback URL containing a fresh token, runs in
real-time for ten seconds, and then prints the graph summary:

```text
ui: http://127.0.0.1:8787/?token=<generated-token>
graph: fugue
commits: 1
schedules: 0
last tag: epoch0@0ns.0
outputs:
  level.out = 0.5
  clamped.out = 0.5
effects: none
```

The token value changes on every invocation; open the printed URL in a browser
to use the panel. Both commands exit with status `0`.

## Why it works

- `structure controls: ui::Panel` declares rows, columns and widgets as typed
  data. The slider's `value: "level.out"` reads the `level` signal and its
  `command: "level"` writes back to it through the `lighting.control`
  capability. The indicator reads the committed `clamped.out` signal.
- `signal level: Signal<F64> = 0.5 capability "lighting.control";` declares the
  capability the host must grant before the panel may write the input.
- `--capability lighting.control` grants exactly that command capability to the
  live panel. `--serve-ui` serves the panel at `--ui-bind`; `--advance 10s`
  bounds the real-time run so the recipe command exits on its own.
- `ui preview` renders a static, accessible HTML form of the same panel
  structure without starting the runtime.

See [Packages, validators and native modules](/reference/packages/) for the
bundled `ui` package, [Types and values](/reference/types/) for capability-gated
host inputs, and [Diagnostics and CLI](/reference/diagnostics-cli/) for
`--serve-ui`, `--ui-bind` and `ui preview`.

## Variations

- `examples/ui-panel.fugue` is a minimal panel with a text label, slider, GO
  button and active indicator. Preview it with `ui preview
  examples/ui-panel.fugue --output /tmp/ui-panel.html`.
- `examples/cue-console.fugue` combines a `cue::Player` with an interactive
  panel and grants separate `cue.go`, `cue.nav` and `cue.cancel` capabilities.
  The bundled `cue` package resolves without extra flags.
- Add more rows and columns to group controls, or use indicators to expose
  additional committed signals. Keep sensitive inputs behind their own
  capability names.

## Limits

- The panel is a descriptor over signals and commands; it is not an executable
  graph operator. Keep show logic in operators and modules, and point widgets at
  committed outputs and declared commands.
- A widget command only runs when the host grants its `capability` with
  `--capability`; without it, the write is refused.
- `ui preview` is static and read-only. Use `run --serve-ui` for a live panel.
- The served panel prints a token in its URL and binds to the address given by
  `--ui-bind`; it is intended for local or trusted network use, not as an
  authenticated public service.

## Related

- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: types and values](/reference/types/)
- [Language reference: modules, records, lists and enums](/reference/modules-records/)
- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- Source: `examples/ui-control.fugue`, `examples/ui-panel.fugue`,
  `examples/cue-console.fugue`
