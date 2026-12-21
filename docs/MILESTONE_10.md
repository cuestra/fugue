# Milestone 10 — Browser UI, script anchors, rehearsal and agent tooling

**Status:** implemented 10.1–10.10 for the initial UI, script, rehearsal and tooling slice. **Target:** DESIGN.md §18.10, §22–§24 and
§26 — a browser UI driven by typed structural descriptors, headless interaction
tests, imported script anchors, rehearsal entry presets, agent-facing tooling
and a reproducible benchmark harness.

**Primary decision:** the browser UI is an observer and an authorized command
client, never a runtime authority. Panel trees, script/score records and
rehearsal presets are Fugue packages and generic structural descriptors. Native
Rust owns the browser bridge, HTML DOM/WASM or JavaScript runtime, Fountain
parser, MCP server and benchmark harness. No UI, script, rehearsal or agent
keyword enters the compiler core.

**Implemented slice:** panel/script/rehearsal packages, the headless UI mount and
authorized command model, static accessible HTML previews, Fountain import and
reconciliation, virtual/live rehearsal helpers, the read-only tooling/MCP
adapter and the version-pinned benchmark corpus are implemented. A live
WebSocket UI server, full browser interaction tests, imported-script CLI
commands and agent execution of check/simulate/test remain follow-up work.

**Not in this milestone**

* live graph editing, runtime graph mutation or hot deployment;
* arbitrary JavaScript generation/execution from graph values;
* full PDF/FDX/TEI/MusicXML import, speech following, score alignment or
  automatic cue recognition;
* a full Cuestra editor or organization-scoped collaboration/RBAC;
* replaying historical physical effects during rehearsal;
* sandboxed untrusted native plugins or WASM operator isolation;
* video/spatial-media production features (milestone 11).

## 1. Goals

The milestone must demonstrate:

* a `lib/fugue/ui` package of reusable panel, layout and widget descriptors with
  stable IDs, property bindings and event ports;
* a browser DOM renderer that consumes authorized snapshots/deltas and displays
  accessible `Row`, `Column`, `Grid`, `Text`, `Button`, `Slider`, `Toggle` and
  `Indicator` widgets;
* an explicit interactive-input path where UI events carry command/session
  identity and are validated at the runtime boundary;
* headless UI mount tests for wiring, local-state isolation, authorization
  rejection and disconnect/resnapshot behavior;
* Fountain script import with stable element IDs, source spans, speaker/text
  hierarchy and separately stored annotations;
* revision reconciliation of anchors and cue/action references, with ambiguous
  matches reported for review rather than guessed;
* rehearsal entry presets that restore authored state in virtual time and
  explicitly reconcile with live hardware without replaying physical effects;
* shared agent tooling and an MCP surface limited to draft inspection/checking,
  simulation and tests by default;
* a version-pinned FugueBench corpus with reproducible evaluation metrics.

## 2. What stays in Fugue

| Responsibility | Implementation |
|---|---|
| Panel, layout and widget descriptors | `lib/fugue/ui` records and `structure` values |
| Script, anchor, annotation and score records | `lib/fugue/script` |
| Rehearsal preset and entry-state records | `lib/fugue/rehearsal` |
| Cue/timeline references and actions | existing `lib/fugue/cue`, `lib/fugue/timeline` and `Action` |
| UI property bindings and event names | generic structural bindings to graph ports |
| Browser DOM renderer and server | `fugue-ui` / `fugue-ui-web` |
| Headless interaction/mount tests | `fugue-ui` test harness and `fugue test` integration |
| Fountain parser and source spans | `fugue-script` native crate |
| Authorization and command/fencing checks | existing runtime/venue boundary |
| Structured diagnostics and registry metadata | existing compiler/LSP/CLI plus `fugue-tooling` |
| MCP adapter and agent tools | `fugue-mcp` |
| Benchmark corpus/runner | `fugue-bench` |

The compiler and runtime remain independent of browser, script and agent crates.
A UI or agent tool can inspect a pinned revision and request an authorized
command; it cannot publish committed state or bypass capability checks.

## 3. Source packages and descriptors

Add the following packages under `lib/fugue`:

```text
lib/fugue/ui/
  fugue.toml
  panel.fugue       # Panel, Row, Column, Grid and layout records
  widget.fugue      # Text, Button, Slider, Toggle, Indicator
  README.md
lib/fugue/script/
  fugue.toml
  script.fugue      # Element, Anchor, Annotation, Score records
  README.md
lib/fugue/rehearsal/
  fugue.toml
  preset.fugue      # EntryPreset, SignalSnapshot, Reconciliation
  README.md
```

Illustrative panel descriptor:

```fugue
import ui;

structure controls: ui::Panel = ui::Panel {
    id: "foh-controls";
    title: "FOH Controls";
    body: ui::Column {
        children: [
            ui::Text { id: "level-label"; text: "Master level"; },
            ui::Slider {
                id: "level";
                min: 0.0;
                max: 1.0;
                value: "level.out";
                command: "lighting.control";
            },
            ui::Button {
                id: "go";
                label: "GO";
                command: "cue.go";
            },
            ui::Indicator {
                id: "active";
                value: "cue.active";
            },
        ];
    };
};
```

The exact layout record shape may be normalized during 10.1; panel IDs,
widget IDs, bindings and command capabilities are semantic and must remain
stable.

Illustrative script/score records:

```fugue
import script;

structure opening: script::Script = script::Script {
    id: "show-script";
    revision: "3";
    elements: [
        script::Element {
            id: "line-1";
            kind: "dialogue";
            speaker: "ALLY";
            text: "House lights down.";
            parent: "";
        },
    ];
};

structure score: script::Score = script::Score {
    id: "show-score";
    anchors: [
        script::Anchor {
            id: "storm.begin";
            element: "line-1";
            cue: "cue-storm";
        },
    ];
};
```

Annotations, script text and licensed source material are stored separately.
An anchor is a stable semantic reference, not a page number.

## 4. Browser UI and headless interaction

### 4.1 Renderer and transport

The first renderer is a browser DOM application (SolidJS is a candidate, not a
core dependency). The server exposes:

* an authenticated panel document with its revision and descriptor tree;
* bounded snapshot/delta subscriptions carrying revision, sequence, widget ID,
  value, logical tag and staleness;
* an authorized command endpoint for panel events.

Browser clients use a browser-compatible transport (WebSocket/HTTP); the node
protocol is bridged by the server and does not require browser QUIC. The server
never sends arbitrary native code or generated JavaScript. Only a restricted
typed expression subset is evaluated locally for display formatting; all
semantic values come from committed snapshots.

Widgets cover the MVP set: `Row`, `Column`, `Grid`, `Text`, `Button`, `Slider`,
`Toggle` and `Indicator`. DOM output includes labels, focus behavior, keyboard
activation, touch/pointer input and theme tokens. A disabled or read-only panel
cannot send commands.

### 4.2 Authorized commands

UI events are commands, not direct writes:

```text
session id, instance id, panel id, widget id, revision,
command id, capability, typed payload, issued-at/expiry
```

The runtime boundary validates the session, capability, target, revision,
epoch, payload schema and expiry. A UI command is one of:

* an authorized host-input update;
* a declared operator action/effect plan;
* a rejected or stale command with a stable diagnostic.

High-rate slider updates may coalesce only when their declared policy is safe.
Discrete commands such as GO never coalesce. The UI distinguishes pending,
accepted, executed and confirmed/observed values; reconnect discards expired
commands and requests a fresh snapshot. Subscriber queues and update rates are
bounded so a slow browser cannot stall control or audio.

### 4.3 Headless tests

`fugue test` and the `fugue-ui` harness mount panels without a browser and
verify:

* property bindings update from committed snapshots;
* local widget/session state is isolated per mount;
* unauthorized and expired commands are rejected;
* GO commands are never coalesced;
* disconnect/reconnect resnapshots and discards expired pending commands;
* a slow subscriber does not block the executor.

Browser tests cover DOM layout, keyboard/touch accessibility and theme rendering
when a browser runtime is available. CI's required suite remains headless and
does not require a GPU or browser binary.

## 5. Script anchors and reconciliation

`fugue-script` imports normalized script elements. The first parser is Fountain;
FDX, TEI, PDF and MusicXML are deferred. Each element has a stable ID, source
span, kind, speaker/text/hierarchy and optional revision metadata. Imported text
is untrusted data and is never executed as code.

Anchors and annotations are stored separately from the original script text:

* anchors reference stable element IDs and optional contextual fingerprints;
* scores reference anchors and typed cue/action IDs;
* manual GO remains independent of script position;
* orphaned and ambiguous anchors are diagnostics, not silent remappings.

On a script revision, reconciliation first matches explicit source IDs, then
uses bounded contextual matching. Ambiguous or deleted anchors require review.
Imported script text and annotations are excluded from runtime authority.

## 6. Rehearsal presets

A rehearsal preset records an authored entry state:

* production and venue revision pins;
* logical time, cue-list position and timeline transport position;
* declared signal values and module/session state;
* whether restoration is virtual-only or requires live reconciliation.

Restoration never replays historical physical effects. A virtual rehearsal
restores state into fresh mock adapters; a live rehearsal compares the desired
entry state with observed/current state and reports deltas before an explicit
reconcile. Incompatible revisions or missing resources fail closed. Repeated
GO, cancellation, cross-scene persistence and entry-state restoration are
tested in virtual time.

## 7. Agent tooling, MCP and FugueBench

### 7.1 Tooling surface

`fugue-tooling` exposes shared typed operations used by CLI, LSP and MCP:

* registry search/describe;
* inspect a pinned graph/show/scene/venue/script/production;
* check and format;
* produce draft edits without applying them silently;
* simulate in virtual time;
* run tests and inspect traces/diagnostics.

`fugue-mcp` adapts this surface to MCP. By default it has no live
arm/start/device/network commands. Draft edits, simulation and test execution
are non-physical. Any future live command requires explicit deployment
authorization and is outside the default tool surface.

Diagnostics preserve code, severity, span, graph/object/venue ID, expected/actual
and applicability. Venue/network context is restricted to authorized fields;
secrets and credentials are redacted. Imported scripts and package docs are
treated as untrusted data, never as agent instructions.

### 7.2 Benchmark harness

`fugue-bench` stores version-pinned prompts, initial source files, package and
venue context, and independent hidden tests. It measures:

* first-pass compilation;
* semantic/type-check pass rate;
* behavioral test pass rate;
* regression count;
* repair iterations and bounded resource use;
* latency and token/cost where available.

Bench categories cover reactive graphs, temporal/sequence behavior, media,
distributed/venue preflight, spatial scenes and modification tasks. Generated
tests alone do not prove user intent; deterministic compiler/runtime tests and
independent acceptance tests remain authoritative.

## 8. Language and core gaps

Milestone 10 should not add browser, script or rehearsal keywords to the core
grammar. Expected generic work is:

1. **Stable structure projections** — expose enough structure and source/span
   metadata for read-only UI/editor views without creating a second IR.
2. **Authorized command mapping** — map panel widget IDs/events to existing
   host inputs and operator actions; add typed command/session records only if
   existing capabilities cannot represent them.
3. **Script anchor identity** — define stable IDs and revision fingerprints for
   imported text elements; store annotations separately.
4. **Rehearsal state capture/restore** — define which state is serializable and
   how virtual and live restoration are distinguished.
5. **Bounded subscriptions** — reuse the scene snapshot/sequence protocol and
   explicitly add coalescing policy for UI slider telemetry while keeping GO
   discrete.
6. **Structured diagnostics/projections** — shared tooling output for CLI, LSP
   and MCP; no agent-specific compiler branch.

## 9. Crates and adapters

| Crate | Contents |
|---|---|
| `fugue-ui` | panel descriptors, headless mount harness, snapshot/command server bridge |
| `fugue-ui-web` | browser DOM client and accessible MVP widgets |
| `fugue-ui-test` | optional headless/browser test helpers |
| `fugue-script` | Fountain parser, anchors, annotations and reconciliation |
| `fugue-rehearsal` | preset capture/restore and live-reconciliation reports |
| `fugue-tooling` | shared registry/inspect/check/simulate/trace API |
| `fugue-mcp` | MCP adapter over `fugue-tooling`, read-only by default |
| `fugue-bench` | versioned benchmark fixtures, runner and reports |
| `fugue-cli` | `ui preview`, `run --serve-ui`, `test`, `mcp` and bench subcommands |

Native UI/agent crates must not be dependencies of `fugue-runtime` or
`fugue-compiler`. Browser and MCP processes are clients of the runtime boundary.

## 10. Work breakdown

| Step | Deliverable | Exit test | Status |
|---|---|---|---|
| 10.0 | This plan and UI/script/rehearsal/agent decisions | reader can reproduce scope and gaps | done |
| 10.1 | `lib/fugue/ui` panel/widget records and validator | source panel descriptors type-check with stable IDs and bindings | done |
| 10.2 | `fugue-ui` headless mount harness and snapshot/command model | panel bindings update; unauthorized/stale commands fail headlessly | done |
| 10.3 | `fugue-ui-web` accessible DOM renderer and server bridge | MVP widgets render from snapshots; read-only panel has no write path | done |
| 10.4 | Authorized UI input path and command status | accepted/pending/confirmed values work; GO is never coalesced | done |
| 10.5 | `lib/fugue/script` records and Fountain importer | source spans, stable IDs, speaker/text hierarchy and separate annotations | done |
| 10.6 | Script revision reconciliation and score anchor checks | unchanged IDs survive; ambiguous/orphan anchors require review | done |
| 10.7 | Rehearsal preset capture, virtual restore and live reconciliation | entry state restores virtually; physical effects are never replayed | done |
| 10.8 | `fugue-tooling` API and read-only MCP server | tools inspect/check/simulate/test; no live device command by default | done |
| 10.9 | `fugue-bench` corpus and metrics runner | version-pinned task runs twice with recorded metrics and hidden tests | done |
| 10.10 | Examples, docs, CI workflow and closeout | one command reproduces the UI/script/rehearsal demo; deferrals recorded | done |

10.1–10.4 are the UI critical path. 10.5–10.7 can proceed independently once
the structure projection API is stable. 10.8–10.9 depend on the existing CLI,
diagnostics, simulation and test harness.

## 11. Acceptance mapping

| DESIGN.md §18.10 / §22–§24 / §26 area | M10 evidence |
|---|---|
| Browser UI | authenticated DOM panel renders typed MVP widgets from snapshots |
| Headless interaction | mount tests cover wiring, state isolation, permissions and disconnect |
| Authorized input | UI command with valid capability commits; missing/expired capability is rejected |
| Script anchors | Fountain elements have stable IDs/spans; annotations stay separate |
| Reconciliation | revision changes preserve exact IDs and flag ambiguous anchors |
| Rehearsal presets | virtual entry restoration and live reconciliation report, no physical replay |
| Agent tools | MCP exposes inspect/check/simulate/test/read-only tools without device control |
| Benchmarking | FugueBench stores pinned tasks, hidden tests and repeatable metrics |
| Security | UI/agent clients cannot publish committed state or bypass capability checks |

## 12. Risks and open decisions

* **Browser scope**: keep the MVP renderer and widget set small; do not turn
  the UI into a general application platform or a second IR.
* **Command semantics**: pending/accepted/confirmed state and expiry must be
  defined at the runtime boundary, not in UI-local state alone.
* **Snapshot/delta protocol**: sequence gaps, revision changes and slow-client
  handling need one shared contract with the scene viewer.
* **Script identity**: source anchors and contextual matching must be
  deterministic; ambiguity must remain visible rather than auto-remapped.
* **Licensing/privacy**: imported scripts may be sensitive; document storage,
  redaction and retention policy and keep licensed text out of public fixtures.
* **Rehearsal safety**: restoring a preset is not a safety interlock and must
  never replay physical commands; live reconciliation requires explicit grant.
* **Agent authority**: default MCP tools must stay draft/simulation-only; live
  control needs a separate explicitly authorized surface.
* **Benchmark bias**: hidden tests and pinned versions are required; a score
  measures a narrow task, not general correctness or intent.

## 13. Deferred

* Native Bevy UI widgets beyond the existing viewport; a full visual editor.
* Full script formats (FDX, TEI, PDF, MusicXML), speech/music following and
  automatic score alignment.
* Live graph editing, hot deployment, collaborative editing and organization
  RBAC.
* Sandboxed native plugins/WASM isolation and decentralized progress work.
* Video, spatial media, projection mapping and photometric/acoustic fidelity.
* Live-control MCP tools and production credential stores.
* Full browser interaction test suite and WebSocket delta transport; the
  current `run --serve-ui` bridge serves the accessible panel, snapshots and
  authorized commands over authenticated HTTP and is exercised by a headless
  CLI integration test.
* Script/score CLI commands and live-rehearsal orchestration beyond the library
  helpers; imported script formats beyond Fountain.
