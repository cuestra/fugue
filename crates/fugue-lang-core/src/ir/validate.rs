//! Static validation (LANGUAGE_SPEC.md §11, DESIGN.md §5).
//!
//! Validation is shared by every frontend: the builder, a future text
//! compiler and the visual authoring path all produce a [`Graph`] and all get
//! the same diagnostics. Everything checkable from the graph alone is checked
//! here — nothing needs the operator registry, because instances carry their
//! own port schemas and execution class.
//!
//! Checks implemented now:
//!
//! | Code | Meaning |
//! |---|---|
//! | `E_IR_VERSION` | Unreadable IR schema version |
//! | `E_DUPLICATE_*` | Repeated operator / edge / clock / node / port id |
//! | `E_UNKNOWN_OPERATOR` | Edge endpoint names a missing instance |
//! | `E_UNKNOWN_PORT` | Edge endpoint names a missing port |
//! | `E_PORT_DIRECTION` | Producer is an input, or consumer is an output |
//! | `E_TYPE_MISMATCH` | Incompatible schemas (§4: no implicit conversion) |
//! | `E_MULTIPLE_PRODUCERS` | Input port with more than one producer |
//! | `E_INSTANTANEOUS_CYCLE` | Cycle over non-delayed edges |
//! | `E_UNKNOWN_CLOCK` | Trigger or clocked edge names an undeclared clock |
//! | `E_CLOCK_NOT_PERIODIC` | Clock-triggered operator on a periodless clock |
//! | `E_UNKNOWN_NODE` | Explicit placement names an undeclared node |
//! | `E_UNSUPPORTED_PORT` | Port schema a slice-1 runtime cannot carry |
//! | `E_DUPLICATE_HANDLER` | Repeated handler id |
//! | `E_HANDLER_EVENT` | Handler event is not an `Event<T>` output |
//! | `E_HANDLER_TARGET` | Handler action does not target a host input |
//! | `E_HANDLER_VALUE` | Handler value does not match its target's payload |
//! | `E_EXPORT_NOT_FOUND` | Exported endpoint does not resolve |
//! | `W_UNCONNECTED_INPUT` | Input with no producer and no initial value |
//! | `W_DELAYED_INTO_DIRTY_TRIGGER` | Delayed edge into a dirty-triggered consumer |
//! | `W_EXTERNAL_INPUT_UNEXPORTED` | Graph input that nothing reads |

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::ir::graph::{Consistency, Direction, ExecutionClass, Graph, SourceSpan, Trigger};
use crate::ir::ids::{ClockId, EdgeId, HandlerId, OperatorId};
use crate::ir::schema::{TypeSchema, element_schema};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Not a problem: a record of something that happened (an effect, a
    /// lifecycle step). Ordered below warnings so a report can be sorted by
    /// severity and read top-down.
    Info,
    Warning,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable machine-readable code. Tests and tooling match on this, never
    /// on the message text.
    pub code: &'static str,
    pub message: String,
    pub operator: Option<OperatorId>,
    pub edge: Option<EdgeId>,
    pub handler: Option<HandlerId>,
    /// Source location resolved from the graph, when available.
    pub source: Option<SourceSpan>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            operator: None,
            edge: None,
            handler: None,
            source: None,
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message: message.into(),
            operator: None,
            edge: None,
            handler: None,
            source: None,
        }
    }

    pub fn at_operator(mut self, operator: &OperatorId) -> Self {
        self.operator = Some(operator.clone());
        self
    }

    pub fn at_edge(mut self, edge: &EdgeId) -> Self {
        self.edge = Some(edge.clone());
        self
    }

    pub fn at_handler(mut self, handler: &HandlerId) -> Self {
        self.handler = Some(handler.clone());
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[{}]: {}", self.severity, self.code, self.message)?;
        if let Some(operator) = &self.operator {
            write!(f, " (operator `{operator}`)")?;
        }
        if let Some(edge) = &self.edge {
            write!(f, " (edge `{edge}`)")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValidationReport {
    pub diagnostics: Vec<Diagnostic>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
    }

    pub fn has_code(&self, code: &str) -> bool {
        self.diagnostics.iter().any(|d| d.code == code)
    }

    pub fn codes(&self) -> Vec<&'static str> {
        let mut codes: Vec<&'static str> = self.diagnostics.iter().map(|d| d.code).collect();
        codes.sort_unstable();
        codes.dedup();
        codes
    }

    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    pub fn extend(&mut self, report: ValidationReport) {
        self.diagnostics.extend(report.diagnostics);
    }
}

impl fmt::Display for ValidationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.diagnostics.is_empty() {
            return f.write_str("graph is valid");
        }
        for (i, diagnostic) in self.diagnostics.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{diagnostic}")?;
        }
        Ok(())
    }
}

/// Validate a whole graph.
pub fn validate(graph: &Graph) -> ValidationReport {
    let mut report = ValidationReport::default();

    check_version(graph, &mut report);
    check_unique_ids(graph, &mut report);
    check_endpoints(graph, &mut report);
    check_producers(graph, &mut report);
    check_cycles(graph, &mut report);
    check_clocks(graph, &mut report);
    check_placement(graph, &mut report);
    check_ports_carriable(graph, &mut report);
    check_handlers(graph, &mut report);
    check_structures(graph, &mut report);
    check_exports(graph, &mut report);
    check_connectivity(graph, &mut report);
    attach_sources(&mut report, graph);

    report
}

/// Populate source locations from the graph's non-semantic source metadata.
pub fn attach_sources(report: &mut ValidationReport, graph: &Graph) {
    for diagnostic in &mut report.diagnostics {
        if diagnostic.source.is_some() {
            continue;
        }
        diagnostic.source = diagnostic
            .operator
            .as_ref()
            .and_then(|id| graph.source_of_operator(id))
            .or_else(|| {
                diagnostic
                    .edge
                    .as_ref()
                    .and_then(|id| graph.source_of_edge(id))
            })
            .or_else(|| {
                diagnostic
                    .handler
                    .as_ref()
                    .and_then(|id| graph.source_of_handler(id))
            })
            .cloned();
    }
}

fn check_version(graph: &Graph, report: &mut ValidationReport) {
    if graph.schema_version != crate::ir::IR_SCHEMA_VERSION {
        report.push(Diagnostic::error(
            "E_IR_VERSION",
            format!(
                "graph declares IR schema version {} but this build understands {}; \
                 refusing to guess at unknown required features",
                graph.schema_version,
                crate::ir::IR_SCHEMA_VERSION
            ),
        ));
    }
}

fn check_unique_ids(graph: &Graph, report: &mut ValidationReport) {
    let mut seen: BTreeSet<&OperatorId> = BTreeSet::new();
    for op in &graph.operators {
        if !seen.insert(&op.id) {
            report.push(
                Diagnostic::error(
                    "E_DUPLICATE_OPERATOR_ID",
                    format!("operator id `{}` is declared more than once", op.id),
                )
                .at_operator(&op.id),
            );
        }
        let mut ports: BTreeSet<&str> = BTreeSet::new();
        for port in &op.ports {
            if !ports.insert(port.name.as_str()) {
                report.push(
                    Diagnostic::error(
                        "E_DUPLICATE_PORT",
                        format!("operator `{}` declares port `{}` twice", op.id, port.name),
                    )
                    .at_operator(&op.id),
                );
            }
        }
    }

    let mut edge_ids: BTreeSet<&EdgeId> = BTreeSet::new();
    for edge in &graph.edges {
        if !edge_ids.insert(&edge.id) {
            report.push(
                Diagnostic::error(
                    "E_DUPLICATE_EDGE_ID",
                    format!("edge id `{}` is declared more than once", edge.id),
                )
                .at_edge(&edge.id),
            );
        }
    }

    let mut clocks: BTreeSet<&ClockId> = BTreeSet::new();
    for clock in &graph.clocks {
        if !clocks.insert(&clock.id) {
            report.push(Diagnostic::error(
                "E_DUPLICATE_CLOCK_ID",
                format!("clock `{}` is declared more than once", clock.id),
            ));
        }
    }

    let mut nodes: BTreeSet<&str> = BTreeSet::new();
    for node in &graph.nodes {
        if !nodes.insert(node.as_str()) {
            report.push(Diagnostic::error(
                "E_DUPLICATE_NODE",
                format!("node `{node}` is declared more than once"),
            ));
        }
    }
}

fn check_endpoints(graph: &Graph, report: &mut ValidationReport) {
    for edge in &graph.edges {
        for (endpoint, expected) in [
            (&edge.from, Direction::Output),
            (&edge.to, Direction::Input),
        ] {
            let Some(op) = graph.operator(&endpoint.operator) else {
                report.push(
                    Diagnostic::error(
                        "E_UNKNOWN_OPERATOR",
                        format!(
                            "edge `{}` references operator `{}`, which is not declared",
                            edge.id, endpoint.operator
                        ),
                    )
                    .at_edge(&edge.id),
                );
                continue;
            };
            match op.port(&endpoint.port) {
                None => report.push(
                    Diagnostic::error(
                        "E_UNKNOWN_PORT",
                        format!(
                            "operator `{}` (kind `{}`) has no port `{}`",
                            op.id, op.kind, endpoint.port
                        ),
                    )
                    .at_edge(&edge.id),
                ),
                Some(port) if port.direction != expected => report.push(
                    Diagnostic::error(
                        "E_PORT_DIRECTION",
                        format!(
                            "edge `{}`: `{}` is an {:?} port but is used as an {:?}",
                            edge.id, endpoint, port.direction, expected
                        ),
                    )
                    .at_edge(&edge.id),
                ),
                Some(port) => {
                    let producer = graph.port(&edge.from);
                    if let Some(producer) = producer
                        && !producer.schema.is_compatible_with(&port.schema)
                    {
                        report.push(
                            Diagnostic::error(
                                "E_TYPE_MISMATCH",
                                format!(
                                    "edge `{}` carries {} into {}; no implicit conversion (§4)",
                                    edge.id, producer.schema, port.schema
                                ),
                            )
                            .at_edge(&edge.id),
                        );
                    }
                }
            }
        }
    }
}

fn check_producers(graph: &Graph, report: &mut ValidationReport) {
    let mut producers: BTreeMap<(&OperatorId, &str), usize> = BTreeMap::new();
    for edge in &graph.edges {
        *producers
            .entry((&edge.to.operator, edge.to.port.as_str()))
            .or_insert(0) += 1;
    }
    for op in &graph.operators {
        for port in op.inputs() {
            if let Some(count) = producers.get(&(&op.id, port.name.as_str()))
                && *count > 1
            {
                report.push(
                    Diagnostic::error(
                        "E_MULTIPLE_PRODUCERS",
                        format!(
                            "input `{}.{}` has {} producers; each input needs exactly one \
                             producer unless an explicit merge operator feeds it",
                            op.id, port.name, count
                        ),
                    )
                    .at_operator(&op.id),
                );
            }
        }
    }
}

fn check_cycles(graph: &Graph, report: &mut ValidationReport) {
    if let Err(cycle) = graph.instantaneous_order() {
        report.push(Diagnostic::error(
            "E_INSTANTANEOUS_CYCLE",
            format!("{cycle}; feedback requires an explicit delay or state operator",),
        ));
    }
}

fn check_clocks(graph: &Graph, report: &mut ValidationReport) {
    for op in &graph.operators {
        match &op.execution {
            crate::ir::graph::ExecutionClass::Stateful { trigger } => {
                if let Trigger::OnClock(clock_id) = trigger {
                    match graph.clock(clock_id) {
                        None => report.push(
                            Diagnostic::error(
                                "E_UNKNOWN_CLOCK",
                                format!(
                                    "operator `{}` is triggered by clock `{}`, which is not declared",
                                    op.id, clock_id
                                ),
                            )
                            .at_operator(&op.id),
                        ),
                        Some(clock) if clock.period.is_none() => report.push(
                            Diagnostic::error(
                                "E_CLOCK_NOT_PERIODIC",
                                format!(
                                    "operator `{}` is triggered by clock `{}`, which declares no \
                                     period and therefore never ticks",
                                    op.id, clock_id
                                ),
                            )
                            .at_operator(&op.id),
                        ),
                        Some(_) => {}
                    }
                }
            }
            crate::ir::graph::ExecutionClass::Pure | crate::ir::graph::ExecutionClass::Effect => {}
        }
    }

    for edge in &graph.edges {
        if let Some(clock) = &edge.clock
            && graph.clock(clock).is_none()
        {
            report.push(
                Diagnostic::error(
                    "E_UNKNOWN_CLOCK",
                    format!("edge `{}` names undeclared clock `{clock}`", edge.id),
                )
                .at_edge(&edge.id),
            );
        }
        if edge.consistency == Consistency::Latest
            && let Some(clock) = &edge.clock
            && graph.clock(clock).is_none()
        {
            // Covered above; kept separate so the intent is visible.
        }
    }
}

fn check_placement(graph: &Graph, report: &mut ValidationReport) {
    for op in &graph.operators {
        if let Some(node) = &op.placement
            && !graph.nodes.iter().any(|n| n == node)
        {
            report.push(
                Diagnostic::error(
                    "E_UNKNOWN_NODE",
                    format!("operator `{}` is placed on undeclared node `{node}`", op.id),
                )
                .at_operator(&op.id),
            );
        }
    }
}

/// A slice-1 runtime stores scalars only. Refusing here beats discovering it
/// at arming time.
fn check_ports_carriable(graph: &Graph, report: &mut ValidationReport) {
    for op in &graph.operators {
        for port in &op.ports {
            // Both directions must be signal or event ports in this slice:
            // a bare scalar would have no update marker to read, which is
            // exactly the distinction §5 insists on.
            let carries_scalar =
                matches!(port.schema, TypeSchema::Signal(_) | TypeSchema::Event(_))
                    && element_schema(&port.schema).is_scalar();
            if !carries_scalar {
                report.push(
                    Diagnostic::error(
                        "E_UNSUPPORTED_PORT",
                        format!(
                            "port `{}.{}` is `{}`; this build carries scalar signal and event ports only",
                            op.id, port.name, port.schema
                        ),
                    )
                    .at_operator(&op.id),
                );
            }
        }
    }
}

fn check_handlers(graph: &Graph, report: &mut ValidationReport) {
    let mut seen: BTreeSet<&HandlerId> = BTreeSet::new();
    for handler in &graph.handlers {
        if !seen.insert(&handler.id) {
            report.push(Diagnostic::error(
                "E_DUPLICATE_HANDLER",
                format!("handler id `{}` is declared more than once", handler.id),
            ));
        }

        let mut event_payload = None;
        match graph.port(&handler.event) {
            None => report.push(Diagnostic::error(
                "E_HANDLER_EVENT",
                format!(
                    "handler `{}` names event `{}`, which is not a declared port",
                    handler.id, handler.event
                ),
            )),
            Some(port)
                if port.direction != Direction::Output
                    || !matches!(port.schema, TypeSchema::Event(_)) =>
            {
                report.push(Diagnostic::error(
                    "E_HANDLER_EVENT",
                    format!(
                        "handler `{}` event `{}` is `{}`; it must be an Event<T> output",
                        handler.id, handler.event, port.schema
                    ),
                ));
            }
            Some(port) => {
                if let TypeSchema::Event(inner) = &port.schema {
                    event_payload = Some((**inner).clone());
                }
            }
        }

        for action in &handler.actions {
            check_handler_action(graph, &handler.id, action, event_payload.as_ref(), report);
        }
        check_handler_steps(
            graph,
            &handler.id,
            &handler.steps,
            event_payload.as_ref(),
            report,
        );
    }
}

fn check_handler_steps(
    graph: &Graph,
    handler: &HandlerId,
    steps: &[crate::ir::graph::HandlerStep],
    event_payload: Option<&TypeSchema>,
    report: &mut ValidationReport,
) {
    for step in steps {
        match step {
            crate::ir::graph::HandlerStep::Action(action) => {
                check_handler_action(graph, handler, action, event_payload, report);
            }
            crate::ir::graph::HandlerStep::If {
                condition,
                then_branch,
                else_branch,
            } => {
                if condition.ty != crate::ir::pure::PureType::Bool {
                    report.push(Diagnostic::error(
                        "E_HANDLER_GUARD",
                        format!("handler `{handler}` guard condition must be Bool"),
                    ));
                }
                check_handler_steps(graph, handler, then_branch, event_payload, report);
                check_handler_steps(graph, handler, else_branch, event_payload, report);
            }
        }
    }
}

fn check_handler_action(
    graph: &Graph,
    handler: &HandlerId,
    action: &crate::ir::graph::HandlerAction,
    event_payload: Option<&TypeSchema>,
    report: &mut ValidationReport,
) {
    match &action.target {
        crate::ir::graph::HandlerActionTarget::Input { endpoint } => {
            let Some(port) = graph.port(endpoint) else {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!(
                        "handler `{handler}` targets `{endpoint}`, which is not a declared port"
                    ),
                ));
                return;
            };
            if !graph.is_input(endpoint) {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!(
                        "handler `{handler}` targets `{endpoint}`; an input action may only write a host input"
                    ),
                ));
                return;
            }
            let Some((_, value)) = action.arguments.iter().find(|(name, _)| name == "value") else {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!("handler `{handler}` targets `{endpoint}` without a `value` argument"),
                ));
                return;
            };
            let expected = element_schema(&port.schema);
            let offered = match value {
                crate::ir::graph::HandlerActionValue::Constant(value) => value.schema(),
                crate::ir::graph::HandlerActionValue::EventPayload => {
                    let Some(payload) = event_payload else {
                        return;
                    };
                    payload.clone()
                }
                crate::ir::graph::HandlerActionValue::Expression(expr) => expr.ty.to_schema(),
            };
            if !expected.is_compatible_with(&offered) {
                report.push(Diagnostic::error(
                    "E_HANDLER_VALUE",
                    format!(
                        "handler `{handler}` writes {offered} to `{endpoint}`, which carries {expected}"
                    ),
                ));
            }
        }
        crate::ir::graph::HandlerActionTarget::Effect { operator, .. } => {
            if graph.operator(operator).is_none() {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!("handler `{handler}` targets unknown operator `{operator}`"),
                ));
            }
        }
        crate::ir::graph::HandlerActionTarget::Schedule { actions, .. } => {
            for action in actions {
                check_handler_action(graph, handler, action, event_payload, report);
            }
        }
        crate::ir::graph::HandlerActionTarget::CancelScope { .. } => {}
        crate::ir::graph::HandlerActionTarget::State { state } => {
            let Some(decl) = graph.states.iter().find(|decl| &decl.id == state) else {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!("handler `{handler}` targets unknown state `{state}`"),
                ));
                return;
            };
            let Some((_, value)) = action.arguments.iter().find(|(name, _)| name == "value") else {
                report.push(Diagnostic::error(
                    "E_HANDLER_TARGET",
                    format!(
                        "handler `{handler}` targets state `{state}` without a `value` argument"
                    ),
                ));
                return;
            };
            let ok = match value {
                crate::ir::graph::HandlerActionValue::Expression(expr) => expr.ty == decl.ty,
                crate::ir::graph::HandlerActionValue::Constant(value) => {
                    decl.ty.to_schema() == value.schema()
                }
                crate::ir::graph::HandlerActionValue::EventPayload => true,
            };
            if !ok {
                report.push(Diagnostic::error(
                    "E_HANDLER_VALUE",
                    format!("handler `{handler}` writes wrong type to state `{state}`"),
                ));
            }
        }
    }
}

fn check_structures(graph: &Graph, report: &mut ValidationReport) {
    let mut ids = BTreeSet::new();
    for structure in &graph.structures {
        if structure.id.trim().is_empty() {
            report.push(Diagnostic::error(
                "E_STRUCTURE_ID",
                "structure id must not be empty",
            ));
        } else if !ids.insert(structure.id.as_str()) {
            report.push(Diagnostic::error(
                "E_DUPLICATE_STRUCTURE",
                format!("structure `{}` is declared twice", structure.id),
            ));
        }
        if structure.schema.trim().is_empty() {
            report.push(Diagnostic::error(
                "E_STRUCTURE_SCHEMA",
                format!("structure `{}` has an empty schema", structure.id),
            ));
        }
    }
}

fn check_exports(graph: &Graph, report: &mut ValidationReport) {
    for export in &graph.exports {
        if graph.port(export).is_none() {
            report.push(Diagnostic::error(
                "E_EXPORT_NOT_FOUND",
                format!("exported endpoint `{export}` does not resolve to a declared port"),
            ));
        }
    }
    for input in &graph.inputs {
        match graph.port(input) {
            None => report.push(Diagnostic::error(
                "E_EXPORT_NOT_FOUND",
                format!("declared input `{input}` does not resolve to a declared port"),
            )),
            Some(port) if port.direction != Direction::Output => report.push(Diagnostic::error(
                "E_PORT_DIRECTION",
                format!("declared input `{input}` is not an output port"),
            )),
            Some(_) => {}
        }
    }
}

fn check_connectivity(graph: &Graph, report: &mut ValidationReport) {
    for op in &graph.operators {
        for port in op.inputs() {
            let endpoint = crate::ir::graph::Endpoint::new(op.id.clone(), port.name.clone());
            let produced = graph.producer_of(&endpoint).is_some();
            let has_initial = op.params.get("initial").is_some();
            if !produced && !has_initial {
                report.push(
                    Diagnostic::warning(
                        "W_UNCONNECTED_INPUT",
                        format!(
                            "input `{endpoint}` has no producer and no `initial` parameter; it \
                             reads as absent"
                        ),
                    )
                    .at_operator(&op.id),
                );
            }
        }
    }

    for edge in &graph.edges {
        if !edge.is_delayed() {
            continue;
        }
        if let Some(consumer) = graph.operator(&edge.to.operator) {
            let dirty_triggered = match &consumer.execution {
                crate::ir::graph::ExecutionClass::Stateful { trigger } => {
                    *trigger == Trigger::OnDirty
                }
                crate::ir::graph::ExecutionClass::Pure => true,
                crate::ir::graph::ExecutionClass::Effect => true,
            };
            if dirty_triggered {
                report.push(
                    Diagnostic::warning(
                        "W_DELAYED_INTO_DIRTY_TRIGGER",
                        format!(
                            "delayed edge `{}` feeds `{}`, which runs only when one of its other \
                             inputs changes; it may never observe the delayed value. A clock \
                             trigger is usually what you want (§5)",
                            edge.id, edge.to.operator
                        ),
                    )
                    .at_edge(&edge.id),
                );
            }
        }
    }

    for edge in &graph.edges {
        let Some(delay) = edge.delay else {
            continue;
        };
        let Some(consumer) = graph.operator(&edge.to.operator) else {
            continue;
        };
        let ExecutionClass::Stateful {
            trigger: Trigger::OnClock(clock_id),
        } = &consumer.execution
        else {
            continue;
        };
        let Some(period) = graph.clock(clock_id).and_then(|clock| clock.period) else {
            continue;
        };
        if delay < period {
            report.push(
                Diagnostic::warning(
                    "W_DELAY_SHORTER_THAN_TRIGGER",
                    format!(
                        "delayed edge `{}` declares {delay} but `{}` is only triggered every                          {period}; local execution delivers the previous commit, which is a                          longer delay than declared",
                        edge.id, edge.to.operator
                    ),
                )
                .at_edge(&edge.id),
            );
        }
    }

    for input in &graph.inputs {
        let read = graph.outgoing(input).next().is_some()
            || graph.handlers.iter().any(|handler| &handler.event == input);
        if !read {
            report.push(Diagnostic::warning(
                "W_EXTERNAL_INPUT_UNEXPORTED",
                format!("declared input `{input}` is driven by the host but read by nothing"),
            ));
        }
    }
}
