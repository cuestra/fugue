# Fugue source libraries

This directory is the single root for the repository's Fugue source packages:

* `std/` — foundational signal and time vocabulary;
* `std/time/` — the `time::Sequence` package;
* `spatial/` — scene records, transforms, aim and fixture semantics;
* `lighting/` — fixture profiles, patches and the typed GDTF adapter.

`std`, `time`, `spatial` and `lighting` remain independent packages with their
own manifests, names and versions. The loader discovers manifested package
directories beneath `lib/fugue`; `--package-root lib` also works for nested
packages. The repository `fugue.lock` records the resolved source paths.
