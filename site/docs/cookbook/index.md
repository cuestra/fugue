---
title: Cookbook
slug: /cookbook/
sidebar_label: Cookbook
---

# Cookbook

The cookbook collects task-focused recipes for the implemented Fugue language
and CLI. Each recipe follows the same shape: the problem, prerequisites,
complete source transcluded from the repository examples, the exact command,
verified expected output, why it works, variations and limits.

Every command runs from the source checkout with the Cargo-built CLI, because
prebuilt `fugue` binaries are not available yet. The recipes link to the
language reference for syntax and semantics instead of repeating them.

## Recipes

- [Trigger a sound on presence](/cookbook/trigger-sound-on-presence/) — turn a
  presence sensor into one-shot `audio.player` playback that restarts on
  re-entry.
- [Schedule and cancel a cue sequence](/cookbook/schedule-and-cancel-cue-sequence/)
  — run timed effect actions with `time::Sequence` and cancel pending steps.
- [Hold state across events](/cookbook/hold-state-across-events/) — keep module
  state between events and expose its committed value.
- [Test timing deterministically with virtual time](/cookbook/test-timing-with-virtual-time/)
  — assert effect counts, cancellation, committed values and temporal
  properties without sleeping.
- [Bind simple lights to a venue](/cookbook/bind-simple-lights-to-a-venue/) —
  control dimmer and RGB roles by name, preflight a venue inventory and simulate
  the resolved effects.
- [Build an operator control panel](/cookbook/build-an-operator-control-panel/)
  — declare a `ui::Panel`, render a static preview and serve a live
  capability-gated panel.
- [Add a house validation rule](/cookbook/add-a-house-validation-rule/) — layer
  a source-package validator onto `ui::Panel` and see it reject a panel.
- [Deploy a show to one node](/cookbook/deploy-a-show-to-one-node/) — make
  certificates, build and verify a bundle, deploy it to a standalone node and
  control it.

## Where to go next

- [Tutorial](/tutorial/) builds the presence-triggered thunder project step by
  step.
- [Language reference](/reference/) describes the implemented types, events,
  packages, time model, CLI and diagnostics.
- The canonical runnable files live under `examples/` in the repository; each
  recipe transcludes the file it uses and names it alongside related examples.
