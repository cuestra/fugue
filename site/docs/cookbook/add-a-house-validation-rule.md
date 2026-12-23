---
title: Add a house validation rule
slug: /cookbook/add-a-house-validation-rule/
sidebar_label: Add a house validation rule
sidebar_position: 7
---

# Add a house validation rule

## Problem

Add a venue or production house rule to the stock `ui::Panel` validation without
rebuilding the compiler or host, then see it reject a panel that the stock
validator accepts.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `ui` and `check` source packages, and the example package under
  `examples/house-rules/` from the repository clone.

## Source

The house package manifest, `examples/house-rules/fugue.toml`:

```toml file="examples/house-rules/fugue.toml"
```

The validator function, `examples/house-rules/rules.fugue`:

```fugue file="examples/house-rules/rules.fugue"
```

The panel under test, `examples/house-rule.fugue`:

```fugue file="examples/house-rule.fugue"
```

## Command

First confirm that the stock `ui` package accepts the panel:

```sh
fugue check examples/house-rule.fugue
```

The repository root `fugue.lock` does not include the example `house` package.
Select the house package with its own temporary lock so the repository's lock
is not changed:

```sh
fugue lock examples/house-rule.fugue \
  --package house=examples/house-rules \
  --lockfile /tmp/fugue-house.lock
fugue check examples/house-rule.fugue \
  --package house=examples/house-rules \
  --lockfile /tmp/fugue-house.lock
```

## Expected output

The stock check prints nothing and exits with status `0`.

The temporary lock command prints:

```text
locked: /tmp/fugue-house.lock
```

The house check fails with status `1` and points at the panel structure:

```text
error[E_HOUSE_PANEL_TITLE]: house panels need a non-empty title
  --> examples/house-rule.fugue:11:1
   |
 11 | structure controls: ui::Panel = ui::Panel {
   | ^
```

## Why it works

- `examples/house-rules/fugue.toml` declares a source package named `house` and a
  `[[validators]]` entry named `house.panel-title`. It targets the `ui::Panel`
  schema and names the pure function `validate_house_panel`, with order `40`.
- `rules.fugue` receives the typed descriptor, the `ui::Panel` value and a
  read-only `check::GraphSummary`, and returns `List<check::Diagnostic>`. When
  `string.trim(panel.title)` is empty it returns `E_HOUSE_PANEL_TITLE` with a
  target of `structure:<id>`, which lets the host attach the structure's source
  span.
- `fugue check` runs core IR validation first, then package validators. The
  stock `ui` validator accepts the panel; adding `--package
  house=examples/house-rules` layers the house validator on top.
- The explicit `--package` selection is missing from the repository's existing
  `fugue.lock`, so the recipe writes a temporary lock with `fugue lock
  --lockfile` and passes the same `--lockfile` to `check`. This keeps the
  repository lockfile untouched and is reproducible on a fresh clone.

See [Packages, validators and native modules](/reference/packages/) for package
manifests, lock files, validator signatures and diagnostic targets, and
[Diagnostics and CLI](/reference/diagnostics-cli/) for `fugue lock`, `fugue
check` and `--package` options.

## Variations

- Give the panel a non-empty title (for example `title: "House Controls";`) and
  rerun the house check; the validator returns an empty diagnostic list and the
  command exits `0`.
- Set `schema` to a different structure record, or omit it for a graph-wide
  validator that receives `check::GraphSummary`.
- Use `--package-root` instead of `--package` when the package directory is
  discovered automatically, but update or select a lock that includes it.
- Set `--deny-warnings` on a check when warnings should fail the command too.

## Limits

- Validators are pure functions. They cannot mutate the graph, read files, use
  clocks or devices, or suppress core IR validation.
- A missing validator function, signature mismatch, malformed result or
  exhausted evaluation budget fails closed.
- The selected package must be discoverable and present in the selected lock.
  If a package is newly selected and the existing lock is missing it, run
  `fugue lock` (or use a separate `--lockfile` as above) rather than editing
  the lock by hand.
- `examples/house-rule.fugue` is intentionally invalid for the house package;
  it is a demonstration fixture, not a production panel.

## Related

- [Language reference: packages, validators and native modules](/reference/packages/)
- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- [Language reference: modules, records, lists and enums](/reference/modules-records/)
- [Language reference: events, handlers, actions and state](/reference/events-handlers/)
- [Language reference: language status](/reference/status/)
- Source: `examples/house-rule.fugue`, `examples/house-rules/fugue.toml`,
  `examples/house-rules/rules.fugue`
