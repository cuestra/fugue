# Fugue standard library

This directory is the source-package home for the Fugue standard library.
`fugue.toml` declares the package and its exported modules. When the current
directory or the source file's directory contains `lib/std/fugue.toml`, the CLI
loads it automatically, so `import std;` works without a package flag.

For an explicit development override:

```sh
fugue check FILE --package std=lib/std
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

`lib/std/time` is the source time package. Its `Sequence` module is the
user-facing finite-sequence constructor; it uses elaboration-time `expand` to
unroll steps and the core `time::Schedule` constructor to record each action.
`time::Step` is a source record in `lib/std/time/sequence.fugue`.
Use it after importing the package:

```fugue
import time;
let look = time::Sequence { steps: [...] };
```

Manifest discovery, version pinning and more standard modules are next.
