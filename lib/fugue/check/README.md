# Fugue check package

The `check` package defines the read-only context records shared by package
validators and the host validator runner:

* `Diagnostic { code, message, target }` — the only value a validator returns;
  `target` is optional and defaults to empty. A target of `structure:<id>`,
  `asset:<name>`, `operator:<id>` or `edge:<id>` asks the host to attach that
  item's source location. An empty or unresolved target falls back to the
  structure or asset being validated, or to the validator declaration for a
  graph-wide validator; unresolved targets never change the code or message;
* `Descriptor { id, schema }` — identity of the schema structure being checked;
* `Structure`, `Operator`, `Port` and `Asset` — read-only graph summary entries;
* `GraphSummary` — the complete immutable projection passed to every validator;
* `GraphSummary` includes structures, operators, ports, inputs, exports and
  declared assets.

Validators are declared in package manifests (`[[validators]]`) and receive the
typed descriptor payload plus `GraphSummary` (and prepared typed asset records
when `asset = "..."` is set). They cannot access files, clocks, devices or
mutable graph state; the host checks signatures and budgets once per package
snapshot. See `docs/LANGUAGE_SPEC.md` §14.5 for the manifest and signature
contract.
