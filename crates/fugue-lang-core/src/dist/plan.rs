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

use crate::ir::ast::{BinaryOp, UnaryOp};
use crate::ir::pure::{
    CheckedFunction, NativeRequirement, NativeSignature, PureCallTarget, PureExpr, PureKind,
    PureMatchArm, PurePattern, PureType, PureValue,
};
use crate::ir::{
    ClockDecl, Consistency, Diagnostic, Direction, Edge, EdgeId, Endpoint, ExecutionClass, Graph,
    Handler, HandlerAction, HandlerActionTarget, HandlerActionValue, HandlerBinding,
    HandlerStateVar, HandlerStep, ModuleRequirement, NativeModuleRequirement, NodeName, OperatorId,
    OperatorInstance, OverflowPolicy, ParamMap, ParamValue, PortSchema, QueuePolicy, StateDecl,
    Structure, StructureValue, Trigger, TypeSchema, ValidationReport, Value, validate,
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
    pub timeout: Option<crate::ir::Duration>,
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
    ///
    /// Every field that affects execution is hashed, including operator
    /// parameters and ports, edge policy (clock, timeout, queue overflow and
    /// delay), handlers and their nested actions/steps, pure functions, states
    /// and native module/requirement contracts. Editor/provenance metadata is
    /// deliberately omitted: `OperatorInstance::{label, source}`, `Edge::label`,
    /// source spans inside checked pure expressions and functions, and
    /// `CheckedFunction::source_digest` (the body itself is hashed).
    ///
    /// `hash_graph` and `node_graph` destructure `Graph` and every nested IR
    /// record exhaustively, so adding a field is a compile error until its
    /// planning and revision treatment is decided.
    pub fn revision(&self) -> u64 {
        let mut hash = Fnv::new();
        hash.u32(self.nodes.len() as u32);
        for plan in &self.nodes {
            hash_node_plan(&mut hash, plan);
        }
        hash.finish()
    }
}

fn hash_node_plan(hash: &mut Fnv, plan: &NodePlan) {
    let NodePlan {
        node,
        graph,
        incoming,
        outgoing,
    } = plan;
    hash.str(node.as_str());
    hash_graph(hash, graph);
    hash.u32(incoming.len() as u32);
    for edge in incoming {
        let IncomingEdge {
            remote,
            source_node,
            local,
        } = edge;
        hash_remote_edge(hash, remote);
        hash.str(source_node.as_str());
        hash_endpoint(hash, local);
    }
    hash.u32(outgoing.len() as u32);
    for edge in outgoing {
        let OutgoingEdge {
            remote,
            target_node,
        } = edge;
        hash_remote_edge(hash, remote);
        hash.str(target_node.as_str());
    }
}

fn hash_remote_edge(hash: &mut Fnv, edge: &RemoteEdge) {
    let RemoteEdge {
        id,
        from,
        to,
        consistency,
        timeout,
        queue,
    } = edge;
    hash.str(id.as_str());
    hash_endpoint(hash, from);
    hash_endpoint(hash, to);
    hash_consistency(hash, *consistency);
    hash_optional_duration(hash, *timeout);
    hash_queue_policy(hash, queue);
}

fn hash_graph(hash: &mut Fnv, graph: &Graph) {
    let Graph {
        schema_version,
        name,
        modules,
        nodes,
        clocks,
        operators,
        edges,
        handlers,
        inputs,
        exports,
        structures,
        pure_functions,
        states,
        native_requirements,
        native_modules,
        // Source metadata is editor/tooling data and deliberately excluded
        // from the semantic revision.
        sources: _,
    } = graph;

    hash.u32(*schema_version);
    hash.str(name);

    hash.u32(modules.len() as u32);
    for module in modules {
        let ModuleRequirement { module, version } = module;
        hash.str(module.as_str());
        hash.str(version);
    }

    hash.u32(nodes.len() as u32);
    for node in nodes {
        hash.str(node.as_str());
    }

    hash.u32(clocks.len() as u32);
    for clock in clocks {
        let ClockDecl {
            id,
            kind,
            period,
            domain,
        } = clock;
        hash.str(id.as_str());
        hash.str(kind);
        hash_optional_duration(hash, *period);
        hash_optional_str(hash, domain.as_deref());
    }

    hash.u32(operators.len() as u32);
    for operator in operators {
        hash_operator(hash, operator);
    }

    hash.u32(edges.len() as u32);
    for edge in edges {
        hash_edge(hash, edge);
    }

    hash.u32(handlers.len() as u32);
    for handler in handlers {
        hash_handler(hash, handler);
    }

    hash.u32(inputs.len() as u32);
    for endpoint in inputs {
        hash_endpoint(hash, endpoint);
    }

    hash.u32(exports.len() as u32);
    for endpoint in exports {
        hash_endpoint(hash, endpoint);
    }

    hash.u32(structures.len() as u32);
    for structure in structures {
        let Structure { id, schema, value } = structure;
        hash.str(id);
        hash.str(schema);
        hash_structure(hash, value);
    }

    hash.u32(pure_functions.len() as u32);
    for function in pure_functions {
        hash_checked_function(hash, function);
    }

    hash.u32(states.len() as u32);
    for state in states {
        hash_state_decl(hash, state);
    }

    hash.u32(native_requirements.len() as u32);
    for requirement in native_requirements {
        hash_native_requirement(hash, requirement);
    }

    hash.u32(native_modules.len() as u32);
    for module in native_modules {
        let NativeModuleRequirement {
            name,
            version,
            interface_digest,
        } = module;
        hash.str(name);
        hash.str(version);
        hash.u64(*interface_digest);
    }
}

fn hash_operator(hash: &mut Fnv, operator: &OperatorInstance) {
    let OperatorInstance {
        id,
        kind,
        version,
        params,
        ports,
        execution,
        capabilities,
        placement,
        externally_driven,
        // Editor metadata: display label and source location do not affect
        // execution, so they are deliberately excluded from the revision.
        label: _,
        source: _,
    } = operator;

    hash.str(id.as_str());
    hash.str(kind);
    hash.str(version);

    hash.u32(params.len() as u32);
    for (name, value) in params.iter() {
        hash.str(name);
        hash_param_value(hash, value);
    }

    hash.u32(ports.len() as u32);
    for port in ports {
        let PortSchema {
            name,
            direction,
            schema,
        } = port;
        hash.str(name);
        hash.u8(match direction {
            Direction::Input => 0,
            Direction::Output => 1,
        });
        hash_type_schema(hash, schema);
    }

    match execution {
        ExecutionClass::Pure => hash.str("pure"),
        ExecutionClass::Stateful { trigger } => {
            hash.str("stateful");
            match trigger {
                Trigger::OnDirty => hash.str("on_dirty"),
                Trigger::OnClock(clock) => {
                    hash.str("on_clock");
                    hash.str(clock.as_str());
                }
            }
        }
        ExecutionClass::Effect => hash.str("effect"),
    }

    hash.u32(capabilities.len() as u32);
    for capability in capabilities {
        hash.str(capability);
    }

    hash_optional_str(hash, placement.as_ref().map(|node| node.as_str()));
    hash.u8(u8::from(*externally_driven));
}

fn hash_edge(hash: &mut Fnv, edge: &Edge) {
    let Edge {
        id,
        from,
        to,
        consistency,
        clock,
        timeout,
        queue,
        delay,
        // Editor metadata: a display label does not affect execution.
        label: _,
    } = edge;

    hash.str(id.as_str());
    hash_endpoint(hash, from);
    hash_endpoint(hash, to);
    hash_consistency(hash, *consistency);
    hash_optional_str(hash, clock.as_ref().map(|clock| clock.as_str()));
    hash_optional_duration(hash, *timeout);
    hash_queue_policy(hash, queue);
    hash_optional_duration(hash, *delay);
}

fn hash_consistency(hash: &mut Fnv, consistency: Consistency) {
    hash.str(match consistency {
        Consistency::Consistent => "consistent",
        Consistency::Latest => "latest",
    });
}

fn hash_queue_policy(hash: &mut Fnv, queue: &QueuePolicy) {
    let QueuePolicy { depth, overflow } = queue;
    hash.u32(*depth);
    hash.str(match overflow {
        OverflowPolicy::Fault => "fault",
        OverflowPolicy::DropOldest => "drop_oldest",
        OverflowPolicy::DropNewest => "drop_newest",
        OverflowPolicy::Backpressure => "backpressure",
    });
}

fn hash_handler(hash: &mut Fnv, handler: &Handler) {
    let Handler {
        id,
        event,
        payload_name,
        state_vars,
        bindings,
        actions,
        steps,
    } = handler;

    hash.str(id.as_str());
    hash_endpoint(hash, event);
    hash_optional_str(hash, payload_name.as_deref());

    hash.u32(state_vars.len() as u32);
    for var in state_vars {
        let HandlerStateVar { name, state } = var;
        hash.str(name);
        hash.str(state);
    }

    hash.u32(bindings.len() as u32);
    for binding in bindings {
        let HandlerBinding { name, ty, value } = binding;
        hash.str(name);
        hash_pure_type(hash, ty);
        hash_pure_expr(hash, value);
    }

    hash.u32(actions.len() as u32);
    for action in actions {
        hash_handler_action(hash, action);
    }

    hash.u32(steps.len() as u32);
    for step in steps {
        hash_handler_step(hash, step);
    }
}

fn hash_handler_action(hash: &mut Fnv, action: &HandlerAction) {
    let HandlerAction { target, arguments } = action;
    match target {
        HandlerActionTarget::Input { endpoint } => {
            hash.str("input");
            hash_endpoint(hash, endpoint);
        }
        HandlerActionTarget::Effect {
            operator,
            action,
            label,
            fixed,
        } => {
            hash.str("effect");
            hash.str(operator.as_str());
            hash.str(action);
            hash.str(label);
            hash.u32(fixed.len() as u32);
            for (name, value) in fixed {
                hash.str(name);
                hash_value(hash, value);
            }
        }
        HandlerActionTarget::Schedule {
            scope,
            delay,
            actions,
        } => {
            hash.str("schedule");
            hash.str(scope);
            hash.i64(delay.as_nanos());
            hash.u32(actions.len() as u32);
            for action in actions {
                hash_handler_action(hash, action);
            }
        }
        HandlerActionTarget::CancelScope { scope } => {
            hash.str("cancel_scope");
            hash.str(scope);
        }
        HandlerActionTarget::State { state } => {
            hash.str("state");
            hash.str(state);
        }
    }

    hash.u32(arguments.len() as u32);
    for (name, value) in arguments {
        hash.str(name);
        match value {
            HandlerActionValue::Constant(value) => {
                hash.str("constant");
                hash_value(hash, value);
            }
            HandlerActionValue::EventPayload => hash.str("event_payload"),
            HandlerActionValue::Expression(expr) => {
                hash.str("expression");
                hash_pure_expr(hash, expr);
            }
        }
    }
}

fn hash_handler_step(hash: &mut Fnv, step: &HandlerStep) {
    match step {
        HandlerStep::Action(action) => {
            hash.str("action");
            hash_handler_action(hash, action);
        }
        HandlerStep::If {
            condition,
            then_branch,
            else_branch,
        } => {
            hash.str("if");
            hash_pure_expr(hash, condition);
            hash.u32(then_branch.len() as u32);
            for step in then_branch {
                hash_handler_step(hash, step);
            }
            hash.u32(else_branch.len() as u32);
            for step in else_branch {
                hash_handler_step(hash, step);
            }
        }
    }
}

fn hash_state_decl(hash: &mut Fnv, state: &StateDecl) {
    let StateDecl {
        id,
        ty,
        initial,
        endpoint,
    } = state;
    hash.str(id);
    hash_pure_type(hash, ty);
    hash_pure_value(hash, initial);
    match endpoint {
        Some(endpoint) => {
            hash.str("endpoint");
            hash_endpoint(hash, endpoint);
        }
        None => hash.str("no_endpoint"),
    }
}

fn hash_checked_function(hash: &mut Fnv, function: &CheckedFunction) {
    let CheckedFunction {
        package,
        name,
        // Provenance/bookkeeping: the evaluated body is hashed below, and the
        // source span plus source digest are editor metadata.
        source_digest: _,
        span: _,
        params,
        return_type,
        body,
    } = function;

    hash.str(package);
    hash.str(name);
    hash.u32(params.len() as u32);
    for (param_name, ty) in params {
        hash.str(param_name);
        hash_pure_type(hash, ty);
    }
    hash_pure_type(hash, return_type);
    hash_pure_expr(hash, body);
}

fn hash_pure_expr(hash: &mut Fnv, expr: &PureExpr) {
    let PureExpr {
        ty,
        kind,
        // Source position is editor metadata.
        span: _,
    } = expr;
    hash_pure_type(hash, ty);
    hash_pure_kind(hash, kind);
}

fn hash_pure_kind(hash: &mut Fnv, kind: &PureKind) {
    match kind {
        PureKind::Const(value) => {
            hash.str("const");
            hash_pure_value(hash, value);
        }
        PureKind::Var(name) => {
            hash.str("var");
            hash.str(name);
        }
        PureKind::Field(expr, field) => {
            hash.str("field");
            hash_pure_expr(hash, expr);
            hash.str(field);
        }
        PureKind::Call { target, args } => {
            hash.str("call");
            match target {
                PureCallTarget::Function(name) => {
                    hash.str("function");
                    hash.str(name);
                }
                PureCallTarget::Builtin(name) => {
                    hash.str("builtin");
                    hash.str(name);
                }
                PureCallTarget::Native { name, version } => {
                    hash.str("native");
                    hash.str(name);
                    hash.str(version);
                }
                PureCallTarget::Some => hash.str("some"),
                PureCallTarget::Ok => hash.str("ok"),
                PureCallTarget::Err => hash.str("err"),
                PureCallTarget::NoneOption => hash.str("none"),
            }
            hash.u32(args.len() as u32);
            for arg in args {
                hash_pure_expr(hash, arg);
            }
        }
        PureKind::Unary { op, value } => {
            hash.str("unary");
            hash.str(match op {
                UnaryOp::Neg => "neg",
                UnaryOp::Not => "not",
            });
            hash_pure_expr(hash, value);
        }
        PureKind::Binary { op, left, right } => {
            hash.str("binary");
            hash.str(match op {
                BinaryOp::Mul => "mul",
                BinaryOp::Div => "div",
                BinaryOp::Add => "add",
                BinaryOp::Sub => "sub",
                BinaryOp::Lt => "lt",
                BinaryOp::Le => "le",
                BinaryOp::Gt => "gt",
                BinaryOp::Ge => "ge",
                BinaryOp::Eq => "eq",
                BinaryOp::Ne => "ne",
                BinaryOp::And => "and",
                BinaryOp::Or => "or",
                BinaryOp::Pipe => "pipe",
            });
            hash_pure_expr(hash, left);
            hash_pure_expr(hash, right);
        }
        PureKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            hash.str("if");
            hash_pure_expr(hash, condition);
            hash_pure_expr(hash, then_branch);
            hash_pure_expr(hash, else_branch);
        }
        PureKind::Block { bindings, result } => {
            hash.str("block");
            hash.u32(bindings.len() as u32);
            for (name, value) in bindings {
                hash.str(name);
                hash_pure_expr(hash, value);
            }
            hash_pure_expr(hash, result);
        }
        PureKind::List(values) => {
            hash.str("list");
            hash.u32(values.len() as u32);
            for value in values {
                hash_pure_expr(hash, value);
            }
        }
        PureKind::Record { fields } => {
            hash.str("record");
            hash.u32(fields.len() as u32);
            for (name, value) in fields {
                hash.str(name);
                hash_pure_expr(hash, value);
            }
        }
        PureKind::Match { scrutinee, arms } => {
            hash.str("match");
            hash_pure_expr(hash, scrutinee);
            hash.u32(arms.len() as u32);
            for arm in arms {
                let PureMatchArm { pattern, body } = arm;
                match pattern {
                    PurePattern::Wildcard => hash.str("wildcard"),
                    PurePattern::Literal(value) => {
                        hash.str("literal");
                        hash_pure_value(hash, value);
                    }
                    PurePattern::Variant {
                        enum_name,
                        variant,
                        fields,
                    } => {
                        hash.str("variant");
                        hash.str(enum_name);
                        hash.str(variant);
                        hash.u32(fields.len() as u32);
                        for field in fields {
                            hash.str(field);
                        }
                    }
                }
                hash_pure_expr(hash, body);
            }
        }
        PureKind::Enum {
            enum_name,
            variant,
            fields,
        } => {
            hash.str("enum");
            hash.str(enum_name);
            hash.str(variant);
            hash.u32(fields.len() as u32);
            for (name, value) in fields {
                hash.str(name);
                hash_pure_expr(hash, value);
            }
        }
    }
}

fn hash_pure_type(hash: &mut Fnv, ty: &PureType) {
    match ty {
        PureType::Unit => hash.str("unit"),
        PureType::Bool => hash.str("bool"),
        PureType::I64 => hash.str("i64"),
        PureType::F64 => hash.str("f64"),
        PureType::String => hash.str("string"),
        PureType::Duration => hash.str("duration"),
        PureType::Asset(kind) => {
            hash.str("asset");
            hash.str(kind);
        }
        PureType::Record(name) => {
            hash.str("record");
            hash.str(name);
        }
        PureType::Enum(name) => {
            hash.str("enum");
            hash.str(name);
        }
        PureType::List(inner) => {
            hash.str("list");
            hash_pure_type(hash, inner);
        }
        PureType::Option(inner) => {
            hash.str("option");
            hash_pure_type(hash, inner);
        }
        PureType::Result(ok, err) => {
            hash.str("result");
            hash_pure_type(hash, ok);
            hash_pure_type(hash, err);
        }
        PureType::Map(value) => {
            hash.str("map");
            hash_pure_type(hash, value);
        }
    }
}

fn hash_pure_value(hash: &mut Fnv, value: &PureValue) {
    match value {
        PureValue::Unit => hash.str("unit"),
        PureValue::Bool(value) => {
            hash.str("bool");
            hash.u8(u8::from(*value));
        }
        PureValue::I64(value) => {
            hash.str("i64");
            hash.i64(*value);
        }
        PureValue::F64(value) => {
            hash.str("f64");
            hash.u64(value.to_bits());
        }
        PureValue::String(value) => {
            hash.str("string");
            hash.str(value);
        }
        PureValue::Duration(value) => {
            hash.str("duration");
            hash.i64(value.as_nanos());
        }
        PureValue::Asset(asset) => {
            hash.str("asset");
            hash.str(&asset.kind);
            hash.str(&asset.locator);
        }
        PureValue::List(values) => {
            hash.str("list");
            hash.u32(values.len() as u32);
            for value in values {
                hash_pure_value(hash, value);
            }
        }
        PureValue::Option(value) => match value {
            Some(value) => {
                hash.str("some");
                hash_pure_value(hash, value);
            }
            None => hash.str("none"),
        },
        PureValue::ResultOk(value) => {
            hash.str("result_ok");
            hash_pure_value(hash, value);
        }
        PureValue::ResultErr(value) => {
            hash.str("result_err");
            hash_pure_value(hash, value);
        }
        PureValue::Map(values) => {
            hash.str("map");
            hash_pure_value_map(hash, values);
        }
        PureValue::Record(fields) => {
            hash.str("record");
            hash_pure_value_map(hash, fields);
        }
        PureValue::Enum {
            enum_name,
            variant,
            fields,
        } => {
            hash.str("enum");
            hash.str(enum_name);
            hash.str(variant);
            hash_pure_value_map(hash, fields);
        }
    }
}

fn hash_pure_value_map(hash: &mut Fnv, fields: &std::collections::BTreeMap<String, PureValue>) {
    hash.u32(fields.len() as u32);
    for (name, value) in fields {
        hash.str(name);
        hash_pure_value(hash, value);
    }
}

fn hash_native_requirement(hash: &mut Fnv, requirement: &NativeRequirement) {
    let NativeRequirement {
        name,
        version,
        signature,
        interface_digest,
        cost,
        max_bytes,
        max_collection,
        reactive,
    } = requirement;
    let NativeSignature {
        params,
        return_type,
    } = signature;

    hash.str(name);
    hash.str(version);
    hash.u32(params.len() as u32);
    for param in params {
        hash_pure_type(hash, param);
    }
    hash_pure_type(hash, return_type);
    hash.u64(*interface_digest);
    hash.u32(*cost);
    hash.u32(*max_bytes);
    hash.u32(*max_collection);
    hash.u8(u8::from(*reactive));
}

fn hash_param_value(hash: &mut Fnv, value: &ParamValue) {
    match value {
        ParamValue::Unit => hash.str("unit"),
        ParamValue::Bool(value) => {
            hash.str("bool");
            hash.u8(u8::from(*value));
        }
        ParamValue::I64(value) => {
            hash.str("i64");
            hash.i64(*value);
        }
        ParamValue::F64(value) => {
            hash.str("f64");
            hash.u64(value.to_bits());
        }
        ParamValue::String(value) => {
            hash.str("string");
            hash.str(value);
        }
        ParamValue::Duration(value) => {
            hash.str("duration");
            hash.i64(value.as_nanos());
        }
        ParamValue::Type(schema) => {
            hash.str("type");
            hash_type_schema(hash, schema);
        }
        ParamValue::Asset(asset) => {
            hash.str("asset");
            hash.str(&asset.kind);
            hash.str(&asset.locator);
        }
    }
}

fn hash_type_schema(hash: &mut Fnv, schema: &TypeSchema) {
    match schema {
        TypeSchema::Unit => hash.str("unit"),
        TypeSchema::Bool => hash.str("bool"),
        TypeSchema::I64 => hash.str("i64"),
        TypeSchema::F64 => hash.str("f64"),
        TypeSchema::String => hash.str("string"),
        TypeSchema::Duration => hash.str("duration"),
        TypeSchema::Option(inner) => {
            hash.str("option");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Result(ok, err) => {
            hash.str("result");
            hash_type_schema(hash, ok);
            hash_type_schema(hash, err);
        }
        TypeSchema::Signal(inner) => {
            hash.str("signal");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Event(inner) => {
            hash.str("event");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Stream(inner) => {
            hash.str("stream");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Asset(inner) => {
            hash.str("asset");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Instant(clock) => {
            hash.str("instant");
            hash.str(clock.as_str());
        }
        TypeSchema::Source(inner) => {
            hash.str("source");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Sink(inner) => {
            hash.str("sink");
            hash_type_schema(hash, inner);
        }
        TypeSchema::Named { path, args } => {
            hash.str("named");
            hash.str(path);
            hash.u32(args.len() as u32);
            for arg in args {
                hash_type_schema(hash, arg);
            }
        }
    }
}

fn hash_value(hash: &mut Fnv, value: &Value) {
    match value {
        Value::Unit => hash.str("unit"),
        Value::Bool(value) => {
            hash.str("bool");
            hash.u8(u8::from(*value));
        }
        Value::I64(value) => {
            hash.str("i64");
            hash.i64(*value);
        }
        Value::F64(value) => {
            hash.str("f64");
            hash.u64(value.to_bits());
        }
        Value::String(value) => {
            hash.str("string");
            hash.str(value);
        }
        Value::Duration(value) => {
            hash.str("duration");
            hash.i64(value.as_nanos());
        }
    }
}

fn hash_endpoint(hash: &mut Fnv, endpoint: &Endpoint) {
    hash.str(endpoint.operator.as_str());
    hash.str(&endpoint.port);
}

fn hash_optional_duration(hash: &mut Fnv, value: Option<crate::ir::Duration>) {
    match value {
        Some(value) => {
            hash.str("some");
            hash.i64(value.as_nanos());
        }
        None => hash.str("none"),
    }
}

fn hash_optional_str(hash: &mut Fnv, value: Option<&str>) {
    match value {
        Some(value) => {
            hash.str("some");
            hash.str(value);
        }
        None => hash.str("none"),
    }
}

fn hash_structure(hash: &mut Fnv, value: &StructureValue) {
    match value {
        StructureValue::Unit => hash.str("unit"),
        StructureValue::Bool(value) => {
            hash.str("bool");
            hash.u8(u8::from(*value));
        }
        StructureValue::I64(value) => {
            hash.str("i64");
            hash.i64(*value);
        }
        StructureValue::F64(value) => {
            hash.str("f64");
            hash.u64(value.to_bits());
        }
        StructureValue::String(value) => {
            hash.str("string");
            hash.str(value);
        }
        StructureValue::Duration(value) => {
            hash.str("duration");
            hash.i64(value.as_nanos());
        }
        StructureValue::Asset(asset) => {
            hash.str("asset");
            hash.str(&asset.kind);
            hash.str(&asset.locator);
        }
        StructureValue::Option(value) => {
            hash.str("option");
            match value {
                Some(value) => {
                    hash.str("some");
                    hash_structure(hash, value);
                }
                None => hash.str("none"),
            }
        }
        StructureValue::Record(fields) => {
            hash.str("record");
            hash.u32(fields.len() as u32);
            for (name, value) in fields {
                hash.str(name);
                hash_structure(hash, value);
            }
        }
        StructureValue::List(values) => {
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

    fn u64(&mut self, value: u64) {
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
        crate::ir::attach_sources(&mut report, graph);
        return Err(PlanError { report });
    }

    check_remote_edges(graph, &node_of, &mut report);
    check_handlers(graph, &node_of, &mut report);
    if !report.is_ok() {
        crate::ir::attach_sources(&mut report, graph);
        return Err(PlanError { report });
    }

    build(graph, &nodes, &node_of)
}

fn check_action_nodes(
    node_of: &BTreeMap<OperatorId, NodeName>,
    report: &mut ValidationReport,
    event_node: &NodeName,
    handler: &crate::ir::HandlerId,
    action: &crate::ir::HandlerAction,
) {
    let operators: Vec<&OperatorId> = match &action.target {
        crate::ir::HandlerActionTarget::Input { endpoint } => vec![&endpoint.operator],
        crate::ir::HandlerActionTarget::Effect { operator, .. } => vec![operator],
        crate::ir::HandlerActionTarget::Schedule { actions, .. } => {
            for nested in actions {
                check_action_nodes(node_of, report, event_node, handler, nested);
            }
            Vec::new()
        }
        crate::ir::HandlerActionTarget::CancelScope { .. } => Vec::new(),
        crate::ir::HandlerActionTarget::State { .. } => Vec::new(),
    };
    for operator in operators {
        let Some(target_node) = node_of.get(operator) else {
            continue;
        };
        if event_node != target_node {
            report.push(
                Diagnostic::error(
                    "E_HANDLER_CROSS_NODE",
                    format!(
                        "handler `{handler}` event is on `{event_node}` but action target `{}` is on \
                         `{target_node}`; cross-node handlers are not implemented",
                        action.target
                    ),
                )
                .at_handler(handler),
            );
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
    handler: &crate::ir::HandlerId,
    steps: &[crate::ir::HandlerStep],
) {
    for step in steps {
        match step {
            crate::ir::HandlerStep::Action(action) => {
                check_action_nodes(node_of, report, event_node, handler, action)
            }
            crate::ir::HandlerStep::If {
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

/// Build the skeleton of one node's local graph.
///
/// The destination graph keeps every graph-wide fact that the local executor
/// needs: validation-relevant headers, shared declarations (clocks, structures,
/// states, checked pure functions) and the native-module/pure-function
/// contracts checked by `Executor::new`. Operators, edges, handlers, inputs and
/// exports are partitioned by node afterwards.
///
/// Both the pattern and the literal are exhaustive with no `..`, so adding a
/// field to [`Graph`] fails compilation here until its split treatment is
/// decided.
fn node_graph(graph: &Graph, node: &NodeName) -> Graph {
    let Graph {
        schema_version,
        name,
        modules,
        nodes: _declared_nodes,
        clocks,
        operators: _operators,
        edges: _edges,
        handlers: _handlers,
        inputs: _inputs,
        exports: _exports,
        structures,
        pure_functions,
        states,
        native_requirements,
        native_modules,
        sources,
    } = graph;

    Graph {
        schema_version: *schema_version,
        name: name.clone(),
        modules: modules.clone(),
        nodes: vec![node.clone()],
        clocks: clocks.clone(),
        operators: Vec::new(),
        edges: Vec::new(),
        handlers: Vec::new(),
        inputs: Vec::new(),
        exports: Vec::new(),
        structures: structures.clone(),
        pure_functions: pure_functions.clone(),
        states: states.clone(),
        native_requirements: native_requirements.clone(),
        native_modules: native_modules.clone(),
        sources: sources.clone(),
    }
}

fn build(
    graph: &Graph,
    nodes: &[NodeName],
    node_of: &BTreeMap<OperatorId, NodeName>,
) -> Result<DeploymentPlan, PlanError> {
    let mut node_plans: Vec<NodePlan> = nodes
        .iter()
        .map(|node| NodePlan {
            node: node.clone(),
            graph: node_graph(graph, node),
            incoming: Vec::new(),
            outgoing: Vec::new(),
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
