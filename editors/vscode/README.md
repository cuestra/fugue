# Fugue for VS Code

A minimal VS Code client for `fugue lsp`. It provides compiler diagnostics and
whole-document formatting for `.fugue` files.

## Build and run

1. Install the CLI with `cargo install fugue-lang` (Rust 1.97.1 or newer).
   Contributors building the language server from a source checkout can instead
   run `cargo build -p fugue-lang --bin fugue --locked`.

2. Install the extension dependencies:

   ```sh
   cd editors/vscode
   npm install
   ```

3. Open `editors/vscode` in VS Code and press `F5` to launch an Extension
   Development Host. Open a `.fugue` file.

`fugue` must be on `PATH`, or set `fugue.serverPath` to the absolute binary path.
Use `fugue.serverArgs` to pass package options, for example:

```json
{
  "fugue.serverPath": "/home/me/.cargo/bin/fugue",
  "fugue.serverArgs": ["--package-root", "packages"]
}
```

Bundled source packages are embedded in the CLI; `--package-root` is only
needed for your own package directories.

## Supported features

- syntax highlighting for `.fugue` files;
- compile errors and warnings as editor diagnostics;
- whole-document formatting;
- completion for keywords, registered operators and package modules;
- hover for operators and packages;
- local declaration go-to-definition;
- document symbols;
- standard LSP document synchronization for open, change, save and close.

Workspace symbols, package-module go-to-definition, rename and incremental sync
are not implemented yet.
