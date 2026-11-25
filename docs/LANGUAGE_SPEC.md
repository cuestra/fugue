# Fugue — Language Specification

**Version:** 0.3 draft · **Status:** proposed semantics, not an implemented standard

**Resolved in 0.3.** Seven contradictions that implementing the core profile turned up in 0.2, each now answered in the section named: `<-` precedence and orientation (§3.3); the sink-first connection form (§3.3); `->` replaced by `<-` in edge declarations (§3.4); member access, dotted calls and clocks (`p.play()`, `audio.rms()`, `show.now()`) (§3.2); units and dimensions, which §9 was quietly contradicting (§4.1); where simultaneous-event priority is declared (§5); and where a signal's initial value comes from (§5). `deploy` and a stray top-level `object` were corrected in the declaration list, the operator table gained the tokens §3 only described in prose (§3.1), and the deployment grammar became explicit while staying provisional (§3.4). Findings and what is deliberately still open: docs/SEMANTICS.md §11.

## 1. Scope and conformance

The language describes distributed, time-aware, heterogeneous dataflow programs for multimedia and cyber-physical systems. Its primary applications are show control, interactive installations, audio processing, video composition and device orchestration. It is not a safety-certified motion-control language or a general-purpose systems language. Rust supplies native operators and host integration.

MUST, SHOULD and MAY describe requirements of a future conforming implementation. Examples are proposed syntax. The initial profile supports scalar signals, events, fixed graph topology, audio assets and explicit placement; video, advanced transport and the spatial profile are extensions. Unsupported constructs MUST produce diagnostics rather than silently degrade semantics.

## 2. Program model

A program elaborates into a finite typed graph of operator instances, ports and edges. Operators may be pure, stateful or effectful. Graph construction occurs before execution; runtime values cannot create arbitrary graph topology. Bounded polyphony is represented by a stateful operator, not dynamic graph construction. A module may define reusable graph templates with compile-time parameters. Names are lexical, immutable bindings; mutable state exists only within declared stateful operators. A deployment binds logical endpoints to physical resources and assigns operators to nodes.

```rust
import audio::{player, gain, output};
import osc;
asset thunder: Audio = "assets/thunder.wav";
clock show = ptp(domain: 0);
node foh;
node stage;

@stage event go: Event<Unit> = osc.trigger("/go");
@foh let p = player(thunder);
@foh signal level: Signal<Decibels> = constant(-12dB);
@foh output("main") <- p.audio |> gain(level);
on go { p.play(at: show.now() + 200ms); }
```

The handler emits a timestamped command to the player, rather than executing a remote Rust function synchronously. A deployment MUST validate clock availability, endpoint bindings and assets before arming.

## 3. Lexical and syntactic structure

Source is UTF-8. Identifiers initially use ASCII letters, digits and underscores, beginning with a letter or underscore. Keywords are reserved. `//` introduces a line comment. Strings use double quotes and conventional escaped quote, backslash and newline. Numeric literals are decimal integers or floating-point numbers; unit suffixes are lexical tokens attached to numbers. Whitespace is insignificant outside strings. Semicolons terminate declarations and statements.

The following EBNF defines the core surface grammar. Expression precedence is specified in §3.1; `type` includes qualified names and generic arguments; module paths use `::` and member access uses `.`, which §3.2 defines in terms of what the receiver resolves to. Deployment statements appear only inside a `deploy` block (§3.4).

```ebnf
program    = { declaration } ;
declaration = import | asset | clock | node | binding | connection | handler
            | sequence | scene | deploy ;
import     = "import" path [ "::" "{" ident { "," ident } "}" ] ";" ;
asset      = "asset" ident ":" type "=" string ";" ;
clock      = "clock" ident "=" expr ";" ;
node       = "node" ident ";" ;
placement  = "@" ident ;
binding    = [ placement ] ("let" | "signal" | "event") ident [ ":" type ] "=" expr ";" ;
connection = [ placement ] target "<-" source ";" ;
handler    = "on" expr "{" { action } "}" ;
action     = call ";" ;
sequence   = "sequence" ident "{" { at_clause } "}" ;
at_clause  = "at" expr "{" { action } "}" ;
expr       = tuple | literal | path | call | field | unary | binary | "(" expr ")" ;
literal    = number [ unit ] | string | boolean ;
number     = integer | float ;
boolean    = "true" | "false" ;
call       = expr "(" [ argument { "," argument } ] ")" ;
argument   = [ ident ":" ] expr ;
field      = expr "." ident ;
path       = ident { "::" ident } ;
type       = path [ "<" type { "," type } ">" ] ;
unary      = ( "-" | "!" ) expr ;
binary     = expr ( "*" | "/" | "+" | "-" | "<" | "<=" | ">" | ">="
                  | "==" | "!=" | "&&" | "||" | "|>" ) expr ;
scene      = "scene" ident "{" { object } "}" ;
object     = "object" ident ":" type "{" { property | object } "}" ;
property   = ident ":" expr ";" ;
tuple      = "(" expr "," expr { "," expr } ")" ;
```

`target`, `source` and `unit` are resolved rather than parsed: `target` is an expression that MUST resolve to a writable input port or sink, `source` an expression that resolves to a producer, and `unit` an identifier that MUST name a declared unit (§4.1) with no whitespace between it and the number (`200ms` is one literal; `200 ms` is a number followed by an identifier, which is not an expression).

Named arguments MUST follow positional arguments, and an argument name MUST be one the operator declares. Comparisons do not chain. Placement on a binding applies to newly instantiated operators, not upstream references; unannotated placement is resolved by deployment or a single-node default.

### 3.1 Expressions and precedence

| Level (tightest first) | Operators | Associativity |
|---|---|---|
| postfix | call `f(…)`, member `.name` | left |
| unary | `-`, `!` | right |
| multiplicative | `*`, `/` | left |
| additive | `+`, `-` | left |
| comparison | `<`, `<=`, `>`, `>=` | non-chaining |
| equality | `==`, `!=` | non-chaining |
| conjunction | `&&` | left |
| disjunction | `||` | left |
| pipeline | `|>` | left |

`and`, `or` and `not` are not operators and are not reserved words. `x |> f(y)` elaborates to `f(x, y)`, and because the pipeline is left associative `a |> f |> g` is `g(f(a))`. Parentheses group as usual. The unit suffix on a literal is not an operator: `-12dB` is unary minus applied to the level literal `12dB`.

### 3.2 Member access, calls and pipelines

`.` is one parse rule — member access on an expression — and name resolution decides what it denotes, from what the receiver is:

- **module** (`audio.rms`, `osc.trigger`): the member names an operator of that module. The receiver contributes no argument of its own, so the arguments are exactly those written and the pipeline rule above supplies the piped value: `mix |> audio.rms(window: 20ms)` elaborates to `audio.rms(mix, window: 20ms)`.
- **operator instance or signal binding** (`p.audio`, `p.play(…)`): the member names a port or an operator on that instance. A *call* on it inserts the receiver as the first positional argument, so `p.play(at: t)` is `play(p, at: t)` and `music.play()` is `play(music)`.
- **clock** (`show.now()`): an explicit clock read (§6) and thus an effect, not a pure computation. `show.now()` is `now(show)`; §2's `p.play(at: show.now() + 200ms)` is one such read.
- **scene object** (`auditorium.actor.position`): a property port of that object (§12.1). Member access chains left to right — scene, then object, then property.

Because the distinction is resolved after parsing, a qualified call has a single syntactic form whether or not the receiver turns out to be a module, and a pipeline can feed a module-qualified operator without special syntax.

### 3.3 Connections

A connection is written target first: `target <- source`. The left side is always the consumer, wherever `<-` appears — a statement here, an edge declaration in §3.4 — so orientation is one rule rather than one per context.

`<-` is a statement form, not an expression operator. It binds looser than every operator in §3.1, including `|>`, and a connection may not be nested or used as a subexpression. `output("main") <- p.audio |> gain(level)` therefore parses as `output("main") <- (p.audio |> gain(level))`, never as `(output("main") <- p.audio) |> gain(level)`.

The target MUST resolve to a writable input port or sink, and each input MUST have exactly one producer unless an explicit merge operator supplies it.

### 3.4 Deployment statements

`deploy` binds logical endpoints to physical resources. It is a top-level declaration whose statements also appear in §12.3.

```ebnf
deploy         = "deploy" "{" { place_stmt | edge_stmt | bind_stmt | observe_stmt } "}" ;
place_stmt     = "place" path "on" ident ";" ;
edge_stmt      = "edge" target "<-" source "{" { edge_property } "}" ;
edge_property  = ( "consistency" | "timeout" | "fallback" | "clock" ) ":" expr ";" ;
bind_stmt      = "bind" path "using" expr "on" ident ";" ;
observe_stmt   = "observe" path "using" expr "on" ident ";" ;
```

`place` names an operator instance or a binding, not a bare signal expression. `edge` refines a connection the graph already contains, using the §3.3 orientation (target first); it MUST NOT introduce an edge between ports the graph does not connect. `bind` and `observe` attach a physical or observational adapter to a logical object or resource and take an operator expression, which is how a fixture profile or a visualizer is configured.

This grammar stays provisional. The fields a planner needs — cost hints, transport constraints, capability requirements, per-edge queue and fallback policy — are named in §7 and DESIGN.md §5 but not enumerated here, and §13 keeps that open.

## 4. Types and values

| Type | Meaning |
|---|---|
| `Bool`, `I64`, `F64`, `String`, `Unit` | Scalar values |
| `Option<T>`, `Result<T,E>` | Explicit absence and failure |
| `Signal<T>` | Latest committed value in a logical time domain |
| `Event<T>` | Discrete occurrence, with payload and identity |
| `Stream<T>` | Ordered timed media units, with format and clock contract |
| `Asset<T>` | Immutable typed content reference |
| `Instant<C>`, `Duration` | Clock-specific timestamp and elapsed interval |
| `Source<T>`, `Sink<T>` | Typed endpoint capabilities |

Types are static; no implicit narrowing, signal-to-event conversion or clock conversion. Record and enum types are supplied by registered modules in the core profile. Units are part of the type: §4.1 states the dimensions, the arithmetic rules and how a literal's unit suffix is checked. Instants from different clocks cannot be compared without a mapping. Wire types require stable schemas; local handles, GPU textures and native pointers cannot cross nodes as ordinary values.

Media kinds are registered asset types, not new categories of value: `Audio`, `Video` and `Model3D` (§8, §12.1) are module-provided aliases for `Asset<…>` carrying a media kind. That is why `asset thunder: Audio = "assets/thunder.wav";` names a type rather than a variable, and why an asset always crosses an edge as a content reference rather than as content.

### 4.1 Units and dimensions

A numeric literal's unit suffix names its dimension, and the dimension is part of the value's type. The core profile's units are the ones §4 lists, grouped by dimension:

| Dimension | Units |
|---|---|
| time | `ms`, `s` |
| frequency | `Hz`, `kHz` |
| level | `dB` |
| length | `m` |
| angle | `deg` |
| dimensionless | a bare number, e.g. `0.0` |

* **Dimensions do not mix implicitly.** `Signal<Decibels>` and `Signal<F64>` are distinct types, so a dimensionless value is never silently a level, a length or an angle; the only implicit conversion is between units *of the same dimension*, which §4 already allows (`500ms` and `0.5s` denote one value).
* **Arithmetic is dimension-checked.** `+`, `-`, `==` and the comparisons require identical dimensions, and an error names both sides. `*` and `/` combine dimensions: a `Duration` times a frequency is dimensionless, and a length divided by a duration is a velocity, which the core profile has no unit for and which therefore cannot be stored in a `Signal` until a module registers it.
* **Levels are logarithmic.** A `dB` value supports addition and comparison within its dimension and nothing else: multiplication or division of two `dB` values is invalid, and so is dividing a `dB` value by a number. Conversion to a linear ratio is explicit, and `audio.gain` (§2 imports it) *is* that conversion — which is why a `Signal<Decibels>` can drive an audio chain while `dmx.intensity`, a ratio, needs the explicit conversion first.
* **Time is not a duration.** `Instant<C> + Duration` yields `Instant<C>`, `Instant<C> - Instant<C>` and `Duration - Duration` yield `Duration`, and `Duration * F64` yields `Duration`. An `at` clause and a playback offset take a constant of dimension time; an instant in their place is a type error rather than an implicit "now".
* **Constants where the grammar says so.** A parameter (`beam_angle: 15deg`), a sequence's `at` clause and an asset path are elaborated before execution, so a signal in those positions is a type error. Reactive positions take signals, as the examples in §2 and §9 show.

## 5. Reactive semantics

A signal has an initial value or an explicit `Option<T>` absence. The initial value comes from the binding's `=` expression (§3), which MUST be constant or a producer expression that is instantiated into the graph; an operator's own initial state is part of its registered contract (DESIGN.md §6), not something a deployment infers. A signal whose producer declares no initial value is **absent** until it is first written, and its consumers observe absence — never a zero, never the last value of some other tag. A value that is legitimately absent from time to time SHOULD be typed `Signal<Option<T>>` so that absence is in the type rather than in a convention. A signal update is a replacement, not an event history. Pure functions lift pointwise over signals; constants may be promoted to constant signals. Events never lift implicitly. `map`, `filter`, `merge`, `hold(initial)` and `changes()` provide explicit conversions. `changes()` emits only on unequal committed values according to the type's equality contract. Stateful operators declare their initial state and evaluation trigger. A smoothing operator evaluated only on input changes does not continue evolving without a clock trigger.

Each logical occurrence has a tag `(epoch, logical_time, microstep)` and a stable origin/sequence identity. Epochs identify deployments or explicit restarts. Within a tag, a consistent graph evaluates in dependency order and commits outputs only after all required inputs are resolved. An unchanged dependency retains its prior value; absence of an update must be established by progress information, not guessed from silence. Simultaneous events are ordered by declared priority, then stable origin and sequence identity. Priority is declared where the occurrence is produced — a named argument on the event source, e.g. `event go: Event<Unit> = osc.trigger("/go", priority: 10);` — and defaults to 0. A **higher** value runs first; equal priorities fall through to origin and sequence, so declaring priority is only necessary when arrival order is not the order you want. Occurrences the runtime produces on its own (clock ticks, scheduled inputs) follow the same rule; the defaults in use are recorded in docs/SEMANTICS.md §2. Independent effects may run concurrently; no global physical ordering is implied.

Cycles of instantaneous dependencies are rejected. Feedback requires an explicit delay or state operator that reads a previous committed value. Zero-duration event feedback is rejected unless statically bounded. A pure operator MUST not access external time, random state or I/O except through explicit inputs. Determinism applies to the same graph, initial state, ordered input trace and operator versions; bitwise cross-platform floating-point equality is not guaranteed.

## 6. Time and scheduling

Logical time orders computation; presentation time determines when external output is intended to occur. A clock maps logical or media time to a physical time domain with measured uncertainty. PTP, monotonic clocks, audio sample clocks and display clocks are distinct domains. `show.now()` is an explicit clock read in an effect handler, recorded for replay. Clock corrections MUST NOT silently move already committed logical time backwards.

```rust
sequence finale {
    at 0s { music.play(); film.play(); }
    at 2s { wash.fade(to: 1.0, over: 3s); }
}
on go { finale.start(at: show.now() + 200ms); }
```

A sequence is a reusable finite relative schedule. Each start creates an invocation identity; relative actions inherit its base presentation timestamp. In the core profile overlapping invocations are rejected unless the target explicitly supports them. Equal offsets use source order for command identity, not a guarantee of simultaneous physical effects. Stop/cancel prevents future uncommitted actions; it cannot undo effects already performed. Pause/seek of an entire sequence is deferred; media players support their own explicit controls.

Late commands require a declared policy: reject, execute immediately, or catch up where the operator supports seeking. Default is reject with a diagnostic. Animation is a time-indexed signal evaluated on a consumer clock; endpoints and interpolation curve are explicit. Synchronisation claims are conditional on clock uncertainty, buffering and device latency; no hard real-time guarantee is implied.

## 7. Distribution and consistency

A deployment may place operators explicitly or bind them via a planner. Remote edges preserve type and declared semantics. The core supports two consistency policies: `consistent` for tag-aligned control dependencies and `latest` for telemetry-like signals. The field that carries the choice is `consistency`, in the spec (§3.4) and in the IR alike. A consistent join waits for required input versions or progress watermarks. A deadline expiry faults the join; it MUST NOT combine mismatched versions while claiming consistency. Latest joins may observe mixed versions and MUST be explicitly selected. The compiler rejects a latest edge entering a consistent region unless an explicit resampling boundary is present.

Events use reliable delivery within a live session, stable IDs and bounded deduplication. Reconnection does not imply replay of expired commands. Exactly-once external effects across crashes are not guaranteed. Signals may coalesce intermediate updates only on latest edges. Disconnect policies are explicit: fault, hold with staleness metadata, or a declared fallback after a timeout. Default is fault. A fallback is not a safety interlock.

```rust
// Deployment statements (§3.4). Note the orientation: the target is on the
// left, as it is for every connection.
deploy {
    place tracking on stage;
    place wash on foh;
    edge wash.position <- tracking.position {
        consistency: latest;
        timeout: 500ms;
        fallback: hold_last;
    }
}
```

## 8. Assets

Asset declarations resolve to immutable content identities, media kind, size and validated metadata. Paths are build-time locators, not runtime identity. A manifest pins the content digest and required decoder capabilities. Asset availability is separate from readiness: a player may require decoding, indexing or prebuffering before it can arm. Missing or corrupt required assets prevent arming. Replacement produces a new asset identity and deployment revision. Assets are never implicitly copied as signal payloads.

## 9. Media streams

An audio stream describes sample format, sample rate, channel layout and clock. A video stream describes pixel format, dimensions, frame rate (rational or variable), colour metadata and clock. Each unit carries a presentation timestamp and duration; audio blocks additionally identify sample count. Local buffers may be borrowed or reference-counted under backend-specific ownership rules. Fan-out must not permit concurrent mutation. Encoded streams are distinct from decoded streams. Format negotiation occurs before arming; incompatible formats require explicit conversion or a deployment policy authorising it.

```rust
@foh let music = audio.player(track);
@foh let mix = audio.mix(music.audio, audio.input("mic"));
@foh signal energy: Signal<F64> = mix |> audio.rms(window: 20ms);
@foh audio.output("main") <- mix;
@stage dmx.intensity <- energy.clamp(0.0, 1.0);
```

Here `energy` is declared dimensionless (`Signal<F64>`), which is what makes `clamp(0.0, 1.0)` type-check and what makes it a valid intensity: an rms published as `Signal<Decibels>` would need the explicit level-to-ratio conversion of §4.1 before it could drive a ratio-typed property.

Media operators run in specialised clocked domains. Signals entering audio processing are sampled or delivered as timestamped automation; interpolation and late-update policy are declared. Stream analysis emits signals/events at declared rates and timestamps. Cross-clock media edges require resampling, retiming or explicit synchronisation. Queues are bounded: audio underrun produces declared silence/fault, video may drop late frames, and offline processing may backpressure. Live capture cannot assume unlimited backpressure. Remote media transport is chosen from compatible capabilities, e.g. RTP/AES67 or ST 2110; these are optional profiles, not core protocol implementations.

Players expose play, pause, stop and seek commands, status and position signals, completion/error events and media outputs. Completion refers to the declared playback endpoint (decoded end or presented end), not an unspecified callback. Polyphonic players declare voice count and exhaustion policy. A player instance owns its playback state; two players of one asset are independent.

## 10. Rust interoperability

Registered modules export stable operator identifiers, versioned schemas, port types, parameters, execution class, effect capabilities and factory functions. Pure Rust functions can lift over signals; purity is a trusted contract, not proven by macros. Stateful operators expose initialization and evaluation; audio processors receive preallocated buffers; video processors receive local GPU handles; async sources/sinks operate outside real-time callbacks. Native Rust types require explicit schema mapping for distributed use. No stable Rust ABI is assumed. The host may build the graph through a typed Rust SDK without parsing source. Plugins must not silently introduce undeclared effects or clock dependencies.

## 11. Errors, lifecycle and security

Compile-time errors include unresolved symbols, invalid types, instantaneous cycles, conflicting producers and incompatible clock/placement constraints. Deployment errors include unavailable modules, devices, assets and incompatible capabilities. Runtime errors are structured diagnostics with operator ID, epoch, tag and severity. Lifecycle: compiled → prepared → armed → running → stopped/faulted. Preparation is side-effect limited; arming confirms readiness; start schedules execution. Partial distributed start remains possible under failure and must be reported. Credentials are deployment secrets, never embedded in portable graph artifacts. External effects require host-granted capabilities. Untrusted native operators are outside the sandbox trust model.

## 12. Spatial profile

### 12.1 Objects and scene elaboration

The optional spatial profile adds typed physical and virtual objects, not general-purpose mutable classes. A scene is a namespace and a rooted transform hierarchy. Objects have stable IDs, a registered schema, named properties and optional child objects. They elaborate into ordinary typed ports and operators plus renderer-independent scene metadata. Object identity is distinct from geometry asset identity and physical device identity. References to objects resolve statically; arbitrary runtime creation and reparenting are outside this profile.

```rust
import spatial;
import lighting;
asset venue: Model3D = "venue.glb";
scene auditorium {
    object building: Model { asset: venue; }
    object actor: Marker { position: (0m, 0m, 0m); }
    object spot: MovingHead {
        position: (0m, -4m, 6m);
        beam_angle: 15deg;
        intensity: 0.8;
    }
}
signal tracking = osc.position("/actor");
auditorium.actor.position <- tracking;
auditorium.spot.orientation <- spatial.look_at(
    auditorium.spot.position, auditorium.actor.position);
```

A property initializer supplies a constant default or a reactive producer. A subsequent connection may replace a constant default, but MUST NOT introduce a second producer. Schemas distinguish configurable inputs, derived outputs and measured feedback. Properties obey ordinary signal consistency, placement and clock rules. A renderer MUST NOT become an implicit producer. Interactive manipulation is permitted only through declared, authorized input sources.

### 12.2 Coordinates and time

The canonical world frame is right-handed, metres, +Z up; +X and +Y are scene-defined horizontal axes. Rotations use normalized quaternions internally; angle constructors and Euler conversions MUST specify order and units. Device axes and imported glTF coordinates are converted explicitly. Local transforms map child coordinates into parent coordinates; world transforms compose along the unique parent chain. Cyclic hierarchies are invalid. Nonuniform scale is restricted to visual geometry, not rigid physical coordinate frames. Frame-tagged points, vectors and poses require explicit conversion between unrelated frames. `look_at` requires a defined forward/up convention and returns a diagnostic or explicit absence for degenerate geometry.

A transform query at a logical tag uses a consistent snapshot or explicit latest policy. Historical queries require retained samples; interpolation/extrapolation and maximum age are declared. Missing or stale tracking MUST NOT silently become a valid pose. Visual interpolation is presentation-only and does not feed control calculations. Spatial events such as zone entry/exit are stateful operators with explicit initial occupancy, sampling and boundary policy; continuous collision detection is not implied.

### 12.3 Bindings and physical effects

Logical objects may have multiple observers but each physical output requires an authorized, exclusive binding or explicit arbitration. Deployment syntax below extends the deployment grammar of §3.4 with the statements a spatial binding needs:

```rust
deploy {
    bind auditorium.spot using lighting.fixture(
        profile: "spot.gdtf", universe: 1, address: 101
    ) on stage;
    observe auditorium using spatial.visualizer() on workstation;
}
```

A binding translates desired properties into device commands, validates ranges and calibration, and exposes measured properties separately where available. Desired pose is not proof of actual pose. Unavailable feedback is explicit. Device limits, loss-of-tracking behavior and stale-input policy must be declared before arming. Multiple bindings must not accidentally duplicate physical effects. Visual-only objects need no hardware binding. Simulation deployments replace physical adapters rather than silently enabling them alongside virtual devices.

### 12.4 Spatial media

A sound source may reference an audio stream and a pose; a projection surface may reference geometry and video content. These references preserve the media stream's clock, format and ownership contract. Spatial renderers consume geometry and media through explicit operators; a scene declaration alone does not imply acoustic simulation, projection warping or automatic routing. Control telemetry MUST NOT implicitly carry media buffers. A visualizer may subscribe to an authorized, separately negotiated preview stream.

### 12.5 Visualization and simulation

Visualization observes revision-pinned scene descriptions and timestamped property snapshots/deltas. Simulation executes the same graph with a virtual clock, virtual devices and explicit input scenarios. Hybrid execution is an explicitly authorized deployment with selected real and simulated bindings. Simulation clocks MUST NOT drive real devices by default. Tests can inject inputs, advance virtual time and assert derived state; the following is proposed test-harness syntax, not part of the core grammar:

```rust
test "spot follows actor" {
    inject(tracking, (3m, 2m, 0m));
    advance(100ms);
    assert spatial.angular_error(spot.forward,
        actor.position - spot.position) < 0.5deg;
}
```

Deterministic replay is conditional on captured inputs and deterministic operator versions. Physics accuracy, photometric fidelity, acoustic fidelity and safety certification are not implied by conformance. A headless implementation of the spatial profile MUST be able to evaluate spatial logic without a GPU or renderer.

### 12.6 Rust extension contract

Registered Rust object schemas describe stable type/version, properties and units, access direction, defaults, transform semantics, geometry references and capabilities. Native factories implement physical adapters and optional simulation operators using existing operator contracts. Declarative visualization descriptors are preferred over executable renderer plugins. Unknown optional visual descriptors may be shown as placeholders; unknown required control schemas prevent deployment. Object schemas and their wire representation are independent of Rust layout and rendering engine types.

## 13. Conformance examples and open issues

A conformance suite should verify diamond propagation (no intermediate inconsistent result), delayed feedback, stable simultaneous event order, explicit latest joins, missing assets, duplicate commands, clock mismatch, bounded queue overflow, unit-dimension errors (multiplying two `dB` values, adding a length to a duration, passing a dimensionless value where a level is required, rejecting a constant-only position), and deterministic trace replay. For example, x changing 10→20 with a=2*x and b=x+1 must yield c=a+b changing 31→61 without publishing 51 in a consistent region.

Spatial conformance additionally covers transform composition, frame mismatch, duplicate producers, stale poses, snapshot consistency, simulated device isolation and headless execution.

Open issues: whether an unguarded command statement — an action outside a handler or a sequence clause, for "do this once when armed" — belongs in the core profile (the grammar of §3 currently has no production for one); spatial schema evolution, interpolation contracts, device calibration and simulation fidelity; precise distributed progress algorithm; the planner-facing fields of the deployment grammar (§3.4 is explicit but provisional) and the grammar for user-defined graph templates and modules; state migration and live edits; numeric reproducibility profiles; full media format algebra; distributed cancellation and readiness protocols; the dimension algebra beyond the core units (§4.1 gives the rules, not the closed unit set). These are deliberately not claimed as solved. The core profile should be implemented and tested before freezing a version 1 grammar.
