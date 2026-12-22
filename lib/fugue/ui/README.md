# Fugue UI package

This package defines the first browser UI descriptor vocabulary:

* `ui::Panel` — a titled panel with rows;
* `ui::Row` and `ui::Column` — simple layout containers;
* `ui::Widget` — Text, Button, Slider, Toggle or Indicator according to its
  `kind`, with an optional property binding (`value`) and command/capability.

Panels are elaboration-time records and `structure` values. The browser and
headless UI runtimes render and interact with the descriptor; they do not
change the graph or its revision. `ui::validation` declares the `ui.panel`
validator for unique IDs, widget kinds, slider ranges and interactive
command/capability metadata. Use `import ui;` and construct
`structure controls: ui::Panel = ui::Panel { ... };`.
