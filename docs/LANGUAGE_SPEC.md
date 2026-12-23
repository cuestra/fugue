# Fugue — Language Specification

**Version:** 0.3 draft · **Status:** proposed semantics, not an implemented standard

## 1. Scope and conformance

The language describes distributed, time-aware, heterogeneous dataflow programs for multimedia and cyber-physical systems. Its primary applications are show control, interactive installations, audio processing, video composition and device orchestration. It is not a safety-certified motion-control language or a general-purpose systems language. Rust supplies native operators and host integration.

MUST, SHOULD and MAY describe requirements of a future conforming implementation. Examples are proposed syntax. The initial profile supports scalar signals, events, fixed graph topology, audio assets and explicit placement; video and advanced transport are optional backends; spatial, UI, theatre and venue features are libraries. Unsupported constructs MUST produce diagnostics rather than silently degrade semantics.

## 2. Program model

A program elaborates into a finite typed graph of operator instances, ports and edges. Operators may be pure, stateful or effectful. Graph construction occurs before execution; runtime values cannot create arbitrary graph topology. Bounded polyphony is represented by a stateful operator, not dynamic graph construction. A module may define reusable graph templates with compile-time parameters and typed capability parameters; an input port may require a host capability that propagates to the host-driven sources feeding it. Runtime collections are values, not permission to instantiate arbitrary graph topology. See section 14. Names are lexical, immutable bindings; mutable state exists only within declared stateful operators. A deployment binds logical endpoints to physical resources and assigns operators to nodes.

```rust
import audio::{player, gain, output};
import osc;
import std::asset;
let thunder = asset::load<Audio>("assets/thunder.wav");
clock show = ptp(domain: 0);
node foh;
node stage;

@stage event go: Event<Unit> = osc.trigger("/go");
@foh let p = player(thunder);
@foh signal level: Signal<Decibels> = constant(-12dB);
@foh output("main") <- p.audio |> gain(level);
on go { p.play(at: show.now() + 200ms); }
```

The handler emits a timestamped command to the player, rather than executing a remote Rust function synchronously. A deployment MUST validate clock availability, endpoint bindings and assets before arming. The optional identifier in `on event(payload)` binds the occurrence payload for the handler's action expressions; an unbound handler may only use elaboration-time values.

## 3. Lexical and syntactic structure

Source is UTF-8. Identifiers initially use ASCII letters, digits and underscores, beginning with a letter or underscore. Keywords are reserved. `//` introduces a line comment. Strings use double quotes and conventional escaped quote, backslash and newline. Numeric literals are decimal integers or floating-point numbers; unit suffixes are lexical tokens attached to numbers. Whitespace is insignificant outside strings. Semicolons terminate declarations and statements.

The following EBNF defines the core surface grammar; expression precedence is specified separately. `type` includes qualified names and generic arguments. Module paths use `::`; field access uses `.`.

```ebnf
program    = { declaration } ;
declaration = import | use | clock | node | record | binding | connection | handler | module | asset_decl ;
record     = "record" ident "{" { ident ":" type ";" } "}" ;
import     = "import" path [ "::" "{" ident { "," ident } "}" ] ";" ;
use        = "use" path [ "::" ( "*" | "{" ident [ "as" ident ] { "," ident [ "as" ident ] } "}" ) ] ";" ;
clock      = "clock" ident "=" expr ";" ;
node       = "node" ident ";" ;
placement  = "@" ident ;
binding    = [ placement ] ("let" | "signal" | "event") ident [ ":" type ] "=" expr [ "capability" string ] ";" ;
asset_decl = "asset" ident ":" type "=" string ";" ;
connection = [ placement ] expr "<-" expr ";" ;
handler    = "on" path [ "(" ident ")" ] "{" { action } "}" ;
action     = [ "do" ] expr ";" ;
module     = "module" ident "(" [ parameter { "," parameter } ] ")" "{" { declaration | port | state | expand } "}" ;
expand     = "expand" [ "(" ident "," ident ")" | ident ] "in" expr "{" { declaration | port | state | expand } "}" ;
parameter  = ident ":" type ;
port       = ("input" | "output") ident ":" type [ "capability" string ] ";" ;
state      = "state" ident ":" type "=" expr ";" ;
expr       = tuple | literal | path | call | field | unary | binary | construct | action_expr | list | "(" expr ")" ;
action_expr= "=>" "{" { action } "}" ;
call       = expr "(" [ argument { "," argument } ] ")" ;
argument   = [ ident ":" ] expr ;
field      = expr "." ident ;
path       = ident { "::" ident } ;
type       = path [ "<" type { "," type } ">" ] ;
construct  = path "{" { property | child | handler } "}" ;
child      = [ ident "=" ] construct ";" ;
list       = "[" [ expr { "," expr } ] "]" ;
property   = ident ":" expr ";" ;
tuple      = "(" expr "," expr { "," expr } ")" ;
```

This is an abstract grammar, not a parser-ready unambiguous grammar. Postfix call/field bind tightest, then unary, multiplication/division, addition/subtraction, comparisons, equality, boolean AND, OR, and finally pipeline `|>`. Binary arithmetic is left associative; comparisons do not chain. `x |> f(y)` elaborates to `f(x,y)`. `<-` is a connection statement, not assignment. Named arguments must follow positional arguments. A connection target must resolve to a writable input port or sink; each input has one producer unless an explicit merge operator is used. Placement on a binding applies to newly instantiated operators, not upstream references. Unannotated placement is resolved by deployment or a single-node default.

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
| `List<T>`, `Action`, user records | Elaboration-time values; not wire payloads |

Types are static; no implicit narrowing, signal-to-event conversion or clock conversion. Record and enum types are initially supplied by registered packages; user-defined algebraic types and generics are planned core composition features. Asset<T> is a standard-library type; media format types are library schemas. Units include ms, s, Hz, kHz, dB, m and deg. Unit conversions are explicit except scale conversions within a dimension. Decibels are logarithmic: conversion to linear gain is explicit, and multiplication of two dB values is invalid. Instants from different clocks cannot be compared without a mapping. Wire types require stable schemas; local handles, GPU textures and native pointers cannot cross nodes as ordinary values.

## 5. Reactive semantics

A signal has an initial value or an explicit `Option<T>` absence. A signal update is a replacement, not an event history. Pure functions lift pointwise over signals; constants may be promoted to constant signals. Events never lift implicitly. `map`, `filter`, `merge`, `hold(initial)` and `changes()` provide explicit conversions. `changes()` emits only on unequal committed values according to the type's equality contract. Stateful operators declare their initial state and evaluation trigger. A smoothing operator evaluated only on input changes does not continue evolving without a clock trigger.

Each logical occurrence has a tag `(epoch, logical_time, microstep)` and a stable origin/sequence identity. Epochs identify deployments or explicit restarts. Within a tag, a consistent graph evaluates in dependency order and commits outputs only after all required inputs are resolved. An unchanged dependency retains its prior value; absence of an update must be established by progress information, not guessed from silence. Simultaneous events are ordered by declared priority, then stable origin and sequence identity. Independent effects may run concurrently; no global physical ordering is implied.

Cycles of instantaneous dependencies are rejected. Feedback requires an explicit delay or state operator that reads a previous committed value. Zero-duration event feedback is rejected unless statically bounded. A pure operator MUST not access external time, random state or I/O except through explicit inputs. Determinism applies to the same graph, initial state, ordered input trace and operator versions; bitwise cross-platform floating-point equality is not guaranteed.

## 6. Time and scheduling

Logical time orders computation; presentation time determines when external output is intended to occur. A clock maps logical or media time to a physical time domain with measured uncertainty. PTP, monotonic clocks, audio sample clocks and display clocks are distinct domains. `show.now()` is an explicit clock read in an effect handler, recorded for replay. Clock corrections MUST NOT silently move already committed logical time backwards.

```fugue
import time;

event go: Event<Unit> = time::after(200ms);
event end: Event<Unit> = time::after(10s);

let finale = time::Sequence {
    start: go;
    stop: end;
    steps: [
        time::Step(0s, => { music.play(); film.play(); }),
        time::Step(2s, => { wash.fade(to: 1.0, over: 3s); }),
    ];
};
```

`time::every(period)` creates a periodic `Event<Unit>` source. It is a timer event source, not an implicit signal-to-event conversion.

The standard-library Sequence is a reusable finite relative schedule built on core timers and deferred actions. Each start creates an invocation identity; relative actions inherit its base logical timestamp. In the initial sequence library a new start cancels pending actions from the previous invocation (last-start-wins), so overlapping invocations do not run concurrently. Equal offsets use source order for command identity, not a guarantee of simultaneous physical effects. Stop/cancel prevents future uncommitted actions; it cannot undo effects already performed or an action already due at the same tag. Pause/seek of an entire sequence is deferred; media players support their own explicit controls.

Late commands require a declared policy: reject, execute immediately, or catch up where the operator supports seeking. Default is reject with a diagnostic. Animation is a time-indexed signal evaluated on a consumer clock; endpoints and interpolation curve are explicit. Synchronisation claims are conditional on clock uncertainty, buffering and device latency; no hard real-time guarantee is implied.

## 7. Distribution and consistency

A deployment may place operators explicitly or bind them via a planner. Remote edges preserve type and declared semantics. The core supports two policies: `consistent` for tag-aligned control dependencies and `latest` for telemetry-like signals. A consistent join waits for required input versions or progress watermarks. A deadline expiry faults the join; it MUST NOT combine mismatched versions while claiming consistency. Latest joins may observe mixed versions and MUST be explicitly selected. The compiler rejects a latest edge entering a consistent region unless an explicit resampling boundary is present.

Events use reliable delivery within a live session, stable IDs and bounded deduplication. Reconnection does not imply replay of expired commands. Exactly-once external effects across crashes are not guaranteed. Signals may coalesce intermediate updates only on latest edges. Disconnect policies are explicit: fault, hold with staleness metadata, or a declared fallback after a timeout. Default is fault. A fallback is not a safety interlock.

```rust
// Proposed deployment policy syntax (extension)
deploy {
    place tracking on stage;
    place wash on foh;
    edge tracking.position -> wash.position {
        consistency: latest;
        timeout: 500ms;
        fallback: hold_last;
    }
}
```

## 8. Assets

Asset library constructors resolve to immutable content identities, media kind, size and validated metadata. Paths are build-time locators, not runtime identity. A manifest pins the content digest and required decoder capabilities. Asset availability is separate from readiness: a player may require decoding, indexing or prebuffering before it can arm. Missing or corrupt required assets prevent arming. Replacement produces a new asset identity and deployment revision. Assets are never implicitly copied as signal payloads.

## 9. Media streams

An audio stream describes sample format, sample rate, channel layout and clock. A video stream describes pixel format, dimensions, frame rate (rational or variable), colour metadata and clock. Each unit carries a presentation timestamp and duration; audio blocks additionally identify sample count. Local buffers may be borrowed or reference-counted under backend-specific ownership rules. Fan-out must not permit concurrent mutation. Encoded streams are distinct from decoded streams. Format negotiation occurs before arming; incompatible formats require explicit conversion or a deployment policy authorising it.

```rust
@foh let music = audio.player(track);
@foh let mix = audio.mix(music.audio, audio.input("mic"));
@foh signal energy = mix |> audio.rms(window: 20ms);
@foh audio.output("main") <- mix;
@stage dmx.intensity <- energy.clamp(0.0, 1.0);
```

Media operators run in specialised clocked domains. Signals entering audio processing are sampled or delivered as timestamped automation; interpolation and late-update policy are declared. Stream analysis emits signals/events at declared rates and timestamps. Cross-clock media edges require resampling, retiming or explicit synchronisation. Queues are bounded: audio underrun produces declared silence/fault, video may drop late frames, and offline processing may backpressure. Live capture cannot assume unlimited backpressure. Remote media transport is chosen from compatible capabilities, e.g. RTP/AES67 or ST 2110; these are optional profiles, not core protocol implementations.

Players expose play, pause, stop and seek commands, status and position signals, completion/error events and media outputs. Completion refers to the declared playback endpoint (decoded end or presented end), not an unspecified callback. Polyphonic players declare voice count and exhaustion policy. A player instance owns its playback state; two players of one asset are independent.

## 10. Rust interoperability

Registered modules export stable operator identifiers, versioned schemas, port types, parameters, execution class, effect capabilities and factory functions. Pure Rust functions can lift over signals; purity is a trusted contract, not proven by macros. Stateful operators expose initialization and evaluation; audio processors receive preallocated buffers; video processors receive local GPU handles; async sources/sinks operate outside real-time callbacks. Native Rust types require explicit schema mapping for distributed use. No stable Rust ABI is assumed. The host may build the graph through a typed Rust SDK without parsing source. Plugins must not silently introduce undeclared effects or clock dependencies.

## 11. Errors, lifecycle and security

Compile-time errors include unresolved symbols, invalid types, instantaneous cycles, conflicting producers and incompatible clock/placement constraints. Deployment errors include unavailable modules, devices, assets and incompatible capabilities. Runtime errors are structured diagnostics with operator ID, epoch, tag and severity. Lifecycle: compiled → prepared → armed → running → stopped/faulted. Preparation is side-effect limited; arming confirms readiness; start schedules execution. Partial distributed start remains possible under failure and must be reported. Credentials are deployment secrets, never embedded in portable graph artifacts. External effects require host-granted capabilities. Untrusted native operators are outside the sandbox trust model.

## 12. Spatial library contract

### 12.1 Objects and scene elaboration

The optional spatial library supplies typed physical and virtual objects, not general-purpose mutable classes. A scene is a namespace and a rooted transform hierarchy. Objects have stable IDs, a registered schema, named properties and optional child objects. They elaborate into ordinary typed ports and operators plus typed structural descriptors with renderer-independent metadata. Object identity is distinct from geometry asset identity and physical device identity. References to objects resolve statically; arbitrary runtime creation and reparenting are outside this profile.

```rust
import spatial;
import lighting;
let geometry = asset::load<Model3D>("venue.glb");
let auditorium = spatial::Scene {
    building = spatial::Model { asset: geometry; };
    actor = spatial::Marker { position: (0m, 0m, 0m); };
    spot = lighting::MovingHead {
        position: (0m, -4m, 6m);
        beam_angle: 15deg;
        intensity: 0.8;
    };
};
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

Logical objects may have multiple observers but each physical output requires an authorized, exclusive binding or explicit arbitration. Deployment syntax below extends the provisional deployment grammar in section 7:

```rust
deploy {
    bind auditorium.spot using lighting.fixture(
        profile: spot, universe: 1, address: 101
    ) on stage;
    observe auditorium using spatial.visualizer() on workstation;
}
```

A binding translates desired properties into device commands, validates ranges and calibration, and exposes measured properties separately where available. Desired pose is not proof of actual pose. Unavailable feedback is explicit. Device limits, loss-of-tracking behavior and stale-input policy must be declared before arming. Multiple bindings must not accidentally duplicate physical effects. Visual-only objects need no hardware binding. Simulation deployments replace physical adapters rather than silently enabling them alongside virtual devices.

### 12.4 Spatial media

A sound source may reference an audio stream and a pose; a projection surface may reference geometry and video content. These references preserve the media stream's clock, format and ownership contract. Spatial renderers consume geometry and media through explicit operators; a scene declaration alone does not imply acoustic simulation, projection warping or automatic routing. Control telemetry MUST NOT implicitly carry media buffers. A visualizer may subscribe to an authorized, separately negotiated preview stream.

### 12.5 Visualization and simulation

Visualization observes revision-pinned scene descriptions and timestamped property snapshots/deltas. Simulation executes the same graph with a virtual clock, virtual devices and explicit input scenarios. Hybrid execution is an explicitly authorized deployment with selected real and simulated bindings. Simulation clocks MUST NOT drive real devices by default. Tests can inject inputs, advance virtual time and assert derived state using the implemented virtual test syntax in §15. Spatial predicates below are illustrative library operations on top of that harness:

```fugue
test "spot follows actor" using virtual {
    emit mock_tracker = actor_position;
    advance 100ms;
    assert spatial.angular_error(auditorium.spot.forward,
        auditorium.actor.position - auditorium.spot.position) < 0.5deg;
}
```

Deterministic replay is conditional on captured inputs and deterministic operator versions. Physics accuracy, photometric fidelity, acoustic fidelity and safety certification are not implied by conformance. A headless implementation of the spatial library MUST be able to evaluate spatial logic without a GPU or renderer.

### 12.6 Rust extension contract

Registered Rust object schemas describe stable type/version, properties and units, access direction, defaults, transform semantics, geometry references and capabilities. Native factories implement physical adapters and optional simulation operators using existing operator contracts. Declarative visualization descriptors are preferred over executable renderer plugins. Unknown optional visual descriptors may be shown as placeholders; unknown required control schemas prevent deployment. Object schemas and their wire representation are independent of Rust layout and rendering engine types.

## 13. Conformance examples and open issues

Core conformance and optional library conformance are separate. A conformance suite should verify diamond propagation (no intermediate inconsistent result), delayed feedback, stable simultaneous event order, explicit latest joins, missing assets, duplicate commands, clock mismatch, bounded queue overflow and deterministic trace replay. For example, x changing 10→20 with a=2*x and b=x+1 must yield c=a+b changing 31→61 without publishing 51 in a consistent region.

Spatial conformance additionally covers transform composition, frame mismatch, duplicate producers, stale poses, snapshot consistency, simulated device isolation and headless execution.

Open issues: spatial schema evolution, interpolation contracts, device calibration and simulation fidelity; precise distributed progress algorithm; formal grammar for deployment and user-defined graph templates; state migration and live edits; numeric reproducibility profiles; full media format algebra; distributed cancellation and readiness protocols. These are deliberately not claimed as solved. The core profile should be implemented and tested before freezing a version 1 grammar.


## 14. Library-first composition and package contracts

The core owns types, reactive values, state, time, effects, composition and distributed execution. Assets, sequences, spatial objects, UI panels, timelines, cue lists, scripts, venues and verification are packages, not reserved language constructs. A package MUST NOT require a compiler fork to introduce a new domain type. Generic construction blocks elaborate to typed parameters, named children, property bindings and event handlers according to registered schemas. Children have stable instance identities; duplicate identities are rejected. Structural conditionals and iteration initially require elaboration-time values and finite bounds. Runtime collection updates do not change executable topology. Dynamic mounting and graph migration are later extensions.

Modules expose typed inputs, outputs, state and capability requirements. `expand` unrolls a finite elaboration-time list into body declarations with scoped identities; the list cannot depend on runtime values. A deferred `Action` is a typed effect plan or reference to a registered action with schema-checked captures, target identity and required capabilities. It is not a serialized native closure. Operators publish named actions with typed parameters; a handler invocation resolves those parameters to a finite effect plan. Captures must be wire-safe or resolvable at the target; authority is checked on invocation, not granted by possession of an action reference. The proposed `=> { ... }` expression captures a finite effect plan; its grammar, capture rules and generic type parameters remain to be formalized. Handlers enqueue effects after commit. Cancellation cannot reverse completed physical effects.

Packages publish versioned schemas, operator signatures, execution classes, capabilities, documentation, examples and optional editor projections and validators. The canonical IR retains typed structural values and stable references alongside the execution graph. Semantic descriptors contribute to the revision digest; purely presentational metadata does not. Editors may inspect arbitrary programs but only edit supported structures through validated semantic transactions. No universal source/graph round trip is promised.

### 14.1 Pure package functions

Source packages may declare first-order pure functions. The initial grammar is:

```text
fn name(a: Type, b: Type) -> Type {
    let local = expr;
    let typed: Option<F64> = None;
    if condition { expr } else if other { expr } else { expr }
}
```

Each function body and each conditional branch is a sequence of immutable `let` bindings followed by one
result expression. Bindings are lexically scoped and may shadow earlier local
names in the same function. `if` is an expression and MUST have an `else`
branch; only the selected branch is evaluated. Parameters are typed and
positional. Calls evaluate arguments from left to right. The initial value
types are `Unit`, `Bool`, `I64`, `F64`, `String`, `Duration`, package records, `Asset<Kind>` (immutable `kind` and `locator` strings, no file access),
`List<T>`, `Option<T>`, `Map<T>` (string keys), and `Result<T, E>`. Numeric
literals are `F64` unless a time unit is supplied (`ms` and `s` produce
`Duration`). Records and deterministic lists are constructed with
`Record { field: expr; ... }` and `[expr, ...]`; `Some`, `None`, `Ok` and `Err`
construct optional and result values. `None` requires an expected `Option`
type from its binding, field, argument or return context. A record field may
declare a default expression (`field: Type = expr;`); a constructor may omit
such a field and the checked default value is used. Defaults are type-checked
against the field type like explicit constructor values.

Name lookup first searches functions and records declared by the current
package, then explicit `package::name` references, and otherwise a unique
definition of that name in a registered package. Missing or ambiguous names
are errors. Built-ins live in the reserved `list`, `map`, `option` and
`result` namespaces, and `Some`, `None`, `Ok` and `Err` are reserved
constructors:

```text
list.map(List<T>, helper) -> List<U>                    // helper (T) -> U
list.flat_map(List<T>, helper) -> List<U>               // helper (T) -> List<U>
list.map_with(List<T>, helper, A) -> List<U>            // helper (T, A) -> U
list.flat_map_with(List<T>, helper, A) -> List<U>       // helper (T, A) -> List<U>
list.flat_map_by(List<T>, key, helper, A) -> List<U>    // helper (T, previously_seen: Bool, A) -> List<U>
list.any(List<T>, predicate) -> Bool                    // short circuit, empty false
list.all(List<T>, predicate) -> Bool                    // short circuit, empty true
list.contains(List<T>, T) -> Bool
list.distinct(List<T>) -> List<T>                       // first occurrence order
list.group_by(List<T>, key) -> Map<List<T>>             // String keys, input order per group
map.keys(Map<T>) -> List<String>                        // ascending
string.trim(String) -> String
list.first(List<T>) -> Option<T>                         // None for an empty list
list.last(List<T>) -> Option<T>
list.length(List<T>) -> I64
list.is_empty(List<T>) -> Bool
list.append(List<T>, T) -> List<T>
list.filter_with(List<T>, helper, U) -> List<T>          // helper (T, U) -> Bool
list.find_with(List<T>, helper, U) -> Option<T>          // helper (T, U) -> Bool
list.fold_with(List<T>, A, helper, U) -> A               // helper (A, T, U) -> A
map.get(Map<T>, String) -> Option<T>
list.index_by(List<T>, key) -> Map<T>                    // last value per String key wins
list.filter_map_with(List<T>, helper, A) -> List<U>      // keep Some(U) in input order
map.values(Map<T>) -> List<T>                            // ascending key order
map.insert(Map<T>, String, T) -> Map<T>
map.contains(Map<T>, String) -> Bool
option.is_some(Option<T>) -> Bool
option.is_none(Option<T>) -> Bool
option.value(Option<T>) -> T                             // E_PURE_OPTION on None
result.is_ok(Result<T, E>) -> Bool
result.is_err(Result<T, E>) -> Bool
result.value(Result<T, E>) -> T                          // E_PURE_RESULT on Err
result.error(Result<T, E>) -> E                          // E_PURE_RESULT on Ok
```

Collection callbacks accept a bare or package-qualified function path.
Legacy literal names are also accepted. Each callback is resolved and type-checked
before any evaluation. Collection operations are immutable and cannot
instantiate graph operators or schedule actions. A function MUST NOT access
graph state, logical or wall clocks, randomness, device handles or effects;
dotted operator calls and `=> { ... }` action blocks are `E_PURE_EFFECT`.
Direct and mutual recursion are rejected in the initial profile with
`E_PURE_RECURSION`.

Type and resolution diagnostics include a stable code, the declaring function
and a source span: `E_PURE_UNKNOWN`, `E_PURE_TYPE`, `E_PURE_BRANCH`,
`E_PURE_FIELD`, `E_PURE_CALL`, `E_PURE_EFFECT`, `E_PURE_LITERAL`,
`E_PURE_RECURSION`, `E_PURE_OPTION` and `E_PURE_RESULT`. Integer overflow and division by zero return `E_PURE_ARITHMETIC`. Budget failures use
`E_PURE_BUDGET`. Package registration replaces the package's records,
modules and functions as a unit and advances `PackageRegistry::revision()`;
`FunctionEnv::sync` rebuilds its checked snapshot when any registered source differs, even across registries with equal revisions,
so changed function bodies invalidate derived caches without rebuilding Rust.

Scalar elaboration expressions may call program functions or imported functions
by qualified name or `use` alias. Arguments must be positional scalar constants.
Calls in signal initializers, module parameters and scalar bindings fold before
graph construction. Reactive arguments and non-scalar results are rejected.

Pure functions are evaluated by one bounded host evaluator used by elaboration
and host invocation. Default limits are 100,000 evaluation steps, call depth 64
(the top-level call is depth 1), 10,000 elements per collection or map, and
8,388,608 allocated value bytes per invocation. Every expression evaluation
costs one step; collection traversal, filter, find, fold and append charge
additional work per visited element. Shared argument and local references do not re-charge their payload. Owned value accounting covers strings
by byte length, list elements at 24 bytes plus nested values, and map or record
entries at 48 bytes plus key bytes and nested values; host arguments are
validated against type, collection and byte bounds before evaluation. Limits
can be lowered through `EvalLimits`; exhaustion returns an error with the
active function and source span and never returns partial output.

A host resolves a package export once and passes typed immutable values on
each call. Evaluation runs off the real-time executor thread. A host validates
the complete result before applying any state change; a failed or missing
package never silently falls back to an imperative implementation. Package
loading errors, signature mismatches and evaluation failures are surfaced to
the caller.

### 14.2 Stateful module handlers

A module `state` declaration is a private cell per module instance, not a graph
input. Its initial value is an elaboration constant. State supports scalars and
records with scalar or record fields; it cannot hold `Action`, assets, functions
or handles. A scalar state may feed a module output and is observed at its
committed value. Hosts, UI commands and scheduled inputs cannot write module
state.

A module handler may declare immutable `let` bindings and read committed module
state, its bound event payload, elaboration constants and pure package
functions. Pure calls evaluate left to right; only the selected conditional
branch evaluates. Reading graph signals, clocks, randomness or effects stays
`E_PURE_EFFECT`/`E_PURE_TYPE`. A handler snapshots state when its microstep
begins; updates are staged and commit atomically with the handler microstep,
and a handler may update each state variable at most once on an executed path.
A failed evaluation, type error or exhausted budget commits no state and queues
no action, effect or schedule.

Handlers support guarded action blocks: `if`, `else if` and `else` with pure
`Bool` conditions and action statements. Every branch is type-, target- and
capability-checked; only the selected branch evaluates its arguments and
queues actions. `do name;` can execute an elaboration-time `Action` value.
Runtime code cannot construct action targets or action plans.

Events and handlers keep the §5 order: higher declared `priority` first (the
`priority` named argument on an event source, default 0), then stable origin,
then sequence. A handler caused by an event runs in the following microstep,
before later causes on the same instant; multiple handlers on one event run in
source order, each seeing prior commits. Cancellation removes pending
uncommitted actions only and never rolls back committed state or effects.

A pure package function called with scalar signals as `let y = f(x)` lowers to
a pointwise pure operator. It runs on dirty tags with the same staging and
commit, faults the whole tag on error or budget failure, and requires the
checked function and exact source digest in the graph so replay and deployment
fail closed when missing or changed.

## 15. Testing and temporal verification library

Tests run against fresh instances of the production executor with injected clocks, transport, randomness and virtual device adapters. Physical I/O is denied by default: `fugue test` never sleeps, opens devices, sockets or audio outputs, and records effects in memory. Pure tests (`test "name" { let ...; BoolExpression }`, §14.4) continue to use the bounded pure evaluator and create no graph. Timed behavioural tests use the implemented `using virtual` syntax; each test compiles the file's graph and runs against a fresh simulation session with virtual time and mock inputs. Declared input capabilities are granted to the test's mock inputs, not to physical devices.

```fugue
test "second effect fires at exactly five seconds" using virtual {
    emit start;
    advance 1s;
    assert effects count == 1;
    assert effects order == ["demo.command"];
    assert no effects during 3999ms;
    advance 1ms;
    assert effects count == 2;
}

test "leaving at two seconds cancels the pending effect" using virtual {
    emit start;
    advance 1s;
    assert effects count == 1;
    advance 1s;
    emit leave;
    assert no effects during 3s;
}
```

A virtual test block contains these statements, each ending in `;`:

- `emit NAME;` or `emit NAME = EXPR;` injects `Unit`, or the scalar result of `EXPR`, into a declared input at the current logical instant. `NAME` is a full input endpoint such as `start.out` or a unique input operator name such as `start`.
- `advance DURATION;` advances virtual time by a duration literal (`ns`, `us`, `ms` or `s`), processing all due timers, scheduled actions and handlers and settling every microstep at or before the target instant.
- `assert EXPR;` asserts a Bool expression over committed values at the current instant. Reference an output port as `<instance>.<port>` or as a unique single-output `<instance>`; scalar literals, arithmetic, comparisons, logical operators and pure functions are available. A missing port or absent committed value fails rather than satisfying the predicate. On failure the report includes the virtual instant, source span and comparison operands when available.
- `assert effects count == N;` (also `!=`, `<`, `<=`, `>`, `>=`) checks the cumulative effect count since the test began, in commit order.
- `assert effects order == ["label", ...];` checks the exact cumulative effect labels in commit order.
- `assert no effects during DURATION;` registers before the interval, advances by the duration and fails if any effect commits in the interval, including the target endpoint.
- `assert eventually within DURATION EXPR;` advances virtual time by the duration and checks the Bool predicate `EXPR` over committed values at the start instant and after every committed observation in the inclusive interval. It succeeds if any observation satisfies `EXPR`. A missing committed value does not satisfy it, even when short-circuit evaluation of `EXPR` could otherwise return true. On failure the message reports the interval and last observation.
- `assert always for DURATION EXPR;` advances virtual time by the duration and requires `EXPR` at every committed observation, including the start instant and the target endpoint. The first violating or missing observation fails with its virtual instant and tag when available.

Advance uses virtual time, processes due work and settles all microsteps at the target before an ordinary assertion. Unresolved progress, infinite microsteps or exceeded budgets fail explicitly. Inputs enter through authorized mock sources. Temporal assertions sample committed observations only, once per committed tag, and advance the full duration even when `eventually` is satisfied early; continuous claims require analytic bounds or declared sampling resolution. Missing or stale observations cannot silently satisfy a predicate. Event ordering, counts, stability and synchronization assertions use explicitly selected logical, scheduled, executed or measured presentation timestamps. Virtual timing does not prove physical timing. `fugue test` emits text results or a JSON result with each test's name, kind, status, source span and, on failure, a message and trace excerpt.

Fixtures substitute nodes, devices and network conditions; seeded latency, jitter, partitions, drift and loss model the chosen transport semantics (packet loss is not necessarily command loss). Capture audio/video with bounded storage and numerical/perceptual tolerances. Mock command histories verify duplicates, ordering and side effects. Generated scenarios have finite horizons, reproducible seeds and shrinkable inputs. Runtime invariants use explicit violation policies and cannot act as certified safety interlocks. Replay requires captured nondeterministic inputs and compatible operator versions. Hardware-in-loop is separately authorized and uses physical clocks.

## 16. UI library

UI components are typed constructors with property inputs and event outputs. A panel is a library value, not a keyword. Rendering is an observer; interaction enters the graph through authorized input ports. For example:

```rust
let panel = ui::Column {
    ui::Text { content: player.status; };
    ui::Button { text: "GO"; on clicked { player.play(); } };
    ui::Slider { value: gain; on changed(v) { controls.set_gain(v); } };
};
```

The parameterized handler form is proposed syntax. UI-local state belongs to a mounted instance; session state belongs to an authenticated operator session; program state is authoritative in the execution graph. Explicit commands, not implicit two-way binding, update program state. Optimistic presentation distinguishes requested, pending, accepted and confirmed values; stale or disconnected values are labelled. Authorization is enforced at the receiving runtime, not just by disabled controls. Layout, themes, accessibility, keyboard/touch interaction and domain widgets are library contracts. Headless tests can mount a component and inject input events; pixel/layout tests are backend-specific. Scene and media widgets use authorized descriptors and separate preview streams.

## 17. Sequencing, scripts and theatrical scores

Cue lists are stateful modules over ordered cue records with stable IDs, trigger policies and typed actions. Timelines are time-indexed tracks with explicit interpolation, transport position, seek and event-crossing policies. Script documents normalize dialogue, directions and dramatic hierarchy into stable anchors independent of page numbers. A score associates anchors with cue IDs or module ports; an anchor is not itself an execution trigger. Manual GO, timecode, spatial and external events are ordinary input sources. Automatic speech alignment exposes estimated position and confidence; default use is advisory, not automatic firing.

```rust
let cues = show::CueList {
    items: [show::Cue { id: "SFX 8"; action: => { storm.begin(); }; }];
};
let score = theatre::Score {
    script: script;
    annotations: [theatre::Annotation { anchor: "storm.begin"; cue: "SFX 8"; }];
};
```

Script revisions preserve anchors where possible and flag ambiguous/orphaned mappings for review. Technical annotations may be stored separately from licensed source text. Modules can span scenes; preparation and activation are distinct, and scene boundaries do not implicitly stop persistent effects. Rehearsal entry uses explicit presets, checkpoints or simulated replay followed by authorized reconciliation; historical physical commands MUST NOT be replayed blindly. Branching scores are library state machines. These packages may define graphical projections and structural validators without extending core grammar.

### 17.1 Downstage script integration contract

**Status — contracted by milestone 20.1; implemented by 20.2–20.5.**

Downstage 1.0 (`.ds`) is the supported script document format. Downstage grammar
is data, never Fugue grammar or executable source. The `downstage-rs` crates own
parsing, validation, formatting, import and rendering; the `fugue-lang-library` crate
is the native adapter and host module; and `lib/fugue/script` owns anchors, score
validation and revision reconciliation. The `.ds` text is canonical. Fugue
stores a flat anchorable projection because inline formatting, comments,
parentheticals and annotations need not become a recursive Fugue block tree;
those details remain in canonical `.ds`. Importers render canonical `.ds` and
then parse that text to produce elements and locations.

#### Projection

Downstage blocks project into `script::Element` values in document order,
depth first, with a song container emitted before its body. Cast entries,
metadata, comments (including line-leading/trailing comments), page breaks and
inline styling are not projected; they remain in `.ds`.

* `act` — `speaker` is empty; `text` is `ACT <number>` or
  `ACT <number>: <title>` when titled; `parent` is empty.
* `scene` — `speaker` is empty; `text` is `SCENE <number>` or
  `SCENE <number>: <title>`; `parent` is the enclosing act element ID, or empty
  when the scene is outside an act.
* `heading` — `speaker` is empty; `text` is the heading text.
* `dialogue` — `speaker` is the Downstage cue name; `text` joins plain run text
  for each dialogue line with `\n`, adding an extra blank line before lines with
  `paragraph_break`. Annotations, parentheticals, dual-delivery and forced/verse
  flags and inline styles are retained in `.ds` but are not part of `text`.
* `action` — Downstage standalone stage directions map to this kind; `speaker`
  is empty and `text` joins the direction lines' plain text with `\n`.
* `callout` — Downstage callouts map to this kind with plain line text joined
  by `\n` and an empty speaker.
* `song` — container element with an empty speaker; `text` is `SONG`,
  `SONG <number>`, `SONG: <title>` or `SONG <number>: <title>` according to the
  fields present. Body blocks have the song element as `parent`.
* `prose` — `speaker` is empty and `text` joins the prose lines' plain text
  with `\n`.

The parent of each top-level body block is the nearest enclosing scene element,
otherwise the nearest enclosing act element, otherwise empty. Blocks inside a
song body use that song element as parent (or the nearest enclosing song when
nested). Each element's `play` is its top-level `#` section title, or empty for
an untitled/body-only section. All plays in a document are projected in
document order, and occurrence counting for IDs is shared across the whole
document so multi-play elements remain unique.

#### Records and locations

The contract adds optional, defaulted fields so existing `{code, message}`
diagnostics, manually constructed elements and source literals remain valid:

```fugue
record Element {
    id: String;
    kind: String;
    speaker: String;
    text: String;
    parent: String;
    line: I64;
    column: I64 = 1;
    end_line: I64 = 0;
    end_column: I64 = 0;
    play: String = "";
}

record Diagnostic {
    code: String;
    message: String;
    severity: String = "error";
    element: String = "";
    line: I64 = 0;
    column: I64 = 0;
    end_line: I64 = 0;
    end_column: I64 = 0;
}
```

Parsed elements always fill 1-based `line`/`column` and exclusive-end
`end_line`/`end_column` from the Downstage AST block span using Downstage's
`line_col` conversion (Unicode scalar columns). A diagnostic with no location
uses zero for line/column fields; `severity` is `info`, `warning` or `error`.
Score diagnostics may set `element` to the related anchor/element ID. A parsed
source projection uses `Script.id = "downstage"`; hosts may keep the file path
separately.

Stable IDs use the existing algorithm: FNV-1a 64-bit over the UTF-8 bytes of
`kind + "\u{1f}" + speaker + "\u{1f}" + text`. The first occurrence of a key is
`el-<16 lowercase hex digits>`; later occurrences append `-1`, `-2`, and so on
in document order across all plays. `play` and source locations are not part of
the hash. An unchanged element keeps its ID; revisions that change or reorder
identical content are resolved through the existing reconciliation rules.

#### Diagnostics and import reports

Fugue runs Downstage parsing and then validation, preserving Downstage's order,
codes (`DS*`), severity, messages and notes without reordering, deduplicating or
merging. `.ds` diagnostics map into the milestone-19 JSON envelope
(`severity`, `code`, `message`, optional `location` with 1-based `file`, `line`,
`column`, `end_line`, `end_column` and exclusive end; absent span means `null`
or omitted location). Diagnostics with notes may carry an additive ordered
`notes` array in JSON; text output prints `note:` lines after the primary
diagnostic. Missing spans are not invented.

Import findings (`IMPORT_*`) are preserved in order with their code, severity,
message and optional free-form `locator`. The import report written by
`--report` is the Downstage `ImportReport` JSON (`source`, `adapter`,
`findings`); `locator` is provenance and is never converted into a line/column.
If findings are rendered as diagnostics, their `location` is null and their
`locator` is retained separately in JSON/text. Locations after an import refer
to the rendered canonical `.ds`, not the original EPUB/Gutenberg source.
Existing `lib/fugue/script` score codes, messages and ordering
(`E_SCRIPT_DUPLICATE_ANCHOR`, `E_SCRIPT_ANCHOR_CUE`,
`E_SCRIPT_ORPHAN_ANCHOR`) remain unchanged.

#### Publication and dependency policy

`downstage-syntax`, `downstage-script`, `downstage-render` and
`downstage-import` are published to crates.io from `cuestra/downstage-rs` under
`MIT OR Apache-2.0`, tagged and versioned together in dependency order
(`syntax` → `script` → `render`/`import`). Fugue depends on normal published
crate versions pinned in workspace dependencies and `Cargo.lock`; no private git
dependency or submodule is used. The adapter crate depends on
`downstage-syntax` and `downstage-script`; only the CLI/import layer may depend
on `downstage-import` and `downstage-render`, keeping HTML/EPUB/zip/scraper
dependencies out of the host, runtime, WASM and deployment artifacts.
`downstage-catalog` and `downstage-cli` remain in `downstage-rs`; Fugue does not
consume them.

Fugue packages use a native module named `downstage` (versioned with the
adapter) whose pure functions parse, validate and project source without I/O.
The `script` package declares its `[native]` requirement; missing or mismatched
modules fail closed before compilation or tests, and the interface digest is
recorded in `fugue.lock`. Import, file I/O and network access stay in the CLI or
host.

#### Boundaries and deferrals

No `.ds` asset kind or show-graph score binding is introduced in milestone 20;
that follows in a later milestone. Downstage HTML/EPUB export is deferred until
downstage-rs M2; PDF remains out of scope. Fugue does not duplicate the `dsx`
catalogue, corpus or Gutenberg download commands. Fountain is not a supported
import format: active documentation and the adapter refer to Downstage, while
historical milestone documents may record the old parser. Scripts remain data
and do not change manual GO, timecode or scheduling semantics.

## 18. Venue and deployment library

The [venue package](../lib/fugue/venue/README.md) implements validation and
resolution as pure functions. Without a deployment, each role matches a
same-ID device. An explicit deployment must bind every role and pin the
production and venue IDs and versions. Device kinds and required capabilities
must match. Multiple roles cannot claim one resource. The default release
policy is `stop`, with `hold` allowed explicitly. Observed capabilities are
compared as sets. Missing, mismatched and unexpected devices produce
diagnostics without changing any assignments. The host must reject incomplete
or invalid policy results and surface evaluation failures.

A venue is a versioned inventory of stable device identities, network endpoints, compute nodes, capabilities, geometry, routing, fixture patches and calibration. Device kinds include GDTF moving fixtures (`fixture`), simple/dimmable/RGB lights (`light`), GPIO/presence sensors (`sensor`) and audio outputs/speakers (`speaker` or `audio_output`). Non-fixture devices carry optional `pin` and `hardware_address` metadata and are not required to declare a GDTF profile or DMX fields; all hardware settings remain in venue and deployment documents, never in show source. Validation diagnoses missing roles/devices, incompatible capabilities, duplicate/conflicting pins or addresses and invalid kind-specific configuration before activation. A production declares typed capability parameters, not hardcoded addresses. A deployment binds these parameters and places operators, pinning both program and venue revisions. IP addresses are locators, not identity or authority. Example:

```rust
let theatre = venue::Venue {
    foh = venue::ComputeNode { endpoint: "10.20.0.10:7443"; };
    mixer = devices::OscDevice { endpoint: "10.20.0.20:8000"; };
    spot = lighting::Fixture { universe: 1; address: 101; };
};
let show = Production(key_light: theatre.spot.control);
```

The binding is a draft capability reference until deployment validation and authorization. Configured inventory and discovered live inventory remain separate. Discovery does not authorize control. Semantic roles may suggest matches; ambiguous or incompatible matches require explicit resolution. Validate endpoint conflicts in network scope, fixture address ranges, channel allocation, capability/format compatibility, calibration and clock requirements. Exclusive resources require leases or equivalent enforced ownership with explicit arbitration for shared resources; stale owners must not continue commanding devices where fencing is supported. Devices without fencing require conservative operational isolation. Secrets are external references. Venue overlays are explicit and revision-pinned. Virtual venues substitute adapters, not physical addresses, and cannot access real devices by default.

## 20. Diagnostics, source locations and recovery

**Status — implemented.**

### 20.1 Source locations

A source location has a file identity and 1-based start/end positions; the end
position is exclusive (just after the range), matching LSP ranges:

```text
SourceSpan {
    file: String;
    line: u32;        // start line, 1-based
    column: u32;      // start column, 1-based
    end_line: u32;
    end_column: u32;
}
```

The main file uses its compiler source-map file name. A bundled package source
uses its logical path from the package root (for example
`guest/presence.fugue` or the actual file path supplied by the loader). Byte
offsets remain a compiler/frontend concern; hosts map line/column positions to
their own encodings (the LSP uses zero-based UTF-16 ranges).

Source metadata is non-semantic. `OperatorInstance.source` and the source spans
on edges, handlers, structures, state/clock declarations and compiled assets
describe where an item came from; they are excluded from deployment revisions,
semantic fingerprints, capability checks and execution decisions. Synthetic or
generated items without a source declaration carry `None`; generated constants
and lifted expressions inherit the span of the expression that created them.
Items lowered from source declarations carry the declaration or use span. When
one source construct lowers to several graph items, each points to the
originating expression or the specific argument that controls it.

### 20.2 Diagnostic representation

Stable diagnostic codes, messages, ordering and exit codes are unchanged by
source linking. A location is additive information. JSON diagnostics use one
shape in `fugue check --json`, `fugue run --json` and other structured outputs:

```json
{
  "severity": "error",
  "code": "E_UNKNOWN_PORT",
  "message": "operator `clamp` has no input port `missing`",
  "location": {
    "file": "examples/basic-level.fugue",
    "line": 8,
    "column": 21,
    "end_line": 8,
    "end_column": 28
  }
}
```

`location` is omitted or `null` when no source location is known. Text output
keeps `error[CODE]: message` on the first line and, when a location is known,
adds an arrow line (`  --> file:line:column`) and source/caret context. Multi-line
ranges point at the start position in text; JSON and LSP retain both endpoints.
Compiler, core-validation, planner and runtime diagnostics resolve locations
from graph source metadata; validator and package diagnostics follow §14.5 and
§20.4. A diagnostic with no resolvable location still reports its stable code
and message.

`fugue check --json` prints:

```json
{
  "ok": false,
  "diagnostics": [ /* the diagnostic objects above, in stable order */ ]
}
```

Compiler diagnostics precede package-validator diagnostics in the same order
as text output; warnings are included and `--deny-warnings` changes only the
exit status. `ok` is true only when the command would exit zero.

### 20.3 Parser recovery

`parse` continues to return the first syntax error. `parse_with_recovery`
returns a partial `Program` plus all recovered `ParseError`s. Recovery applies
at top-level items, module members, function/test/handler statements, handler
action blocks and test blocks; it synchronizes on statement semicolons, balanced
braces, and member/declaration keywords appropriate to the enclosing block. A
malformed construct yields one primary error and resumes at the next safe
boundary rather than discarding the rest of the file. Errors are emitted in
source order, duplicate errors at the same span/code/message are removed, and
recovery must make progress so it cannot loop or panic on truncated input. A
lexical error still stops parsing because there is no reliable token stream.

Syntax errors suppress semantic analysis for that file: compilation returns the
parse diagnostics without lowering a recovered AST, so bogus cascade errors
are not reported. The partial AST remains available to editor features such as
document symbols, hover and go-to-definition. The formatter refuses invalid
source and returns its first parse error.

### 20.4 Package and manifest diagnostics

Validator and package-loader failures use the same diagnostic object shape.
Validator failures produced while checking a loaded `fugue.toml` or lock entry
point at the manifest/lock file and the line/column of the relevant field or
table entry when available; otherwise they report the file path without a
location. Runtime validator failures (missing function, signature mismatch,
malformed result, failed call, asset preparation) point at the validator's
`[[validators]]` entry when available, else the package manifest. LSP publishes
exact ranges when a location refers to the open document and carries other
files as contextual `file:line:column` details.

## 19. Machine introspection and AI tooling contract

Compiler, SDK and package registry expose machine-readable versioned types, signatures, units, effects, execution constraints, examples and diagnostics with stable codes and source/graph locations. The formatter produces canonical source; partial inspection is supported where possible. Documentation examples should be compiled and tested in CI. Agents may generate source or transactional semantic edits against a pinned draft revision; both paths undergo identical validation. The runtime has no LLM dependency. Tooling distinguishes syntactic, semantic, deployment, behavioral and measured operational validity from human intent alignment. Generated acceptance tests do not independently prove intent; review the behavioral contract and use independent regression tests. Agent access defaults to draft editing and simulation, not arming or live commands. No generated program is declared safe solely because it compiles or passes tests.

### 14.3 Typed Rust boundary and native pure functions

Rust hosts exchange typed values with source package exports through generated
value conversions. Scalar Rust types map directly to `Unit`, `Bool`, `I64`,
`F64`, `String` and `Duration`; `Vec<T>`, `Option<T>`, `BTreeMap<String, T>`
and `Result<T, E>` map to the corresponding pure types; `AssetRef` maps to an
asset and named-field structs map to package records. Conversions are strict:
no numeric coercion, missing-field default, extra-field drop or host-handle
leakage. Conversion errors carry a field/index path.

A host resolves an export handle once against a package snapshot. Resolution
checks export existence and exact parameter/return types (record names may be
package-qualified); calls convert arguments, run the bounded evaluator,
validate the complete result and convert back. Any failure returns an error
naming the export and source span and never falls back to another
implementation.

Native pure Rust functions are registered by trusted host modules with a
qualified name, version, exact signature, interface digest, declared worst-case
cost, argument/result byte and collection bounds and a reaction profile.
They must be deterministic, side-effect free, bounded and free of external I/O
or clocks. The wrapper owns those guarantees; the runtime enforces declared
bounds and charges cost before invocation. A native error or panic maps to a
pure-expression fault naming the native function and call span; no partial
output or state survives. `catch_unwind` containment requires a build that
unwinds; abort builds cannot contain native panics.

Native functions are host-only by default. A function may be opted into
reactive use only when it is bounded within the reactive profile; otherwise its
call in handler expressions or lifted operators is rejected at compile time.
Graphs record each native requirement with name, version, signature, digest and
profile. Execution, replay and distributed preparation fail closed when a
required implementation is absent or incompatible.

### 14.4 Integers, enums, strings and pure tests

Integer-shaped decimal literals without a unit are `I64`; literals containing a
decimal point or time unit remain `F64`/`Duration`. Numeric conversion is
explicit (`number.from_f64`, `number.to_f64`) and never implicit; bad
conversions and integer overflow return `E_PURE_ARITHMETIC`. `number.is_finite(F64) -> Bool` reports whether a value is
finite without implicit conversion, and `number.is_integer(F64) -> Bool` reports
whether a finite value is integral.

Enums are declared with named-field or unit variants and constructed with
`Enum::Variant { field: expr }` or `Enum::Variant`. `match` is an expression;
arms destructure variant fields, only the selected arm evaluates, and all
variants must be covered. Missing/duplicate arms produce `E_PURE_MATCH`.

String built-ins are deterministic and locale-independent: `string.length`
returns UTF-8 byte length; `string.is_empty`, `string.starts_with`,
`string.ends_with`, `string.contains`, `string.join`, `string.from_i64` and
`string.from_f64` are provided; `<`/`<=`/`>`/`>=` compare UTF-8 bytes. No
slicing, normalization or Unicode segmentation is provided.

Pure tests use `test "name" { let ...; BoolExpression }`. They run on a fresh
bounded evaluator with no graph or effects. `fugue test FILE...` reports test
name and source span on failure and exits non-zero unless all selected tests
pass.

### 14.5 Package validators

Packages declare domain validators in `fugue.toml`:

```toml
[[validators]]
name = "scene.hierarchy"
schema = "spatial::Scene"
function = "validate_scene"
order = 10
# optional:
# asset = "Gdtf"
```

Each entry has a unique `name`, a package-local pure `function`, an optional
`order` (default 100, ascending, tie-broken by package name and declaration
order), and either a `schema` or no schema for a graph-wide validator. A
schema validator runs once for every structure whose schema is the declared
record schema (canonical package-qualified names match existing descriptor
aliases). A graph-wide validator runs once per graph. The optional `asset`
names an asset kind whose prepared records are passed as an extra argument.

Validation context records live in the `check` standard package:

```text
record Diagnostic { code: String; message: String; target: String = ""; }
record Descriptor { id: String; schema: String; }
record Structure { id: String; schema: String; }
record Operator { id: String; kind: String; version: String; execution: String; }
record Port { operator: String; port: String; direction: String; ty: String; }
record Asset { name: String; kind: String; locator: String; }
record GraphSummary {
    name: String;
    structures: List<Structure>;
    operators: List<Operator>;
    ports: List<Port>;
    inputs: List<String>;
    exports: List<String>;
    assets: List<Asset>;
}
```

Descriptor payloads use the record type declared by the package for that schema
(for example `spatial::Scene`, `ui::Panel` or `lighting::Patch`). The host
converts `StructureValue` to the typed record through the strict value
conversion boundary; descriptor decoding/shape failures are reported before the
validator is called. The descriptor id and schema are passed separately as
`check::Descriptor`, and `GraphSummary` is an immutable projection built once
from the compiled graph. Pure functions cannot mutate the graph, device state
or validation context.

`Diagnostic.target` is optional and defaults to the empty string, so existing
`{ code, message }` validators remain valid. A non-empty target selects a
source-linked item with one of these forms:

```text
structure:<id>   an elaboration-time structure descriptor
asset:<name>     a declared asset
operator:<id>    a lowered graph operator
edge:<id>        a lowered graph edge
```

The host resolves the target against the compiled graph and its source metadata.
An empty target, unknown prefix, or unresolved id falls back to the item being
validated: the current structure for a schema validator, the current asset list
for an asset validator, or the validator declaration in `fugue.toml` for a
graph-wide validator. An unresolved target never fails validation and never
changes the diagnostic code or message; it only affects the additive source
location.

The supported validator signatures are:

```text
// schema validator
fn validate_scene(
    descriptor: check::Descriptor,
    payload: spatial::Scene,
    graph: check::GraphSummary,
) -> List<check::Diagnostic>

// graph-wide validator
fn validate_graph(graph: check::GraphSummary) -> List<check::Diagnostic>
```

When `asset = "Kind"` is declared, the prepared typed asset map is the final
parameter. Asset preparation (file access, GDTF parsing and channel data) stays
in trusted Rust code; pure validators receive only immutable records through
the milestone 14 typed boundary.

The host resolves every declared validator when packages load, checks the
signature against its contract, and runs validators in deterministic order before
execution. Missing functions, signature mismatches, malformed results, unknown
diagnostic codes or exhausted budgets fail closed with stable diagnostics; no
Rust fallback implementation runs. Validators return diagnostics only: they
cannot suppress core graph validation, grant capabilities, mutate graph state or
authorize effects. Users replace rules by overriding the package through normal
package selection or add house rules by declaring additional validators in
another package.
