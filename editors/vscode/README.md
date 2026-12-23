# Fugue for VS Code

A minimal VS Code client for `fugue lsp`. It provides compiler diagnostics and
whole-document formatting for `.fugue` files.

## Build and run

1. Build the language server:

   ```sh
   cargo build -p fugue-lang --bin fugue
   ```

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
  "fugue.serverPath": "/home/me/src/fugue/target/debug/fugue",
  "fugue.serverArgs": ["--package-root", "/home/me/src/fugue/lib/fugue/std"]
}
```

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
