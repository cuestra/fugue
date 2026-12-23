//! Typed graph builder.
//!
//! DESIGN.md §18 puts this before the text parser so the runtime can be
//! evaluated without inventing syntax first. The builder is deliberately
//! thin: it creates IR, checks port contracts as it connects, and validates
//! the finished graph. It holds no runtime state and never evaluates anything.
//!
//! ```no_run
//! use fugue_lang_core::sdk::{GraphBuilder, Registry};
//!
//! let mut registry = Registry::new();
//! registry.register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0).unwrap();
//!
//! let mut builder = GraphBuilder::new("diamond", &registry);
//! let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
//! let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
//! assert_eq!(a.endpoint().to_string(), "a.out");
//! ```

use std::fmt;
use std::marker::PhantomData;

use crate::ir::{
    ClockDecl, ClockId, Consistency, Duration, Edge, EdgeId, Endpoint, ExecutionClass, Graph,
    NodeName, OperatorId, ParamMap, ParamValue, PortSchema, QueuePolicy, TypeSchema,
    ValidationReport,
};

use crate::sdk::registry::{Registry, RegistryError};
use crate::sdk::wire::Wire;

/// Kind used for a host-driven input port. Synthesized by the builder rather
/// than looked up, because the deployment that drives it lives outside this
/// process (an OSC listener, a test harness, a remote node's send operator).
/// Kind of a pure-function lift operator.
pub const PURE_KIND: &str = "fugue.core.pure";

pub const SOURCE_KIND: &str = "fugue.core.source";
/// Kind used for a compile-time scalar promoted into an expression.
pub const CONSTANT_KIND: &str = "fugue.core.constant";
/// Kind used for the built-in effect capture operator. The implementation
/// lives in the runtime; the builder only describes the instance.
pub const CAPTURE_KIND: &str = "fugue.core.capture";
/// Kind of the built-in periodic event source. The compiler creates instances
/// with an `OnClock` trigger; the runtime supplies the operator.
pub const CLOCK_EVENT_KIND: &str = "fugue.core.clock_event";
pub const CORE_VERSION: &str = "0.1.0";

/// A typed handle to a producer port. Not a value: you cannot read a signal at
/// build time, by construction (§2: runtime values cannot create graph
/// topology).
pub struct Signal<T> {
    endpoint: Endpoint,
    schema: TypeSchema,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            schema: self.schema.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("endpoint", &self.endpoint)
            .field("schema", &self.schema)
            .finish()
    }
}

impl<T> Signal<T> {
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Port schema, i.e. `Signal<T>`.
    pub fn schema(&self) -> &TypeSchema {
        &self.schema
    }

    /// True when both handles name the same port.
    pub fn same_port_as(&self, other: &Signal<T>) -> bool {
        self.endpoint == other.endpoint
    }
}

/// A typed handle to a consumer port.
pub struct Sink<T> {
    endpoint: Endpoint,
    schema: TypeSchema,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Sink<T> {
    fn clone(&self) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            schema: self.schema.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> fmt::Debug for Sink<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sink")
            .field("endpoint", &self.endpoint)
            .field("schema", &self.schema)
            .finish()
    }
}

impl<T> Sink<T> {
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn schema(&self) -> &TypeSchema {
        &self.schema
    }
}

/// A handle to an instantiated operator, used to name its ports.
#[derive(Clone, Debug)]
pub struct Instance {
    id: OperatorId,
    kind: String,
    version: String,
}

impl Instance {
    pub fn id(&self) -> &OperatorId {
        &self.id
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn version(&self) -> &str {
        &self.version
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BuildError {
    UnknownOperatorKind {
        kind: String,
    },
    DuplicateOperator {
        id: OperatorId,
    },
    DuplicateClock {
        id: ClockId,
    },
    DuplicateNode {
        node: NodeName,
    },
    DuplicateAsset {
        name: String,
    },
    DuplicatePure {
        name: String,
    },
    UnknownNode {
        node: NodeName,
    },
    UnknownEdge {
        id: EdgeId,
    },
    UnknownOperator {
        id: OperatorId,
    },
    UnknownPort {
        operator: OperatorId,
        kind: String,
        port: String,
    },
    PortDirection {
        operator: OperatorId,
        port: String,
        expected: &'static str,
    },
    SchemaMismatch {
        context: String,
        expected: TypeSchema,
        found: TypeSchema,
    },
    Invalid(ValidationReport),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::UnknownOperatorKind { kind } => {
                write!(f, "no registered operator has kind `{kind}`")
            }
            BuildError::DuplicateOperator { id } => {
                write!(f, "operator id `{id}` is already used in this graph")
            }
            BuildError::DuplicateClock { id } => write!(f, "clock `{id}` is already declared"),
            BuildError::DuplicateNode { node } => write!(f, "node `{node}` is already declared"),
            BuildError::DuplicatePure { name } => {
                write!(f, "native pure function `{name}` is already registered")
            }
            BuildError::DuplicateAsset { name } => {
                write!(f, "asset kind `{name}` is already registered")
            }
            BuildError::UnknownNode { node } => {
                write!(f, "node `{node}` has not been declared in this graph")
            }
            BuildError::UnknownEdge { id } => {
                write!(f, "edge `{id}` does not exist in this graph")
            }
            BuildError::UnknownOperator { id } => {
                write!(f, "operator `{id}` does not exist in this graph")
            }
            BuildError::UnknownPort {
                operator,
                kind,
                port,
            } => write!(
                f,
                "operator `{operator}` (kind `{kind}`) has no port `{port}`"
            ),
            BuildError::PortDirection {
                operator,
                port,
                expected,
            } => write!(
                f,
                "port `{operator}.{port}` is not an {expected} port of that operator"
            ),
            BuildError::SchemaMismatch {
                context,
                expected,
                found,
            } => write!(f, "{context}: expected {expected}, found {found}"),
            BuildError::Invalid(report) => write!(f, "{report}"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<ValidationReport> for BuildError {
    fn from(report: ValidationReport) -> Self {
        BuildError::Invalid(report)
    }
}

impl From<RegistryError> for BuildError {
    fn from(error: RegistryError) -> Self {
        match error {
            RegistryError::NotFound { kind } => BuildError::UnknownOperatorKind { kind },
            RegistryError::Duplicate { kind, version } => BuildError::UnknownOperatorKind {
                kind: format!("{kind}@{version}"),
            },
            RegistryError::DuplicateAsset { name } => BuildError::DuplicateAsset { name },
            RegistryError::DuplicatePure { name } => BuildError::DuplicatePure { name },
        }
    }
}

pub struct GraphBuilder<'r> {
    graph: Graph,
    registry: &'r Registry,
    edge_counter: u64,
}

impl<'r> GraphBuilder<'r> {
    pub fn new(name: &str, registry: &'r Registry) -> Self {
        Self {
            graph: Graph::new(name),
            registry,
            edge_counter: 0,
        }
    }

    pub fn registry(&self) -> &Registry {
        self.registry
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn declare_node(&mut self, node: &str) -> Result<NodeName, BuildError> {
        let node = NodeName::new(node);
        if self.graph.nodes.contains(&node) {
            return Err(BuildError::DuplicateNode { node });
        }
        self.graph.nodes.push(node.clone());
        Ok(node)
    }

    pub fn declare_clock(
        &mut self,
        id: &str,
        kind: &str,
        period: Option<Duration>,
    ) -> Result<ClockId, BuildError> {
        let id = ClockId::new(id);
        if self.graph.clocks.iter().any(|clock| clock.id == id) {
            return Err(BuildError::DuplicateClock { id });
        }
        self.graph.clocks.push(ClockDecl {
            id: id.clone(),
            kind: kind.to_owned(),
            period,
            domain: None,
        });
        Ok(id)
    }

    pub fn require_module(&mut self, module: &str, version: &str) -> Result<(), BuildError> {
        self.graph.modules.push(crate::ir::ModuleRequirement {
            module: crate::ir::ModuleName::new(module),
            version: version.to_owned(),
        });
        Ok(())
    }

    /// Declare a host-driven input (an OSC address, a test injection, a remote
    /// producer). The runtime seeds the port from `initial` and never
    /// evaluates the source itself.
    pub fn declare_input<T: Wire>(
        &mut self,
        id: &str,
        initial: Option<T>,
    ) -> Result<Signal<T>, BuildError> {
        let id = OperatorId::new(id);
        self.reject_duplicate(&id)?;
        let schema = signal_schema::<T>();
        let mut params = ParamMap::new();
        if let Some(initial) = initial {
            params.insert("initial", value_to_param(&initial.to_value()));
        }
        self.graph.operators.push(crate::ir::OperatorInstance {
            id: id.clone(),
            kind: SOURCE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params,
            ports: vec![PortSchema::output("out", schema.clone())],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: true,
            label: None,
            source: None,
        });
        let endpoint = Endpoint::new(id, "out");
        self.graph.inputs.push(endpoint.clone());
        Ok(Signal {
            endpoint,
            schema,
            _marker: PhantomData,
        })
    }

    /// Instantiate a registered operator at its highest registered version.
    pub fn instantiate(
        &mut self,
        id: &str,
        kind: &str,
        params: ParamMap,
    ) -> Result<Instance, BuildError> {
        self.instantiate_version(id, kind, None, params)
    }

    pub fn instantiate_version(
        &mut self,
        id: &str,
        kind: &str,
        version: Option<&str>,
        params: ParamMap,
    ) -> Result<Instance, BuildError> {
        let id = OperatorId::new(id);
        self.reject_duplicate(&id)?;
        let descriptor = self.registry.resolve(kind, version)?;
        self.graph.operators.push(crate::ir::OperatorInstance {
            id: id.clone(),
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
            params,
            ports: descriptor.ports.clone(),
            execution: descriptor.execution.clone(),
            capabilities: descriptor.capabilities.clone(),
            placement: None,
            externally_driven: false,
            label: None,
            source: None,
        });
        Ok(Instance {
            id,
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
        })
    }

    /// The output port of an instance, typed.
    pub fn signal<T: Wire>(
        &mut self,
        instance: &Instance,
        port: &str,
    ) -> Result<Signal<T>, BuildError> {
        let schema = self.port_schema(instance, port, crate::ir::Direction::Output)?;
        check_wire_schema::<T>(instance, port, &schema)?;
        Ok(Signal {
            endpoint: Endpoint::new(instance.id.clone(), port),
            schema,
            _marker: PhantomData,
        })
    }

    /// The input port of an instance, typed.
    pub fn sink<T: Wire>(
        &mut self,
        instance: &Instance,
        port: &str,
    ) -> Result<Sink<T>, BuildError> {
        let schema = self.port_schema(instance, port, crate::ir::Direction::Input)?;
        check_wire_schema::<T>(instance, port, &schema)?;
        Ok(Sink {
            endpoint: Endpoint::new(instance.id.clone(), port),
            schema,
            _marker: PhantomData,
        })
    }

    /// Connect a producer to a consumer. Instantaneous: the consumer sees the
    /// value in the same tag, so the edge may not participate in a cycle.
    pub fn connect<T: Wire>(
        &mut self,
        from: &Signal<T>,
        to: &Sink<T>,
    ) -> Result<EdgeId, BuildError> {
        self.connect_with(from, to, None, Consistency::Consistent)
    }

    /// Connect across an explicit delay: the consumer sees the producer's
    /// previously committed value. This is what makes feedback legal (§5), and
    /// the graph author has to say it out loud rather than getting it by
    /// accident.
    pub fn connect_delayed<T: Wire>(
        &mut self,
        from: &Signal<T>,
        to: &Sink<T>,
        delay: Duration,
    ) -> Result<EdgeId, BuildError> {
        self.connect_with(from, to, Some(delay), Consistency::Consistent)
    }

    /// Connect with an explicit consistency policy. A `Latest` edge may feed a
    /// consumer that tolerates mixed versions; §7 forbids one entering a
    /// consistent region without an explicit resampling boundary, which the
    /// validator will grow into once regions exist.
    pub fn connect_latest<T: Wire>(
        &mut self,
        from: &Signal<T>,
        to: &Sink<T>,
    ) -> Result<EdgeId, BuildError> {
        self.connect_with(from, to, None, Consistency::Latest)
    }

    fn connect_with<T: Wire>(
        &mut self,
        from: &Signal<T>,
        to: &Sink<T>,
        delay: Option<Duration>,
        consistency: Consistency,
    ) -> Result<EdgeId, BuildError> {
        if from.schema != to.schema {
            return Err(BuildError::SchemaMismatch {
                context: format!("edge {} -> {}", from.endpoint, to.endpoint),
                expected: to.schema.clone(),
                found: from.schema.clone(),
            });
        }
        self.edge_counter += 1;
        let id = EdgeId::new(format!("e{}", self.edge_counter));
        self.graph.edges.push(Edge {
            id: id.clone(),
            from: from.endpoint.clone(),
            to: to.endpoint.clone(),
            consistency,
            clock: None,
            timeout: None,
            queue: QueuePolicy::default(),
            delay,
            label: None,
        });
        Ok(id)
    }

    /// Set the consistent-join deadline on an existing edge. A remote
    /// consistent edge needs one; the planner rejects it otherwise.
    pub fn set_edge_timeout(&mut self, id: &EdgeId, timeout: Duration) -> Result<(), BuildError> {
        match self.graph.edges.iter_mut().find(|edge| &edge.id == id) {
            Some(edge) => {
                edge.timeout = Some(timeout);
                Ok(())
            }
            None => Err(BuildError::UnknownEdge { id: id.clone() }),
        }
    }

    /// Replace the bounded-queue policy on an existing edge.
    pub fn set_edge_queue(&mut self, id: &EdgeId, queue: QueuePolicy) -> Result<(), BuildError> {
        match self.graph.edges.iter_mut().find(|edge| &edge.id == id) {
            Some(edge) => {
                edge.queue = queue;
                Ok(())
            }
            None => Err(BuildError::UnknownEdge { id: id.clone() }),
        }
    }

    /// Attach a clock domain to an existing edge.
    pub fn set_edge_clock(&mut self, id: &EdgeId, clock: ClockId) -> Result<(), BuildError> {
        match self.graph.edges.iter_mut().find(|edge| &edge.id == id) {
            Some(edge) => {
                edge.clock = Some(clock);
                Ok(())
            }
            None => Err(BuildError::UnknownEdge { id: id.clone() }),
        }
    }

    /// Pure unary operator: instantiate `kind`, wire `input` into its `x` port
    /// and return its `out` port. This is the shape `register_fn1` produces.
    pub fn fn1<A: Wire, B: Wire>(
        &mut self,
        id: &str,
        kind: &str,
        input: &Signal<A>,
    ) -> Result<Signal<B>, BuildError> {
        self.fn1_with(id, kind, input, ParamMap::new())
    }

    pub fn fn1_with<A: Wire, B: Wire>(
        &mut self,
        id: &str,
        kind: &str,
        input: &Signal<A>,
        params: ParamMap,
    ) -> Result<Signal<B>, BuildError> {
        let instance = self.instantiate(id, kind, params)?;
        let sink = self.sink::<A>(&instance, "x")?;
        self.connect(input, &sink)?;
        self.signal::<B>(&instance, "out")
    }

    /// Pure binary operator over ports `a`, `b` and `out`.
    pub fn fn2<A: Wire, B: Wire, C: Wire>(
        &mut self,
        id: &str,
        kind: &str,
        a: &Signal<A>,
        b: &Signal<B>,
    ) -> Result<Signal<C>, BuildError> {
        let instance = self.instantiate(id, kind, ParamMap::new())?;
        let sink_a = self.sink::<A>(&instance, "a")?;
        let sink_b = self.sink::<B>(&instance, "b")?;
        self.connect(a, &sink_a)?;
        self.connect(b, &sink_b)?;
        self.signal::<C>(&instance, "out")
    }

    /// Add the built-in effect capture: a labelled record of the committed
    /// values of `input`, queued after each tag commits. Useful as an
    /// observer, a test probe and the skeleton of the OSC/sACN adapters.
    pub fn capture<T: Wire>(
        &mut self,
        id: &str,
        label: &str,
        input: &Signal<T>,
    ) -> Result<Instance, BuildError> {
        let id = OperatorId::new(id);
        self.reject_duplicate(&id)?;
        let schema = signal_schema::<T>();
        let params = ParamMap::new().with("label", label);
        self.graph.operators.push(crate::ir::OperatorInstance {
            id: id.clone(),
            kind: CAPTURE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params,
            ports: vec![PortSchema::input("in", schema)],
            execution: ExecutionClass::Effect,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: false,
            label: None,
            source: None,
        });
        let instance = Instance {
            id,
            kind: CAPTURE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
        };
        let sink = self.sink::<T>(&instance, "in")?;
        self.connect(input, &sink)?;
        Ok(instance)
    }

    /// Declare the priority an occurrence produced by this source takes when it
    /// lands on the same logical instant as another cause (LANGUAGE_SPEC §5):
    /// higher runs first, and ties break on stable origin then sequence.
    /// Recorded as the source instance's `priority` parameter, which is how the
    /// textual form's named argument reaches the IR.
    pub fn set_source_priority<T: Wire>(
        &mut self,
        signal: &Signal<T>,
        priority: i64,
    ) -> Result<(), BuildError> {
        let endpoint = signal.endpoint().clone();
        match self
            .graph
            .operators
            .iter_mut()
            .find(|op| op.id == endpoint.operator)
        {
            Some(operator) => {
                operator.params.insert("priority", priority);
                Ok(())
            }
            None => Err(BuildError::UnknownPort {
                operator: endpoint.operator.clone(),
                kind: "<unknown>".to_owned(),
                port: endpoint.port.clone(),
            }),
        }
    }

    /// Add a source-level `on` handler. Validation checks that the event is an
    /// `Event<T>` output and that every action target is a declared host input.
    pub fn add_handler(&mut self, handler: crate::ir::Handler) {
        self.graph.handlers.push(handler);
    }

    /// Mark a port as readable by the host. Observers see committed values
    /// only, and only for tags that actually changed them.
    pub fn export<T: Wire>(&mut self, signal: &Signal<T>) -> Result<(), BuildError> {
        let endpoint = signal.endpoint().clone();
        if self.graph.port(&endpoint).is_none() {
            return Err(BuildError::UnknownPort {
                operator: endpoint.operator.clone(),
                kind: "<unknown>".to_owned(),
                port: endpoint.port.clone(),
            });
        }
        if !self.graph.exports.contains(&endpoint) {
            self.graph.exports.push(endpoint);
        }
        Ok(())
    }

    /// Place an instance explicitly on a declared node.
    pub fn place(&mut self, instance: &Instance, node: &str) -> Result<(), BuildError> {
        self.place_operator(&instance.id, node)
    }

    /// Place a declared input (or any producer handle) explicitly on a
    /// declared node.
    pub fn place_signal<T: Wire>(
        &mut self,
        signal: &Signal<T>,
        node: &str,
    ) -> Result<(), BuildError> {
        self.place_operator(&signal.endpoint.operator, node)
    }

    /// Place an operator id explicitly on a declared node. `place` and
    /// `place_signal` are typed wrappers around this.
    pub fn place_operator(&mut self, id: &OperatorId, node: &str) -> Result<(), BuildError> {
        let node = NodeName::new(node);
        if !self.graph.nodes.contains(&node) {
            return Err(BuildError::UnknownNode { node });
        }
        match self.graph.operators.iter_mut().find(|op| &op.id == id) {
            Some(op) => {
                op.placement = Some(node);
                Ok(())
            }
            None => Err(BuildError::UnknownOperator { id: id.clone() }),
        }
    }

    /// Validate without consuming the builder.
    pub fn validate(&self) -> ValidationReport {
        crate::ir::validate(&self.graph)
    }

    /// Validate and return the graph. Errors, not warnings, stop a build.
    pub fn build(self) -> Result<Graph, BuildError> {
        let report = crate::ir::validate(&self.graph);
        if report.is_ok() {
            Ok(self.graph)
        } else {
            Err(BuildError::Invalid(report))
        }
    }

    /// Return the graph without validating. For tests that assert on
    /// diagnostics, and for tooling that wants to show partial results.
    pub fn build_unchecked(self) -> Graph {
        self.graph
    }

    fn reject_duplicate(&self, id: &OperatorId) -> Result<(), BuildError> {
        if self.graph.operators.iter().any(|op| &op.id == id) {
            return Err(BuildError::DuplicateOperator { id: id.clone() });
        }
        Ok(())
    }

    fn port_schema(
        &self,
        instance: &Instance,
        port: &str,
        direction: crate::ir::Direction,
    ) -> Result<TypeSchema, BuildError> {
        let operator = self
            .graph
            .operator(&instance.id)
            .expect("instance was just added");
        let schema = operator.port(port).ok_or_else(|| BuildError::UnknownPort {
            operator: instance.id.clone(),
            kind: operator.kind.clone(),
            port: port.to_owned(),
        })?;
        if schema.direction != direction {
            return Err(BuildError::PortDirection {
                operator: instance.id.clone(),
                port: port.to_owned(),
                expected: match direction {
                    crate::ir::Direction::Input => "input",
                    crate::ir::Direction::Output => "output",
                },
            });
        }
        Ok(schema.schema.clone())
    }
}

fn signal_schema<T: Wire>() -> TypeSchema {
    TypeSchema::signal(T::schema())
}

/// The Rust type and the declared port schema must agree exactly. Catching it
/// here means a mismatch is a build error with a name in it, not a runtime
/// fault in an operator three edges away.
fn check_wire_schema<T: Wire>(
    instance: &Instance,
    port: &str,
    schema: &TypeSchema,
) -> Result<(), BuildError> {
    let expected = crate::ir::element_schema(schema);
    let found = T::schema();
    if !expected.is_compatible_with(&found) {
        return Err(BuildError::SchemaMismatch {
            context: format!(
                "port `{}.{}` of operator `{}` (kind `{}`)",
                instance.id, port, instance.id, instance.kind
            ),
            expected: expected.clone(),
            found,
        });
    }
    Ok(())
}

/// Convert a wire value back into a parameter literal, for the `initial`
/// parameter of a host-driven input.
fn value_to_param(value: &crate::ir::Value) -> ParamValue {
    use crate::ir::Value;
    match value {
        Value::Unit => ParamValue::Unit,
        Value::Bool(v) => ParamValue::Bool(*v),
        Value::I64(v) => ParamValue::I64(*v),
        Value::F64(v) => ParamValue::F64(*v),
        Value::String(v) => ParamValue::String(v.clone()),
        Value::Duration(v) => ParamValue::Duration(*v),
    }
}
