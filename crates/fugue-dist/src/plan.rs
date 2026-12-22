//! Placement planning: one validated graph becomes one plan per node.
//!
//! Planning is the step between validation and transport lowering (DESIGN.md
//! §5). It resolves explicit placement, removes cross-node edges from each
//! node's local graph and records what must cross the wire. It does not open a
//! socket, instantiate an operator or evaluate anything.
//!
//! A cross-node edge becomes one [`IncomingEdge`] on the destination and one
//! [`OutgoingEdge`] on the source. The destination gets a synthetic,
//! externally driven source (`__remote_in:<edge>`) wired to the original target
//! port, so the local executor sees an ordinary local producer. A consistent
//! edge keeps its policy; a latest edge is turned into a tag-aligned local edge
//! at that synthetic source, which is the resampling boundary described in
//! `docs/MILESTONE_3.md`.
//!
//! | Code | Meaning |
//! |---|---|
//! | `E_UNPLACED_OPERATOR` | Multi-node graph with an operator that has no placement |
//! | `E_HANDLER_CROSS_NODE` | Handler action target is on a different node from its event |
//! | `E_CROSS_NODE_DELAY` | Delayed edge between two nodes; cross-node delay is not implemented |
//! | `E_CROSS_NODE_CLOCK` | Clocked edge between two nodes; there is no distributed clock mapping |
//! | `E_CONSISTENT_EDGE_NO_TIMEOUT` | Consistent remote edge without a positive deadline |
//! | `E_UNSAFE_CONSISTENT_QUEUE` | Consistent remote edge whose queue would drop versions |
//! | `E_INVALID_QUEUE_DEPTH` | Consistent remote edge with a zero-depth queue |
//! | `E_REMOTE_ID_COLLISION` | An operator already uses the synthetic remote-source id |
//! | `E_PLAN_INVALID` | A bug: splitting produced a subgraph that does not validate |

use std::collections::BTreeMap;
use std::fmt;

use fugue_ir::{
    Consistency, Diagnostic, Edge, EdgeId, Endpoint, ExecutionClass, Graph, NodeName, OperatorId,
    OperatorInstance, OverflowPolicy, ParamMap, PortSchema, QueuePolicy, ValidationReport,
    validate,
};

/// Node name used when a graph declares no nodes at all: single-node mode.
pub const DEFAULT_NODE: &str = "default";
/// Prefix for the synthetic source that stands in for an incoming remote edge.
pub const REMOTE_SOURCE_PREFIX: &str = "__remote_in:";
/// Kind recorded for that synthetic source. It is never resolved because the
/// instance is marked externally driven.
pub const REMOTE_SOURCE_KIND: &str = "fugue.core.remote_source";

/// A planned node: the local graph plus the edges that cross its boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct NodePlan {
    pub node: NodeName,
    pub graph: Graph,
    pub incoming: Vec<IncomingEdge>,
    pub outgoing: Vec<OutgoingEdge>,
}

/// The transport-relevant copy of an edge. The local subgraphs keep their own
/// edge records; this is what the node runtime needs to send or wait for.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteEdge {
    pub id: EdgeId,
    pub from: Endpoint,
    pub to: Endpoint,
    pub consistency: Consistency,
    pub timeout: Option<fugue_ir::Duration>,
    pub queue: QueuePolicy,
}

/// A remote edge entering this node. `local` is the synthetic source endpoint
/// wired to the original consumer port.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingEdge {
    pub remote: RemoteEdge,
    pub source_node: NodeName,
    pub local: Endpoint,
}

/// A remote edge leaving this node. `remote.from` is the producer endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct OutgoingEdge {
    pub remote: RemoteEdge,
    pub target_node: NodeName,
}

/// The whole deployment plan, in declared node order.
#[derive(Clone, Debug, PartialEq)]
pub struct DeploymentPlan {
    pub nodes: Vec<NodePlan>,
}

impl DeploymentPlan {
    pub fn node(&self, name: &str) -> Option<&NodePlan> {
        self.nodes.iter().find(|plan| plan.node.as_str() == name)
    }

    /// A stable, non-cryptographic fingerprint of the semantic plan. Both
    /// processes build the same fixture and compare this during the transport
    /// handshake; BLAKE3 and a canonical graph encoding come with the
    /// deployment artifact.
    pub fn revision(&self) -> u64 {
        let mut hash = Fnv::new();
        for node in &self.nodes {
            hash.str(node.node.as_str());
            hash.str(&node.graph.name);
            for operator in &node.graph.operators {
                hash.str(operator.id.as_str());
                hash.str(&operator.kind);
                hash.str(&operator.version);
                hash.str(operator.placement.as_ref().map_or("", |n| n.as_str()));
            }
            for clock in &node.graph.clocks {
                hash.str(clock.id.as_str());
                hash.str(&clock.kind);
                hash.i64(clock.period.map_or(-1, |period| period.as_nanos()));
                hash.str(clock.domain.as_deref().unwrap_or(""));
            }
            for edge in &node.graph.edges {
                hash.str(edge.id.as_str());
                hash.str(edge.from.operator.as_str());
                hash.str(&edge.from.port);
                hash.str(edge.to.operator.as_str());
                hash.str(&edge.to.port);
                hash.u8(edge.consistency as u8);
                hash.i64(edge.timeout.map_or(-1, |timeout| timeout.as_nanos()));
                hash.u32(edge.queue.depth);
            }
            for structure in &node.graph.structures {
                hash.str(&structure.id);
                hash.str(&structure.schema);
                hash_structure(&mut hash, &structure.value);
            }
            for module in &node.graph.native_modules {
                hash.str(&format!("{module:?}"));
            }
            for requirement in &node.graph.native_requirements {
                hash.str(&format!("{requirement:?}"));
            }
            for state in &node.graph.states {
                hash.str(&state.id);
                hash.str(&format!("{:?}", state.ty));
                hash.str(&format!("{:?}", state.initial));
                hash.str(&format!("{:?}", state.endpoint));
            }
            for function in &node.graph.pure_functions {
                hash.str(&function.package);
                hash.str(&function.name);
                hash.str(&format!("{:?}", function.params));
                hash.str(&format!("{:?}", function.return_type));
                hash.str(&format!("{:?}", function.body));
            }
            for handler in &node.graph.handlers {
                hash.str(handler.id.as_str());
                hash.str(handler.event.operator.as_str());
                hash.str(&handler.event.port);
                for action in &handler.actions {
                    match &action.target {
                        fugue_ir::HandlerActionTarget::Input { endpoint } => {
                            hash.str("input");
                            hash.str(endpoint.operator.as_str());
                            hash.str(&endpoint.port);
                        }
                        fugue_ir::HandlerActionTarget::Effect {
                            operator,
                            action,
                            label,
                            fixed,
                        } => {
                            hash.str("effect");
                            hash.str(operator.as_str());
                            hash.str(action);
                            hash.str(label);
                            for (name, value) in fixed {
                                hash.str(name);
                                hash.str(&format!("{value:?}"));
                            }
                        }
                        fugue_ir::HandlerActionTarget::Schedule {
                            scope,
                            delay,
                            actions,
                        } => {
                            hash.str("schedule");
                            hash.str(scope);
                            hash.i64(delay.as_nanos());
                            for action in actions {
                                hash.str(&format!("{action:?}"));
                            }
                        }
                        fugue_ir::HandlerActionTarget::CancelScope { scope } => {
                            hash.str("cancel");
                            hash.str(scope);
                        }
                        fugue_ir::HandlerActionTarget::State { state } => {
                            hash.str("state");
                            hash.str(state);
                        }
                    }
                    for (name, value) in &action.arguments {
                        hash.str(name);
                        hash.str(&format!("{value:?}"));
                    }
                }
                for step in &handler.steps {
                    hash.str(&format!("{step:?}"));
                }
            }
        }
        hash.finish()
    }
}

fn hash_structure(hash: &mut Fnv, value: &fugue_ir::StructureValue) {
    match value {
        fugue_ir::StructureValue::Unit => hash.str("unit"),
        fugue_ir::StructureValue::Bool(value) => {
            hash.str("bool");
            hash.u8(u8::from(*value));
        }
        fugue_ir::StructureValue::I64(value) => {
            hash.str("i64");
            hash.i64(*value);
        }
        fugue_ir::StructureValue::F64(value) => {
            hash.str("f64");
            hash.str(&format!("{value:?}"));
        }
        fugue_ir::StructureValue::String(value) => {
            hash.str("string");
            hash.str(value);
        }
        fugue_ir::StructureValue::Duration(value) => {
            hash.str("duration");
            hash.i64(value.as_nanos());
        }
        fugue_ir::StructureValue::Asset(asset) => {
            hash.str("asset");
            hash.str(&asset.kind);
            hash.str(&asset.locator);
        }
        fugue_ir::StructureValue::Record(fields) => {
            hash.str("record");
            hash.u32(fields.len() as u32);
            for (name, value) in fields {
                hash.str(name);
                hash_structure(hash, value);
            }
        }
        fugue_ir::StructureValue::List(values) => {
            hash.str("list");
            hash.u32(values.len() as u32);
            for value in values {
                hash_structure(hash, value);
            }
        }
    }
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn u8(&mut self, value: u8) {
        self.bytes(&[value]);
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.bytes(&value.to_le_bytes());
    }

    fn str(&mut self, value: &str) {
        self.u32(value.len() as u32);
        self.bytes(value.as_bytes());
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// Why a graph could not be planned. The report uses the same diagnostics and
/// stable codes as validation, so a frontend can present them together.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanError {
    pub report: ValidationReport,
}

impl PlanError {
    pub fn codes(&self) -> Vec<&'static str> {
        self.report.codes()
    }
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "graph cannot be planned:\n{}", self.report)
    }
}

impl std::error::Error for PlanError {}

impl From<ValidationReport> for PlanError {
    fn from(report: ValidationReport) -> Self {
        Self { report }
    }
}

/// Split a validated graph into per-node plans.
///
/// A graph with no declared nodes runs on [`DEFAULT_NODE`]. With one declared
/// node, unplaced operators belong to it. With two or more, every operator must
/// be placed explicitly.
pub fn plan(graph: &Graph) -> Result<DeploymentPlan, PlanError> {
    let validation = validate(graph);
    if !validation.is_ok() {
        return Err(PlanError { report: validation });
    }

    let mut nodes = graph.nodes.clone();
    if nodes.is_empty() {
        nodes.push(NodeName::new(DEFAULT_NODE));
    }
    let multi_node = nodes.len() > 1;

    let mut report = ValidationReport::default();
    let mut node_of: BTreeMap<OperatorId, NodeName> = BTreeMap::new();
    for operator in &graph.operators {
        let node = operator
            .placement
            .clone()
            .or_else(|| (!multi_node).then(|| nodes[0].clone()));
        match node {
            Some(node) => {
                node_of.insert(operator.id.clone(), node);
            }
            None => report.push(
                Diagnostic::error(
                    "E_UNPLACED_OPERATOR",
                    format!(
                        "operator `{}` has no placement; a multi-node graph needs every operator \
                         placed explicitly",
                        operator.id
                    ),
                )
                .at_operator(&operator.id),
            ),
        }
    }

    if !report.is_ok() {
        return Err(PlanError { report });
    }

    check_remote_edges(graph, &node_of, &mut report);
    check_handlers(graph, &node_of, &mut report);
    if !report.is_ok() {
        return Err(PlanError { report });
    }

    build(graph, &nodes, &node_of)
}

fn check_action_nodes(
    node_of: &BTreeMap<OperatorId, NodeName>,
    report: &mut ValidationReport,
    event_node: &NodeName,
    handler: &fugue_ir::HandlerId,
    action: &fugue_ir::HandlerAction,
) {
    let operators: Vec<&OperatorId> = match &action.target {
        fugue_ir::HandlerActionTarget::Input { endpoint } => vec![&endpoint.operator],
        fugue_ir::HandlerActionTarget::Effect { operator, .. } => vec![operator],
        fugue_ir::HandlerActionTarget::Schedule { actions, .. } => {
            for nested in actions {
                check_action_nodes(node_of, report, event_node, handler, nested);
            }
            Vec::new()
        }
        fugue_ir::HandlerActionTarget::CancelScope { .. } => Vec::new(),
        fugue_ir::HandlerActionTarget::State { .. } => Vec::new(),
    };
    for operator in operators {
        let Some(target_node) = node_of.get(operator) else {
            continue;
        };
        if event_node != target_node {
            report.push(Diagnostic::error(
                "E_HANDLER_CROSS_NODE",
                format!(
                    "handler `{handler}` event is on `{event_node}` but action target `{}` is on \
                     `{target_node}`; cross-node handlers are not implemented",
                    action.target
                ),
            ));
        }
    }
}

fn check_handlers(
    graph: &Graph,
    node_of: &BTreeMap<OperatorId, NodeName>,
    report: &mut ValidationReport,
) {
    for handler in &graph.handlers {
        let Some(event_node) = node_of.get(&handler.event.operator) else {
            continue;
        };
        for action in &handler.actions {
            check_action_nodes(node_of, report, event_node, &handler.id, action);
        }
        check_step_nodes(node_of, report, event_node, &handler.id, &handler.steps);
    }
}

fn check_step_nodes(
    node_of: &BTreeMap<OperatorId, NodeName>,
    report: &mut ValidationReport,
    event_node: &NodeName,
    handler: &fugue_ir::HandlerId,
    steps: &[fugue_ir::HandlerStep],
) {
    for step in steps {
        match step {
            fugue_ir::HandlerStep::Action(action) => {
                check_action_nodes(node_of, report, event_node, handler, action)
            }
            fugue_ir::HandlerStep::If {
                then_branch,
                else_branch,
                ..
            } => {
                check_step_nodes(node_of, report, event_node, handler, then_branch);
                check_step_nodes(node_of, report, event_node, handler, else_branch);
            }
        }
    }
}

fn check_remote_edges(
    graph: &Graph,
    node_of: &BTreeMap<OperatorId, NodeName>,
    report: &mut ValidationReport,
) {
    for edge in &graph.edges {
        let Some(from_node) = node_of.get(&edge.from.operator) else {
            continue;
        };
        let Some(to_node) = node_of.get(&edge.to.operator) else {
            continue;
        };
        if from_node == to_node {
            continue;
        }

        if edge.delay.is_some() {
            report.push(
                Diagnostic::error(
                    "E_CROSS_NODE_DELAY",
                    format!(
                        "edge `{}` is delayed and crosses from `{from_node}` to `{to_node}`; \
                         cross-node delays are not implemented",
                        edge.id
                    ),
                )
                .at_edge(&edge.id),
            );
        }

        if edge.clock.is_some() {
            report.push(
                Diagnostic::error(
                    "E_CROSS_NODE_CLOCK",
                    format!(
                        "edge `{}` names a clock domain and crosses nodes; distributed clock \
                         mapping is not implemented",
                        edge.id
                    ),
                )
                .at_edge(&edge.id),
            );
        }

        if edge.consistency == Consistency::Consistent {
            if edge.timeout.is_none_or(|timeout| timeout.as_nanos() <= 0) {
                report.push(
                    Diagnostic::error(
                        "E_CONSISTENT_EDGE_NO_TIMEOUT",
                        format!(
                            "consistent edge `{}` crosses from `{from_node}` to `{to_node}` but \
                             declares no positive timeout",
                            edge.id
                        ),
                    )
                    .at_edge(&edge.id),
                );
            }
            if matches!(
                edge.queue.overflow,
                OverflowPolicy::DropOldest | OverflowPolicy::DropNewest
            ) {
                report.push(
                    Diagnostic::error(
                        "E_UNSAFE_CONSISTENT_QUEUE",
                        format!(
                            "consistent edge `{}` declares `{:?}`; dropping a consistent version \
                             would silently violate the join. Use `Fault` or `Backpressure`",
                            edge.id, edge.queue.overflow
                        ),
                    )
                    .at_edge(&edge.id),
                );
            }
            if edge.queue.depth == 0 {
                report.push(
                    Diagnostic::error(
                        "E_INVALID_QUEUE_DEPTH",
                        format!(
                            "consistent edge `{}` declares a zero-depth queue, which cannot hold a \
                             tag's progress marker",
                            edge.id
                        ),
                    )
                    .at_edge(&edge.id),
                );
            }
        }

        let synthetic = remote_source_id(&edge.id);
        if graph.operators.iter().any(|op| op.id == synthetic) {
            report.push(
                Diagnostic::error(
                    "E_REMOTE_ID_COLLISION",
                    format!(
                        "operator id `{synthetic}` is already used; it is reserved for the remote \
                         source of edge `{}`",
                        edge.id
                    ),
                )
                .at_edge(&edge.id),
            );
        }
    }
}

fn build(
    graph: &Graph,
    nodes: &[NodeName],
    node_of: &BTreeMap<OperatorId, NodeName>,
) -> Result<DeploymentPlan, PlanError> {
    let mut node_plans: Vec<NodePlan> = nodes
        .iter()
        .map(|node| {
            let mut sub = Graph::new(graph.name.clone());
            sub.schema_version = graph.schema_version;
            sub.modules = graph.modules.clone();
            sub.nodes = vec![node.clone()];
            sub.clocks = graph.clocks.clone();
            sub.structures = graph.structures.clone();
            NodePlan {
                node: node.clone(),
                graph: sub,
                incoming: Vec::new(),
                outgoing: Vec::new(),
            }
        })
        .collect();

    let index_of = |node: &NodeName| {
        nodes
            .iter()
            .position(|candidate| candidate == node)
            .expect("every assigned node was declared")
    };

    for operator in &graph.operators {
        let node = node_of
            .get(&operator.id)
            .expect("planning resolved every operator");
        let mut local = operator.clone();
        local.placement = Some(node.clone());
        node_plans[index_of(node)].graph.operators.push(local);
    }

    for edge in &graph.edges {
        let from_node = node_of
            .get(&edge.from.operator)
            .expect("planning resolved every producer");
        let to_node = node_of
            .get(&edge.to.operator)
            .expect("planning resolved every consumer");
        let target = index_of(to_node);

        if from_node == to_node {
            node_plans[target].graph.edges.push(edge.clone());
            continue;
        }

        let source_id = remote_source_id(&edge.id);
        let source_endpoint = Endpoint::new(source_id.clone(), "out");
        let source_schema = graph
            .port(&edge.from)
            .expect("a validated edge has a producer port")
            .schema
            .clone();
        node_plans[target].graph.operators.push(OperatorInstance {
            id: source_id,
            kind: REMOTE_SOURCE_KIND.to_owned(),
            version: "0.1.0".to_owned(),
            params: ParamMap::new(),
            ports: vec![PortSchema::output("out", source_schema)],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: Some(to_node.clone()),
            externally_driven: true,
            label: None,
            source: None,
        });

        // A latest edge is resampled at this synthetic source: the node writes
        // it only at a tag boundary, so everything downstream sees a
        // tag-aligned value. The transport record still says `Latest`.
        let local_consistency = Consistency::Consistent;
        node_plans[target].graph.edges.push(Edge {
            id: edge.id.clone(),
            from: source_endpoint.clone(),
            to: edge.to.clone(),
            consistency: local_consistency,
            clock: edge.clock.clone(),
            timeout: edge.timeout,
            queue: edge.queue,
            delay: None,
            label: edge.label.clone(),
        });

        node_plans[target].incoming.push(IncomingEdge {
            remote: RemoteEdge {
                id: edge.id.clone(),
                from: edge.from.clone(),
                to: edge.to.clone(),
                consistency: edge.consistency,
                timeout: edge.timeout,
                queue: edge.queue,
            },
            source_node: from_node.clone(),
            local: source_endpoint,
        });

        node_plans[index_of(from_node)].outgoing.push(OutgoingEdge {
            remote: RemoteEdge {
                id: edge.id.clone(),
                from: edge.from.clone(),
                to: edge.to.clone(),
                consistency: edge.consistency,
                timeout: edge.timeout,
                queue: edge.queue,
            },
            target_node: to_node.clone(),
        });
    }

    for plan in &mut node_plans {
        plan.graph.inputs = graph
            .inputs
            .iter()
            .filter(|endpoint| node_of.get(&endpoint.operator) == Some(&plan.node))
            .cloned()
            .collect();
        plan.graph.exports = graph
            .exports
            .iter()
            .filter(|endpoint| node_of.get(&endpoint.operator) == Some(&plan.node))
            .cloned()
            .collect();
        plan.graph.handlers = graph
            .handlers
            .iter()
            .filter(|handler| node_of.get(&handler.event.operator) == Some(&plan.node))
            .cloned()
            .collect();

        let sub_report = validate(&plan.graph);
        if !sub_report.is_ok() {
            let mut report = ValidationReport::default();
            report.push(Diagnostic::error(
                "E_PLAN_INVALID",
                format!(
                    "splitting node `{}` produced a subgraph that does not validate",
                    plan.node
                ),
            ));
            report.extend(sub_report);
            return Err(PlanError { report });
        }
    }

    Ok(DeploymentPlan { nodes: node_plans })
}

fn remote_source_id(edge: &EdgeId) -> OperatorId {
    OperatorId::new(format!("{REMOTE_SOURCE_PREFIX}{edge}"))
}
