# Fugue

Fugue is a Rust-native language and runtime for time-aware, heterogeneous
dataflow: show control, installations, audio, lighting, spatial scenes and
device orchestration.

**Documentation:** <https://fugue.cuestra.io> ·
[Tutorial](https://fugue.cuestra.io/tutorial/) ·
[Language reference](https://fugue.cuestra.io/reference/) ·
[Cookbook](https://fugue.cuestra.io/cookbook/) ·
[Source](https://github.com/cuestra/fugue)

> **Early preview (0.1.1).** The public documentation covers the implemented
> language subset. The design drafts under [`docs/`](docs/) describe a broader
> language and are not all shipped.

## What it does

- **Declarative source language.** Write graphs, signals, events, handlers,
  modules, packages, tests and deployment structure in `.fugue` files. A
  span-preserving parser, resolver, validator and formatter produce stable
  diagnostics, with `fugue lsp` for editor tooling.
- **Time-aware runtime.** Logical tags, virtual time, scheduled sequences,
  resumable execution and recorded-cause replay make cue timing deterministic
  and testable without wall-clock sleeps.
- **Distributed control.** Placement plans, latest edges, authenticated QUIC,
  coordinator/node transactions, coordinated playback and deterministic failure
  scenarios. Bundles and node commands deploy and control a one-node show.
- **Show and installation libraries.** Bundled source packages for presence,
  sequences, GDTF lighting, venue preflight, spatial scenes, UI panels, cues,
  timelines, scripts and rehearsal, plus an audio asset store, graph audio
  player, OSC and sACN effect transports.
- **Rust-native hosts.** Use the `fugue` CLI or embed the reusable host crates,
  add Cargo-backed native modules and generate a project with `fugue host new`.

## Install

Rust 1.97.1 or newer is required. Install the CLI from crates.io:

```sh
cargo install fugue-lang
```

For graph audio on a real output device, include the CPAL backend:

```sh
cargo install fugue-lang --features cpal-backend
```

On Linux the CPAL build needs ALSA development headers and `pkg-config`. The
installed binary includes the bundled `std`, `time`, `presence`, `lighting`,
`venue`, `ui` and other source packages, so no repository checkout is needed.

To build from source instead:

```sh
cargo build -p fugue-lang --bin fugue --locked
cargo run -q -p fugue-lang --bin fugue -- --version
```

## Quickstart

Create `show.fugue`:

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);

test "clamping commits the bounded value" using virtual {
    emit level = 2.0;
    assert clamped.out == 1.0;
}
```

Check, run in virtual time and test it:

```sh
fugue check show.fugue
fugue run show.fugue --input level=2.0 --virtual
fugue test show.fugue
```

`fugue run` is real-time by default; `--virtual` advances the schedule instantly
and does not open devices. The [tutorial](https://fugue.cuestra.io/tutorial/)
builds a complete presence-triggered thunder cue with audio, events, sequences
and virtual-time tests.

## Documentation

- [Tutorial](https://fugue.cuestra.io/tutorial/) — step-by-step path from a
  first program to a tested show.
- [Language reference](https://fugue.cuestra.io/reference/) — implemented
  syntax, types, events, packages, time and testing.
- [Cookbook](https://fugue.cuestra.io/cookbook/) — runnable recipes for audio,
  lighting and venues, operator panels, validation and deployment.
- [Examples](examples/README.md) — canonical `.fugue` programs and assets in
  this repository.
- [Language status](https://fugue.cuestra.io/reference/status/) — current
  boundaries and unsupported constructs.
- Deployment — the [single-node cookbook
  recipe](https://fugue.cuestra.io/cookbook/deploy-a-show-to-one-node/) and
  [`docs/DEPLOYMENT.md`](docs/DEPLOYMENT.md).

## Status and limits

Fugue is an early preview. The current release implements a deliberately bounded
surface; see [Language status](https://fugue.cuestra.io/reference/status/) for
the exact list. In particular:

- The text frontend covers scalar signals and events, modules, records, enums,
  handlers, packages, validators and virtual-time tests. Some syntax in the
  design drafts under `docs/` is not implemented.
- Graph audio is an asset-backed `audio.player` path with offline and CPAL
  output, not a general stream/DSP graph. Video is not implemented; spatial
  scenes have a read-only Bevy viewport with SVG/HTML export.
- Lighting supports GDTF profiles, role-bound fixtures and sACN output; full
  GDTF/MVR interchange and measured hardware feedback are deferred.
- Distributed control covers placement, latest edges, QUIC transport,
  coordinated playback and replay; link-drop resume, per-edge queue lowering and
  coordinator failover remain deferred.
- Deployment packages and controls one-node bundles. Canonical graph artifact
  serialization, multi-node deployment and the Downstage script commands
  (`.ds` assets) are not implemented.

## Repository and contributing

The workspace lives under `crates/` and `lib/`, with runnable programs in
`examples/`, the Docusaurus docs site in `site/`, and design and release records
in `docs/`. It publishes five crates:

- `fugue-lang` — the `fugue` CLI binary, reusable host, tooling, MCP and bench.
- `fugue-lang-core` — IR, pure evaluator, compiler, runtime, clocks, distributed
  layer, I/O, media, bundles and spatial support.
- `fugue-lang-library` — bundled `lib/fugue` source packages and domain
  libraries.
- `fugue-lang-viz` — Bevy-backed read-only scene viewport.
- `fugue-lang-derive` — `FugueValue` derive macro.

Run the workspace checks from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

Deeper contributor guides: [`site/README.md`](site/README.md) for the docs site
and its checks, [`docs/CLI.md`](docs/CLI.md) for the CLI and language
implementation record, [`docs/DISTRIBUTED.md`](docs/DISTRIBUTED.md) for bundles
and deployment, and [`docs/RELEASING.md`](docs/RELEASING.md) for publishing the
crates.

Contributions are welcome: open an issue or pull request on
<https://github.com/cuestra/fugue>.

## License

Fugue is available under either the MIT license or the Apache License 2.0, at
your option (`MIT OR Apache-2.0`), as declared in [`Cargo.toml`](Cargo.toml).
