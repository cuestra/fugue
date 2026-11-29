# Fugue standard library

This directory is the source-package home for the Fugue standard library.
`fugue.toml` declares the package and its exported modules. When the current
directory or the source file's directory contains `lib/fugue/std/fugue.toml`, the CLI
loads it automatically, so `import std;` works without a package flag.

For an explicit development override:

```sh
fugue check FILE --package std=lib/fugue/std
```

A directory package is parsed from its declared modules, or from its sorted
`.fugue` files when no module list is supplied. Imported modules are available
as `std::Module`.

Current modules:

* `std::Constant { value: F64 }`
* `std::Identity { value: Signal<F64> }`

Use directives shorten references:

```fugue
import std;
use std::{Constant, Identity as Id};
```

`lib/fugue/std/time` is the source time package. Its `Sequence` module is the
user-facing finite-sequence constructor; it uses elaboration-time `expand` to
unroll steps into per-step `start` handlers and schedules each action relative
to the start event. Starting again cancels the previous invocation, and the
`stop` event cancels pending actions for that instance. `time::Step` is the
source record in `lib/fugue/std/time/sequence.fugue`; it can be constructed
positionally and `=> { ... }` is shorthand for an action block.

Use it after importing the package:

```fugue
import time;

event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [...];
};
```

Manifests declare semver versions and optional dependencies. Run `fugue lock`
to resolve package sources and write `fugue.lock`; use `--locked` in CI or
reproducible runs to require an exact match. More standard modules are next.
