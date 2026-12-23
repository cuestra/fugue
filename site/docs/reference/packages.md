---
title: Packages, validators and native modules
slug: /reference/packages/
sidebar_label: Packages and native modules
sidebar_position: 8
---

# Packages, validators and native modules

Source packages extend Fugue without changing the compiler. This page covers
imports, `fugue.toml`, dependency locks, package validators, nested native
crates and the packages bundled with the CLI.

## Imports and `use`

`import package;` makes a source package's modules available under its package
name. `use` shortens module, record and enum names.

```fugue
import presence;
import time;
use time::{Sequence, Step};

signal sensor: Signal<F64> = 0.0;
let room = presence::Presence {
    sensor: sensor;
    threshold: 0.5;
    hold: 500ms;
    initially_present: false;
};
let fixture = demo.command();

event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(2s);
let cue = Sequence {
    start: start;
    stop: stop;
    steps: [
        Step {
            at: 1s;
            action: => {
                fixture.set(level: 0.5);
            };
        },
    ];
};
```

Supported `use` forms are:

- `use package::Module;` — import one module or record name
- `use package::{Module, Other as Alias};` — import several names, with aliases
- `use package::*;` — import all module and record names in the package

Duplicate aliases and unknown targets are diagnosed during resolution. An
unqualified name must resolve uniquely once the program's declarations and
explicit package imports are considered.

## Package discovery

The resolver discovers directory packages from `lib/fugue` under the source
file's directory and the working directory. The CLI also embeds the standard
packages from `lib/fugue`, so they resolve without a repository checkout. It
also uses:

| Option | Effect |
| --- | --- |
| `--package-root DIR` | Scan `DIR` for package directories with `fugue.toml`; may be repeated |
| `--package NAME=DIR` | Load one directory package explicitly under `NAME` |
| `--package NAME=FILE` | Load one single-file package under `NAME` |
| `--lockfile PATH` | Select a lock file other than the default `fugue.lock` |
| `--locked` | Require the selected lock to match exactly |

Package names must be unique within one compilation. An explicit `--package`
override replaces the discovered package of the same name.

## `fugue.toml`

A source package has a `fugue.toml` manifest and one or more `.fugue` files:

```toml
[package]
name = "house"
version = "0.1.0"
language = "0.4"
description = "Example house rule validator for UI panels"

[exports]
modules = ["rules"]
```

- `[package]` declares `name`, semantic `version` and optional descriptive
  metadata including `language`.
- `[exports].modules` names the exported modules. When the list is absent, the
  package loader uses its sorted `.fugue` files.
- `[dependencies]` declares semantic-version requirements for other packages:

```toml
[dependencies]
std = "0.1.0"
```

A plain version is a caret requirement; `=0.1.0` pins exactly. Every dependency
must resolve to a discovered package whose version satisfies it. The current
resolver keeps one active version per package name.

## Lock files

`fugue lock FILE` resolves the discovered packages and writes `fugue.lock` next
to the source file (or to `--lockfile PATH`). The lock records exact package
names, versions, relative source paths, dependencies and native module entries.
A lock with native entries uses `lock_version = 2`.

```toml
lock_version = 1
native = []

[[package]]
dependencies = []
name = "presence"
source = "lib/fugue/presence"
version = "0.1.0"
```

`--locked` requires the lock to exist and match exactly. A stale or missing
lock reports a package diagnostic and tells the caller to run `fugue lock`.
`fugue packages FILE` reports the resolved package set and lock state.

## Bundled packages

These packages are bundled with the CLI and use the same source-package
mechanism as user packages:

| Package | Exports and purpose |
| --- | --- |
| `std` | `Constant`, `Identity` signal helpers |
| `time` | `Sequence` and `Step` for relative scheduled actions |
| `presence` | `Presence`: sensor level to `enter`/`leave` events and `present` signal |
| `lighting` | Fixture profiles, patches, fixtures, role-bound dimmable/RGB lights and lighting validators |
| `spatial` | Spatial records, transforms, aim modules, scene validation and moving-head simulation |
| `venue` | Venue inventory, production roles, deployment bindings, resolution and observed comparison |
| `ui` | `Panel`, `Row`, `Column`, `Widget` descriptors and the UI panel validator |
| `cue` | `Cue`, `CueList` and the interactive `Player` state machine |
| `timeline` | Timeline records and the `Player` wrapper over `time::Sequence` |
| `script` | Script/projection records, score validation and reconciliation functions |
| `rehearsal` | Rehearsal entry presets and reconciliation records/functions |
| `check` | Read-only validation context records (`Descriptor`, `GraphSummary`, `Diagnostic`, and summary entries) |

`time::after`, `time::every`, `host::event`, `audio.player`, `math.*` and the
`demo.*` operators are built-in registry entries rather than source packages.
Use `fugue registry` to list the registry's operators, actions and asset kinds.

## Package validators

A package can declare domain validators in `fugue.toml`:

```toml
[package]
name = "house"
version = "0.1.0"
language = "0.4"
description = "Example house rules"

[exports]
modules = ["rules"]

[[validators]]
name = "house.panel-title"
schema = "ui::Panel"
function = "validate_house_panel"
order = 40
```

A graph-wide validator omits `schema`:

```toml
[[validators]]
name = "house.graph"
function = "validate_graph"
```

Each entry has:

- a unique `name`
- a package-local pure `function`
- an optional `order` (default `100`; ascending, then package name and
  declaration order)
- an optional `schema` naming the structure record to validate; omit it for a
  graph-wide validator
- an optional `asset` naming an asset kind whose prepared records are passed to
  the validator

A schema validator receives the typed descriptor payload, the structure's
typed schema value and the read-only `check::GraphSummary`; when `asset` is
declared it also receives prepared asset records. A graph-wide validator
receives `check::GraphSummary` (and asset records when declared). Validators
return `List<check::Diagnostic>`:

```fugue
// The validator function lives in the package's exported source module.
// This is the shape of its signature and return value.
fn validate_graph(graph: check::GraphSummary) -> List<check::Diagnostic> {
    [
        check::Diagnostic {
            code: "E_HOUSE_RULE";
            message: "house validator saw graph `" + graph.name + "`";
        },
    ]
}
```

`check::Diagnostic` fields are `code: String`, `message: String` and
`target: String = ""`. A target such as `structure:<id>`, `asset:<name>`,
`operator:<id>` or `edge:<id>` asks the host to attach that item's source
location; an empty or unresolved target falls back to the structure or asset
being validated, or to the validator declaration. Validators cannot mutate the
graph, access files, clocks or devices, or suppress core IR validation. A
missing function, signature mismatch, malformed result or exhausted evaluation
budget fails closed.

Select an additional or replacement validator package with `--package` (or let
`--package-root` discover it) and run `fugue check`. If a package lock already
exists and does not include a newly selected package, run `fugue lock` to update
it.

## Native modules and Cargo hosts

A package can require statically linked native modules declared in its
manifest:

```toml
[package]
name = "semver_rules"
version = "0.1.0"
description = "Example Cargo-backed native package"

[exports]
modules = ["rules"]

[native]
semver_ext = { crate = "fugue-semver-native", version = "^0.1" }
```

- Native modules register operators, actions, asset kinds and native pure
  functions with the host. Cargo remains the resolver and builder for Rust
  dependencies; a package's `[native]` entry names the crate and version
  requirement.
- A host composes modules with `fugue_host::Host` and `.with_module(...)`;
  `fugue host new DIR` scaffolds a project binary using the standard host
  command surface.
- Before compilation or execution, the host checks required module names,
  semantic versions and interface digests against the linked modules. A
  missing or mismatched module fails closed (`E_NATIVE_MODULE_MISSING`,
  `E_NATIVE_MODULE_VERSION`). The lock records linked native entries and their
  interface digests.
- Native functions have qualified names, exact signatures, declared bounds and
  an interface digest. They are host-only by default and must be opted into the
  reactive profile before use in lifted operators or handler expressions.
- Native modules are trusted host code; the core language does not sandbox
  them. Native package artifact registries and discovery across multiple
  installed versions are not yet implemented.

See [Diagnostics and CLI](/reference/diagnostics-cli/) for the package and
deployment commands, and [Language status](/reference/status/) for the current
not-yet-supported boundaries.
