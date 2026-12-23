# Fugue text frontend and CLI

This document records the implemented milestone-6 profile and the local
`fugue run`, sequence, sACN/OSC, graph-driven audio and editor extensions: how
source is compiled, which language subset the v1 lowering accepts, what the
`fugue` binary does, and what remains deliberately absent. The plan and acceptance
mapping are in `docs/MILESTONE_6.md`.

## 1. Pipeline

```text
source
  -> SourceMap + lexer
  -> AST + recursive-descent parser
  -> resolver and type/unit checks
  -> v1 graph lowering
  -> fugue_ir::validate
  -> CompileOutput { source_map, graph, diagnostics, schedules }
```

`fugue-lang-compiler` depends on `fugue-lang-ir` and `fugue-lang-sdk`; it does not depend on
the runtime, transport, media or clock crates. `fugue-lang` is the only crate in
the frontend path that owns process I/O and exit codes.

The parser keeps byte spans on declarations, expressions, statements and edge
properties. `SourceMap` turns a byte offset into a line and column when a
diagnostic is rendered.

## 2. Commands

```text
fugue check FILE [--json] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--deny-warnings] [--registry demo]
fugue test FILE... [--filter NAME] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]
fugue preflight FILE --venue FILE [--deployment FILE] [--observed FILE] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]
fugue fmt FILE [--check]
fugue lock FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH]
fugue packages FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]
fugue registry [--registry demo] [--json]
fugue inspect FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--registry demo]
fugue build FILE [--json] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--registry demo]
fugue run FILE [--input NAME=VALUE]... [--capability NAME]... [--advance DURATION] [--virtual] \
             [--sacn HOST:PORT] [--osc HOST:PORT] [--audio FILE] \
             [--audio-gain GAIN] [--venue FILE] [--deployment FILE] [--serve-ui] [--ui-bind HOST:PORT] [--asset-root DIR] [--package NAME=FILE|DIR] \
             [--package-root DIR] [--lockfile PATH] [--locked] [--json] [--registry demo]
fugue sim FILE [--input NAME=VALUE]... [--capability NAME]... [--advance DURATION] [--sacn HOST:PORT] [--venue FILE] [--deployment FILE] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]
fugue viz FILE [--output PATH] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]
fugue lsp [--registry demo] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]
fugue script import|check|parse|fmt                      (see §10; contracted for milestone 20)
fugue bundle | node | deploy | stop | rollback | status   (see §9)
fugue --version
fugue help
```

`FILE` may be `-` to read stdin. `--registry demo` selects the built-in demo
registry; it is also the default. `--package NAME=FILE|DIR` loads a Fugue source
package before compiling. Directory packages read `fugue.toml` and their
`[exports].modules`; `--package-root DIR` scans package directories. A package
with `fugue.toml` under `lib/fugue/std` is discovered automatically from the working
directory or the source file's directory. Imported modules are available as
`package::Module` constructors, optionally shortened with
`use package::{Module as Alias};`. `use` also aliases package records, so
`use time::{Sequence, Step};` makes both the `Sequence` module and `Step`
record available without the `time::` prefix; `use time::*;` imports all
modules and records in the package.

Directory manifests also declare a semantic version and optional dependencies:

```toml
[package]
name = "show"
version = "0.1.0"
language = "0.4"

[exports]
modules = ["show"]

[dependencies]
std = "0.1.0"
```

Dependency requirements use semver (`0.1.0` is a caret requirement; `=0.1.0`
pins exactly). Every dependency must resolve to a discovered package whose
version satisfies the requirement. Package names are unique in one compilation;
an explicit `--package` overrides automatic discovery.

Native modules register asset kinds through the SDK. `Audio` is built in and
`fugue-lang-lighting` registers `Gdtf`; source can then declare
`asset spot: Gdtf = "fixtures/spot.gdtf";` and pass `spot` as `Asset<Gdtf>`.
The locator is kind-specific and remains opaque to the compiler; a future GDTF
resolver can accept `gdtf:<rid>` instead of a filesystem path. Declared GDTF
assets are loaded during `check`; missing assets and unreadable profiles are
reported even when no patch references them.

### `check`

Parses, resolves, lowers and validates the source, then prints diagnostics.
`fugue check FILE [--json]` prints `{"ok":bool,"diagnostics":[...]}` in JSON
mode where each diagnostic has `severity`, `code`, `message` and an optional
`location` `{file,line,column,end_line,end_column}`; exit codes match text mode.
Text output keeps `error[CODE]: message` and adds the source location and caret
context when known. After core `fugue_ir::validate`, declared package validators
run in deterministic order. Spatial scene structures are checked for unique IDs, parent
existence/cycles and resolvable property ports. UI panels are checked for unique
IDs, known widget kinds, slider ranges and interactive widget command/capability
metadata. Lighting patches are checked against GDTF profiles under the source
directory's `assets/` root or `--asset-root DIR`: duplicate IDs, missing
profiles/modes, universe/address ranges, channel footprints, overlapping patches
and pan/tilt limits, including compatibility with the selected GDTF mode's
physical travel. Warnings do not fail the command unless `--deny-warnings` is
given.

Validators are declared by source packages in `fugue.toml` (`[[validators]]`)
and receive typed descriptor payloads plus the read-only `check::GraphSummary`
context. A missing validator function, signature mismatch, malformed result or
exhausted evaluation budget is an error; there is never a Rust fallback
implementation. Replacing a package with `--package` (or adding a package with
additional `[[validators]]` entries) replaces or extends the reported rules
without rebuilding the host. Core Rust graph validation always runs and
validators cannot suppress it.

```sh
cat > /tmp/level.fugue <<'EOF'
node foh;
@foh signal level: Signal<F64> = 0.0;
@foh let clamped = demo.clamp(level);
EOF
fugue check /tmp/level.fugue
# exit 0, no output
```

A diagnostic includes a stable code, location and caret:

```text
error[E_UNKNOWN_OPERATOR]: cannot resolve operator `missing.op`: no registered operator has kind `missing.op`
  --> show.fugue:2:9
   |
 2 | let y = missing.op(x);
   |         ^^^^^^^^^^
```

### `test`

Runs `test` declarations from one or more source files (or `-` for stdin):

```sh
fugue test examples/pure-tests.fugue
fugue test examples/timed-tests.fugue
fugue test examples/temporal-tests.fugue
fugue test examples/timed-tests.fugue --filter five --json
```

Pure tests keep the original `test "name" { let ...; BoolExpression }` form and
run on the bounded pure evaluator without creating a graph or effects. Timed
behavioural tests use `test "name" using virtual { ... }`, compile the file's
graph and run each test against a fresh `SimulationSession` with virtual time,
mock inputs and no physical I/O (no sleeping, sockets, devices or audio). The
time `DURATION` uses `ns`, `us`, `ms` or `s` literals. Statements are:

* `emit NAME;` or `emit NAME = EXPR;` inject Unit or a scalar expression into a
  graph input at the current virtual instant; declared input capabilities are
  granted to the test's mock inputs;
* `advance DURATION;` processes due timers, scheduled actions, handlers and
  microsteps up to the new virtual instant;
* `assert EXPR;` checks a Bool expression over committed output ports at the
  current instant; use `instance.port` or a unique single-output `instance`;
* `assert effects count == N;` (also `!=`, `<`, `<=`, `>`, `>=`) checks the
  cumulative effect count;
* `assert effects order == ["label", ...];` checks cumulative effect labels in
  commit order;
* `assert no effects during DURATION;` advances by the duration and fails if
  any effect committed in that inclusive interval;
* `assert eventually within DURATION EXPR;` advances by the duration and
  succeeds if the Bool expression held at the start or after any committed
  observation in the inclusive interval; missing committed values never
  satisfy it;
* `assert always for DURATION EXPR;` advances by the duration and fails at the
  first committed observation (or endpoint) where the Bool expression is false
  or a referenced port has no committed value.

Both temporal assertions advance the full duration. On failure the message and
JSON include the interval/observation time and operand detail where available.

`--filter NAME` selects tests whose name contains `NAME`. Text output prints
each passing test and a failure with its name and `file:line:column`, then a
trace excerpt with recent trace events/effects and tags. `--json` prints
`{"passed":N,"failed":M,"tests":[...]}` where each test entry carries its name,
kind (`pure` or `virtual`), status, file, line/column and byte span, plus a
failure message and trace excerpt array for failures. Exit code is 1 if any
selected test fails or errors, 0 when all pass. Compile diagnostics in a file
containing virtual tests are attributed to those tests with spans. See
LANGUAGE_SPEC §15 for the normative test syntax.

### `preflight`

Validates a production against a configured venue and optional deployment
without opening physical devices:

```sh
fugue preflight examples/lighting-bound.fugue --venue examples/venue-a.fugue \
  --deployment examples/deployment-a.fugue \
  --asset-root examples/assets --package-root lib --json
```

The check covers unique IDs, production roles and bindings, venue routes and
node references, capability compatibility, deployment revision pins, GDTF
profiles/modes, DMX footprints, duplicate patch ranges and pan/tilt limits.
Venue devices may be GDTF fixtures, simple/dimmable/RGB lights, GPIO/presence
sensors or audio outputs/speakers; non-fixture devices are validated from
their kind, endpoint, capabilities, `pin` and `hardware_address` metadata
without requiring a GDTF profile or DMX fields. Conflicts report
`E_VENUE_PIN_CONFLICT` or `E_VENUE_ADDRESS_CONFLICT`, invalid hardware
settings report `E_VENUE_DEVICE_CONFIG`, and missing roles or resources report
`E_VENUE_UNBOUND` or `E_VENUE_BINDING` before activation. The same show source
can preflight against simulated and Raspberry Pi venues:

```sh
fugue preflight examples/haunted-room.fugue \
  --venue examples/venue-haunted-room-simulated.fugue \
  --asset-root examples/assets --package-root lib
fugue preflight examples/haunted-room.fugue \
  --venue examples/venue-haunted-room-pi.fugue \
  --asset-root examples/assets --package-root lib
```

`--observed FILE` additionally compares a separate observed snapshot and
reports missing, unexpected or mismatched devices without modifying the venue.
The structural result is emitted as text diagnostics or JSON; `ok` is true
only when there are no errors.

### `fmt`

Rewrites one source file in place using the canonical formatter. `-` reads stdin
and writes the formatted source to stdout. `--check` does not modify files: it
exits zero when the file is already formatted and one with `<file> is not
formatted` otherwise.

The formatter runs the parser first, so invalid syntax is reported with a span
and is never rewritten. It preserves strings, numeric literal spelling,
comments and at most one blank line. The style is four-space indentation, one
statement or field per line, inline call/import lists, and multi-line brace
blocks and list literals. Trailing comments may be promoted to their own line.

### `lock`

Resolves the discovered source packages and writes `fugue.lock`. By default the
lock is written next to the source file; `--lockfile PATH` selects another
location. The lock records each package's exact name, version, source path
(relative to the lock) and dependency names:

```toml
lock_version = 1

[[package]]
dependencies = ["std"]
name = "show"
source = "lib/show"
version = "0.1.0"
```

`check`, `inspect`, `build`, `run` and `lsp` verify an existing `fugue.lock`
automatically. `--locked` requires the lock to exist and match; a missing or
stale lock is an error. `fugue lock` is the update command and replaces the lock
without requiring it to be current.

### `packages`

Reports the source packages discovered for one graph and the state of its lock:

```text
packages: 3
lock: fugue.lock (current)
  spatial 0.1.0  lib/fugue/spatial
    modules: Aim2D, Aim3D, MovingHead, Object, PanTiltLimits, Property, Scene, Transform2D, Vec3
  std 0.1.0  lib/fugue/std
    modules: Constant, Identity
  time 0.1.0  lib/fugue/std/time
    modules: Sequence, Step
```

`--json` emits the same data for tooling. `--locked` fails when the lock is
missing or stale.

### `registry`

Lists the native operators available in a registry, including versions,
execution class, ports, actions, capabilities and summaries. `--json` emits the
same metadata for editors and automation.

```text
registry: demo
operators: 5
  demo.command@0.1.0  effect
    action set(level: F64) label=demo.command fixed=channel=1
    summary: execute a named command action as an effect
```

### `inspect`

Prints the graph name, nodes, clocks, operators (with placement), edges,
handlers, inputs, exports and the deployment-plan revision when the graph plans.

```text
graph: fugue
nodes: foh
clocks:
operators: 2
  level  fugue.core.source@0.1.0  foh
  clamped  demo.clamp@0.1.0  foh
edges: 1
handlers: 0
inputs: 1
exports: 0
revision: 16095322325205572699
```

### `build`

Prints a deterministic summary and the revision. `--json` emits a summary
object (`name`, `revision`, `nodes`, `operators`, `edges`). It is deliberately
not presented as a canonical graph artifact: canonical IR serialization is
deferred.

```json
{"name":"fugue","revision":16095322325205572699,"nodes":1,"operators":2,"edges":1}
```

### `run`

Builds the graph and executes it locally. By default it runs in **real time**:
clock deadlines and scheduled cues are spaced with wall-clock sleeps. It starts
the graph, applies any `--input` writes, schedules compiler-known actions (for
example the `time::after` start/stop events), runs to the final scheduled action
(or `--advance`), then prints the latest value of every output port and every
queued effect. Runtime `time::Sequence` steps are scheduled by their `start`
handler; an explicit `stop` event or `--advance` bounds how far they can run.
Use `--virtual` for fast, deterministic execution without sleeping.

```sh
fugue run examples/audio-lighting.fugue
fugue run examples/audio-lighting.fugue --input rms=0.6 --advance 100ms
fugue run examples/basic-level.fugue --input level=2 --json
fugue run examples/events.fugue --input level=0.5 --virtual
fugue run examples/timer-event.fugue --advance 1.1s --virtual
fugue run examples/sequence-look.fugue             # real-time, 12 seconds
fugue run examples/sequence-look.fugue --virtual   # instant replay
fugue run examples/audio-lighting.fugue --virtual --sacn 127.0.0.1:5568
fugue run examples/audio-lighting.fugue --virtual --osc 127.0.0.1:9000
fugue run examples/native-semver.fugue --input 'go.out=1.2.3' --virtual
fugue run examples/audio-player.fugue --virtual
fugue run examples/presence.fugue --package-root lib --virtual
fugue run examples/simple-lights.fugue --venue examples/venue-room.fugue \
  --asset-root examples/assets --package-root lib --virtual
fugue run examples/one-shot-sound.fugue --package-root lib \
  --asset-root examples/assets --virtual
# Requires a build with --features cpal-backend:
cargo run -p fugue-lang --features cpal-backend --bin fugue -- \
  run examples/audio-player.fugue
cargo run -p fugue-lang --features cpal-backend --bin fugue -- \
  run examples/sequence-look.fugue --audio /path/to/tone.wav --audio-gain 0.8
```

Behavior:

* declared input initial values seed the first commit;
* `--input NAME=VALUE` may be repeated; `NAME` may be an input operator name
  such as `rms` or the full endpoint `rms.out`. A source input declared with
  `capability "name"`, or a module input that requires one, also requires
  `--capability name`;
* values are parsed from the input port schema (`F64`, `I64`, `Bool`, `String`,
  `Duration`, `Unit`);
* `--advance` sets the logical end time; in real-time mode it is the wall-clock
  duration as well. `--virtual` executes the same schedule without sleeping;
* when compiler-known scheduled actions exist and no `--advance` is given,
  `run` goes to the last one automatically; an explicit shorter `--advance`
  stops earlier. With real-time `--serve-ui` and no `--advance`, `run` keeps
  serving and following wall-clock logical time until interrupted; `--advance`
  bounds such a session for scripts and tests;
* sequence actions may write host inputs or queue effect plans; effects are
  printed and sent through the configured OSC/sACN sinks after their tag commits.
  Starting a sequence again cancels its pending steps; `stop` cancels only
  uncommitted future steps;
* periodic timer events from `time::every` and one-shot events from `time::after`
  fire only when logical time reaches them; use `--advance` to run them. An
  `on` handler's host-input write commits in the next microstep at the same
  instant;
* all output ports are observed so a graph without explicit exports still
  shows useful values, including host inputs;
* `--serve-ui` serves a live HTML panel from the graph's `ui::Panel` structure
  over HTTP at `--ui-bind HOST:PORT` (default `127.0.0.1:8787`); the printed URL
  contains a session token. `GET /api/snapshot` returns bound committed values
  and `POST /api/command` accepts authorized UI commands, including `input`
  text widgets for string payloads. The server never grants capabilities by
  itself; the process must be started with the matching `--capability` grant.
  In real time it runs for `--advance` if given, otherwise until interrupted;
  logical time follows the monotonic wall clock so UI commands arrive at
  distinct instants. `examples/cue-console.fugue` provides GO/Next/Back/Jump/Cancel
  controls for `cue::Player`;
* `--venue FILE` resolves `lighting::BoundFixture` roles against a configured
  venue; `--deployment FILE` selects explicit role-to-resource bindings and
  revision pins. Bound fixture effects require a resolved venue and use the
  venue device's profile, mode, universe and address;
* `--sacn HOST:PORT` sends effects with label `sacn` as E1.31 packets. Fixture
  effects with label `lighting.fixture` are resolved through the GDTF profile
  under `--asset-root` and sent as one multi-channel frame; their profile,
  mode, universe, address, pan, tilt and intensity fields are required;
* `--osc HOST:PORT` sends every effect as an OSC message at
  `/fugue/<operator>/<label>` with alternating key/value arguments;
* effects are also printed locally. `run` is a local executor probe, not a
  deployment command. Graph `audio.player` nodes are the graph-driven path;
  `--audio FILE` is a sidecar fallback and cannot be combined with them;
* `--audio FILE` decodes a sidecar file and plays it on the default CPAL output
  when built with `--features cpal-backend`; it requires real-time mode, and the
  file duration extends the default run end when `--advance` is omitted.
  `--audio-gain` defaults to `1.0`. It cannot be combined with graph
  `audio.player` nodes. On Linux the feature build needs ALSA development
  headers and `pkg-config`; no audio device is opened by CI tests;
* graph `audio.player` nodes use `--asset-root DIR` (or the source file's
  directory) to resolve relative asset paths. Asset bytes are verified through
  `AssetStore`, decoded, prepared and armed before the graph starts; gain/play
  signals drive the player through `audio.player` effects. Any number of
  `audio.player` nodes can be prepared; `play()` is a one-shot trigger carrying
  `restart: true`, which plays that sound from frame zero on every trigger,
  including re-entry;
* without `cpal-backend`, graph audio still verifies/prepares and reports its
  lifecycle, but no device is opened. With `cpal-backend`, the default output
  device is opened once per prepared player and the run reports callbacks/
  underruns;
* placement is not enforced: every operator runs in one local executor. Use
  `inspect`/`build` for the deployment plan and the distributed host APIs for
  real multi-node execution;
* `--json` prints a machine-readable report with graph name, commit count, last
  tag, outputs, effects and runtime diagnostics.

Example output from the audio/lighting example:

```text
graph: fugue
commits: 1
last tag: epoch0@0ns.0
outputs:
  rms.out = 0
  level.out = 0
effects:
  fixture [sacn] epoch0@0ns.0 universe=1 channel=1 level=0 priority=100
```

### `sim`

Runs a graph with virtual time and the built-in virtual spatial devices. It is
equivalent to a run with virtual time, but never opens an audio or lighting
device unless `--sacn HOST:PORT` is given. `--sacn` lets the same graph drive a
virtual head and a physical fixture adapter in one deterministic run:

```sh
fugue sim examples/spatial-aim.fugue --virtual
fugue sim examples/lighting-hybrid.fugue --package-root lib \
  --asset-root examples/assets --sacn 127.0.0.1:5568
```

The current virtual device is `sim.moving_head`: it consumes desired pan/tilt
signals and exposes measured pan/tilt with a bounded slew rate. The graph and
the Fugue `spatial` math remain ordinary source packages.

`sim` is also the virtual-venue path: with `--venue` it resolves
`lighting::BoundFixture` roles against the venue document and encodes the
result in memory without opening an sACN socket or any other physical adapter.
Passing `--sacn HOST:PORT` is the explicit opt-in that transmits the resulting
frames.

### Embedding `run` and `sim`

`fugue run` and `fugue sim` orchestrate execution through
`fugue_host::session::SimulationSession`. The same library API is available to
browsers, agent tools and nodes:

* `MemoryProject` compiles an entry source and its `MemoryPackage` values
  entirely in memory, without filesystem access;
* `SimulationSession` starts the compiled graph, injects capability-authorized
  inputs, advances logical time, resets, reads committed values, and drains
  effects, diagnostics and trace entries;
* the session returns structured data only: wall-clock pacing, devices and
  printing remain with the caller (the CLI supplies those around the session).

### `viz`

Opens the first validated `spatial::Scene` in a read-only Bevy viewport. In live
mode the source graph is stepped in the background and committed scene property
values are fed to the viewer; the window cannot write graph state. `--output`
instead selects a headless export: `.html`/`.htm` produce a standalone HTML page,
otherwise SVG.

```sh
fugue viz examples/spatial-scene.fugue --output /tmp/stage.svg
fugue viz examples/spatial-scene.fugue --output /tmp/stage.html
```

Viewer camera controls are mouse-only and presentation-only: left-drag orbits,
right-drag or middle-drag pans, the wheel zooms, and `F` refits the camera to the
current scene bounds. Scene positions use +Z up. Camera state never enters the
graph or its revision digest.

`fugue-lang-viz` has Bevy as a hard dependency; the runtime and compiler do not.
Non-empty object `geometry` paths are loaded through Bevy's glTF asset loader
into `WorldAssetRoot` entities. Paths are relative to the source directory's
`assets/` root by default: `examples/spatial-scene.fugue` uses
`examples/assets/spatial-scene.gltf`; `--asset-root DIR` overrides the root.
Missing/failed geometry is marked on the object while control continues. A
startup HUD and SVG/HTML labels show object IDs, virtual/physical role labels and
desired/measured property values. The live HUD also displays the snapshot
sequence, gap count and stale marker after a missed sequence. The Bevy ECS tests
exercise synchronization without opening a window. Camera framing, full
delta/resnapshot protocol and interactive controls remain follow-up work.

### `ui preview`

Renders a validated `ui::Panel` structure as a static, accessible HTML page:

```sh
fugue ui preview examples/ui-panel.fugue --package-root lib --output /tmp/panel.html
```

Widgets expose `data-fugue-widget`, binding and command/capability metadata;
the static preview contains no command transport or write path.

### `lsp`

Runs the Fugue language server over stdio. The server is built on
`tower-lsp-server`; it provides compiler diagnostics, whole-document formatting,
completion for keywords/operators/package modules, hover for registry operators
and packages, local declaration definitions and document symbols. It uses
full-document text synchronization and shares the `fugue fmt` formatter and the
package validator runner with the CLI. It accepts the same package discovery
options as `check`:

```sh
fugue lsp
fugue lsp --package-root lib/fugue/std
```

The editor client is in `editors/vscode`. It is still intentionally small:
workspace symbols, package-module go-to-definition, rename, semantic tokens and
incremental synchronization are not implemented yet. The server publishes
warnings and errors after open/change/save, uses exact source ranges for
compiler, validator and runtime diagnostics, includes recovered parser errors
while preserving document symbols/hover/definition on the partial AST, and
reports diagnostics for other files with contextual `file:line:column` text.
It clears diagnostics on close.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | command completed successfully |
| `1` | source/lowering/validation error, runtime fault, denied warning, or a failed `fmt --check` |
| `2` | usage or I/O error, including an unknown registry or bad `--input`/`--advance` |

## 3. v1 source subset

The parser accepts the core LANGUAGE_SPEC 0.3 surface, including constructs it
does not lower. The checker never silently accepts a construct it cannot lower
faithfully.

| Construct | v1 behavior |
|---|---|
| `import` | becomes a `ModuleRequirement` with version `0.3`; source packages can be loaded with `--package NAME=FILE\|DIR`, native packages come from the registry |
| `use package::Module;` / `use package::{Module as Alias};` | aliases imported module constructors or records; `use package::*` imports all module and record names |
| `node`, `@node` placement | lowered; placement must name a declared node |
| `clock ... = domain(period: 20ms)` | lowered as `ClockDecl`; `ms` and `s` supported; clock domain is a string in v1 |
| `signal name: Signal<T> = literal` | lowered as the host-driven `fugue.core.source`, matching `GraphBuilder::declare_input` |
| `signal ... = call` / `signal ... = pipeline` | lowered under the binding name; declared schema is checked |
| `signal ... = a + b`, `a * b`, unary `-` | scalar `F64` arithmetic lowers to pure `math.*` operators; constant subexpressions fold |
| `math.sin`, `math.cos`, `math.atan2`, `math.sqrt`, `math.abs`, `math.clamp` | native pure scalar primitives used by spatial formulas |
| `let name = call` | lowered as an operator instance under the binding name; an effect operator with no output is allowed but exposes no signal handle |
| `let name = pipeline` | lowered left-to-right; the terminal operator uses the binding name |
| direct calls | positional and named arguments map to descriptor input ports |
| member calls such as `p.play()` | the receiver is inserted as the first positional argument |
| `a |> f |> g` | `g(f(a))`; values are fed as the first positional argument |
| `target <- source` | target must be `instance.port` and name an existing input; one producer per input |
| `deploy { place ... }` | equivalent to builder placement APIs |
| `deploy { edge ... }` | refines an existing connection; `consistency`, `timeout` and `clock` are lowered |
| `deploy { edge ... fallback ... }` | parsed, warning, not lowered |
| `asset name: Audio = ...` | lowered into `CompileOutput.assets`; duplicate names and non-Audio kinds diagnose |
| `audio.player(asset: NAME)` | lowered as an effect operator; `gain`/`play` inputs and `audio.player` effects; `play()`/`trigger()` are one-shot `restart: true` effects |
| `record Name { field: Type; ... }` | elaboration-time record type; usable in `List<T>` and record constructors |
| `structure name: Type = constructor;` | elaboration-time structural descriptor lowered to `Graph.structures`; included in the revision |
| `let a = => { ... };` | elaboration-time action value; use `do a;` in a handler |
| `test "name" { ... }` and `fugue test FILE...` | runs pure Bool test blocks with `--filter`, reporting name/spans; no graph or effects are created |
| `test "name" using virtual { ... }` | runs timed behavioural tests against a fresh virtual simulation session: `emit`, `advance`, committed-value `assert`, `assert eventually within`, `assert always for`, effect count/order and `assert no effects during`; `--json` reports spans and trace excerpts on failure; no physical I/O |
| native pure calls such as `semver::parse(text)` | resolved against host-registered `NativeDescriptor` signatures; host-only by default, reactive-safe opt-in, graph requirements checked before run/replay |
| `event name: Event<T> = operator(...)` | lowered as an event source; `time::every(period, priority?)` is periodic, `time::after(delay, priority?)` is one-shot and `host::event(priority?)` is a capability-gated host event input; `T` must be a supported scalar |
| `module` with parameters, input/output ports and body declarations | expanded through `let c = Module { parameter: const; input: signal; }`; private scalar/record `state`, `on` handlers and `expand` blocks are expanded |
| `expand (index, item) in list` | elaboration-time unroll of a finite `List<Step>`; items and fields are type-checked |
| `time::Sequence { steps: [...]; start: Event<Unit>; stop: Event<Unit>; }` | source `lib/fugue/std/time` module over `List<Step>`; each `start` schedules the steps relative to that event and `stop` cancels pending steps |
| `--package NAME=FILE\|DIR` | source package modules are available after `import NAME`; directory packages read `fugue.toml`, `[exports].modules` and `[dependencies]` |
| `fugue lock` / `fugue.lock` | resolves package versions and relative sources; `--locked` requires an exact match |
| `=> { <input>.emit(literal); }` | captured as a finite action plan; sequences and handlers both lower host input writes |
| `on event[(payload)] { ... }` | handlers name event bindings, including dotted module output events such as `on room.enter`; support `let` pure bindings, expressions, `if`/`else` guarded action blocks and state/payload writes; every branch is checked and only the selected branch evaluates |
| `on event { <operator>.<action>(...); }` | lowered to a typed effect action plan when the operator descriptor exposes the action; it runs after the event tag commits |
| `list` literals | elaboration-time values for `expand` and constructors; not runtime values |
| `let y = f(x)` with a pure package function `f` and scalar signal `x` | lifted to a pointwise pure operator with checked source-digest graph artifact |
| other constructor/action targets, `scene` | parsed or diagnosed as unsupported; see `docs/CORE.md` |
| `deploy { bind; observe; }` | `E_UNSUPPORTED_DEPLOY` |
| units other than `ms`/`s` | `E_UNSUPPORTED_UNIT` |
| `output(...)`, capture and export | not lowered; exports remain empty in v1 |
| delayed edges | builder-only; the v1 text grammar has no delay edge property |

Scalar types supported by the v1 checker are `Bool`, `I64`, `F64`, `String`,
`Unit` and `Duration`, plus `Signal<T>` and `Event<T>` over them. `Signal` and
`event` bindings require an explicit type. Other schemas parse but produce
`E_UNSUPPORTED_TYPE`.

Syntax errors are collected in source order while the parser recovers at
statement, member and block boundaries and returns a partial AST for editor
features. A lexical error stops immediately. Compilation does not lower a
recovered AST with syntax errors, so parse errors are reported without semantic
cascade diagnostics. Unsupported valid syntax is different: it parses, then
lowering emits an `E_UNSUPPORTED_*` diagnostic.

Diagnostic JSON objects across `check --json` and `run --json` use a shared
shape: `severity`, `code`, `message` and an optional `location` with 1-based
`file`, `line`, `column`, `end_line` and `end_column` (the end position is
exclusive). Stable codes, messages, ordering and exit codes are unchanged by
locations. Text output prints the location line and source/caret context after
the primary message when known; locations are omitted or `null` when unavailable.
Package-manifest and lockfile errors report the file and line/column of the
relevant entry when known; package-load diagnostics in `check --json` use the
same object shape and may also carry a `file` field when only the path is known.

## 4. Diagnostic families

The compiler emits stable frontend codes and merges `fugue_ir::validate` codes
after lowering:

* `E_LEX` — invalid token, string or number;
* `E_PARSE` — unexpected token, missing terminator or brace;
* `E_DUPLICATE_*` — duplicate binding, node, clock, operator or argument;
* `E_UNKNOWN_*` — unknown operator, port, symbol, node or edge;
* `E_TYPE_*`, `E_ARGUMENT_ORDER`, `E_MULTIPLE_PRODUCERS` — resolution/type and
  graph-shape errors;
* `E_UNSUPPORTED_*` — valid grammar whose lowering is outside v1;
* existing IR validator codes such as `E_CYCLE` and `E_UNKNOWN_PORT`;
* package validator failure codes `E_VALIDATOR_DUPLICATE`, `E_VALIDATOR_MISSING`,
  `E_VALIDATOR_SIGNATURE`, `E_VALIDATOR_VALUE`, `E_VALIDATOR_RESULT`,
  `E_VALIDATOR_POLICY` and `E_VALIDATOR_ASSET`.

Any error prevents `CompileOutput.graph` from being returned. The CLI renders
all collected frontend/validator diagnostics before printing summary output.
Validator failures fail closed and never fall back to a Rust rule.

## 5. Frontend equivalence

`crates/fugue-compiler/tests/equivalence.rs` builds the same graph through the
text compiler and `GraphBuilder`, then compares the semantic `Graph` and the
deployment-plan revision. The fixtures cover:

* a scalar diamond with explicit source/operator placement;
* a clock declaration and `deploy { edge ... }` refinement of consistency,
  timeout and clock;
* a textual/Rust revision comparison.

`crates/fugue-compiler/tests/pipelines.rs` separately covers left-associative
pipelines, named arguments around a piped value, member-call receiver insertion,
and the positional-before-named argument rule. `tests/compiler.rs` covers
unsupported constructs and resolution diagnostics.

## 6. Reproduction

```sh
cargo test -p fugue-lang-compiler
cargo test -p fugue-lang
cargo test --workspace
```

The CLI integration tests use the built binary through
`CARGO_BIN_EXE_fugue` and cover valid check/fmt/inspect/build, invalid source
with a span, warnings with and without `--deny-warnings`, usage errors, package
dependency and lock updates, and an LSP initialize/diagnostics/formatting round
trip, plus registry and package introspection output.

## 7. Deferred

* Native package manifests, registry-backed artifact discovery and package
  resolution across multiple versions; the source package resolver keeps one
  active version per package name.
* Full unit/dimension algebra; only `Duration`/time literals in `ms`/`s` are
  lowered. `dB`, `m`, `deg` and other dimensioned literals are rejected.
* Full stream/DSP audio graphs, mixing, sample-accurate automation and
  resampling; the current graph path is one effect-driven player. Canonical
  assets in `Graph` remain A.7 work in `docs/AUDIO_GRAPH.md`. Sequence actions
  beyond deterministic input writes and finite effect plans (fades, dynamic
  targets, pause and seek) remain deferred. Runtime records as graph ports,
  cross-node state transfer, recursion and user-defined generics remain
  deferred by milestone 13.
* Spatial scene bind/observe, camera framing/stale-delta protocols, full
  GDTF/MVR interchange, measured fixture feedback and hardware-in-the-loop
  timing. The implemented subset is documented in `docs/LIGHTING.md`.
* Explicit output/capture bindings, export inference and textual delayed edges.
* `fugue deploy` and a live REPL plus richer editor features beyond
  diagnostics and whole-document formatting. Deployment commands are in
  §9, with a step-by-step guide in [`docs/DEPLOYMENT.md`](DEPLOYMENT.md).
* Canonical graph artifact serialization; `build --json` is a summary.
* Production CLI packaging, shell installation and credential handling.

## 8. Native modules and Cargo hosts

Projects may extend the host with statically linked native modules providing
operators, actions, asset kinds and native pure functions. A host validates
package `[native]` requirements against linked module names, semantic versions
and interface digests before compilation or execution; `fugue.lock` version 2
records exact native entries. Cargo remains the resolver and builder for Rust
dependencies. `fugue host new DIR` generates a project binary using the
standard host command surface; by default it depends on the published
`fugue-lang-host` crate version (aliased as `fugue-lang-host`), and `--host-path PATH` selects a source checkout.

## 9. Deployment commands and bundles

**Status:** implemented. The normative bundle,
node-state, trust, release-policy, protocol and error-code contract is in
[`docs/DISTRIBUTED.md`](DISTRIBUTED.md) §§11–16; this section records the
command surface, observable results and exit behavior for the CLI.

### 9.1 Commands

```text
fugue bundle build FILE --out PATH [--version VERSION] [--node NAME] [--venue FILE] [--deployment FILE] \
  [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] \
  [--lockfile PATH] [--locked] [--json]
fugue bundle verify BUNDLE [--json]
fugue node serve --config FILE
fugue deploy ADDR --node NAME --bundle BUNDLE --ca FILE --cert FILE --key FILE \
  --expect-spki HEX [--json]
fugue stop ADDR --node NAME --ca FILE --cert FILE --key FILE --expect-spki HEX [--json]
fugue rollback ADDR --node NAME --ca FILE --cert FILE --key FILE --expect-spki HEX [--json]
fugue status ADDR --node NAME --ca FILE --cert FILE --key FILE --expect-spki HEX [--json]
```

`ADDR` is `HOST:PORT`, where `HOST` is a DNS name or an IP address. The last
four commands also accept `--listen`: `ADDR` is then a local `IP:PORT` on which
the command waits up to a minute for the node to connect, for nodes configured
with `connect`.

`fugue bundle build` packages the source, discovered source packages, assets,
venue/deployment/binding documents, `fugue.lock`, native requirements and
validator declarations into a deterministic manifest (`fugue-bundle.json`,
`manifest_version = 1`) with per-entry BLAKE3 digests and a `content_hash`
(bundle identity `blake3:<content_hash>`). `--node` defaults to
the node the show declares, or `default` if it declares none, and must match a
declared node. `--version` is a semantic version for display, `0.0.0` by
default. The build runs every check a node will run, on the packed copy, and
writes nothing if one fails. It includes no compiled graph, certificates
or private keys; see DISTRIBUTED §11 for required fields, path rules, limits,
hash scope and signature reservation.

`fugue bundle verify` checks manifest version/fields, path safety, limits,
entry digests, `content_hash` and signature reservation without a node. It
prints the bundle name, version and digest, or the stable error code; `--json`
emits `{ok, code?, message?, bundle?}`.

`fugue node serve` runs the deployment node from a hand-configured TOML file:
node name, listen address, data root, TLS CA/certificate/key and per-peer
SPKI-to-identity/role/node-scope mappings (DISTRIBUTED §13.1). Node config is
static; trust changes require a restart. The node stays alive when a deployment
controller disconnects and resolves an in-flight switch from its journal.

`fugue deploy` opens an authenticated deployment session to `ADDR`, verifies
the server certificate against `--expect-spki`, uploads the bundle in bounded
chunks, then runs verify, prepare and switch. It requires the `deploy`
permission. On success the body is the new show, started from its initial
state, with a short switch gap; the result reports `node`, `bundle` (name,
version, digest), `previous` and `runtime:"running"`.

`fugue stop`, `fugue rollback` and `fugue status` require the `stop`,
`rollback` and `status` permissions respectively. `stop` applies the current
bundle's `release` policy (`stop` or `hold`; DISTRIBUTED §14) and is idempotent
when already stopped/idle. `rollback` switches to `previous` and starts it from
its initial state; it fails with `E_DEPLOY_NO_ROLLBACK` when there is no
previous bundle. `status` is read-only and returns the node's runtime state,
transaction stage, `current`/`previous`/`last_good` identities, release policy,
health, restart count and last error (DISTRIBUTED §12.4).

`deploy` reports each stage on stderr as it begins (`receiving`, `verifying`,
`preparing`, `switching`), as a word or, with `--json`, as `{"stage": ...}`.
stdout holds only the result. After a failed switch the result's `details` say
whether the previous show was `restored` and what `runtime` the node is in.

All controller commands accept `--json` with `{ok, ...}` on success and
`{ok:false, code, stage, message}` on failure. Text errors use the existing
`error[CODE]: message` form.

### 9.2 Exit codes

These commands follow the table in §2 with this clarification:

| Code | Meaning for deployment/bundle commands |
|---|---|
| `0` | command completed successfully (bundle built/verified; deploy switched and started; stop/rollback/status completed) |
| `1` | bundle validation failure, remote rejection/failure, disconnect, node fault, or failed start/rollback; stable `E_*` code in text/JSON |
| `2` | CLI usage error, local file I/O error, invalid node configuration, or missing required TLS/connection flag |

After a disconnect during switching, `fugue deploy` exits 1 with a
disconnect code; the controller must call `fugue status` to learn whether the
new bundle is running, the previous bundle was restored, or the node is
faulted. A node that fails to start a bundle applies the failed bundle's
release policy and auto-restores the previous bundle when possible.

### 9.3 Deployment error codes

The following stable codes are shared with DISTRIBUTED §16; the full failure
class and node outcome for each is normative there.

| Code | CLI surface |
|---|---|
| `E_BUNDLE_MANIFEST` | `bundle build`/`verify` and remote verify reject malformed/invalid manifest or unsupported node count |
| `E_BUNDLE_VERSION` | unsupported manifest version/feature |
| `E_BUNDLE_PATH` | unsafe, duplicate, colliding, reserved or unlisted path/link |
| `E_BUNDLE_LIMIT` | manifest size, entry count, per-file or total payload limit exceeded |
| `E_BUNDLE_INCOMPLETE` | declared entry missing/truncated or bundle incomplete |
| `E_BUNDLE_HASH` | entry digest or manifest content hash mismatch (altered/corrupt bundle) |
| `E_BUNDLE_SIGNATURE` | signature unsupported/invalid, or required signature absent (reserved for FUG-34) |
| `E_BUNDLE_RUNTIME` | node runtime version does not satisfy the bundle's `runtime` requirement |
| `E_BUNDLE_NATIVE_MISSING` | required native module not linked on node |
| `E_BUNDLE_NATIVE_VERSION` | linked native module version mismatch |
| `E_BUNDLE_NATIVE_DIGEST` | linked native module interface digest mismatch |
| `E_BUNDLE_PACKAGE` | bundled package/lock missing, stale, unresolvable or mismatched |
| `E_BUNDLE_VALIDATOR` | required validator missing/mismatched or validator run failure |
| `E_BUNDLE_COMPILE` | bundled source/packages fail compilation or core validation on node |
| `E_BUNDLE_PREFLIGHT` | bundled venue/binding preflight fails on node |
| `E_BUNDLE_ASSET` | bundled asset cannot be read/verified/prepared |
| `E_DEPLOY_TLS` | TLS handshake/certificate failure (untrusted, expired, missing) |
| `E_DEPLOY_IDENTITY` | certificate identity unmapped, misnamed node/principal or out of node scope |
| `E_DEPLOY_FORBIDDEN` | authenticated identity lacks permission for deploy/stop/rollback/status |
| `E_DEPLOY_PROTOCOL` | unsupported deployment protocol version, malformed/oversized frame or wrong namespace |
| `E_DEPLOY_BUSY` | another transaction is active or command invalid in current state |
| `E_DEPLOY_NO_ROLLBACK` | rollback has no previous bundle target |
| `E_DEPLOY_DISCONNECT` | connection lost before/outside a transaction or during status |
| `E_DEPLOY_DISCONNECT_RECEIVE` | disconnect during upload/receive; staging discarded, active unchanged |
| `E_DEPLOY_DISCONNECT_VERIFY` | disconnect during checking/verify; active unchanged |
| `E_DEPLOY_DISCONNECT_PREPARE` | disconnect during prepare; active unchanged |
| `E_DEPLOY_DISCONNECT_SWITCH` | disconnect during switch; sender must check status, node resolves journal |
| `E_DEPLOY_DISCONNECT_STOP` | disconnect during stop; node reconciles journal |
| `E_DEPLOY_DISCONNECT_ROLLBACK` | disconnect during rollback; node reconciles journal |
| `E_DEPLOY_START` | new/target bundle fails to start; policy applied and previous auto-restored if available |
| `E_DEPLOY_ROLLBACK` | failed restore/rollback; node faulted, pointers retained for intervention |
| `E_DEPLOY_RUNTIME` | active show runtime fault; policy applied and restore attempted |
| `E_DEPLOY_RELEASE` | safe/stop output command failed during release/transition; best-effort continue, health degraded |
| `E_DEPLOY_STORAGE` | node state/bundle storage I/O or corruption; fail closed/faulted |
| `E_NODE_CRASH` | node crashed/restarted unexpectedly; reported by status after §12.3 recovery |

## 10. Script commands and Downstage integration

**Status — contracted by milestone 20.1; implemented by 20.3.**

The `fugue script` group works on Downstage 1.0 (`.ds`) documents. Downstage
grammar is not Fugue source and is never parsed as `.fugue`; `.ds` is the
canonical script document and Fugue projects it into flat anchorable elements
(see [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) §17.1). The `downstage` native module
may parse, validate and project source for package code without host I/O, while
the CLI/import layer owns files. Frozen fixtures live under `fixtures/scripts/`.

### 10.1 Commands

```text
fugue script import epub FILE -o OUTPUT.ds [--report PATH] [--strict]
fugue script import gutenberg --input FILE [--format epub|html|txt] -o OUTPUT.ds \
    [--report PATH] [--strict] [--play-index N] [--strip-line-numbers]
fugue script check FILE... [--json] [--deny-warnings]
fugue script parse FILE [--json]
fugue script fmt FILE... [--check]
```

`fugue script import` reads local EPUB or Project Gutenberg input through
`downstage-import`, renders canonical `.ds` with `downstage-render`, writes the
output file and then parses that canonical text to produce the reported
elements and locations. `--strict` fails instead of emitting a best-effort
script when import confidence is low; `--play-index` selects a play from a
compilation; `--strip-line-numbers` enables the Downstage line-number cleanup.
`--report PATH` writes the Downstage `ImportReport` JSON verbatim (`source`,
`adapter`, `findings` with `code`, `severity`, `message` and optional
`locator`). Import findings preserve Downstage order and codes (`IMPORT_*`);
locators remain provenance and are not converted to line/column locations.
Importing without `--strict` succeeds with findings; invalid/unsupported input,
a strict failure or a failing parser diagnostic exits 1. Network download and
cache (`--id`/`--offline`/`--cache-dir`) remains in `dsx` rather than the Fugue
CLI.

`fugue script check` parses and validates each input in argument order. Within
each file, parser diagnostics come first, followed by validation diagnostics in
Downstage's order; codes (`DS*`), severity, messages and notes are never
reordered, merged or rewritten. With `--json` it prints an array matching
`dsx check --json`:

```json
[
  {
    "path": "play.ds",
    "ok": false,
    "diagnostics": [
      {
        "severity": "warning",
        "code": "DS005",
        "message": "`MOTH` speaks but is not in the dramatis personae",
        "location": {
          "file": "play.ds",
          "line": 14,
          "column": 1,
          "end_line": 14,
          "end_column": 5
        },
        "notes": ["use `@NAME` for a deliberate one-off cue"]
      }
    ]
  }
]
```

Each diagnostic uses the shared milestone-19 envelope: lowercase `severity`
(`info`, `warning`, `error`), stable `code` and verbatim `message`, optional
`location` with 1-based `file`, `line`, `column`, `end_line`, `end_column`
(end exclusive; Downstage `line_col` uses Unicode scalar columns), and optional
ordered `notes` when Downstage supplied them. A missing span produces `null` or
an omitted location; locations are never invented. Text output uses the same
`error[CODE]: message`/location/caret rendering as other Fugue diagnostics,
followed by `note:` lines, and prints `<path>: ok` for clean files. Warning-only
files exit 0 unless `--deny-warnings` is given; any error or denied warning
exits 1.

`fugue script parse` parses one file without semantic validation. `--json`
prints:

```json
{
  "path": "play.ds",
  "script": {
    "id": "downstage",
    "elements": [
      {
        "id": "el-0123456789abcdef",
        "kind": "dialogue",
        "speaker": "ALICE",
        "text": "Hello, world.",
        "parent": "",
        "line": 4,
        "column": 1,
        "end_line": 4,
        "end_column": 14,
        "play": "A Short Play"
      }
    ]
  },
  "diagnostics": []
}
```

Elements are in document order with the block-to-element mapping, parent links,
play titles and stable FNV-1a IDs defined in LANGUAGE_SPEC §17.1. `parse` exits
0 when there are no error diagnostics and 1 when parser errors exist. Text mode
prints the projection and diagnostics for humans.

`fugue script fmt FILE...` parses first (invalid source is reported and never
rewritten), writes canonical Downstage using `downstage-syntax`, and with
`--check` exits 1 when a file would change (or contains parse errors). `fugue
fmt` remains the Fugue `.fugue` formatter; `fugue script fmt` never accepts
`.fugue` files as Downstage or vice versa.

### 10.2 Exit codes and dependency boundary

`fugue script` follows the shared CLI exit codes: `0` success, `1` parse/
validation/import error, denied warning or failing `fmt --check`, and `2` usage
or local I/O error.

`downstage-syntax`, `downstage-script`, `downstage-render` and
`downstage-import` are published crates.io dependencies pinned in the workspace
and lockfile; no private git dependency or submodule is used. The adapter and
`downstage` native module depend only on the syntax/script crates. Only the
CLI/import layer links `downstage-import`/`downstage-render`, so zip, HTML
parsing and importer dependencies do not enter `fugue-lang-host`, runtime, WASM or
deployment artifacts. Package manifests declare the `downstage` native module
through `[native]`; missing or mismatched modules fail closed before
compilation or tests.

### 10.3 Deferrals

Milestone 20 does not add `.ds` script assets or show-graph score binding,
Downstage HTML/EPUB export (upstream M2), PDF import/export, a `.ds` language
server, or duplicate `dsx` corpus/catalog/download commands. Fountain is not a
supported import format; `dsx` remains the standalone Downstage tool for its
corpus, catalogue and downloader.
