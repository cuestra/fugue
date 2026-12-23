---
title: Diagnostics and CLI
slug: /reference/diagnostics-cli/
sidebar_label: Diagnostics and CLI
sidebar_position: 10
---

# Diagnostics and CLI

The CLI is the process boundary over the compiler, validators, simulator,
runtime, platform hosts and deployment commands. This page summarizes the
diagnostic formats, commands, shared options and exit codes.

## Diagnostic output

Text diagnostics use a stable code, message and source location when known:

```text
error[E_UNKNOWN_OPERATOR]: cannot resolve operator `missing.op`: no registered operator has kind `missing.op`
  --> show.fugue:2:9
   |
 2 | let y = missing.op(x);
   |         ^^^^^^^^^^
```

`fugue check --json` reports an object with `ok` and a `diagnostics` array:

```json
{
  "ok": false,
  "diagnostics": [
    {
      "severity": "error",
      "code": "E_UNSUPPORTED_EXPRESSION",
      "message": "this expression is not lowered in v1",
      "location": {
        "file": "show.fugue",
        "line": 2,
        "column": 29,
        "end_line": 2,
        "end_column": 40
      }
    }
  ]
}
```

- Locations are 1-based; `end_line` and `end_column` are exclusive. A
  diagnostic without a known location omits `location` or sets it to `null`.
- Compiler, planner, runtime and validator diagnostics share this shape.
  Package manifest and lockfile diagnostics include file/location information
  when the relevant entry is known.
- `fugue run --json` returns a machine-readable report with fields including
  `graph`, `commits`, `schedules`, `last_tag`, `outputs`, `effects` and
  `diagnostics`. Output entries identify an `endpoint` and `value`; effects
  include their tag, operator, label and payload.
- `fugue test --json` returns `{passed, failed, tests}`; each test entry
  includes its name, kind, status, source span and, on failure, a message and
  trace excerpt.
- `--deny-warnings` turns warnings into a failing check. Without it, warnings
  do not change exit code `0`.

### Diagnostic families

| Family | Examples and meaning |
| --- | --- |
| Lexical and syntax | `E_LEX`, `E_PARSE`; invalid token/string/number or unexpected/missing syntax |
| Duplicates | `E_DUPLICATE_*`; duplicate bindings, nodes, clocks, operators, arguments or assets |
| Names and graph shape | `E_UNKNOWN_*`, `E_MULTIPLE_PRODUCERS`, `E_CYCLE`, `E_UNKNOWN_PORT` |
| Types and arguments | `E_TYPE_*`, `E_ARGUMENT_ORDER`, `E_EVENT_TYPE`, `E_UNSUPPORTED_TYPE` |
| Unsupported lowering | `E_UNSUPPORTED_*`, including `E_UNSUPPORTED_UNIT`, `E_UNSUPPORTED_DEPLOY`, `E_UNSUPPORTED_EXPRESSION`, `E_UNSUPPORTED_ASSET_KIND`, `E_UNSUPPORTED_HANDLER_ACTION` |
| Pure evaluation | `E_PURE_UNKNOWN`, `E_PURE_TYPE`, `E_PURE_BRANCH`, `E_PURE_FIELD`, `E_PURE_CALL`, `E_PURE_EFFECT`, `E_PURE_LITERAL`, `E_PURE_RECURSION`, `E_PURE_OPTION`, `E_PURE_RESULT`, `E_PURE_MATCH`, `E_PURE_ARITHMETIC`, `E_PURE_BUDGET` |
| Packages and native modules | `E_PACKAGE`, `E_NATIVE_MODULE_MISSING`, `E_NATIVE_MODULE_VERSION` |
| Validators | `E_VALIDATOR_DUPLICATE`, `E_VALIDATOR_MISSING`, `E_VALIDATOR_SIGNATURE`, `E_VALIDATOR_VALUE`, `E_VALIDATOR_RESULT`, `E_VALIDATOR_POLICY`, `E_VALIDATOR_ASSET` |

Parser recovery collects multiple syntax errors at statement, member and block
boundaries for editor features; a lexical error stops immediately. Files with
syntax errors are not lowered, so parse errors are not mixed with semantic
cascade diagnostics. Valid syntax outside the implemented subset fails with a
specific diagnostic instead.

## Shared CLI options

| Option | Meaning |
| --- | --- |
| `FILE` | Source path; `-` reads source from stdin where supported |
| `--package NAME=FILE` or `--package NAME=DIR` | Load a source package explicitly |
| `--package-root DIR` | Scan a directory for package directories |
| `--lockfile PATH` | Use a non-default package lock file |
| `--locked` | Require the selected lock file to match exactly |
| `--registry demo` | Select the built-in demo registry (the default) |
| `--json` | Emit machine-readable output where supported |
| `--deny-warnings` | Fail `check` on warnings |
| `--asset-root DIR` | Override the asset root used by asset-aware checks and hosts |

`run` and `sim` add execution options:

- `--input NAME=VALUE` (repeatable) seeds a host input; `NAME` may be an input
  operator name or an endpoint such as `level.out`.
- `--capability NAME` (repeatable) grants a host input/event capability
  declared by the source.
- `--advance DURATION` bounds the logical end time; `--virtual` executes
  without wall-clock sleeping; `--realtime` selects real-time execution.
- `--sacn HOST:PORT` and `--osc HOST:PORT` transmit recorded effects;
  `--venue FILE` and `--deployment FILE` resolve role-bound bindings;
  `--audio FILE` and `--audio-gain GAIN` configure the sidecar audio fallback.
- `--serve-ui`, `--ui-bind HOST:PORT` serve a panel from a `ui::Panel`
  structure. `--asset-root`, `--package`, `--package-root`, `--lockfile`,
  `--locked` and `--json` are accepted as above.

## Command reference

### Inspect, validate and package

| Command | What it does |
| --- | --- |
| `fugue check FILE ...` | Parse, resolve, lower, validate the core graph and run package validators; prints diagnostics |
| `fugue test FILE...` | Run pure and virtual-time tests; supports `--filter NAME` and `--json` |
| `fugue fmt FILE [--check]` | Format a `.fugue` file in place, or report whether it is formatted with `--check` |
| `fugue lock FILE ...` | Resolve packages and write `fugue.lock` |
| `fugue packages FILE ...` | Report the resolved package set and lock state |
| `fugue registry [--json]` | List registry operators, actions and asset kinds |
| `fugue inspect FILE ...` | Print a graph summary and deployment-plan revision |
| `fugue build FILE ...` | Build and inspect the deployment plan; `--json` prints a summary |
| `fugue preflight FILE --venue FILE ...` | Validate a production against a venue and optional deployment/observed snapshot |
| `fugue host new DIR ...` | Generate a Cargo host project for a custom host binary |

### Execute and present

| Command | What it does |
| --- | --- |
| `fugue run FILE ...` | Compile and execute locally; real-time by default, `--virtual` for instant deterministic runs |
| `fugue sim FILE ...` | Run with virtual time and built-in virtual spatial devices; emits sACN only when `--sacn` is given |
| `fugue viz FILE [--output PATH]` | Open a read-only Bevy scene or export an SVG/HTML scene |
| `fugue ui preview FILE --output PATH` | Render a static, accessible HTML preview of a `ui::Panel` structure |
| `fugue lsp ...` | Run the language server over stdio for diagnostics, formatting, completion, hover, definitions and symbols |

### Deploy

Deployment is implemented for one-node bundles:

| Command | What it does |
| --- | --- |
| `fugue bundle build FILE --out PATH ...` | Package source, packages, assets, venue/deployment documents, lock, native requirements and validators into a deterministic bundle with BLAKE3 digests |
| `fugue bundle verify BUNDLE [--json]` | Verify manifest fields, path safety, limits, digests and content hash without a node |
| `fugue node serve --config FILE` | Run a long-lived deployment node from static TLS and trust configuration |
| `fugue deploy ADDR --node NAME --bundle BUNDLE ...` | Authenticate to a node, verify the bundle, then prepare and switch to it |
| `fugue status ADDR ...` | Read node runtime state, transaction stage, current/previous/last-good bundles, health and last error |
| `fugue stop ADDR ...` | Apply the active bundle's release policy (`stop` or `hold`) |
| `fugue rollback ADDR ...` | Switch back to the previous bundle |

Controller commands require the node address and TLS files (`--ca`, `--cert`,
`--key`, `--expect-spki`); they can also use `--listen` to wait for a node
configured to connect. Deployment commands emit stable `E_BUNDLE_*`,
`E_DEPLOY_*` and `E_NODE_CRASH` codes on failure. Bundle signing is reserved
and not yet implemented; bundles contain no compiled graph, certificates or
private keys.

`fugue bundle build` and the validator/deployment commands share the common
package, asset, venue and JSON flags documented above.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Source, lowering, validation or runtime fault; denied warning; failed `fmt --check`; failed test; bundle/deployment failure; failed remote start/rollback |
| `2` | Usage or local I/O error; unknown registry; invalid `--input`/`--advance`; invalid node configuration; missing required deployment/TLS flag |

After a disconnect during a deployment switch, `fugue deploy` exits `1`; call
`fugue status` to determine whether the new bundle is running, the previous
bundle was restored, or the node is faulted.

## Not in the current CLI

The milestone-20 Downstage script commands (`fugue script import`, `check`,
`parse`, `fmt`) and `.ds` asset binding are specified but not implemented in
this checkout; they do not appear in `fugue help`. Canonical graph artifact
serialization, broad native package artifact resolution and production
packaging/installers are also outside the current CLI. See
[Language status](/reference/status/) for the language-side boundary.
