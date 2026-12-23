# Releasing Fugue crates

Fugue publishes **five** crates to crates.io:

- **`fugue-lang`** — the `fugue` binary, reusable command host, tooling, MCP and
  benchmark modules.
- **`fugue-lang-core`** — the language IR, pure evaluator, SDK, compiler,
  runtime, clocks, distributed layer, I/O, media, bundle and demo engine.
- **`fugue-lang-library`** — the bundled `lib/fugue` source packages and the
  GDTF, lighting, scene, simulation, presence, UI, venue, validator, script and
  rehearsal libraries.
- **`fugue-lang-viz`** — the Bevy-backed read-only viewport.
- **`fugue-lang-derive`** — the `FugueValue` derive proc macro.

`fugue-lang-derive` must remain a separate proc-macro crate. The CLI crate
depends on the other four in this order during publishing:

`fugue-lang-derive` → `fugue-lang-core` → `fugue-lang-library` → `fugue-lang-viz` → `fugue-lang`

## Packaging layout

- `fugue-lang` (in `crates/fugue-lang/`) installs the `fugue` binary and
  re-exports the host API.
- `fugue-lang-core` (in `crates/fugue-lang-core/`) exposes `ir`, `pure`, `sdk`,
  `compiler`, `runtime`, `clock`, `dist`, `io`, `media`, `bundle`, `demo` and
  `spatial` modules. Its `cpal-backend` feature forwards to the optional CPAL
  media backend.
- `fugue-lang-library` (in `lib/`) embeds the source packages under `lib/fugue`,
  so an installed binary resolves `std`, `time`, `presence`, `lighting`,
  `venue`, `ui`, `check`, `script`, `timeline`, `cue`, `rehearsal` and `spatial`
  without a repository checkout.
- `fugue-lang-viz` (in `crates/fugue-lang-viz/`) owns the Bevy viewport.
- All five crates are versioned together through `[workspace.package]`.
  Internal dependencies carry their version alongside their workspace path so
  Cargo can replace paths with crates.io versions when packaging.

## Versioning

The current release line is `0.1.1`. Note that `fugue-lang-derive 0.1.0` was published before the five-crate consolidation; use `0.1.1` for the consolidated release. Before a release, update the version in
both places in the root `Cargo.toml`:

- `[workspace.package].version`
- every internal `[workspace.dependencies]` entry with `version = "..."`

Then run `cargo check --workspace` to refresh `Cargo.lock`. The tag `vX.Y.Z`
must match the `fugue-lang` package version; the publish workflow rejects
mismatches.

## Local checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo publish --workspace --dry-run --locked
```

`cargo publish --workspace` publishes the five crates in dependency order.

## Publishing from GitHub Actions

`.github/workflows/publish.yml` runs on annotated/lightweight tags matching
`v*`, and can be run manually with `workflow_dispatch`:

- `publish=false` (the default) runs formatting, clippy, the workspace tests,
  the tag/version check and `cargo publish --workspace --dry-run --locked`.
- `publish=true` or a matching tag pushes publishes the workspace crates and
  runs `scripts/smoke-install.sh VERSION`, which installs `fugue-lang` from
  crates.io into a clean temporary directory and checks/tests a show that uses
  bundled packages.

### Bootstrap token

For the first release, add a crates.io API token as the repository secret
`CARGO_REGISTRY_TOKEN` (prefer a scoped token limited to publishing the Fugue
crates). The workflow uses that secret when present. The `crates-io` GitHub
environment can be protected with required reviewers if manual approval is
wanted before upload.

### Switch to crates.io Trusted Publishing

After the first version of all five crates exists on crates.io, configure
Trusted Publishing for each crate in its crates.io settings:

- GitHub repository: `cuestra/fugue`
- Workflow: `.github/workflows/publish.yml`
- Environment: `crates-io`

The workflow already requests `id-token: write` and uses
`rust-lang/crates-io-auth-action@v1` when `CARGO_REGISTRY_TOKEN` is unset. Once
all five crates are configured, delete the `CARGO_REGISTRY_TOKEN` secret; the
next tag or `publish=true` run will authenticate with short-lived OIDC
credentials.

## Post-release check

```sh
scripts/smoke-install.sh 0.1.1
```

The script retries while the crates.io index catches up, verifies
`fugue --version`, and runs `fugue check`, `fugue test` and `fugue run --virtual`
on a show importing the bundled `presence` package from outside the repository.
