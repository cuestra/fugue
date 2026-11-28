# Fugue standard library

This directory is the first source-package home for the Fugue standard
library. Load it explicitly for now:

```sh
fugue check FILE --package std=lib/std
```

A directory package is parsed as the concatenation of its sorted `.fugue`
files. Imported modules are then available as `std::Module`.

Current modules:

* `std::Constant { value: F64 }`
* `std::Identity { value: Signal<F64> }`

The native `time` package supplies `time::Sequence` and `time::Step`. Manifest
discovery, version pinning and more standard modules are next.
