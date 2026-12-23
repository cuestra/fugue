//! Local reactive executor (DESIGN.md §7, LANGUAGE_SPEC.md §5).
//!
//! The executor is deliberately the boring part of the system: one thread, one
//! dependency order, an explicit dirty set per tag, staged writes that become
//! visible to observers only when the tag commits. Everything interesting
//! (transport, clocks, media) is meant to sit *around* this, not inside it.
//!
//! Per tag the executor does exactly five things:
//!
//! 1. applies the cause for this microstep (initial commit, a host input
//!    write, or a clock tick) and computes the dirty set;
//! 2. evaluates dirty operators in dependency order, writer-to-staged;
//! 3. commits: staged writes become the committed values;
//! 4. publishes committed changes to observers, and only now enqueues the
//!    effects operators asked for;
//! 5. rolls this tag's change set into the previous-change set that delayed
//!    edges read, and clears the per-tag state.
//!
//! Steps 3 and 4 are the ones §5 and DESIGN.md §7 are strict about: an
//! observer never sees a partially updated graph, and an effect is never
//! performed before the state that justifies it is committed.
//!
//! ## Slice-1 shape
//!
//! * Storage is a flat vector of scalar [`Value`] slots, one per indicator
//!   (output) port. Operator *inputs* read a per-tag snapshot copied from the
//!   slots, so input reads and output writes can never alias.
//! * Intensity: values are cloned into the snapshot. That is a deliberate
//!   correctness-first choice; see docs/SEMANTICS.md.
//! * Dirty propagation is conservative: a dirty operator's consumers are
//!   marked dirty even if it ends up writing nothing. Pruning on explicit
//!   no-change markers is a later optimisation, and the markers are already
//!   in place for it.
//!
//! ## Resumable tags
//!
//! The five steps above are also exposed as [`Executor::begin`],
//! [`Executor::apply_remote`], [`Executor::is_ready`] and
//! [`Executor::commit`] (or [`Executor::abort`]). A node marks its incoming
//! consistent edges with [`Executor::mark_remote_input`]; operators downstream
//! of an unresolved edge are blocked, including transitively, so a later
//! remote value cannot invalidate an output or effect that was already staged.
//! The local `emit` and `advance_by` paths use the same begin/commit machinery
//! and never leave a tag pending.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{
    Consistency, Duration, Endpoint, Epoch, ExecutionClass, Graph, HandlerAction,
    HandlerActionTarget, HandlerActionValue, HandlerId, OperatorId, ParamValue, Severity, Tag,
    TypeSchema, Value, element_schema, validate,
};
use crate::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputIndex, InputPortRef, InputSnapshot,
    OutputBatch, OutputIndex, OutputPortRef, PendingEffect, Registry,
};

use crate::pure::{EvalLimits, FunctionEnv, PureError, PureValue};

use crate::runtime::core_ops;
use crate::runtime::error::{ExecError, RuntimeDiagnostic};
use crate::runtime::trace::{Trace, TraceCause, TraceEvent};

/// Bounds the executor enforces so a bad graph cannot hang a show
/// (DESIGN.md §7: "guard against unbounded microsteps and excessive operator
/// execution time").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutorLimits {
    /// Independent causes that may land on one logical instant. Each gets its
    /// own microstep, so this bounds microsteps per instant.
    pub max_microsteps_per_instant: u32,
    /// Operator evaluations permitted inside one tag.
    pub max_operator_evaluations_per_tag: u32,
    /// Actions a single handler invocation may select.
    pub max_handler_actions: u32,
}

impl Default for ExecutorLimits {
    fn default() -> Self {
        Self {
            max_microsteps_per_instant: 32,
            max_operator_evaluations_per_tag: 10_000,
            max_handler_actions: 256,
        }
    }
}

/// A committed value change, as an observer sees it: after the tag, never
/// during it.
#[derive(Clone, Debug, PartialEq)]
pub struct CommitRecord {
    pub tag: Tag,
    pub endpoint: Endpoint,
    pub value: Value,
}

/// An effect an operator asked for, stamped with the tag whose commit made it
/// legitimate.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectRecord {
    pub tag: Tag,
    pub operator: OperatorId,
    pub label: String,
    pub payload: Vec<(String, Value)>,
    pub severity: Severity,
}

/// What one remote edge delivers for a tag, and what [`Executor::staged`]
/// reports for an outgoing edge before commit.
///
/// `Absent` is not `NoChange`: the producer has never held a value, so the
/// consumer reads absence rather than keeping a previous one (SEMANTICS §4).
#[derive(Clone, Debug, PartialEq)]
pub enum RemoteUpdate {
    Absent,
    NoChange,
    Value(Value),
}

fn same_remote_update(left: &RemoteUpdate, right: &RemoteUpdate) -> bool {
    match (left, right) {
        (RemoteUpdate::Absent, RemoteUpdate::Absent) => true,
        (RemoteUpdate::NoChange, RemoteUpdate::NoChange) => true,
        (RemoteUpdate::Value(left), RemoteUpdate::Value(right)) => left.equals(right),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingTag {
    tag: Tag,
    /// Operator evaluations charged to this tag, across every `run_ready`
    /// call, so a resumable tag cannot evade the per-tag budget.
    evaluations: u32,
}

#[derive(Clone, Debug)]
struct Cause {
    /// Higher runs first when causes share an instant (LANGUAGE_SPEC §5:
    /// simultaneous events are ordered by declared priority first, and a bigger
    /// number means more urgent).
    priority: i32,
    /// Stable origin, the second tie-break.
    origin: crate::ir::OriginId,
    /// Monotonic sequence within an origin, the third tie-break.
    sequence: u64,
    kind: CauseKind,
}

#[derive(Clone, Debug)]
enum CauseKind {
    /// A value written by the host into a declared input.
    External { slot: usize, value: Value },
    /// A tick of a periodic control clock.
    Tick { clock: crate::ir::ClockId },
    /// Actions of an `on` handler whose event committed.
    Handler {
        handler: usize,
        payload: Option<Value>,
    },
    /// A finite action batch scheduled by a handler or sequence.
    ScheduledAction {
        scope: Option<String>,
        actions: Vec<HandlerAction>,
    },
    /// A logical-time deadline declared by a stateful operator.
    Wakeup { operator: usize },
}

impl Cause {
    fn external(slot: usize, value: Value, sequence: u64, priority: i32) -> Self {
        Self {
            priority,
            origin: crate::ir::OriginId::new("host"),
            sequence,
            kind: CauseKind::External { slot, value },
        }
    }

    fn tick(clock: crate::ir::ClockId, priority: i32) -> Self {
        Self {
            priority,
            origin: crate::ir::OriginId::new(format!("clock:{clock}")),
            sequence: 0,
            kind: CauseKind::Tick { clock },
        }
    }

    fn handler(handler: usize, sequence: u64, priority: i32, payload: Option<Value>) -> Self {
        Self {
            priority,
            origin: crate::ir::OriginId::new("handler"),
            sequence,
            kind: CauseKind::Handler { handler, payload },
        }
    }

    fn scheduled_action(
        sequence: u64,
        scope: Option<String>,
        actions: Vec<HandlerAction>,
        priority: i32,
    ) -> Self {
        Self {
            priority,
            origin: crate::ir::OriginId::new("schedule"),
            sequence,
            kind: CauseKind::ScheduledAction { scope, actions },
        }
    }

    fn wakeup(operator: usize, sequence: u64, priority: i32) -> Self {
        Self {
            priority,
            origin: crate::ir::OriginId::new("wakeup"),
            sequence,
            kind: CauseKind::Wakeup { operator },
        }
    }
}

/// One operator instance, its ports, and where its slots live.
struct OpSlot {
    id: OperatorId,
    kind: String,
    version: String,
    /// Position in `Graph::operators`, for looking the instance back up.
    instance_position: usize,
    externally_driven: bool,
    pure_lift: Option<String>,
    /// Set for clock-triggered stateful operators.
    clock: Option<crate::ir::ClockId>,
    /// `None` for host-driven inputs: there is no operator to evaluate.
    operator: Option<Box<dyn ControlOperator>>,
    inputs: InputIndex,
    /// Producer slot per input port, in the same order as `inputs`. `None`
    /// means the input has no producer and reads as absent.
    input_slots: Vec<Option<usize>>,
    outputs: OutputIndex,
    /// First of this operator's contiguous slot range.
    output_base: usize,
}

/// A handler lowered onto slots.
struct HandlerSlot {
    id: HandlerId,
    event_slot: usize,
    payload_name: Option<String>,
    state_vars: Vec<(String, String)>,
    bindings: Vec<crate::ir::HandlerBinding>,
    actions: Vec<HandlerAction>,
    steps: Vec<crate::ir::HandlerStep>,
}

#[derive(Clone, Debug)]
struct Slots {
    /// Last committed value per port.
    committed: Vec<Option<Value>>,
    /// This tag's staged write per port. Only meaningful where `staged_dirty`
    /// is set.
    staged: Vec<Option<Value>>,
    /// Did this tag write the port?
    staged_dirty: Vec<bool>,
    /// Did this tag's commit change the port?
    changed: Vec<bool>,
    /// Did the previous tag's commit change the port? This is what a delayed
    /// edge reads.
    prev_changed: Vec<bool>,
}

impl Slots {
    fn new(count: usize) -> Self {
        Self {
            committed: vec![None; count],
            staged: vec![None; count],
            staged_dirty: vec![false; count],
            changed: vec![false; count],
            prev_changed: vec![false; count],
        }
    }

    fn len(&self) -> usize {
        self.committed.len()
    }
}

pub type PendingAction = (i64, u64, Option<String>, Vec<HandlerAction>, i32);

pub struct Executor {
    graph: Graph,
    ops: Vec<OpSlot>,
    /// Operator indices in dependency order over instantaneous edges.
    eval_order: Vec<usize>,
    slots: Slots,
    /// Slot index of every output port.
    slot_of_endpoint: BTreeMap<Endpoint, usize>,
    /// Slot index -> the endpoint it belongs to (every slot is an output).
    endpoint_of_slot: Vec<Endpoint>,
    /// Slot index -> the operator that produces it.
    producer_op_of_slot: Vec<Option<usize>>,
    /// Slots fed by remote consistent edges, configured by
    /// [`Executor::mark_remote_input`].
    remote_slots: BTreeSet<usize>,
    /// Remote slots that have delivered their marker for the pending tag.
    remote_resolved: BTreeSet<usize>,
    /// The marker delivered per remote slot, for duplicate detection.
    remote_updates: BTreeMap<usize, RemoteUpdate>,
    /// Operators downstream of an unresolved remote slot. They must not run
    /// yet even if they are not dirty: a later remote value would change their
    /// inputs after they had already published a provisional value.
    remote_blocks: Vec<bool>,
    /// The tag currently being assembled, if the resumable API is in use.
    pending: Option<PendingTag>,
    /// Declared element schema per slot, for injection checks.
    schema_of_slot: Vec<TypeSchema>,
    /// Priority a host write into each slot takes, from the owning instance.
    priority_of_slot: Vec<i32>,
    /// Non-delayed consumers of a slot, by operator index.
    consumer_ops_of_slot: BTreeMap<usize, Vec<usize>>,
    /// Non-delayed consumers of an operator, by operator index.
    consumer_ops_of_op: BTreeMap<usize, Vec<usize>>,
    handlers: Vec<HandlerSlot>,
    handler_sequence: u64,
    pure_env: FunctionEnv,
    handler_limits: EvalLimits,
    state_values: BTreeMap<String, crate::pure::PureValue>,
    state_staged: BTreeMap<String, crate::pure::PureValue>,
    state_slots: BTreeMap<String, Option<usize>>,
    state_types: BTreeMap<String, crate::pure::PureType>,
    dirty: Vec<bool>,
    observed: BTreeSet<usize>,
    // per-tag scratch, reused so steady-state execution allocates nothing
    input_values: Vec<Option<Value>>,
    input_changed: Vec<bool>,
    pending_effects: Vec<(usize, PendingEffect)>,
    /// Timestamped host writes waiting for their instant:
    /// (instant, sequence, slot, value, priority).
    pending_inputs: Vec<(i64, u64, usize, Value, i32)>,
    /// Timestamped action batches waiting for their instant:
    /// (instant, sequence, scope, actions).
    pending_actions: Vec<PendingAction>,
    dirty_queue: Vec<usize>,
    // observable state
    epoch: Epoch,
    tag: Tag,
    last_instant: Option<i64>,
    microsteps_used: u32,
    host_sequence: u64,
    started: bool,
    /// A trace of the causes this executor has applied, when recording.
    /// `Some` after [`Executor::start_recording`], even once recording stopped,
    /// so the captured trace remains available.
    recorded: Option<Vec<TraceEvent>>,
    recording: bool,
    /// The instant recording stopped, so a trace taken later still ends where
    /// the recorded run ended rather than where the executor has since moved.
    recorded_until: Option<Duration>,
    limits: ExecutorLimits,
    commits: Vec<Tag>,
    history: Vec<CommitRecord>,
    effects: Vec<EffectRecord>,
    diagnostics: Vec<RuntimeDiagnostic>,
}

impl Executor {
    /// Prepare a graph for local execution.
    ///
    /// Preparation is side-effect limited (LANGUAGE_SPEC.md §11): validation,
    /// operator instantiation and slot layout. Nothing is evaluated and no
    /// effect is performed until [`Executor::start`].
    pub fn new(graph: Graph, registry: &Registry) -> Result<Self, ExecError> {
        let report = validate(&graph);
        if !report.is_ok() {
            return Err(ExecError::Invalid(report));
        }

        let order = graph.instantaneous_order().map_err(|cycle| {
            // Validation already rejected cycles; reaching here means the two
            // disagree, which is a bug worth surfacing loudly.
            ExecError::Invalid({
                let mut report = crate::ir::ValidationReport::default();
                report.push(crate::ir::Diagnostic {
                    severity: Severity::Error,
                    code: "E_INSTANTANEOUS_CYCLE",
                    message: cycle.to_string(),
                    operator: None,
                    edge: None,
                    handler: None,
                    source: None,
                });
                report
            })
        })?;

        let mut ops = Vec::with_capacity(graph.operators.len());
        let mut endpoint_of_slot = Vec::new();
        let mut schema_of_slot = Vec::new();
        let mut priority_of_slot = Vec::new();

        for (instance_index, instance) in graph.operators.iter().enumerate() {
            let output_base = endpoint_of_slot.len();
            // A host write into this instance's port carries the priority the
            // source declared (LANGUAGE_SPEC §5: a named argument on the source).
            let host_priority = instance
                .params
                .i64("priority")
                .unwrap_or(0)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                as i32;

            let mut outputs = Vec::new();
            for port in instance.outputs() {
                let element = element_schema(&port.schema);
                if !element.is_scalar() {
                    return Err(ExecError::UnsupportedPort {
                        operator: instance.id.clone(),
                        port: port.name.clone(),
                        schema: Box::new(port.schema.clone()),
                    });
                }
                outputs.push(OutputPortRef {
                    name: port.name.clone(),
                    schema: element.clone(),
                });
                endpoint_of_slot.push(Endpoint::new(instance.id.clone(), port.name.clone()));
                schema_of_slot.push(element.clone());
                priority_of_slot.push(host_priority);
            }

            let mut inputs = Vec::new();
            for port in instance.inputs() {
                inputs.push(InputPortRef {
                    name: port.name.clone(),
                    delayed: false,
                });
            }
            let input_count = inputs.len();

            let clock = match &instance.execution {
                ExecutionClass::Stateful {
                    trigger: crate::ir::Trigger::OnClock(clock),
                } => Some(clock.clone()),
                _ => None,
            };

            let pure_lift =
                if !instance.externally_driven && instance.kind == crate::sdk::builder::PURE_KIND {
                    match instance.params.string("function") {
                        Some(key) => Some(key.to_owned()),
                        None => {
                            return Err(ExecError::ContractMismatch {
                                operator: instance.id.clone(),
                                detail: "pure lift has no function key".to_owned(),
                            });
                        }
                    }
                } else {
                    None
                };
            let operator = if instance.externally_driven || pure_lift.is_some() {
                None
            } else {
                let factory = match core_ops::builtin(&instance.kind) {
                    Some(factory) => factory,
                    None => {
                        let descriptor = registry
                            .resolve(&instance.kind, Some(&instance.version))
                            .map_err(|_| ExecError::UnknownOperator {
                                operator: instance.id.clone(),
                                kind: instance.kind.clone(),
                                version: instance.version.clone(),
                            })?;
                        // The artifact and the code must agree. A mismatch
                        // would otherwise show up as a wrong-typed write
                        // somewhere else entirely.
                        if descriptor.ports != instance.ports {
                            return Err(ExecError::ContractMismatch {
                                operator: instance.id.clone(),
                                detail: format!(
                                    "graph records {:?} but `{}` version `{}` declares {:?}",
                                    instance.ports,
                                    instance.kind,
                                    instance.version,
                                    descriptor.ports
                                ),
                            });
                        }
                        if descriptor.execution != instance.execution {
                            return Err(ExecError::ContractMismatch {
                                operator: instance.id.clone(),
                                detail: format!(
                                    "graph records execution class {:?} but `{}` version `{}` declares {:?}",
                                    instance.execution,
                                    instance.kind,
                                    instance.version,
                                    descriptor.execution
                                ),
                            });
                        }
                        descriptor.factory.clone()
                    }
                };
                let operator =
                    factory(&instance.params).map_err(|source| ExecError::FactoryFailed {
                        operator: instance.id.clone(),
                        source,
                    })?;
                Some(operator)
            };

            ops.push(OpSlot {
                id: instance.id.clone(),
                kind: instance.kind.clone(),
                version: instance.version.clone(),
                instance_position: instance_index,
                externally_driven: instance.externally_driven,
                pure_lift,
                clock,
                operator,
                inputs: InputIndex::new(inputs),
                input_slots: vec![None; input_count],
                outputs: OutputIndex::new(outputs),
                output_base,
            });
        }

        let slot_count = endpoint_of_slot.len();

        let mut producer_op_of_slot = vec![None; slot_count];
        for (index, op) in ops.iter().enumerate() {
            for position in 0..op.outputs.len() {
                producer_op_of_slot[op.output_base + position] = Some(index);
            }
        }

        let mut slot_of_endpoint: BTreeMap<Endpoint, usize> = BTreeMap::new();
        for op in &ops {
            for (position, port) in op.outputs.iter().enumerate() {
                slot_of_endpoint.insert(
                    Endpoint::new(op.id.clone(), port.name.clone()),
                    op.output_base + position,
                );
            }
        }

        let mut consumer_ops_of_slot: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut consumer_ops_of_op: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for edge in &graph.edges {
            let Some(&from_slot) = slot_of_endpoint.get(&edge.from) else {
                return Err(ExecError::UnknownEndpoint {
                    endpoint: edge.from.clone(),
                });
            };
            let Some(consumer_index) = graph.operator_index(&edge.to.operator) else {
                return Err(ExecError::UnknownEndpoint {
                    endpoint: edge.to.clone(),
                });
            };
            let Some(position) = ops[consumer_index].inputs.position(&edge.to.port) else {
                return Err(ExecError::UnknownEndpoint {
                    endpoint: edge.to.clone(),
                });
            };
            if edge.is_delayed() {
                // The producer slot is still the input's source of values; it
                // is only the *triggering* that differs. Leaving the slot
                // unset here would make a delayed input look like an absent
                // one, which is exactly the confusion §5 forbids.
                ops[consumer_index].inputs.mark_delayed(position);
                ops[consumer_index].input_slots[position] = Some(from_slot);
                // A delayed edge is not a same-tag trigger: the consumer sees
                // this value only after the next commit, so it must be driven
                // by something else (a clock trigger, in practice).
                continue;
            }
            ops[consumer_index].input_slots[position] = Some(from_slot);
            if edge.consistency == Consistency::Latest {
                // Local execution of a latest edge behaves like a consistent
                // one until transport exists; the difference is in what a
                // remote admission may coalesce. Recorded, not yet enforced.
            }
            consumer_ops_of_slot
                .entry(from_slot)
                .or_default()
                .push(consumer_index);
            consumer_ops_of_op
                .entry(
                    graph
                        .operator_index(&edge.from.operator)
                        .expect("producer exists"),
                )
                .or_default()
                .push(consumer_index);
        }
        for consumers in consumer_ops_of_slot.values_mut() {
            consumers.sort_unstable();
            consumers.dedup();
        }
        for consumers in consumer_ops_of_op.values_mut() {
            consumers.sort_unstable();
            consumers.dedup();
        }

        for input in &graph.inputs {
            let Some(op) = graph.operator(&input.operator) else {
                return Err(ExecError::UnknownEndpoint {
                    endpoint: input.clone(),
                });
            };
            if !op.externally_driven {
                return Err(ExecError::InputNotDriven {
                    endpoint: input.clone(),
                });
            }
        }

        let mut handlers = Vec::with_capacity(graph.handlers.len());
        for handler in &graph.handlers {
            let Some(&event_slot) = slot_of_endpoint.get(&handler.event) else {
                return Err(ExecError::HandlerEvent {
                    handler: handler.id.clone(),
                    endpoint: handler.event.clone(),
                });
            };
            let Some(TypeSchema::Event(event_payload)) =
                graph.port(&handler.event).map(|port| &port.schema)
            else {
                return Err(ExecError::HandlerEvent {
                    handler: handler.id.clone(),
                    endpoint: handler.event.clone(),
                });
            };
            let event_payload = (**event_payload).clone();
            let mut actions = Vec::with_capacity(handler.actions.len());
            for action in &handler.actions {
                match &action.target {
                    HandlerActionTarget::Input { endpoint } => {
                        if !graph.is_input(endpoint) {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: endpoint.clone(),
                                detail: "an input action may only write a host input".to_owned(),
                            });
                        }
                        let Some(&target_slot) = slot_of_endpoint.get(endpoint) else {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: endpoint.clone(),
                                detail: "the target is not a declared port".to_owned(),
                            });
                        };
                        let Some(target_schema) = graph.port(endpoint) else {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: endpoint.clone(),
                                detail: "the target has no schema".to_owned(),
                            });
                        };
                        let Some((_, value)) =
                            action.arguments.iter().find(|(name, _)| name == "value")
                        else {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: endpoint.clone(),
                                detail: "the input action has no `value` argument".to_owned(),
                            });
                        };
                        let expected = element_schema(&target_schema.schema);
                        let offered = match value {
                            HandlerActionValue::Constant(value) => value.schema(),
                            HandlerActionValue::EventPayload => event_payload.clone(),
                            HandlerActionValue::Expression(expr) => expr.ty.to_schema(),
                        };
                        if !expected.is_compatible_with(&offered) {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: endpoint.clone(),
                                detail: format!("expected {expected}, found {offered}"),
                            });
                        }
                        let _ = target_slot;
                        actions.push(action.clone());
                    }
                    HandlerActionTarget::Effect {
                        operator,
                        label,
                        fixed,
                        ..
                    } => {
                        let Some(operator_index) = graph.operator_index(operator) else {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: Endpoint::new(operator.clone(), label.clone()),
                                detail: "the action operator is not in the graph".to_owned(),
                            });
                        };
                        let _ = (operator_index, label, fixed);
                        actions.push(action.clone());
                    }
                    HandlerActionTarget::State { state } => {
                        if !graph.states.iter().any(|decl| &decl.id == state) {
                            return Err(ExecError::HandlerTarget {
                                handler: handler.id.clone(),
                                endpoint: Endpoint::new(OperatorId::new(state.clone()), "state"),
                                detail: "the state cell is not declared".to_owned(),
                            });
                        }
                        actions.push(action.clone());
                    }
                    HandlerActionTarget::Schedule { .. }
                    | HandlerActionTarget::CancelScope { .. } => {
                        actions.push(action.clone());
                    }
                }
            }
            handlers.push(HandlerSlot {
                id: handler.id.clone(),
                event_slot,
                payload_name: handler.payload_name.clone(),
                state_vars: handler
                    .state_vars
                    .iter()
                    .map(|var| (var.name.clone(), var.state.clone()))
                    .collect(),
                bindings: handler.bindings.clone(),
                actions,
                steps: handler.steps.clone(),
            });
        }

        let mut eval_order = Vec::with_capacity(order.len());
        for id in &order {
            let Some(index) = graph.operator_index(id) else {
                return Err(ExecError::UnknownEndpoint {
                    endpoint: Endpoint::new(id.clone(), ""),
                });
            };
            eval_order.push(index);
        }

        let mut observed = BTreeSet::new();
        for export in &graph.exports {
            if let Some(&slot) = slot_of_endpoint.get(export) {
                observed.insert(slot);
            }
        }

        let op_count = ops.len();
        let mut pure_env = FunctionEnv::from_checked(graph.pure_functions.clone());
        let registry_modules: Vec<crate::ir::NativeModuleRequirement> = registry
            .modules()
            .map(|module| crate::ir::NativeModuleRequirement {
                name: module.name.clone(),
                version: module.version.clone(),
                interface_digest: module.interface_digest,
            })
            .collect();
        if graph.native_modules != registry_modules {
            return Err(ExecError::ContractMismatch {
                operator: OperatorId::new("native-modules"),
                detail: "linked native modules do not match the graph's module requirements"
                    .to_owned(),
            });
        }
        for requirement in &graph.native_requirements {
            let Some(function) = registry.pure_function(&requirement.name) else {
                return Err(ExecError::ContractMismatch {
                    operator: OperatorId::new(requirement.name.clone()),
                    detail: format!(
                        "native pure function `{}` version `{}` is not registered",
                        requirement.name, requirement.version
                    ),
                });
            };
            if function.requirement() != *requirement {
                return Err(ExecError::ContractMismatch {
                    operator: OperatorId::new(requirement.name.clone()),
                    detail: format!(
                        "native pure function `{}` version `{}` has an incompatible interface",
                        requirement.name, requirement.version
                    ),
                });
            }
            pure_env.add_native(function.clone());
        }
        for op in &ops {
            if let Some(key) = &op.pure_lift {
                match pure_env.checked_function(key) {
                    Ok(checked) => {
                        if checked.params.len() != op.inputs.len() || op.outputs.len() != 1 {
                            return Err(ExecError::ContractMismatch {
                                operator: op.id.clone(),
                                detail: format!(
                                    "pure function `{key}` signature does not match lifted ports"
                                ),
                            });
                        }
                    }
                    Err(error) => {
                        return Err(ExecError::ContractMismatch {
                            operator: op.id.clone(),
                            detail: format!(
                                "pure function `{key}` is missing or unreadable: {error}"
                            ),
                        });
                    }
                }
            }
        }
        let state_values = graph
            .states
            .iter()
            .map(|decl| (decl.id.clone(), decl.initial.clone()))
            .collect();
        let state_types = graph
            .states
            .iter()
            .map(|decl| (decl.id.clone(), decl.ty.clone()))
            .collect();
        let state_slots = graph
            .states
            .iter()
            .map(|decl| {
                (
                    decl.id.clone(),
                    decl.endpoint
                        .as_ref()
                        .and_then(|endpoint| slot_of_endpoint.get(endpoint).copied()),
                )
            })
            .collect();
        Ok(Self {
            graph,
            ops,
            eval_order,
            slots: Slots::new(slot_count),
            slot_of_endpoint,
            endpoint_of_slot,
            producer_op_of_slot,
            remote_slots: BTreeSet::new(),
            remote_resolved: BTreeSet::new(),
            remote_updates: BTreeMap::new(),
            remote_blocks: vec![false; op_count],
            pending: None,
            schema_of_slot,
            priority_of_slot,
            consumer_ops_of_slot,
            consumer_ops_of_op,
            handlers,
            handler_sequence: 0,
            pure_env,
            handler_limits: EvalLimits {
                max_steps: 10_000,
                max_depth: 16,
                max_collection: 1_000,
                max_bytes: 65_536,
            },
            state_values,
            state_staged: BTreeMap::new(),
            state_slots,
            state_types,
            dirty: vec![false; op_count],
            observed,
            input_values: Vec::new(),
            input_changed: Vec::new(),
            pending_effects: Vec::new(),
            pending_inputs: Vec::new(),
            pending_actions: Vec::new(),
            dirty_queue: Vec::new(),
            epoch: Epoch(0),
            tag: Tag::start(Epoch(0)),
            last_instant: None,
            microsteps_used: 0,
            host_sequence: 0,
            started: false,
            recorded: None,
            recording: false,
            recorded_until: None,
            limits: ExecutorLimits::default(),
            commits: Vec::new(),
            history: Vec::new(),
            effects: Vec::new(),
            diagnostics: Vec::new(),
        })
    }

    pub fn limits_mut(&mut self) -> &mut ExecutorLimits {
        &mut self.limits
    }

    /// Mutable reactive handler evaluation limits. Tests lower these to check
    /// exact boundaries; hosts normally use the documented defaults.
    pub fn handler_limits_mut(&mut self) -> &mut EvalLimits {
        &mut self.handler_limits
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Start the epoch: seed declared initial state and commit the graph once
    /// at logical zero, first microstep. This is the "the graph has a value"
    /// half of §5 — a signal with no initial value stays absent.
    ///
    /// This is [`Executor::begin_initial`] followed by [`Executor::commit`].
    /// A distributed node with remote inputs calls those two separately and
    /// resolves the remote markers in between.
    pub fn start(&mut self) -> Result<(), ExecError> {
        self.begin_initial()?;
        self.commit()
    }

    /// Begin the initial tag without committing it. Seeds declared initial
    /// outputs, marks every non-clock operator dirty and evaluates whatever is
    /// already runnable. Clock-triggered operators wait for a tick, so logical
    /// zero is not a phantom tick.
    pub fn begin_initial(&mut self) -> Result<(), ExecError> {
        self.state_values = self
            .graph
            .states
            .iter()
            .map(|decl| (decl.id.clone(), decl.initial.clone()))
            .collect();
        self.state_staged.clear();
        if self.started {
            return Err(ExecError::AlreadyStarted);
        }
        self.started = true;
        self.epoch = Epoch(0);
        self.last_instant = None;
        self.microsteps_used = 0;
        self.start_pending(Tag::start(self.epoch))?;

        // Seeding is not a separate step: the declared initial values are this
        // tag's staged writes, so the first commit publishes them exactly like
        // any other tag's writes.
        if let Err(error) = self.seed_initial_outputs() {
            self.discard_pending();
            return Err(error);
        }
        self.mark_initial_dirty();
        self.run_runnable()
    }

    fn mark_initial_dirty(&mut self) {
        for (index, op) in self.ops.iter().enumerate() {
            self.dirty[index] = op.clock.is_none();
        }
    }

    /// Declare an externally driven source as fed by a remote consistent edge.
    ///
    /// A marked source is never written by a host transaction; it is resolved
    /// by [`Executor::apply_remote`]. The node runtime marks every incoming
    /// consistent edge before the epoch starts. Latest edges are not marked:
    /// they are sampled into an ordinary local write at the start of a tag.
    pub fn mark_remote_input(&mut self, endpoint: &Endpoint) -> Result<(), ExecError> {
        if let Some(pending) = self.pending {
            return Err(ExecError::PendingTag { tag: pending.tag });
        }
        let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
            return Err(ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            });
        };
        let Some(producer) = self.producer_op_of_slot[slot] else {
            return Err(ExecError::NotRemoteInput {
                endpoint: endpoint.clone(),
            });
        };
        if !self.ops[producer].externally_driven {
            return Err(ExecError::NotRemoteInput {
                endpoint: endpoint.clone(),
            });
        }
        self.remote_slots.insert(slot);
        Ok(())
    }

    /// Begin a non-initial tag with a batch of local writes. Host inputs and
    /// synthetic resampling sources are both allowed; a remote consistent
    /// source is not. Nothing is applied until the whole batch validates; then
    /// the writes are staged together, dependants are marked dirty, and every
    /// runnable operator is evaluated.
    ///
    /// The tag is not committed. Call [`Executor::apply_remote`] for missing
    /// incoming edges, then [`Executor::commit`] once [`Executor::is_ready`].
    pub fn begin(&mut self, tag: Tag, writes: Vec<(Endpoint, Value)>) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        if let Some(pending) = self.pending {
            return Err(ExecError::PendingTag { tag: pending.tag });
        }

        let mut prepared = Vec::with_capacity(writes.len());
        let mut seen = BTreeSet::new();
        for (endpoint, value) in writes {
            let (slot, value) = self.prepare_local_source(&endpoint, value)?;
            if self.remote_slots.contains(&slot) {
                return Err(ExecError::CannotWriteRemote { endpoint });
            }
            if !seen.insert(slot) {
                return Err(ExecError::DuplicateWrite { endpoint });
            }
            prepared.push((slot, value));
        }

        self.start_pending(tag)?;
        let slots: Vec<usize> = prepared.iter().map(|(slot, _)| *slot).collect();
        for (slot, value) in prepared {
            self.slots.staged[slot] = Some(value);
            self.slots.staged_dirty[slot] = true;
        }
        self.mark_dirty_from_slots(&slots);
        self.run_runnable()
    }

    /// Deliver one remote consistent-edge marker for the pending tag.
    ///
    /// Duplicate markers are idempotent; a different marker for the same edge
    /// and tag is a protocol fault. A value or no-change/absence marker must
    /// agree with the source's committed history.
    pub fn apply_remote(
        &mut self,
        endpoint: &Endpoint,
        update: RemoteUpdate,
    ) -> Result<(), ExecError> {
        if self.pending.is_none() {
            return Err(ExecError::NotPending);
        }
        let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
            return Err(ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            });
        };
        if !self.remote_slots.contains(&slot) {
            return Err(ExecError::NotRemoteInput {
                endpoint: endpoint.clone(),
            });
        }
        if let Some(previous) = self.remote_updates.get(&slot) {
            return if same_remote_update(previous, &update) {
                Ok(())
            } else {
                Err(ExecError::RemoteConflict {
                    endpoint: endpoint.clone(),
                })
            };
        }

        match &update {
            RemoteUpdate::Value(value) => {
                let declared = &self.schema_of_slot[slot];
                if !declared.is_compatible_with(&value.schema()) {
                    return Err(ExecError::SchemaMismatch {
                        endpoint: endpoint.clone(),
                        expected: Box::new(declared.clone()),
                        found: Box::new(value.schema()),
                    });
                }
                self.slots.staged[slot] = Some(value.clone());
                self.slots.staged_dirty[slot] = true;
            }
            RemoteUpdate::NoChange => {
                if self.slots.committed[slot].is_none() {
                    return Err(ExecError::RemoteNoChangeWithoutValue {
                        endpoint: endpoint.clone(),
                    });
                }
            }
            RemoteUpdate::Absent => {
                if self.slots.committed[slot].is_some() {
                    return Err(ExecError::RemoteAbsentAfterValue {
                        endpoint: endpoint.clone(),
                    });
                }
            }
        }

        let is_value = matches!(update, RemoteUpdate::Value(_));
        self.remote_updates.insert(slot, update);
        self.remote_resolved.insert(slot);
        self.recompute_remote_blocks();
        if is_value {
            self.mark_dirty_from_slots(&[slot]);
        }
        self.run_runnable()
    }

    /// Continue evaluating runnable operators for the pending tag. `begin` and
    /// `apply_remote` already do this; it is public for a caller that wants to
    /// drive the loop explicitly.
    pub fn run_ready(&mut self) -> Result<(), ExecError> {
        if self.pending.is_none() {
            return Err(ExecError::NotPending);
        }
        self.run_runnable()
    }

    /// Every dirty operator has run and every marked remote edge has delivered
    /// its marker for the pending tag.
    pub fn is_ready(&self) -> bool {
        self.pending.is_some()
            && self.remote_resolved.len() == self.remote_slots.len()
            && !self.remote_blocks.iter().any(|blocked| *blocked)
            && !self.dirty.iter().any(|dirty| *dirty)
    }

    /// Incoming remote endpoints still missing a marker for the pending tag.
    pub fn awaiting(&self) -> Vec<Endpoint> {
        if self.pending.is_none() {
            return Vec::new();
        }
        self.remote_slots
            .iter()
            .filter(|slot| !self.remote_resolved.contains(slot))
            .map(|slot| self.endpoint_of_slot[*slot].clone())
            .collect()
    }

    pub fn pending_tag(&self) -> Option<Tag> {
        self.pending.map(|pending| pending.tag)
    }

    /// Whether the producer of `endpoint` has finished for the pending tag.
    /// An outgoing edge may only be read once this is true; a blocked producer
    /// has no marker yet, and reporting `NoChange` would be a lie.
    pub fn is_settled(&self, endpoint: &Endpoint) -> Result<bool, ExecError> {
        let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
            return Err(ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            });
        };
        let Some(producer) = self.producer_op_of_slot[slot] else {
            return Ok(false);
        };
        Ok(!self.dirty[producer] && !self.remote_blocks[producer])
    }

    /// What an outgoing edge would send for the pending tag: a committed value
    /// is `NoChange` until this tag stages a replacement, and a source that
    /// has never held a value is `Absent`.
    ///
    /// Errors with [`ExecError::NotSettled`] if the producer has not run yet.
    /// Read this before [`Executor::commit`]: commit clears the staged markers,
    /// so a latest edge that sends after commit should capture the marker
    /// first.
    pub fn staged(&self, endpoint: &Endpoint) -> Result<RemoteUpdate, ExecError> {
        let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
            return Err(ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            });
        };
        if let Some(producer) = self.producer_op_of_slot[slot]
            && (self.dirty[producer] || self.remote_blocks[producer])
        {
            return Err(ExecError::NotSettled {
                endpoint: endpoint.clone(),
            });
        }
        Ok(if self.slots.staged_dirty[slot] {
            self.slots.staged[slot]
                .clone()
                .map(RemoteUpdate::Value)
                .unwrap_or(RemoteUpdate::Absent)
        } else if self.slots.committed[slot].is_some() {
            RemoteUpdate::NoChange
        } else {
            RemoteUpdate::Absent
        })
    }

    /// Commit the pending tag. Refuses to commit until every marked remote
    /// edge is resolved and every dirty operator has run.
    pub fn commit(&mut self) -> Result<(), ExecError> {
        let Some(pending) = self.pending else {
            return Err(ExecError::NotPending);
        };
        if !self.is_ready() {
            return Err(ExecError::NotReady {
                awaiting: self.awaiting(),
            });
        }
        let handler_causes = self.commit_tag(pending.tag);
        self.pending = None;
        self.remote_resolved.clear();
        self.remote_updates.clear();
        self.remote_blocks.fill(false);
        if !handler_causes.is_empty() {
            self.run_causes(self.current_instant(), handler_causes)?;
        }
        Ok(())
    }

    /// Discard the pending tag. Staged writes, queued effects and dirty marks
    /// are dropped; committed state is untouched.
    pub fn abort(&mut self) -> Result<(), ExecError> {
        if self.pending.is_none() {
            return Err(ExecError::NotPending);
        }
        self.discard_pending();
        Ok(())
    }

    fn start_pending(&mut self, tag: Tag) -> Result<(), ExecError> {
        if let Some(pending) = self.pending {
            return Err(ExecError::PendingTag { tag: pending.tag });
        }
        if tag.epoch != self.epoch {
            return Err(ExecError::WrongEpoch {
                expected: self.epoch,
                found: tag.epoch,
            });
        }
        if let Some(last) = self.last_instant {
            if tag.logical_ns < last {
                return Err(ExecError::ClockRegression {
                    from: last,
                    to: tag.logical_ns,
                });
            }
            if tag.logical_ns == last && tag.microstep < self.microsteps_used {
                return Err(ExecError::TagOutOfOrder {
                    tag,
                    after: Tag::new(self.epoch, last, self.microsteps_used.saturating_sub(1)),
                });
            }
            if tag.logical_ns > last {
                self.microsteps_used = 0;
            }
        }

        self.reset_tag_scratch();
        self.last_instant = Some(tag.logical_ns);
        self.microsteps_used = tag.microstep.saturating_add(1);
        self.tag = tag;
        self.pending = Some(PendingTag {
            tag,
            evaluations: 0,
        });
        self.remote_resolved.clear();
        self.remote_updates.clear();
        self.recompute_remote_blocks();
        Ok(())
    }

    fn reset_tag_scratch(&mut self) {
        self.slots.staged_dirty.fill(false);
        self.slots.changed.fill(false);
        self.dirty.fill(false);
        self.pending_effects.clear();
        self.input_values.clear();
        self.input_changed.clear();
        self.remote_resolved.clear();
        self.remote_updates.clear();
        self.remote_blocks.fill(false);
    }

    fn discard_pending(&mut self) {
        self.discard_tag();
        self.pending = None;
        self.remote_resolved.clear();
        self.remote_updates.clear();
        self.remote_blocks.fill(false);
    }

    fn run_runnable(&mut self) -> Result<(), ExecError> {
        let Some(pending) = self.pending else {
            return Err(ExecError::NotPending);
        };
        let tag = pending.tag;

        loop {
            let mut progressed = false;
            for position in 0..self.eval_order.len() {
                let index = self.eval_order[position];
                if !self.dirty[index] || !self.input_ready(index) {
                    continue;
                }

                let evaluations = self
                    .pending
                    .as_ref()
                    .expect("pending tag exists")
                    .evaluations
                    .saturating_add(1);
                if evaluations > self.limits.max_operator_evaluations_per_tag {
                    self.discard_pending();
                    return Err(ExecError::TagBudgetExceeded {
                        tag,
                        limit: self.limits.max_operator_evaluations_per_tag,
                    });
                }
                self.pending
                    .as_mut()
                    .expect("pending tag exists")
                    .evaluations = evaluations;

                if let Err(error) = self.evaluate_op(index, tag) {
                    // A fault discards the whole transaction: staged writes are
                    // dropped, nothing commits and no effect is queued.
                    let source = self.graph.source_of_operator(&self.ops[index].id).cloned();
                    self.push_diagnostic(RuntimeDiagnostic {
                        severity: Severity::Error,
                        code: "E_OPERATOR_FAULT",
                        message: format!(
                            "operator `{}` (kind `{}` version `{}`): {error}",
                            self.ops[index].id, self.ops[index].kind, self.ops[index].version
                        ),
                        operator: Some(self.ops[index].id.clone()),
                        tag: Some(tag),
                        source,
                    });
                    self.discard_pending();
                    return Err(error);
                }
                self.dirty[index] = false;
                progressed = true;
            }
            if !progressed {
                break;
            }
        }
        Ok(())
    }

    /// An operator is runnable when every marked remote input has delivered its
    /// marker and every instantaneous producer that is still dirty has already
    /// run. Delayed inputs read the previous commit, so they never wait.
    fn input_ready(&self, index: usize) -> bool {
        if self.remote_blocks[index] {
            return false;
        }
        let op = &self.ops[index];
        for (position, port) in op.inputs.iter().enumerate() {
            let Some(slot) = op.input_slots[position] else {
                continue;
            };
            if self.remote_slots.contains(&slot) && !self.remote_resolved.contains(&slot) {
                return false;
            }
            if !port.delayed
                && let Some(producer) = self.producer_op_of_slot[slot]
                && self.dirty[producer]
            {
                return false;
            }
        }
        true
    }

    /// Recompute the downstream closure of every unresolved remote slot. A
    /// consumer of a blocked operator is blocked too, even before it becomes
    /// dirty: a remote value discovered later would otherwise change its input
    /// after it had already staged a provisional output or queued an effect.
    fn recompute_remote_blocks(&mut self) {
        let mut blocks = vec![false; self.ops.len()];
        let mut queue: Vec<usize> = Vec::new();
        for slot in &self.remote_slots {
            if self.remote_resolved.contains(slot) {
                continue;
            }
            if let Some(consumers) = self.consumer_ops_of_slot.get(slot) {
                queue.extend(consumers.iter().copied());
            }
        }
        while let Some(index) = queue.pop() {
            if blocks[index] {
                continue;
            }
            blocks[index] = true;
            if let Some(consumers) = self.consumer_ops_of_op.get(&index) {
                queue.extend(consumers.iter().copied());
            }
        }
        self.remote_blocks = blocks;
    }

    fn seed_initial_outputs(&mut self) -> Result<(), ExecError> {
        for index in 0..self.ops.len() {
            let initial: Vec<(String, Value)> = if self.ops[index].externally_driven {
                // A host-driven input takes its value from the `initial`
                // parameter; the host can replace it at any instant.
                let instance = &self.graph.operators[self.ops[index].instance_position];
                match instance
                    .params
                    .get("initial")
                    .and_then(ParamValue::to_value)
                {
                    Some(value) => vec![("out".to_owned(), value)],
                    None => Vec::new(),
                }
            } else if let Some(operator) = &self.ops[index].operator {
                operator.initial_outputs()
            } else {
                Vec::new()
            };

            for (port, value) in initial {
                let operator = self.ops[index].id.clone();
                let Some(position) = self.ops[index].outputs.position(&port) else {
                    return Err(ExecError::InitialOutput {
                        operator,
                        port,
                        detail: "the operator declares no such output port".to_owned(),
                    });
                };
                let declared = self.ops[index]
                    .outputs
                    .port(&port)
                    .expect("just found")
                    .schema
                    .clone();
                let written = value.schema();
                if !declared.is_compatible_with(&written) {
                    return Err(ExecError::InitialOutput {
                        operator,
                        port,
                        detail: format!("declared {declared}, initial value is {written}"),
                    });
                }
                let slot = self.ops[index].output_base + position;
                self.slots.staged[slot] = Some(value);
                self.slots.staged_dirty[slot] = true;
            }
        }
        Ok(())
    }

    /// Write a value into a declared input at the current logical instant.
    ///
    /// The write is an external cause, so it takes a microstep of its own. Two
    /// writes in the same instant do not race: they are ordered by origin and
    /// sequence and each commits before the next runs (§5).
    pub fn emit<T: crate::sdk::Wire>(
        &mut self,
        endpoint: &Endpoint,
        value: T,
    ) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        if let Some(pending) = self.pending {
            return Err(ExecError::PendingTag { tag: pending.tag });
        }
        let (slot, value) = self.prepare_input(endpoint, value.to_value())?;
        self.host_sequence += 1;
        let sequence = self.host_sequence;
        let priority = self.priority_of_slot[slot];
        let instant = self.current_instant();
        self.run_causes(
            instant,
            vec![Cause::external(slot, value, sequence, priority)],
        )
    }

    /// Declare an input value for a future logical instant, the way a real
    /// arrival would be timestamped. Nothing is applied until
    /// [`Executor::advance_by`] reaches that instant, at which point the write
    /// becomes a cause on the same footing as a clock tick.
    ///
    /// Rejects an instant that has already passed: §6 requires an explicit
    /// late policy and the default is rejection, so a caller that wants
    /// "execute now" should call [`Executor::emit`].
    pub fn schedule_input<T: crate::sdk::Wire>(
        &mut self,
        endpoint: &Endpoint,
        value: T,
        at: Duration,
    ) -> Result<(), ExecError> {
        self.schedule_input_value(endpoint, value.to_value(), at)
    }

    /// Runtime-typed form of [`Executor::schedule_input`], for hosts that
    /// already hold a [`Value`] (for example a textual sequence scheduler).
    pub fn schedule_input_value(
        &mut self,
        endpoint: &Endpoint,
        value: Value,
        at: Duration,
    ) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        let now = self.current_instant();
        if at.as_nanos() < now {
            return Err(ExecError::LateInput {
                endpoint: endpoint.clone(),
                at_ns: at.as_nanos(),
                now_ns: now,
            });
        }
        let (slot, value) = self.prepare_input(endpoint, value)?;
        self.host_sequence += 1;
        self.pending_inputs.push((
            at.as_nanos(),
            self.host_sequence,
            slot,
            value,
            self.priority_of_slot[slot],
        ));
        Ok(())
    }

    /// Declare a finite sequence action for a future logical instant. The
    /// action may write a host input or queue an effect plan. Event-payload
    /// captures are only valid for handlers; scheduled actions are constants.
    pub fn schedule_action(
        &mut self,
        action: HandlerAction,
        at: Duration,
    ) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        let now = self.current_instant();
        if at.as_nanos() < now {
            return Err(ExecError::LateAction {
                action: action.target.to_string(),
                at_ns: at.as_nanos(),
                now_ns: now,
            });
        }
        self.validate_scheduled_action(&action)?;
        self.host_sequence += 1;
        let priority = self.action_priority(&action);
        self.pending_actions.push((
            at.as_nanos(),
            self.host_sequence,
            None,
            vec![action],
            priority,
        ));
        Ok(())
    }

    fn action_priority(&self, action: &HandlerAction) -> i32 {
        match &action.target {
            HandlerActionTarget::Input { endpoint } => self
                .slot_of_endpoint
                .get(endpoint)
                .map(|slot| self.priority_of_slot[*slot])
                .unwrap_or(0),
            HandlerActionTarget::Schedule { actions, .. } => actions
                .iter()
                .map(|a| self.action_priority(a))
                .max()
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn validate_scheduled_action(&self, action: &HandlerAction) -> Result<(), ExecError> {
        let handler = HandlerId::new("schedule");
        match &action.target {
            HandlerActionTarget::Input { endpoint } => {
                if !self.graph.is_input(endpoint) {
                    return Err(ExecError::HandlerTarget {
                        handler,
                        endpoint: endpoint.clone(),
                        detail: "a scheduled input action must target a host input".to_owned(),
                    });
                }
                let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
                    return Err(ExecError::HandlerTarget {
                        handler,
                        endpoint: endpoint.clone(),
                        detail: "the target is not a declared port".to_owned(),
                    });
                };
                let Some((_, value)) = action.arguments.iter().find(|(name, _)| name == "value")
                else {
                    return Err(ExecError::HandlerTarget {
                        handler,
                        endpoint: endpoint.clone(),
                        detail: "the input action has no `value` argument".to_owned(),
                    });
                };
                let HandlerActionValue::Constant(value) = value else {
                    return Err(ExecError::HandlerPayload { handler });
                };
                let expected = &self.schema_of_slot[slot];
                if !expected.is_compatible_with(&value.schema()) {
                    return Err(ExecError::SchemaMismatch {
                        endpoint: endpoint.clone(),
                        expected: Box::new(expected.clone()),
                        found: Box::new(value.schema()),
                    });
                }
            }
            HandlerActionTarget::Effect {
                operator, label, ..
            } => {
                if self.graph.operator_index(operator).is_none() {
                    return Err(ExecError::HandlerTarget {
                        handler,
                        endpoint: Endpoint::new(operator.clone(), label.clone()),
                        detail: "the action operator is not in the graph".to_owned(),
                    });
                }
                if action
                    .arguments
                    .iter()
                    .any(|(_, value)| matches!(value, HandlerActionValue::EventPayload))
                {
                    return Err(ExecError::HandlerPayload { handler });
                }
            }
            HandlerActionTarget::Schedule { actions, .. } => {
                for action in actions {
                    self.validate_scheduled_action(action)?;
                }
            }
            HandlerActionTarget::CancelScope { .. } => {}
            HandlerActionTarget::State { state } => {
                return Err(ExecError::HandlerTarget {
                    handler,
                    endpoint: Endpoint::new(OperatorId::new(state.clone()), "state"),
                    detail: "state updates cannot be scheduled".to_owned(),
                });
            }
        }
        Ok(())
    }

    fn prepare_input(
        &self,
        endpoint: &Endpoint,
        value: Value,
    ) -> Result<(usize, Value), ExecError> {
        let slot = self.input_slot(endpoint)?;
        let declared = &self.schema_of_slot[slot];
        if !declared.is_compatible_with(&value.schema()) {
            return Err(ExecError::SchemaMismatch {
                endpoint: endpoint.clone(),
                expected: Box::new(declared.clone()),
                found: Box::new(value.schema()),
            });
        }
        Ok((slot, value))
    }

    /// Prepare a write for [`Executor::begin`]. A transaction may write a host
    /// input or a synthetic externally driven source (the latest resampling
    /// boundary); it may not write a regular operator's output. Remote
    /// consistent sources are rejected separately by `begin`.
    fn prepare_local_source(
        &self,
        endpoint: &Endpoint,
        value: Value,
    ) -> Result<(usize, Value), ExecError> {
        let Some(&slot) = self.slot_of_endpoint.get(endpoint) else {
            return Err(ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            });
        };
        let Some(producer) = self.producer_op_of_slot[slot] else {
            return Err(ExecError::NotLocalSource {
                endpoint: endpoint.clone(),
            });
        };
        if !self.ops[producer].externally_driven {
            return Err(ExecError::NotLocalSource {
                endpoint: endpoint.clone(),
            });
        }
        let declared = &self.schema_of_slot[slot];
        if !declared.is_compatible_with(&value.schema()) {
            return Err(ExecError::SchemaMismatch {
                endpoint: endpoint.clone(),
                expected: Box::new(declared.clone()),
                found: Box::new(value.schema()),
            });
        }
        Ok((slot, value))
    }

    fn input_slot(&self, endpoint: &Endpoint) -> Result<usize, ExecError> {
        if !self.graph.inputs.contains(endpoint) {
            return Err(ExecError::NotAnInput {
                endpoint: endpoint.clone(),
            });
        }
        self.slot_of_endpoint
            .get(endpoint)
            .copied()
            .ok_or_else(|| ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            })
    }

    /// Advance virtual time, firing every clock tick in `(now, now + delta]`.
    /// This is the deterministic test path (DESIGN.md §7): no wall clock, no
    /// sleeping.
    pub fn advance_by(&mut self, delta: Duration) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        let start = self.current_instant();
        let target = start.saturating_add(delta.as_nanos());
        self.advance_to(target)
    }

    /// Advance to an absolute logical instant, firing every clock tick and
    /// scheduled input in `(now, target]`. Absolute time is the bridge a host
    /// clock driver uses after mapping a show deadline to a local instant.
    pub fn advance_to(&mut self, target: i64) -> Result<(), ExecError> {
        if !self.started {
            return Err(ExecError::NotStarted);
        }
        if let Some(pending) = self.pending {
            return Err(ExecError::PendingTag { tag: pending.tag });
        }
        let start = self.current_instant();
        if target < start {
            return Err(ExecError::ClockRegression {
                from: start,
                to: target,
            });
        }

        // Everything landing in this window, grouped by instant. Ticks and
        // scheduled inputs at the same instant are separate causes and so take
        // separate microsteps, in the order §5 prescribes.
        let mut causes_at: BTreeMap<i64, Vec<Cause>> = BTreeMap::new();

        for clock in self.graph.clocks.clone() {
            let Some(period) = clock.period else {
                continue;
            };
            let period_ns = period.as_nanos();
            if period_ns <= 0 {
                continue;
            }
            let mut k = start.div_euclid(period_ns) + 1;
            while k * period_ns <= target {
                let priority =
                    self.graph
                        .operators
                        .iter()
                        .find(|op| {
                            matches!(
                                &op.execution,
                                ExecutionClass::Stateful {
                                    trigger: crate::ir::Trigger::OnClock(id)
                                } if id == &clock.id
                            )
                        })
                        .and_then(|op| op.params.i64("priority"))
                        .unwrap_or(0)
                        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                causes_at
                    .entry(k * period_ns)
                    .or_default()
                    .push(Cause::tick(clock.id.clone(), priority));
                k += 1;
            }
        }

        loop {
            let current = self.current_instant();
            let next_cause = causes_at.keys().next().copied();
            let next_input = self
                .pending_inputs
                .iter()
                .map(|(at_ns, ..)| *at_ns)
                .filter(|at_ns| *at_ns <= target)
                .min();
            let next_action = self
                .pending_actions
                .iter()
                .map(|(at_ns, ..)| *at_ns)
                .filter(|at_ns| *at_ns <= target)
                .min();
            let next_wakeup = self
                .ops
                .iter()
                .filter_map(|op| op.operator.as_ref().and_then(|op| op.next_wakeup_ns()))
                .filter(|at_ns| *at_ns > current && *at_ns <= target)
                .min();
            let instant = [next_cause, next_input, next_action, next_wakeup]
                .into_iter()
                .flatten()
                .min();
            let Some(instant) = instant else {
                break;
            };

            let mut causes = causes_at.remove(&instant).unwrap_or_default();
            if next_wakeup == Some(instant) {
                let due: Vec<usize> = self
                    .ops
                    .iter()
                    .enumerate()
                    .filter(|(_, op)| {
                        op.operator
                            .as_ref()
                            .and_then(|op| op.next_wakeup_ns())
                            .is_some_and(|at_ns| at_ns <= instant)
                    })
                    .map(|(index, _)| index)
                    .collect();
                for index in due {
                    causes.push(Cause::wakeup(
                        index,
                        index as u64,
                        self.operator_priority(index),
                    ));
                }
            }
            let pending_inputs = std::mem::take(&mut self.pending_inputs);
            for (at_ns, sequence, slot, value, priority) in pending_inputs {
                if at_ns <= instant {
                    causes.push(Cause::external(slot, value, sequence, priority));
                } else {
                    self.pending_inputs
                        .push((at_ns, sequence, slot, value, priority));
                }
            }
            let pending_actions = std::mem::take(&mut self.pending_actions);
            for (at_ns, sequence, scope, actions, priority) in pending_actions {
                if at_ns <= instant {
                    causes.push(Cause::scheduled_action(sequence, scope, actions, priority));
                } else {
                    self.pending_actions
                        .push((at_ns, sequence, scope, actions, priority));
                }
            }
            self.run_causes(instant, causes)?;
        }

        // Time moves even when no cause fires: otherwise a later host write
        // would be admitted against a stale instant and could be ordered
        // before a cause that already ran.
        if target > self.current_instant() {
            self.last_instant = Some(target);
            self.microsteps_used = 0;
        }
        Ok(())
    }

    /// The first periodic clock tick or operator wakeup instant strictly after
    /// the current instant. A host clock driver maps this show instant to a
    /// local deadline and then calls [`Executor::advance_to`].
    pub fn next_clock_deadline_ns(&self) -> Option<i64> {
        let now = self.current_instant();
        let clock = self
            .graph
            .clocks
            .iter()
            .filter_map(|clock| clock.period)
            .filter_map(|period| {
                let period_ns = period.as_nanos();
                if period_ns <= 0 {
                    return None;
                }
                Some((now.div_euclid(period_ns) + 1).saturating_mul(period_ns))
            })
            .min();
        let wakeup = self
            .ops
            .iter()
            .filter_map(|op| op.operator.as_ref().and_then(|op| op.next_wakeup_ns()))
            .filter(|at_ns| *at_ns > now)
            .min();
        [clock, wakeup].into_iter().flatten().min()
    }

    fn operator_priority(&self, index: usize) -> i32 {
        let instance = &self.graph.operators[self.ops[index].instance_position];
        instance
            .params
            .i64("priority")
            .unwrap_or(0)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    /// The next instant at which anything is due: a clock tick, a scheduled
    /// input or a scheduled action. `None` means nothing will happen until the
    /// host writes an input.
    pub fn next_deadline_ns(&self) -> Option<i64> {
        self.pending_inputs
            .iter()
            .map(|(at_ns, ..)| *at_ns)
            .chain(self.pending_actions.iter().map(|(at_ns, ..)| *at_ns))
            .chain(self.next_clock_deadline_ns())
            .min()
    }

    /// Run every cause landing on one logical instant, one microstep each, in
    /// the order §5 prescribes: priority, then stable origin, then sequence.
    fn run_causes(&mut self, logical_ns: i64, mut causes: Vec<Cause>) -> Result<(), ExecError> {
        match self.last_instant {
            Some(last) if logical_ns < last => {
                return Err(ExecError::ClockRegression {
                    from: last,
                    to: logical_ns,
                });
            }
            Some(last) if logical_ns > last => self.microsteps_used = 0,
            _ => {}
        }
        self.last_instant = Some(logical_ns);

        causes.sort_by(|left, right| {
            // Descending priority (bigger is more urgent), then the stable
            // origin, then the sequence within that origin.
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.origin.as_str().cmp(right.origin.as_str()))
                .then_with(|| left.sequence.cmp(&right.sequence))
        });

        for cause in &causes {
            if let CauseKind::Handler { handler, payload } = &cause.kind {
                match self.handler_will_act(*handler, payload.as_ref()) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        if let ExecError::HandlerFault {
                            handler: id,
                            source,
                        } = &error
                        {
                            let location = self.graph.source_of_handler(id).cloned();
                            self.push_diagnostic(RuntimeDiagnostic {
                                severity: Severity::Error,
                                code: "E_HANDLER_FAULT",
                                message: format!("handler `{id}` failed: {source}"),
                                operator: None,
                                tag: Some(self.tag),
                                source: location,
                            });
                        }
                        return Err(error);
                    }
                }
            }
            if self.microsteps_used >= self.limits.max_microsteps_per_instant {
                return Err(ExecError::MicrostepLimit {
                    instant_ns: logical_ns,
                    limit: self.limits.max_microsteps_per_instant,
                });
            }
            let microstep = self.microsteps_used;
            let tag = Tag::new(self.epoch, logical_ns, microstep);
            if self.recording
                && let Some(event) = self.trace_event(tag, cause)
            {
                self.recorded
                    .as_mut()
                    .expect("recording implies a trace buffer")
                    .push(event);
            }
            self.execute_tag(logical_ns, microstep, cause)?;
        }
        Ok(())
    }

    fn execute_tag(
        &mut self,
        logical_ns: i64,
        microstep: u32,
        cause: &Cause,
    ) -> Result<(), ExecError> {
        let tag = Tag::new(self.epoch, logical_ns, microstep);
        if let Err(error) = self.begin_cause(tag, cause) {
            if let ExecError::HandlerFault { handler, source } = &error {
                let location = self.graph.source_of_handler(handler).cloned();
                self.push_diagnostic(RuntimeDiagnostic {
                    severity: Severity::Error,
                    code: "E_HANDLER_FAULT",
                    message: format!("handler `{handler}` failed: {source}"),
                    operator: None,
                    tag: Some(tag),
                    source: location,
                });
            }
            self.discard_pending();
            return Err(error);
        }
        self.commit()
    }

    fn begin_cause(&mut self, tag: Tag, cause: &Cause) -> Result<(), ExecError> {
        self.start_pending(tag)?;

        match &cause.kind {
            CauseKind::External { slot, value } => {
                // The host wrote a source port directly; the source instance
                // itself has no operator to evaluate.
                self.slots.staged[*slot] = Some(value.clone());
                self.slots.staged_dirty[*slot] = true;
                self.mark_dirty_from_slots(&[*slot]);
            }
            CauseKind::Tick { clock } => {
                let triggered: Vec<usize> = self
                    .ops
                    .iter()
                    .enumerate()
                    .filter(|(_, op)| op.clock.as_ref() == Some(clock))
                    .map(|(index, _)| index)
                    .collect();
                for index in triggered {
                    self.mark_dirty_op_and_downstream(index);
                }
            }
            CauseKind::Handler { handler, payload } => {
                let index = *handler;
                let id = self.handlers[index].id.clone();
                let payload_name = self.handlers[index].payload_name.clone();
                let state_vars = self.handlers[index].state_vars.clone();
                let bindings = self.handlers[index].bindings.clone();
                let actions = self.handlers[index].actions.clone();
                let steps = self.handlers[index].steps.clone();
                let mut locals = BTreeMap::new();
                for (name, state) in &state_vars {
                    if let Some(value) = self.state_values.get(state) {
                        locals.insert(name.clone(), value.clone());
                    }
                }
                if let Some(name) = payload_name {
                    let value = payload.as_ref().ok_or_else(|| ExecError::HandlerPayload {
                        handler: id.clone(),
                    })?;
                    locals.insert(name, value_to_pure(value));
                }
                for binding in &bindings {
                    let value = self
                        .pure_env
                        .eval_expression(&binding.value, &locals, &self.handler_limits)
                        .map_err(|source| ExecError::HandlerFault {
                            handler: id.clone(),
                            source,
                        })?;
                    locals.insert(binding.name.clone(), value);
                }
                let selected_actions = if steps.is_empty() {
                    actions
                } else {
                    self.select_handler_steps(&steps, &locals, &id)?
                };
                if selected_actions.len() > self.limits.max_handler_actions as usize {
                    return Err(ExecError::HandlerFault {
                        handler: id,
                        source: PureError {
                            code: "E_HANDLER_BUDGET",
                            message: format!(
                                "handler selected {} actions, exceeding limit {}",
                                selected_actions.len(),
                                self.limits.max_handler_actions
                            ),
                            function: None,
                            span: None,
                        },
                    });
                }
                let state_updates =
                    self.resolve_state_actions(&selected_actions, payload.as_ref(), &locals, &id)?;
                let non_state: Vec<HandlerAction> = selected_actions
                    .into_iter()
                    .filter(|action| !matches!(action.target, HandlerActionTarget::State { .. }))
                    .collect();
                let resolved =
                    self.resolve_handler_actions(&non_state, payload.as_ref(), &locals, &id)?;
                let mut slots =
                    self.apply_actions(&resolved, payload.as_ref(), &id, None, cause.priority)?;
                for (state, value) in state_updates {
                    self.state_staged.insert(state.clone(), value);
                    if let Some(Some(slot)) = self.state_slots.get(&state).copied() {
                        let Some(scalar) = pure_value_to_value(&self.state_staged[&state]) else {
                            continue;
                        };
                        self.slots.staged[slot] = Some(scalar);
                        self.slots.staged_dirty[slot] = true;
                        slots.push(slot);
                    }
                }
                self.mark_dirty_from_slots(&slots);
            }
            CauseKind::ScheduledAction { scope, actions } => {
                let id = HandlerId::new("schedule");
                let slots =
                    self.apply_actions(actions, None, &id, scope.as_deref(), cause.priority)?;
                self.mark_dirty_from_slots(&slots);
            }
            CauseKind::Wakeup { operator } => {
                self.mark_dirty_op_and_downstream(*operator);
            }
        }

        self.run_runnable()
    }

    fn handler_will_act(
        &mut self,
        index: usize,
        payload: Option<&Value>,
    ) -> Result<bool, ExecError> {
        let id = self.handlers[index].id.clone();
        let payload_name = self.handlers[index].payload_name.clone();
        let state_vars = self.handlers[index].state_vars.clone();
        let bindings = self.handlers[index].bindings.clone();
        let steps = self.handlers[index].steps.clone();
        let actions = self.handlers[index].actions.clone();
        if steps.is_empty() {
            return Ok(!actions.is_empty());
        }
        let mut locals = BTreeMap::new();
        for (name, state) in &state_vars {
            if let Some(value) = self.state_values.get(state) {
                locals.insert(name.clone(), value.clone());
            }
        }
        if let Some(name) = payload_name {
            let value = payload.ok_or_else(|| ExecError::HandlerPayload {
                handler: id.clone(),
            })?;
            locals.insert(name, value_to_pure(value));
        }
        for binding in &bindings {
            let value = self
                .pure_env
                .eval_expression(&binding.value, &locals, &self.handler_limits)
                .map_err(|source| ExecError::HandlerFault {
                    handler: id.clone(),
                    source,
                })?;
            locals.insert(binding.name.clone(), value);
        }
        Ok(!self.select_handler_steps(&steps, &locals, &id)?.is_empty())
    }

    fn select_handler_steps(
        &mut self,
        steps: &[crate::ir::HandlerStep],
        locals: &BTreeMap<String, crate::pure::PureValue>,
        handler: &HandlerId,
    ) -> Result<Vec<HandlerAction>, ExecError> {
        let mut actions = Vec::new();
        for step in steps {
            match step {
                crate::ir::HandlerStep::Action(action) => actions.push(action.clone()),
                crate::ir::HandlerStep::If {
                    condition,
                    then_branch,
                    else_branch,
                } => {
                    let value = self
                        .pure_env
                        .eval_expression(condition, locals, &self.handler_limits)
                        .map_err(|source| ExecError::HandlerFault {
                            handler: handler.clone(),
                            source,
                        })?;
                    let flag = match value {
                        crate::pure::PureValue::Bool(flag) => flag,
                        other => {
                            return Err(ExecError::HandlerFault {
                                handler: handler.clone(),
                                source: PureError {
                                    code: "E_HANDLER_GUARD",
                                    message: format!(
                                        "guard evaluated to {} instead of Bool",
                                        other.value_type().name()
                                    ),
                                    function: None,
                                    span: Some(condition.span),
                                },
                            });
                        }
                    };
                    let branch = if flag { then_branch } else { else_branch };
                    actions.extend(self.select_handler_steps(branch, locals, handler)?);
                }
            }
        }
        Ok(actions)
    }

    fn resolve_state_actions(
        &mut self,
        actions: &[HandlerAction],
        payload: Option<&Value>,
        locals: &BTreeMap<String, crate::pure::PureValue>,
        handler: &HandlerId,
    ) -> Result<Vec<(String, crate::pure::PureValue)>, ExecError> {
        let mut updates = Vec::new();
        for action in actions {
            let HandlerActionTarget::State { state } = &action.target else {
                continue;
            };
            let Some((_, value)) = action.arguments.iter().find(|(name, _)| name == "value") else {
                return Err(ExecError::HandlerTarget {
                    handler: handler.clone(),
                    endpoint: Endpoint::new(OperatorId::new(state.clone()), "state"),
                    detail: "state action has no value".to_owned(),
                });
            };
            let value = match value {
                HandlerActionValue::Constant(value) => value_to_pure(value),
                HandlerActionValue::EventPayload => {
                    payload
                        .map(value_to_pure)
                        .ok_or_else(|| ExecError::HandlerPayload {
                            handler: handler.clone(),
                        })?
                }
                HandlerActionValue::Expression(expr) => self
                    .pure_env
                    .eval_expression(expr, locals, &self.handler_limits)
                    .map_err(|source| ExecError::HandlerFault {
                        handler: handler.clone(),
                        source,
                    })?,
            };
            if let Some(expected) = self.state_types.get(state)
                && value.value_type() != *expected
                && !(matches!(expected, crate::pure::PureType::Record(_))
                    && matches!(value, crate::pure::PureValue::Record(_)))
            {
                return Err(ExecError::HandlerFault {
                    handler: handler.clone(),
                    source: PureError {
                        code: "E_HANDLER_VALUE",
                        message: format!(
                            "state `{state}` expects {} but value is {}",
                            expected.name(),
                            value.value_type().name()
                        ),
                        function: None,
                        span: None,
                    },
                });
            }
            updates.push((state.clone(), value));
        }
        Ok(updates)
    }

    fn resolve_handler_actions(
        &mut self,
        actions: &[HandlerAction],
        payload: Option<&Value>,
        locals: &BTreeMap<String, PureValue>,
        handler: &HandlerId,
    ) -> Result<Vec<HandlerAction>, ExecError> {
        let mut resolved = Vec::with_capacity(actions.len());
        for action in actions {
            let mut values = Vec::with_capacity(action.arguments.len());
            for (name, value) in &action.arguments {
                let value = match value {
                    HandlerActionValue::Constant(value) => value.clone(),
                    HandlerActionValue::EventPayload => {
                        payload.cloned().ok_or_else(|| ExecError::HandlerPayload {
                            handler: handler.clone(),
                        })?
                    }
                    HandlerActionValue::Expression(expr) => {
                        let value = self
                            .pure_env
                            .eval_expression(expr, locals, &self.handler_limits)
                            .map_err(|source| ExecError::HandlerFault {
                                handler: handler.clone(),
                                source,
                            })?;
                        pure_to_value(value).map_err(|message| ExecError::HandlerFault {
                            handler: handler.clone(),
                            source: PureError {
                                code: "E_HANDLER_VALUE",
                                message,
                                function: None,
                                span: Some(expr.span),
                            },
                        })?
                    }
                };
                values.push((name.clone(), HandlerActionValue::Constant(value)));
            }
            let target = match &action.target {
                HandlerActionTarget::Schedule {
                    scope,
                    delay,
                    actions,
                } => HandlerActionTarget::Schedule {
                    scope: scope.clone(),
                    delay: *delay,
                    actions: self.resolve_handler_actions(actions, payload, locals, handler)?,
                },
                target => target.clone(),
            };
            resolved.push(HandlerAction {
                target,
                arguments: values,
            });
        }
        Ok(resolved)
    }

    fn apply_actions(
        &mut self,
        actions: &[HandlerAction],
        event_payload: Option<&Value>,
        handler: &HandlerId,
        inherited_scope: Option<&str>,
        cause_priority: i32,
    ) -> Result<Vec<usize>, ExecError> {
        let mut slots = Vec::new();
        for action in actions {
            match &action.target {
                HandlerActionTarget::Input { endpoint } => {
                    let slot = *self.slot_of_endpoint.get(endpoint).ok_or_else(|| {
                        ExecError::HandlerTarget {
                            handler: handler.clone(),
                            endpoint: endpoint.clone(),
                            detail: "the target is not a declared port".to_owned(),
                        }
                    })?;
                    let Some((_, value)) =
                        action.arguments.iter().find(|(name, _)| name == "value")
                    else {
                        return Err(ExecError::HandlerTarget {
                            handler: handler.clone(),
                            endpoint: endpoint.clone(),
                            detail: "the input action has no `value` argument".to_owned(),
                        });
                    };
                    let value = resolve_action_value(value, event_payload, handler)?.clone();
                    self.slots.staged[slot] = Some(value);
                    self.slots.staged_dirty[slot] = true;
                    slots.push(slot);
                }
                HandlerActionTarget::Effect {
                    operator,
                    label,
                    fixed,
                    ..
                } => {
                    let operator = self.graph.operator_index(operator).ok_or_else(|| {
                        ExecError::HandlerTarget {
                            handler: handler.clone(),
                            endpoint: Endpoint::new(operator.clone(), label.clone()),
                            detail: "the action operator is not in the graph".to_owned(),
                        }
                    })?;
                    let mut payload = Vec::with_capacity(fixed.len() + action.arguments.len());
                    payload.extend(
                        fixed
                            .iter()
                            .map(|(name, value)| (name.clone(), value.clone())),
                    );
                    for (name, value) in &action.arguments {
                        payload.push((
                            name.clone(),
                            resolve_action_value(value, event_payload, handler)?.clone(),
                        ));
                    }
                    self.pending_effects.push((
                        operator,
                        PendingEffect {
                            label: label.clone(),
                            payload,
                        },
                    ));
                }
                HandlerActionTarget::Schedule {
                    scope,
                    delay,
                    actions: nested,
                } => {
                    let scope = inherited_scope.unwrap_or(scope).to_owned();
                    let at = self.current_instant().saturating_add(delay.as_nanos());
                    self.host_sequence = self.host_sequence.saturating_add(1);
                    self.pending_actions.push((
                        at,
                        self.host_sequence,
                        Some(scope),
                        nested.clone(),
                        cause_priority,
                    ));
                }
                HandlerActionTarget::CancelScope { scope } => {
                    self.pending_actions.retain(|(_, _, pending_scope, _, _)| {
                        pending_scope.as_deref() != Some(scope)
                    });
                }
                HandlerActionTarget::State { state } => {
                    return Err(ExecError::HandlerTarget {
                        handler: handler.clone(),
                        endpoint: Endpoint::new(OperatorId::new(state.clone()), "state"),
                        detail: "state update was not resolved".to_owned(),
                    });
                }
            }
        }
        Ok(slots)
    }

    fn evaluate_op(&mut self, index: usize, tag: Tag) -> Result<(), ExecError> {
        // Gather this tag's inputs. A non-delayed input is the writer's staged
        // value if it wrote this tag, else its last committed value; a delayed
        // input is always the last committed value, with the previous tag's
        // change marker.
        self.input_values.clear();
        self.input_changed.clear();
        {
            let op = &self.ops[index];
            for (position, port) in op.inputs.iter().enumerate() {
                let (value, changed) = match op.input_slots[position] {
                    None => (None, false),
                    Some(slot) => {
                        if port.delayed {
                            (
                                self.slots.committed[slot].clone(),
                                self.slots.prev_changed[slot],
                            )
                        } else if self.slots.staged_dirty[slot] {
                            (self.slots.staged[slot].clone(), true)
                        } else {
                            (self.slots.committed[slot].clone(), false)
                        }
                    }
                };
                self.input_values.push(value);
                self.input_changed.push(changed);
            }
        }

        if let Some(key) = self.ops[index].pure_lift.clone() {
            let mut args = Vec::with_capacity(self.ops[index].inputs.len());
            for value in &self.input_values {
                let Some(value) = value else {
                    return Ok(());
                };
                args.push(value_to_pure(value));
            }
            let id = self.ops[index].id.clone();
            let result = self
                .pure_env
                .call_checked_key(&key, args, &self.handler_limits)
                .map_err(|error| ExecError::OperatorFault {
                    operator: id.clone(),
                    tag,
                    source: crate::sdk::OperatorError::new(error.to_string()),
                })?;
            let value = pure_to_value(result).map_err(|message| ExecError::OperatorFault {
                operator: id.clone(),
                tag,
                source: crate::sdk::OperatorError::new(message),
            })?;
            let base = self.ops[index].output_base;
            self.slots.staged[base] = Some(value);
            self.slots.staged_dirty[base] = true;
            return Ok(());
        }
        let Self {
            ops,
            slots,
            input_values,
            input_changed,
            pending_effects,
            ..
        } = self;

        let op = &mut ops[index];
        let Some(operator) = op.operator.as_mut() else {
            // Host-driven input: its value arrives as a cause, not from code.
            return Ok(());
        };
        let base = op.output_base;
        let count = op.outputs.len();
        let ctx = EvalContext::new(tag, op.id.clone());
        let id = op.id.clone();
        let snapshot = InputSnapshot::new(
            &id,
            &op.inputs,
            input_values.as_slice(),
            input_changed.as_slice(),
        );
        let mut outputs = OutputBatch::new(
            &id,
            &op.outputs,
            &mut slots.staged[base..base + count],
            &mut slots.staged_dirty[base..base + count],
        );
        let mut effects = EffectBatch::new(pending_effects, index);
        operator
            .evaluate(&ctx, &snapshot, &mut outputs, &mut effects)
            .map_err(|source| ExecError::OperatorFault {
                operator: id,
                tag,
                source,
            })
    }

    fn discard_tag(&mut self) {
        for slot in 0..self.slots.len() {
            self.slots.staged_dirty[slot] = false;
            self.slots.changed[slot] = false;
        }
        self.dirty.iter_mut().for_each(|dirty| *dirty = false);
        self.pending_effects.clear();
        self.state_staged.clear();
        self.input_values.clear();
        self.input_changed.clear();
    }

    fn commit_tag(&mut self, tag: Tag) -> Vec<Cause> {
        for (state, value) in std::mem::take(&mut self.state_staged) {
            self.state_values.insert(state, value);
        }
        for slot in 0..self.slots.len() {
            if self.slots.staged_dirty[slot] {
                self.slots.committed[slot] = self.slots.staged[slot].clone();
                self.slots.changed[slot] = true;
            }
        }

        // Observers see committed values only, and only for tags that changed
        // them: this is what makes the diamond test's history [31, 61] rather
        // than anything involving 51.
        for slot in 0..self.slots.len() {
            if !self.slots.changed[slot] || !self.observed.contains(&slot) {
                continue;
            }
            if let Some(value) = &self.slots.committed[slot] {
                self.history.push(CommitRecord {
                    tag,
                    endpoint: self.endpoint_of_slot[slot].clone(),
                    value: value.clone(),
                });
            }
        }

        for (index, pending) in self.pending_effects.drain(..) {
            self.effects.push(EffectRecord {
                tag,
                operator: self.ops[index].id.clone(),
                label: pending.label,
                payload: pending.payload,
                severity: Severity::Info,
            });
        }

        self.commits.push(tag);

        let triggered: Vec<usize> = self
            .handlers
            .iter()
            .enumerate()
            .filter(|(_, handler)| {
                (!handler.actions.is_empty() || !handler.steps.is_empty())
                    && self.slots.changed[handler.event_slot]
            })
            .map(|(index, _)| index)
            .collect();
        let mut causes = Vec::with_capacity(triggered.len());
        for index in triggered {
            self.handler_sequence = self.handler_sequence.saturating_add(1);
            let payload = self.slots.committed[self.handlers[index].event_slot].clone();
            let event_priority = self.producer_op_of_slot[self.handlers[index].event_slot]
                .and_then(|producer| {
                    let instance = &self.graph.operators[self.ops[producer].instance_position];
                    instance.params.i64("priority")
                })
                .unwrap_or(0)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                as i32;
            causes.push(Cause::handler(
                index,
                self.handler_sequence,
                event_priority,
                payload,
            ));
        }

        // Roll forward: this tag's change set becomes what delayed edges read
        // next tag.
        self.slots.prev_changed.copy_from_slice(&self.slots.changed);
        self.slots.changed.fill(false);
        self.slots.staged_dirty.fill(false);
        self.dirty.fill(false);
        causes
    }

    fn mark_dirty_from_slots(&mut self, slots: &[usize]) {
        for slot in slots {
            if let Some(consumers) = self.consumer_ops_of_slot.get(slot) {
                let consumers = consumers.clone();
                for consumer in consumers {
                    self.mark_dirty_op_and_downstream(consumer);
                }
            }
        }
    }

    fn mark_dirty_op_and_downstream(&mut self, index: usize) {
        self.dirty_queue.clear();
        self.dirty_queue.push(index);
        while let Some(current) = self.dirty_queue.pop() {
            if self.dirty[current] {
                continue;
            }
            self.dirty[current] = true;
            if let Some(consumers) = self.consumer_ops_of_op.get(&current) {
                for &consumer in consumers {
                    if !self.dirty[consumer] {
                        self.dirty_queue.push(consumer);
                    }
                }
            }
        }
    }

    /// Begin recording every cause this executor applies, so the run can be
    /// replayed into a fresh executor (DESIGN.md §14, §17).
    ///
    /// Call this before [`Executor::start`], or at least before the first host
    /// input: the initial commit is not part of the trace because replay
    /// reproduces it by calling `start` on the same graph. Calling this again
    /// discards any previously recorded causes.
    pub fn start_recording(&mut self) {
        self.recorded = Some(Vec::new());
        self.recording = true;
        self.recorded_until = None;
    }

    /// Stop appending causes. The trace recorded so far stays available from
    /// [`Executor::trace`], ending at the instant recording stopped.
    pub fn stop_recording(&mut self) {
        if self.recording {
            self.recorded_until = Some(self.now());
        }
        self.recording = false;
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    /// The causes recorded so far, with the logical instant the recorded run
    /// had reached. `None` if recording was never started.
    pub fn trace(&self) -> Option<Trace> {
        self.recorded.as_ref().map(|events| Trace {
            graph: self.graph.clone(),
            events: events.clone(),
            ended_at: if self.recording {
                self.now()
            } else {
                self.recorded_until.unwrap_or_else(|| self.now())
            },
        })
    }

    fn trace_event(&self, tag: Tag, cause: &Cause) -> Option<TraceEvent> {
        let cause = match &cause.kind {
            CauseKind::External { slot, value } => TraceCause::External {
                endpoint: self.endpoint_of_slot.get(*slot)?.clone(),
                value: value.clone(),
            },
            CauseKind::Tick { clock } => TraceCause::Tick {
                clock: clock.clone(),
            },
            CauseKind::ScheduledAction { scope, actions } => TraceCause::Action {
                scope: scope.clone(),
                actions: actions.clone(),
            },
            CauseKind::Wakeup { operator } => TraceCause::Wakeup {
                operator: self.ops.get(*operator)?.id.clone(),
            },
            // Handlers are deterministic consequences of a recorded cause;
            // replay re-runs them from the same event, so storing them would
            // apply each action twice.
            CauseKind::Handler { .. } => return None,
        };
        Some(TraceEvent { tag, cause })
    }

    /// Replay recorded causes in their original order, at their original tags.
    ///
    /// Re-executing the exact tag, rather than re-deriving microsteps from the
    /// cause ordering, is what makes replay faithful when a cause arrived after
    /// an instant was already in progress: logical time cannot reorder past a
    /// cause that has committed, even if the late cause has higher priority.
    ///
    /// A tag whose operator faulted is replayed too: the diagnostic is recorded,
    /// the tag is discarded exactly as in the original run, and replay
    /// continues, because the executor is usable after a fault (SEMANTICS §9).
    pub(crate) fn replay_events(&mut self, events: &[TraceEvent]) -> Result<(), ExecError> {
        let mut previous: Option<Tag> = None;
        for event in events {
            let tag = event.tag;
            if tag.epoch != self.epoch {
                return Err(ExecError::TraceMismatch {
                    detail: format!(
                        "cause {tag} is in epoch {:?}, but this executor is in {:?}",
                        tag.epoch, self.epoch
                    ),
                });
            }
            if let Some(previous) = previous {
                let ordered = tag.logical_ns > previous.logical_ns
                    || (tag.logical_ns == previous.logical_ns
                        && tag.microstep > previous.microstep);
                if !ordered {
                    return Err(ExecError::TraceMismatch {
                        detail: format!("cause tags are not increasing: {previous} then {tag}"),
                    });
                }
            }

            let cause = match &event.cause {
                TraceCause::External { endpoint, value } => {
                    let (slot, value) = self.prepare_input(endpoint, value.clone())?;
                    Cause {
                        // Priority, origin and sequence only decide the order of
                        // simultaneous causes; replay already has the tag.
                        priority: 0,
                        origin: crate::ir::OriginId::new("replay"),
                        sequence: u64::from(tag.microstep),
                        kind: CauseKind::External { slot, value },
                    }
                }
                TraceCause::Tick { clock } => {
                    if self.graph.clock(clock).is_none() {
                        return Err(ExecError::TraceMismatch {
                            detail: format!(
                                "a recorded tick names clock `{clock}`, which this graph does not declare"
                            ),
                        });
                    }
                    Cause::tick(clock.clone(), 0)
                }
                TraceCause::Action { scope, actions } => Cause::scheduled_action(
                    u64::from(tag.microstep),
                    scope.clone(),
                    actions.clone(),
                    actions
                        .iter()
                        .map(|action| self.action_priority(action))
                        .max()
                        .unwrap_or(0),
                ),
                TraceCause::Wakeup { operator } => {
                    let Some(index) = self.graph.operator_index(operator) else {
                        return Err(ExecError::TraceMismatch {
                            detail: format!(
                                "a recorded wakeup names operator `{operator}`, which this graph does not contain"
                            ),
                        });
                    };
                    if self.ops[index].operator.is_none() {
                        return Err(ExecError::TraceMismatch {
                            detail: format!(
                                "a recorded wakeup names `{operator}`, which has no runtime operator"
                            ),
                        });
                    }
                    Cause::wakeup(index, u64::from(tag.microstep), 0)
                }
            };

            match self.execute_tag(tag.logical_ns, tag.microstep, &cause) {
                Ok(()) => {}
                Err(ExecError::OperatorFault { .. }) => {
                    // The original run surfaced this error and stayed usable;
                    // the trace says the run continued, so replay does too.
                }
                Err(error) => return Err(error),
            }
            previous = Some(tag);
        }
        Ok(())
    }

    /// Move the replayed executor to the instant the original run finished at.
    /// No causes occur between the last trace entry and this point, so no ticks
    /// are generated here: the recorded trace is the source of time.
    pub(crate) fn seek_to(&mut self, at: Duration) -> Result<(), ExecError> {
        let target = at.as_nanos();
        let now = self.current_instant();
        if target < now {
            return Err(ExecError::ClockRegression {
                from: now,
                to: target,
            });
        }
        if target > now {
            self.last_instant = Some(target);
            self.microsteps_used = 0;
        }
        Ok(())
    }

    /// Watch a port. Observers record committed changes; they cannot influence
    /// execution (§16.3 makes the same point for visualization).
    pub fn observe(&mut self, endpoint: &Endpoint) -> Result<(), ExecError> {
        let slot = self
            .slot_of_endpoint
            .get(endpoint)
            .copied()
            .ok_or_else(|| ExecError::UnknownEndpoint {
                endpoint: endpoint.clone(),
            })?;
        self.observed.insert(slot);
        Ok(())
    }

    pub fn current_instant(&self) -> i64 {
        self.last_instant.unwrap_or(0)
    }

    pub fn now(&self) -> Duration {
        Duration::from_nanos(self.current_instant())
    }

    pub fn tag(&self) -> Tag {
        self.tag
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Every observed committed change recorded so far, in commit order.
    pub fn commit_records(&self) -> &[CommitRecord] {
        &self.history
    }

    /// Committed changes of one port, in tag order.
    pub fn history(&self, endpoint: &Endpoint) -> Vec<(Tag, Value)> {
        self.history
            .iter()
            .filter(|record| &record.endpoint == endpoint)
            .map(|record| (record.tag, record.value.clone()))
            .collect()
    }

    /// Committed changes of one port, values only.
    pub fn values(&self, endpoint: &Endpoint) -> Vec<Value> {
        self.history
            .iter()
            .filter(|record| &record.endpoint == endpoint)
            .map(|record| record.value.clone())
            .collect()
    }

    /// The current committed value of a port, if it has one.
    pub fn latest(&self, endpoint: &Endpoint) -> Option<&Value> {
        let slot = self.slot_of_endpoint.get(endpoint)?;
        self.slots.committed[*slot].as_ref()
    }

    /// Every tag that committed, in order. A tag that faulted is absent,
    /// because nothing about it was published.
    pub fn commits(&self) -> &[Tag] {
        &self.commits
    }

    pub fn effects(&self) -> &[EffectRecord] {
        &self.effects
    }

    pub fn take_effects(&mut self) -> Vec<EffectRecord> {
        std::mem::take(&mut self.effects)
    }

    pub fn diagnostics(&self) -> &[RuntimeDiagnostic] {
        &self.diagnostics
    }

    /// Remove and return the recorded diagnostics. A long-running host calls
    /// this and its siblings so that records do not accumulate.
    pub fn take_diagnostics(&mut self) -> Vec<RuntimeDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    /// Remove and return the committed tags recorded so far.
    pub fn take_commits(&mut self) -> Vec<Tag> {
        std::mem::take(&mut self.commits)
    }

    /// Remove and return the observed changes recorded so far.
    pub fn take_history(&mut self) -> Vec<CommitRecord> {
        std::mem::take(&mut self.history)
    }

    /// Record a fault for the host without changing execution. Called
    /// internally; public so a host can annotate the log with its own events.
    pub fn push_diagnostic(&mut self, diagnostic: RuntimeDiagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

fn resolve_action_value<'a>(
    value: &'a HandlerActionValue,
    event_payload: Option<&'a Value>,
    handler: &HandlerId,
) -> Result<&'a Value, ExecError> {
    match value {
        HandlerActionValue::Constant(value) => Ok(value),
        HandlerActionValue::EventPayload => {
            event_payload.ok_or_else(|| ExecError::HandlerPayload {
                handler: handler.clone(),
            })
        }
        HandlerActionValue::Expression(expr) => Err(ExecError::HandlerFault {
            handler: handler.clone(),
            source: PureError {
                code: "E_HANDLER_VALUE",
                message: "unresolved handler expression".to_owned(),
                function: None,
                span: Some(expr.span),
            },
        }),
    }
}

fn value_to_pure(value: &Value) -> PureValue {
    match value {
        Value::Unit => PureValue::Unit,
        Value::Bool(value) => PureValue::Bool(*value),
        Value::I64(value) => PureValue::I64(*value),
        Value::F64(value) => PureValue::F64(*value),
        Value::String(value) => PureValue::String(value.clone()),
        Value::Duration(value) => PureValue::Duration(*value),
    }
}

fn pure_value_to_value(value: &PureValue) -> Option<Value> {
    match value {
        PureValue::Unit => Some(Value::Unit),
        PureValue::Bool(value) => Some(Value::Bool(*value)),
        PureValue::I64(value) => Some(Value::I64(*value)),
        PureValue::F64(value) => Some(Value::F64(*value)),
        PureValue::String(value) => Some(Value::String(value.clone())),
        PureValue::Duration(value) => Some(Value::Duration(*value)),
        _ => None,
    }
}

fn pure_to_value(value: PureValue) -> Result<Value, String> {
    match value {
        PureValue::Unit => Ok(Value::Unit),
        PureValue::Bool(value) => Ok(Value::Bool(value)),
        PureValue::I64(value) => Ok(Value::I64(value)),
        PureValue::F64(value) => Ok(Value::F64(value)),
        PureValue::String(value) => Ok(Value::String(value)),
        PureValue::Duration(value) => Ok(Value::Duration(value)),
        other => Err(format!(
            "handler value {} is not a graph scalar",
            other.value_type().name()
        )),
    }
}
