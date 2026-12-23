# Releasing Fugue crates

Fugue publishes its command-line install crate as **`fugue-lang`** (the binary
is `fugue`), together with the workspace library crates. Every other workspace
package is published under the **`fugue-lang-*`** namespace (for example
`fugue-lang-ir`, `fugue-lang-host` and `fugue-lang-stdlib`). Existing Rust
library/import names such as `fugue_ir`, `fugue_sdk` and `fugue_host` are kept
unchanged through explicit `[lib]` names and workspace dependency aliases.

## Packaging layout

- `fugue-lang` (in `crates/fugue-lang/`) installs the `fugue` binary.
- `fugue-lang-stdlib` (in `lib/`) embeds the source packages under `lib/fugue`,
  so an installed binary resolves `std`, `time`, `presence`, `lighting`,
  `venue`, `ui`, `check`, `script`, `timeline`, `cue`, `rehearsal` and `spatial`
  without a repository checkout.
- All internal libraries publish as `fugue-lang-*` packages (for example
  `fugue-lang-compiler`, `fugue-lang-runtime`, `fugue-lang-media` and
  `fugue-lang-ui-web`). Workspace dependency keys keep the short `fugue-*`
  aliases so Cargo resolves the packages through their `package = "fugue-lang-*"`
  entries.
- All workspace crates are versioned together through `[workspace.package]`.
  Internal dependencies carry their version alongside their workspace path so
  Cargo can replace paths with crates.io versions when packaging.

## Versioning

The current release line is `0.1.0`. Before a release, update the version in
both places in the root `Cargo.toml`:

- `[workspace.package].version`
- every internal `[workspace.dependencies]` entry with `version = "..."`

Then run `cargo check --workspace` to refresh `Cargo.lock` (including the
`fugue-lang-*` package names). The tag `vX.Y.Z` must match the `fugue-lang`
package version; the publish workflow rejects mismatches.

## Local checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo publish --workspace --dry-run --locked
```

`cargo publish --workspace` publishes in dependency order and skips nothing:
every workspace crate is currently publishable. If a crate is later marked
`publish = false`, exclude it from the workspace package/publish commands or
ensure no publishable crate depends on it.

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

After the first version of every workspace crate exists on crates.io, configure
Trusted Publishing for each `fugue-lang` / `fugue-lang-*` crate in its crates.io
settings:

- GitHub repository: `cuestra/fugue`
- Workflow: `.github/workflows/publish.yml`
- Environment: `crates-io`

The workflow already requests `id-token: write` and uses
`rust-lang/crates-io-auth-action@v1` when `CARGO_REGISTRY_TOKEN` is unset. Once
all crates are configured, delete the `CARGO_REGISTRY_TOKEN` secret; the next
tag or `publish=true` run will authenticate with short-lived OIDC credentials.

## Post-release check

```sh
scripts/smoke-install.sh 0.1.0
```

The script retries while the crates.io index catches up, verifies
`fugue --version`, and runs `fugue check`, `fugue test` and `fugue run --virtual`
on a show importing the bundled `presence` package from outside the repository.
