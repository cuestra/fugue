//! The canonical graph (DESIGN.md §4).
//!
//! A [`Graph`] is graph *intent*: operators, their port schemas, edges and the
//! declarations that deployment needs. It contains no resolved placement plan
//! and no Rust code — it must be serializable and identical across frontends,
//! so operator implementations are looked up by `(kind, version)` at
//! deployment time.
//!
//! `Graph` also carries the traversal helpers the executor and the validator
//! both need, so the two cannot disagree about what "the graph" means.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ir::ids::{ClockId, EdgeId, HandlerId, ModuleName, NodeName, OperatorId};
use crate::ir::schema::TypeSchema;
use crate::ir::tag::Duration;
use crate::ir::value::Value;

/// A typed reference to an immutable asset declaration.
///
/// `locator` is opaque to the IR: it may be a filesystem-relative path, an
/// absolute path, or a kind-specific URI such as a GDTF rid. The asset kind's
/// resolver decides how to fetch it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetRef {
    pub kind: String,
    pub locator: String,
}

impl AssetRef {
    pub fn new(kind: impl Into<String>, locator: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            locator: locator.into(),
        }
    }
}

/// Literal parameters attached to an operator instance.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ParamMap(BTreeMap<String, ParamValue>);

impl ParamMap {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Chainable insert.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<ParamValue>) -> Self {
        self.insert(key, value);
        self
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<ParamValue>) {
        self.0.insert(key.into(), value.into());
    }

    pub fn get(&self, key: &str) -> Option<&ParamValue> {
        self.0.get(key)
    }

    pub fn f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(ParamValue::as_f64)
    }

    pub fn i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(ParamValue::as_i64)
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(ParamValue::as_bool)
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(ParamValue::as_str)
    }

    pub fn duration(&self, key: &str) -> Option<Duration> {
        self.get(key).and_then(ParamValue::as_duration)
    }

    pub fn asset(&self, key: &str) -> Option<&AssetRef> {
        self.get(key).and_then(ParamValue::as_asset)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &ParamValue)> {
        self.0.iter()
    }
}

/// A parameter literal. Values that only exist at runtime (handles, streams)
/// never appear here.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
    /// A type argument, e.g. the element type of a buffer-sizing parameter.
    Type(TypeSchema),
    /// A typed asset reference resolved at elaboration/deployment time.
    Asset(AssetRef),
}

impl ParamValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            ParamValue::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            ParamValue::I64(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            ParamValue::F64(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            ParamValue::String(v) => Some(v.as_str()),
            _ => None,
        }
    }

    pub fn as_duration(&self) -> Option<Duration> {
        match self {
            ParamValue::Duration(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_asset(&self) -> Option<&AssetRef> {
        match self {
            ParamValue::Asset(v) => Some(v),
            _ => None,
        }
    }

    /// The value as a runtime value, for parameters that seed state.
    pub fn to_value(&self) -> Option<Value> {
        match self {
            ParamValue::Unit => Some(Value::Unit),
            ParamValue::Bool(v) => Some(Value::Bool(*v)),
            ParamValue::I64(v) => Some(Value::I64(*v)),
            ParamValue::F64(v) => Some(Value::F64(*v)),
            ParamValue::String(v) => Some(Value::String(v.clone())),
            ParamValue::Duration(v) => Some(Value::Duration(*v)),
            ParamValue::Type(_) | ParamValue::Asset(_) => None,
        }
    }
}

impl From<bool> for ParamValue {
    fn from(value: bool) -> Self {
        ParamValue::Bool(value)
    }
}

impl From<i64> for ParamValue {
    fn from(value: i64) -> Self {
        ParamValue::I64(value)
    }
}

impl From<f64> for ParamValue {
    fn from(value: f64) -> Self {
        ParamValue::F64(value)
    }
}

impl From<String> for ParamValue {
    fn from(value: String) -> Self {
        ParamValue::String(value)
    }
}

impl From<&str> for ParamValue {
    fn from(value: &str) -> Self {
        ParamValue::String(value.to_owned())
    }
}

impl From<Duration> for ParamValue {
    fn from(value: Duration) -> Self {
        ParamValue::Duration(value)
    }
}

impl From<()> for ParamValue {
    fn from(_: ()) -> Self {
        ParamValue::Unit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

/// A port as recorded in the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct PortSchema {
    pub name: String,
    pub direction: Direction,
    pub schema: TypeSchema,
}

impl PortSchema {
    pub fn input(name: impl Into<String>, schema: TypeSchema) -> Self {
        Self {
            name: name.into(),
            direction: Direction::Input,
            schema,
        }
    }

    pub fn output(name: impl Into<String>, schema: TypeSchema) -> Self {
        Self {
            name: name.into(),
            direction: Direction::Output,
            schema,
        }
    }
}

/// When a stateful operator is evaluated (§5: stateful operators declare their
/// evaluation trigger; a smoothing operator evaluated only on input changes
/// does not continue evolving without a clock trigger).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Evaluated when at least one non-delayed input changed.
    OnDirty,
    /// Evaluated once per tick of the named clock, whether or not an input
    /// changed.
    OnClock(ClockId),
}

/// How an operator is allowed to behave (§5, §7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionClass {
    /// No state, no effects, no clock or random access; safe to evaluate only
    /// when an input changed.
    Pure,
    /// Holds state across tags; declares when it must run.
    Stateful { trigger: Trigger },
    /// Performs external effects. Effects are queued and executed after the
    /// tag commits, never during evaluation.
    Effect,
}

/// A single operator instance. Ports and execution class are recorded in the
/// IR so validation never needs the operator registry.
#[derive(Clone, Debug)]
pub struct OperatorInstance {
    pub id: OperatorId,
    pub kind: String,
    pub version: String,
    pub params: ParamMap,
    pub ports: Vec<PortSchema>,
    pub execution: ExecutionClass,
    /// Capability strings the deployment must grant (e.g. `audio.output`,
    /// `dmx.universe`). Empty for pure/stateful control operators.
    pub capabilities: Vec<String>,
    /// Explicit placement, if the author gave one. `None` means "resolve at
    /// deployment"; single-node mode defaults to the default node.
    pub placement: Option<NodeName>,
    /// True when the host drives this instance's output port directly (an OSC
    /// listener, a clock read, a test harness). The runtime seeds the port
    /// from the `initial` parameter and never evaluates the operator itself.
    pub externally_driven: bool,
    /// Non-semantic metadata; excluded from any revision digest.
    pub label: Option<String>,
    /// Non-semantic metadata; excluded from any revision digest.
    pub source: Option<SourceSpan>,
}

impl OperatorInstance {
    pub fn port(&self, name: &str) -> Option<&PortSchema> {
        self.ports.iter().find(|p| p.name == name)
    }

    pub fn outputs(&self) -> impl Iterator<Item = &PortSchema> {
        self.ports
            .iter()
            .filter(|p| p.direction == Direction::Output)
    }

    pub fn inputs(&self) -> impl Iterator<Item = &PortSchema> {
        self.ports
            .iter()
            .filter(|p| p.direction == Direction::Input)
    }
}

impl PartialEq for OperatorInstance {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.kind == other.kind
            && self.version == other.version
            && self.params == other.params
            && self.ports == other.ports
            && self.execution == other.execution
            && self.capabilities == other.capabilities
            && self.placement == other.placement
            && self.externally_driven == other.externally_driven
            && self.label == other.label
    }
}

/// Where a piece of IR came from. Non-semantic.
///
/// Lines and columns are 1-based; the end position is exclusive (just after
/// the source range), matching LSP ranges and compiler byte spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSpan {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// Source locations for non-operator graph items. Non-semantic and excluded
/// from revision and semantic equality.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceIndex {
    pub edges: BTreeMap<EdgeId, SourceSpan>,
    pub handlers: BTreeMap<HandlerId, SourceSpan>,
    pub structures: BTreeMap<String, SourceSpan>,
    pub clocks: BTreeMap<ClockId, SourceSpan>,
    pub states: BTreeMap<String, SourceSpan>,
}

/// One end of an edge.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Endpoint {
    pub operator: OperatorId,
    pub port: String,
}

impl Endpoint {
    pub fn new(operator: impl Into<OperatorId>, port: impl Into<String>) -> Self {
        Self {
            operator: operator.into(),
            port: port.into(),
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.operator, self.port)
    }
}

/// Consistency policy for an edge (§7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consistency {
    /// Tag-aligned: the consumer sees all required inputs at the same tag, or
    /// faults. The default.
    Consistent,
    /// Telemetry-like: intermediate updates may coalesce and mixed versions
    /// may be observed. Must be selected explicitly.
    Latest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowPolicy {
    /// Fault the region. The default.
    Fault,
    DropOldest,
    DropNewest,
    Backpressure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePolicy {
    pub depth: u32,
    pub overflow: OverflowPolicy,
}

impl QueuePolicy {
    pub const fn bounded(depth: u32, overflow: OverflowPolicy) -> Self {
        Self { depth, overflow }
    }

    pub const fn fault_on_overflow(depth: u32) -> Self {
        Self::bounded(depth, OverflowPolicy::Fault)
    }
}

impl Default for QueuePolicy {
    fn default() -> Self {
        Self::fault_on_overflow(64)
    }
}

/// A producer-to-consumer edge. `delay` non-`None` marks an explicitly
/// delayed edge: it is what makes a feedback cycle legal (§5). `timeout` is the
/// consistent-join deadline for a remote hop (§7); it is ignored for an edge
/// whose endpoints are on the same node.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub id: EdgeId,
    pub from: Endpoint,
    pub to: Endpoint,
    pub consistency: Consistency,
    pub clock: Option<ClockId>,
    /// Declared deadline for a consistent remote edge. `None` means the
    /// deployment must supply one or reject the edge.
    pub timeout: Option<Duration>,
    pub queue: QueuePolicy,
    /// Explicit delay. `None` means the edge is instantaneous and may not
    /// participate in a cycle.
    pub delay: Option<Duration>,
    /// Non-semantic metadata.
    pub label: Option<String>,
}

impl Edge {
    pub fn is_delayed(&self) -> bool {
        self.delay.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClockDecl {
    pub id: ClockId,
    /// Domain kind, e.g. `ptp`, `monotonic`, `audio`, `display`.
    pub kind: String,
    /// Tick period for control clocks. A clock without a period never
    /// triggers an operator, so an `OnClock` operator on it is a static
    /// error.
    pub period: Option<Duration>,
    /// Free-form domain selector, e.g. a PTP domain number.
    pub domain: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleRequirement {
    pub module: ModuleName,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeModuleRequirement {
    pub name: String,
    pub version: String,
    pub interface_digest: u64,
}

/// The value carried by one handler action.
#[derive(Clone, Debug, PartialEq)]
pub enum HandlerActionValue {
    /// A value known at elaboration time.
    Constant(Value),
    /// The payload of the triggering `Event<T>`.
    EventPayload,
    /// A checked pure expression over handler locals and the payload.
    Expression(crate::ir::pure::PureExpr),
}

/// What a handler action targets.
#[derive(Clone, Debug, PartialEq)]
pub enum HandlerActionTarget {
    /// A host-driven graph input.
    Input { endpoint: Endpoint },
    /// A named command on an operator. The runtime turns it into an effect
    /// record after the handler tag commits.
    Effect {
        operator: OperatorId,
        action: String,
        label: String,
        fixed: Vec<(String, Value)>,
    },
    /// Schedule a nested action batch relative to the current tag.
    Schedule {
        scope: String,
        delay: Duration,
        actions: Vec<HandlerAction>,
    },
    /// Cancel pending actions belonging to one sequence/invocation scope.
    CancelScope { scope: String },
    /// Update a private module state cell.
    State { state: String },
}

impl std::fmt::Display for HandlerActionTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HandlerActionTarget::Input { endpoint } => write!(f, "{endpoint}"),
            HandlerActionTarget::Effect {
                operator, action, ..
            } => write!(f, "{operator}.{action}"),
            HandlerActionTarget::Schedule { scope, delay, .. } => {
                write!(f, "schedule {delay} in {scope}")
            }
            HandlerActionTarget::CancelScope { scope } => write!(f, "cancel {scope}"),
            HandlerActionTarget::State { state } => write!(f, "state {state}"),
        }
    }
}

/// One deferred command requested by an `on` handler. Handler actions are
/// finite, typed plans, not native closures (LANGUAGE_SPEC.md §14).
#[derive(Clone, Debug, PartialEq)]
pub struct HandlerAction {
    pub target: HandlerActionTarget,
    /// Named arguments. Input writes use the single argument `value`.
    pub arguments: Vec<(String, HandlerActionValue)>,
}

/// A source-level `on event { ... }` handler. The executor runs its actions
/// after the tag that committed the event, as a new microstep at the same
/// logical instant.
/// One immutable handler-local binding, evaluated in order after the payload
/// is visible.
#[derive(Clone, Debug, PartialEq)]
pub struct HandlerBinding {
    pub name: String,
    pub ty: crate::ir::pure::PureType,
    pub value: crate::ir::pure::PureExpr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HandlerStateVar {
    pub name: String,
    pub state: String,
}

/// A private module state cell.
#[derive(Clone, Debug, PartialEq)]
pub struct StateDecl {
    pub id: String,
    pub ty: crate::ir::pure::PureType,
    pub initial: crate::ir::pure::PureValue,
    /// Observable output endpoint for scalar state.
    pub endpoint: Option<Endpoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HandlerStep {
    Action(HandlerAction),
    If {
        condition: crate::ir::pure::PureExpr,
        then_branch: Vec<HandlerStep>,
        else_branch: Vec<HandlerStep>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Handler {
    pub id: HandlerId,
    /// An output port whose schema is `Event<T>`.
    pub event: Endpoint,
    /// Name bound by `on event(payload)` when present.
    pub payload_name: Option<String>,
    pub state_vars: Vec<HandlerStateVar>,
    pub bindings: Vec<HandlerBinding>,
    pub actions: Vec<HandlerAction>,
    /// Guarded action program. When non-empty the runtime executes this
    /// instead of the flat `actions` list.
    pub steps: Vec<HandlerStep>,
}

/// A typed, elaboration-time structural value. It is not a runtime wire value.
#[derive(Clone, Debug, PartialEq)]
pub enum StructureValue {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
    Asset(AssetRef),
    Option(Option<Box<StructureValue>>),
    Record(BTreeMap<String, StructureValue>),
    List(Vec<StructureValue>),
}

impl StructureValue {
    pub fn from_value(value: Value) -> Self {
        match value {
            Value::Unit => Self::Unit,
            Value::Bool(value) => Self::Bool(value),
            Value::I64(value) => Self::I64(value),
            Value::F64(value) => Self::F64(value),
            Value::String(value) => Self::String(value),
            Value::Duration(value) => Self::Duration(value),
        }
    }
}

/// One semantic structural descriptor carried by the graph, e.g. a scene.
/// It participates in the deployment revision but is not executable by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Structure {
    pub id: String,
    pub schema: String,
    pub value: StructureValue,
}

/// A graph is finite and its topology is fixed before execution (§2).
#[derive(Clone, Debug)]
pub struct Graph {
    pub schema_version: u32,
    pub name: String,
    pub modules: Vec<ModuleRequirement>,
    /// Declared deployment nodes. Explicit placement must name one of these.
    pub nodes: Vec<NodeName>,
    pub clocks: Vec<ClockDecl>,
    pub operators: Vec<OperatorInstance>,
    pub edges: Vec<Edge>,
    /// Source-level event handlers, executed after the event's tag commits.
    pub handlers: Vec<Handler>,
    /// Ports the host may write (external inputs).
    pub inputs: Vec<Endpoint>,
    /// Ports the host may read (observers, and the graph's own outputs).
    pub exports: Vec<Endpoint>,
    /// Typed elaboration-time descriptors such as scenes and venue metadata.
    pub structures: Vec<Structure>,
    /// Checked pure functions required by handlers and lifted calls.
    pub pure_functions: Vec<crate::ir::pure::CheckedFunction>,
    /// Private module state cells.
    pub states: Vec<StateDecl>,
    /// Native pure functions required by this graph.
    pub native_requirements: Vec<crate::ir::pure::NativeRequirement>,
    /// Native host modules linked when the graph was compiled.
    pub native_modules: Vec<NativeModuleRequirement>,
    /// Non-semantic source metadata for non-operator graph items.
    pub sources: SourceIndex,
}

impl PartialEq for Graph {
    fn eq(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.name == other.name
            && self.modules == other.modules
            && self.nodes == other.nodes
            && self.clocks == other.clocks
            && self.operators == other.operators
            && self.edges == other.edges
            && self.handlers == other.handlers
            && self.inputs == other.inputs
            && self.exports == other.exports
            && self.structures == other.structures
            && self.pure_functions == other.pure_functions
            && self.states == other.states
            && self.native_requirements == other.native_requirements
            && self.native_modules == other.native_modules
    }
}

impl Graph {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema_version: crate::ir::IR_SCHEMA_VERSION,
            name: name.into(),
            modules: Vec::new(),
            nodes: Vec::new(),
            clocks: Vec::new(),
            operators: Vec::new(),
            edges: Vec::new(),
            handlers: Vec::new(),
            inputs: Vec::new(),
            exports: Vec::new(),
            structures: Vec::new(),
            pure_functions: Vec::new(),
            states: Vec::new(),
            native_requirements: Vec::new(),
            native_modules: Vec::new(),
            sources: SourceIndex::default(),
        }
    }

    pub fn operator(&self, id: &OperatorId) -> Option<&OperatorInstance> {
        self.operators.iter().find(|op| &op.id == id)
    }

    pub fn operator_index(&self, id: &OperatorId) -> Option<usize> {
        self.operators.iter().position(|op| &op.id == id)
    }

    pub fn clock(&self, id: &ClockId) -> Option<&ClockDecl> {
        self.clocks.iter().find(|clock| &clock.id == id)
    }

    /// Source location of an operator, if it was lowered from source.
    pub fn source_of_operator(&self, id: &OperatorId) -> Option<&SourceSpan> {
        self.operator(id)
            .and_then(|operator| operator.source.as_ref())
    }

    pub fn source_of_edge(&self, id: &EdgeId) -> Option<&SourceSpan> {
        self.sources.edges.get(id)
    }

    pub fn source_of_handler(&self, id: &HandlerId) -> Option<&SourceSpan> {
        self.sources.handlers.get(id)
    }

    pub fn source_of_structure(&self, id: &str) -> Option<&SourceSpan> {
        self.sources.structures.get(id)
    }

    pub fn source_of_clock(&self, id: &ClockId) -> Option<&SourceSpan> {
        self.sources.clocks.get(id)
    }

    pub fn source_of_state(&self, id: &str) -> Option<&SourceSpan> {
        self.sources.states.get(id)
    }

    pub fn port(&self, endpoint: &Endpoint) -> Option<&PortSchema> {
        self.operator(&endpoint.operator)
            .and_then(|op| op.port(&endpoint.port))
    }

    pub fn is_input(&self, endpoint: &Endpoint) -> bool {
        self.inputs.iter().any(|ep| ep == endpoint)
    }

    pub fn is_export(&self, endpoint: &Endpoint) -> bool {
        self.exports.iter().any(|ep| ep == endpoint)
    }

    /// Every edge whose consumer is `endpoint`, in graph order.
    pub fn incoming(&self, endpoint: &Endpoint) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |edge| &edge.to == endpoint)
    }

    /// Every edge whose producer is `endpoint`.
    pub fn outgoing(&self, endpoint: &Endpoint) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |edge| &edge.from == endpoint)
    }

    /// The single producer of an input port, if any (§3: one producer per
    /// input unless an explicit merge operator is used).
    pub fn producer_of(&self, endpoint: &Endpoint) -> Option<&Edge> {
        self.edges.iter().find(|edge| &edge.to == endpoint)
    }

    pub fn instantaneous_edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(|edge| !edge.is_delayed())
    }

    /// Dependency order over instantaneous edges, with a deterministic
    /// tie-break so two runs of the same graph agree.
    ///
    /// Delayed edges are excluded: removing them is exactly what makes a
    /// feedback cycle legal (§5, DESIGN.md §5).
    pub fn instantaneous_order(&self) -> Result<Vec<OperatorId>, CycleReport> {
        let mut indegree: BTreeMap<&OperatorId, usize> = BTreeMap::new();
        for op in &self.operators {
            indegree.insert(&op.id, 0);
        }
        let mut consumers: BTreeMap<&OperatorId, BTreeSet<&OperatorId>> = BTreeMap::new();
        for edge in self.instantaneous_edges() {
            let from = &edge.from.operator;
            let to = &edge.to.operator;
            if from == to {
                // A non-delayed self edge is an instantaneous cycle of one.
                *indegree.entry(to).or_insert(0) += 1;
                continue;
            }
            if consumers.entry(from).or_default().insert(to) {
                *indegree.entry(to).or_insert(0) += 1;
            }
        }

        let mut ready: VecDeque<&OperatorId> = indegree
            .iter()
            .filter(|(_, degree)| **degree == 0)
            .map(|(id, _)| *id)
            .collect();
        let mut order = Vec::with_capacity(self.operators.len());
        while let Some(id) = ready.pop_front() {
            order.push(id.clone());
            if let Some(next) = consumers.get(id) {
                for consumer in next.clone() {
                    let degree = indegree.get_mut(consumer).expect("known operator");
                    *degree -= 1;
                    if *degree == 0 {
                        ready.push_back(consumer);
                    }
                }
            }
        }

        if order.len() == self.operators.len() {
            Ok(order)
        } else {
            let residual: Vec<OperatorId> = self
                .operators
                .iter()
                .filter(|op| !order.contains(&op.id))
                .map(|op| op.id.clone())
                .collect();
            Err(CycleReport {
                operators: residual.clone(),
                cycle: self.representative_cycle(&residual),
            })
        }
    }

    /// Depth-first search for one concrete instantaneous cycle, for the
    /// diagnostic message. Returns an empty vector when the residual set
    /// contains no cycle start reachable this way.
    fn representative_cycle(&self, residual: &[OperatorId]) -> Vec<OperatorId> {
        let allowed: BTreeSet<&OperatorId> = residual.iter().collect();
        for start in residual {
            let mut stack = vec![(start.clone(), 0usize)];
            let mut path = vec![start.clone()];
            let mut visited: BTreeSet<OperatorId> = BTreeSet::new();
            while let Some((current, next_index)) = stack.pop() {
                let successors: Vec<OperatorId> = self
                    .instantaneous_edges()
                    .filter(|edge| edge.from.operator == current)
                    .filter(|edge| allowed.contains(&edge.from.operator))
                    .map(|edge| edge.to.operator.clone())
                    .collect();
                if next_index >= successors.len() {
                    path.pop();
                    continue;
                }
                stack.push((current.clone(), next_index + 1));
                let next = successors[next_index].clone();
                if next == *start {
                    return path;
                }
                if allowed.contains(&next) && visited.insert(next.clone()) {
                    path.push(next.clone());
                    stack.push((next, 0));
                }
            }
        }
        Vec::new()
    }
}

/// Why an instantaneous dependency cycle was rejected.
#[derive(Clone, Debug, PartialEq)]
pub struct CycleReport {
    /// Operators that could not be ordered (in or downstream of a cycle).
    pub operators: Vec<OperatorId>,
    /// One representative cycle, if the search found one.
    pub cycle: Vec<OperatorId>,
}

impl std::fmt::Display for CycleReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = |ids: &[OperatorId]| {
            ids.iter()
                .map(|id| id.as_str().to_owned())
                .collect::<Vec<_>>()
                .join(" -> ")
        };
        if self.cycle.is_empty() {
            write!(
                f,
                "instantaneous dependency cycle among: {}",
                names(&self.operators)
            )
        } else {
            write!(
                f,
                "instantaneous dependency cycle {} (unordered: {})",
                names(&self.cycle),
                names(&self.operators)
            )
        }
    }
}
