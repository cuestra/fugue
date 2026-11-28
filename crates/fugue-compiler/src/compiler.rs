//! Resolver and v1 lowering from the source AST to the canonical graph.

use std::collections::{BTreeMap, BTreeSet};

use fugue_ir::{
    ClockDecl, ClockId, Consistency, Direction, Duration, Edge, EdgeId, Endpoint, ExecutionClass,
    Graph, ModuleName, NodeName, OperatorId, OperatorInstance, ParamMap, PortSchema, QueuePolicy,
    Severity, TypeSchema, Value,
};
use fugue_sdk::Registry;
use fugue_sdk::builder::{CORE_VERSION, SOURCE_KIND};

use crate::ast::{
    Arg, AssetDecl, BinaryOp, Binding, BindingKind, ClockDecl as AstClock, Connection, DeployStmt,
    Expr, Item, Literal, Program, SequenceDecl, TypeExpr, UnaryOp, UnsupportedDecl,
};
use crate::parser::parse_with_recovery;
use crate::source::{SourceMap, Span};

#[derive(Clone, Debug, PartialEq)]
pub struct CompileDiagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
}

impl CompileDiagnostic {
    fn error(code: &'static str, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
        }
    }

    fn warning(code: &'static str, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message: message.into(),
            span,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledAsset {
    pub name: String,
    pub kind: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledInput {
    pub sequence: String,
    pub at: Duration,
    pub endpoint: Endpoint,
    pub value: Value,
}

#[derive(Clone, Debug)]
pub struct CompileOutput {
    pub source_map: SourceMap,
    pub graph: Option<Graph>,
    pub diagnostics: Vec<CompileDiagnostic>,
    /// Assets referenced by the graph, in declaration order.
    pub assets: Vec<CompiledAsset>,
    /// Deterministic sequence actions lowered to future host input writes.
    pub schedules: Vec<ScheduledInput>,
}

impl CompileOutput {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

pub fn compile(name: &str, source: &str, registry: &Registry) -> CompileOutput {
    compile_source(name, SourceMap::new("<source>", source), source, registry)
}

pub fn compile_file(
    name: &str,
    file: impl Into<String>,
    source: &str,
    registry: &Registry,
) -> CompileOutput {
    compile_source(name, SourceMap::new(file, source), source, registry)
}

fn compile_source(
    name: &str,
    source_map: SourceMap,
    source: &str,
    registry: &Registry,
) -> CompileOutput {
    let parsed = match parse_with_recovery(source) {
        Ok(parsed) => parsed,
        Err(error) => {
            return CompileOutput {
                source_map,
                graph: None,
                diagnostics: vec![CompileDiagnostic::error(
                    error.code,
                    error.message,
                    Some(error.span),
                )],
                assets: Vec::new(),
                schedules: Vec::new(),
            };
        }
    };
    if !parsed.errors.is_empty() {
        return CompileOutput {
            source_map,
            graph: None,
            diagnostics: parsed
                .errors
                .into_iter()
                .map(|error| CompileDiagnostic::error(error.code, error.message, Some(error.span)))
                .collect(),
            assets: Vec::new(),
            schedules: Vec::new(),
        };
    }
    compile_program(name, source_map, &parsed.program, registry)
}

fn compile_program(
    name: &str,
    source_map: SourceMap,
    program: &Program,
    registry: &Registry,
) -> CompileOutput {
    let mut lowerer = Lowerer::new(name, registry);
    lowerer.lower_program(program);
    let mut diagnostics = lowerer.diagnostics;
    let assets = lowerer.assets;
    let schedules = lowerer.schedules;
    let graph = if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        None
    } else {
        let report = fugue_ir::validate(&lowerer.graph);
        diagnostics.extend(
            report
                .diagnostics
                .iter()
                .map(|diagnostic| CompileDiagnostic {
                    severity: diagnostic.severity,
                    code: diagnostic.code,
                    message: diagnostic.message.clone(),
                    span: None,
                }),
        );
        if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            None
        } else {
            Some(lowerer.graph)
        }
    };
    CompileOutput {
        source_map,
        graph,
        diagnostics,
        assets,
        schedules,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Symbol {
    endpoint: Endpoint,
    schema: TypeSchema,
}

struct CallOptions<'a> {
    piped: Option<Symbol>,
    placement: Option<&'a str>,
    allow_effect: bool,
}

struct Lowerer<'r> {
    registry: &'r Registry,
    graph: Graph,
    symbols: BTreeMap<String, Symbol>,
    nodes: BTreeSet<String>,
    clocks: BTreeSet<ClockId>,
    diagnostics: Vec<CompileDiagnostic>,
    assets: Vec<CompiledAsset>,
    asset_names: BTreeSet<String>,
    schedules: Vec<ScheduledInput>,
    next_edge: u64,
    next_generated: u64,
}

impl<'r> Lowerer<'r> {
    fn new(name: &str, registry: &'r Registry) -> Self {
        Self {
            registry,
            graph: Graph::new(name),
            symbols: BTreeMap::new(),
            nodes: BTreeSet::new(),
            clocks: BTreeSet::new(),
            diagnostics: Vec::new(),
            assets: Vec::new(),
            asset_names: BTreeSet::new(),
            schedules: Vec::new(),
            next_edge: 1,
            next_generated: 1,
        }
    }

    fn lower_program(&mut self, program: &Program) {
        for item in &program.items {
            if let Item::Node(node) = item {
                self.add_node(&node.name, node.span);
            }
        }
        for item in &program.items {
            match item {
                Item::Import(import) => {
                    let module = ModuleName::new(import.path.join("::"));
                    if self
                        .graph
                        .modules
                        .iter()
                        .any(|requirement| requirement.module == module)
                    {
                        self.error(
                            "E_DUPLICATE_MODULE",
                            format!("module `{module}` is imported twice"),
                            import.span,
                        );
                    } else {
                        self.graph.modules.push(fugue_ir::ModuleRequirement {
                            module,
                            version: "0.3".to_owned(),
                        });
                    }
                }
                Item::Node(_) => {}
                Item::Clock(clock) => self.lower_clock(clock),
                Item::Binding(binding) => self.lower_binding(binding),
                Item::Connection(connection) => self.lower_connection(connection),
                Item::Deploy(statements) => {
                    for statement in statements {
                        self.lower_deploy(statement);
                    }
                }
                Item::Asset(asset) => self.lower_asset(asset),
                Item::Sequence(_) => {}
                Item::Unsupported(unsupported) => self.unsupported_decl(unsupported),
            }
        }
        // Sequences are resolved after the graph exists, so an `at` clause may
        // refer to an input declared later in the file.
        for item in &program.items {
            if let Item::Sequence(sequence) = item {
                self.lower_sequence(sequence);
            }
        }
    }

    fn add_node(&mut self, name: &str, span: Span) {
        if !self.nodes.insert(name.to_owned()) {
            self.error(
                "E_DUPLICATE_NODE",
                format!("node `{name}` is declared twice"),
                span,
            );
            return;
        }
        self.graph.nodes.push(NodeName::new(name));
    }

    fn lower_clock(&mut self, clock: &AstClock) {
        let Expr::Call { callee, args, .. } = &clock.expr else {
            self.error(
                "E_CLOCK_EXPRESSION",
                "a clock initializer must be a clock-domain call",
                clock.span,
            );
            return;
        };
        let Expr::Path { segments, .. } = callee.as_ref() else {
            self.error(
                "E_CLOCK_EXPRESSION",
                "the clock domain must be a path",
                clock.span,
            );
            return;
        };
        let kind = segments.join("::");
        let mut period = None;
        let mut domain = None;
        for arg in args {
            match arg.name.as_deref() {
                Some("period") => {
                    period = self.duration_argument(&arg.value, arg.span);
                }
                Some("domain") => {
                    domain = match &arg.value {
                        Expr::Literal {
                            value: Literal::String(value),
                            ..
                        } => Some(value.clone()),
                        _ => {
                            self.error("E_CLOCK_DOMAIN", "clock domain must be a string", arg.span);
                            None
                        }
                    };
                }
                _ => self.error(
                    "E_UNKNOWN_CLOCK_ARGUMENT",
                    "clock arguments are `period` and `domain`",
                    arg.span,
                ),
            }
        }
        let id = ClockId::new(&clock.name);
        if !self.clocks.insert(id.clone()) {
            self.error(
                "E_DUPLICATE_CLOCK",
                format!("clock `{}` is declared twice", clock.name),
                clock.span,
            );
            return;
        }
        self.graph.clocks.push(ClockDecl {
            id,
            kind,
            period,
            domain,
        });
    }

    fn lower_sequence(&mut self, sequence: &SequenceDecl) {
        for clause in &sequence.clauses {
            let Some(at) = self.duration_argument(&clause.offset, clause.span) else {
                continue;
            };
            for action in &clause.actions {
                self.lower_sequence_action(&sequence.name, at, action);
            }
        }
    }

    fn lower_sequence_action(
        &mut self,
        sequence: &str,
        at: Duration,
        action: &crate::ast::SequenceAction,
    ) {
        let Expr::Call { callee, args, span } = &action.expr else {
            self.error(
                "E_SEQUENCE_ACTION",
                "v1 sequence actions must be calls",
                action.span,
            );
            return;
        };
        let Expr::Path { segments, .. } = callee.as_ref() else {
            self.error(
                "E_SEQUENCE_ACTION",
                "the sequence action target must be a path",
                callee.span(),
            );
            return;
        };
        if segments.len() < 2 || segments.last().map(String::as_str) != Some("emit") {
            self.error(
                "E_UNSUPPORTED_SEQUENCE_ACTION",
                "v1 sequence actions support `<input>.emit(value)` only",
                callee.span(),
            );
            return;
        }
        let target = segments[..segments.len() - 1].join(".");
        let Some(endpoint) = self
            .graph
            .inputs
            .iter()
            .find(|endpoint| endpoint.to_string() == target || endpoint.operator.as_str() == target)
            .cloned()
        else {
            self.error(
                "E_SEQUENCE_TARGET",
                format!("sequence action target `{target}` is not a declared input"),
                *span,
            );
            return;
        };
        if args.len() != 1 {
            self.error(
                "E_SEQUENCE_ACTION",
                "`emit` takes exactly one value argument",
                *span,
            );
            return;
        }
        let arg = &args[0];
        if arg.name.as_deref().is_some_and(|name| name != "value") {
            self.error(
                "E_SEQUENCE_ACTION",
                "`emit` accepts only the named argument `value`",
                arg.span,
            );
            return;
        }
        let Some((literal, value_span)) = constant_literal(&arg.value) else {
            self.error(
                "E_UNSUPPORTED_SEQUENCE_VALUE",
                "sequence values must be constants in v1",
                arg.span,
            );
            return;
        };
        let Some(value) = self.literal_value(&literal, value_span) else {
            return;
        };
        let schema = self.graph.port(&endpoint).map(|port| port.schema.clone());
        let Some(schema) = schema else {
            self.error(
                "E_SEQUENCE_TARGET",
                format!("input `{endpoint}` has no schema"),
                *span,
            );
            return;
        };
        let Some(element) = schema_element(&schema) else {
            self.error(
                "E_SEQUENCE_TARGET",
                format!("input `{endpoint}` is not a Signal<T>"),
                *span,
            );
            return;
        };
        if !element.is_compatible_with(&value.schema()) {
            self.error(
                "E_TYPE_MISMATCH",
                format!(
                    "sequence value is {} but input expects {element}",
                    value.schema()
                ),
                value_span,
            );
            return;
        }
        self.schedules.push(ScheduledInput {
            sequence: sequence.to_owned(),
            at,
            endpoint,
            value,
        });
    }

    fn lower_binding(&mut self, binding: &Binding) {
        if self.symbols.contains_key(&binding.name)
            || self
                .graph
                .operator(&OperatorId::new(&binding.name))
                .is_some()
        {
            self.error(
                "E_DUPLICATE_BINDING",
                format!("binding `{}` is declared twice", binding.name),
                binding.span,
            );
            return;
        }
        match binding.kind {
            BindingKind::Let => {
                if !matches!(
                    &binding.expr,
                    Expr::Call { .. }
                        | Expr::Binary {
                            op: BinaryOp::Pipe,
                            ..
                        }
                ) {
                    self.error(
                        "E_BINDING_EXPRESSION",
                        "`let` bindings must instantiate an operator",
                        binding.span,
                    );
                    return;
                }
                let errors_before = self.error_count();
                let symbol = self.lower_named_expr(
                    &binding.expr,
                    &binding.name,
                    binding.placement.as_deref(),
                    matches!(&binding.expr, Expr::Call { .. }),
                );
                if let Some(symbol) = symbol {
                    self.symbols.insert(binding.name.clone(), symbol);
                } else if self.error_count() == errors_before {
                    // An effect operator has no output port. The binding still
                    // names an instance for placement/deploy, but exposes no
                    // signal handle.
                }
            }
            BindingKind::Signal => {
                let Some(ty) = &binding.ty else {
                    self.error(
                        "E_SIGNAL_TYPE",
                        "`signal` bindings need an explicit Signal<T> type",
                        binding.span,
                    );
                    return;
                };
                let Some(schema) = self.type_schema(ty) else {
                    return;
                };
                if let Some((literal, span)) = constant_literal(&binding.expr) {
                    let Some(value) = self.literal_value(&literal, span) else {
                        return;
                    };
                    let Some(inner) = schema_element(&schema) else {
                        self.error(
                            "E_SIGNAL_TYPE",
                            "a signal source must be typed Signal<T>",
                            ty.span(),
                        );
                        return;
                    };
                    if !inner.is_compatible_with(&value.schema()) {
                        self.error(
                            "E_TYPE_MISMATCH",
                            format!(
                                "initial value is {} but signal element is {inner}",
                                value.schema()
                            ),
                            span,
                        );
                        return;
                    }
                    let id = OperatorId::new(&binding.name);
                    let endpoint = Endpoint::new(id.clone(), "out");
                    let params = ParamMap::new().with("initial", value_to_param(&value));
                    self.graph.operators.push(OperatorInstance {
                        id: id.clone(),
                        kind: SOURCE_KIND.to_owned(),
                        version: CORE_VERSION.to_owned(),
                        params,
                        ports: vec![PortSchema::output("out", schema.clone())],
                        execution: ExecutionClass::Pure,
                        capabilities: Vec::new(),
                        placement: binding.placement.as_ref().map(NodeName::new),
                        externally_driven: true,
                        label: None,
                        source: None,
                    });
                    self.graph.inputs.push(endpoint.clone());
                    self.symbols
                        .insert(binding.name.clone(), Symbol { endpoint, schema });
                } else {
                    let symbol = match &binding.expr {
                        Expr::Call { .. }
                        | Expr::Binary {
                            op: BinaryOp::Pipe, ..
                        } => self.lower_named_expr(
                            &binding.expr,
                            &binding.name,
                            binding.placement.as_deref(),
                            false,
                        ),
                        _ => self.lower_expr(&binding.expr),
                    };
                    let Some(symbol) = symbol else {
                        return;
                    };
                    if !schema.is_compatible_with(&symbol.schema) {
                        self.error(
                            "E_TYPE_MISMATCH",
                            format!(
                                "declared signal type is {schema} but producer is {}",
                                symbol.schema
                            ),
                            binding.span,
                        );
                        return;
                    }
                    self.symbols.insert(binding.name.clone(), symbol);
                }
            }
            BindingKind::Event => self.error(
                "E_UNSUPPORTED_EVENT",
                "event bindings are parsed but not lowered in v1",
                binding.span,
            ),
        }
    }

    fn lower_connection(&mut self, connection: &Connection) {
        let Some(target) = self.resolve_target(&connection.target) else {
            return;
        };
        let Some(source) = self.lower_expr(&connection.source) else {
            return;
        };
        self.connect(source.endpoint, target, connection.span);
    }

    fn lower_deploy(&mut self, statement: &DeployStmt) {
        match statement {
            DeployStmt::Place { target, node, span } => {
                if !self.nodes.contains(node) {
                    self.error(
                        "E_UNKNOWN_NODE",
                        format!("placement names undeclared node `{node}`"),
                        *span,
                    );
                    return;
                }
                let target_name = target.first().cloned().unwrap_or_default();
                let id = self
                    .symbols
                    .get(&target_name)
                    .map(|symbol| symbol.endpoint.operator.clone())
                    .unwrap_or_else(|| OperatorId::new(target_name));
                if let Some(operator) = self
                    .graph
                    .operators
                    .iter_mut()
                    .find(|operator| operator.id == id)
                {
                    operator.placement = Some(NodeName::new(node));
                } else {
                    self.error(
                        "E_UNKNOWN_OPERATOR",
                        format!("placement names unknown operator `{id}`"),
                        *span,
                    );
                }
            }
            DeployStmt::Edge {
                target,
                source,
                properties,
                span,
            } => {
                let Some(target) = self.resolve_target(target) else {
                    return;
                };
                let Some(source) = self.lower_expr(source) else {
                    return;
                };
                let Some(index) = self
                    .graph
                    .edges
                    .iter()
                    .position(|edge| edge.from == source.endpoint && edge.to == target)
                else {
                    self.error(
                        "E_UNKNOWN_EDGE",
                        "deploy edge refines a connection that does not exist",
                        *span,
                    );
                    return;
                };
                for (name, value) in properties {
                    match name.as_str() {
                        "consistency" => {
                            let consistency = match value {
                                Expr::Path { segments, .. } => {
                                    match segments.first().map(String::as_str) {
                                        Some("consistent") => Some(Consistency::Consistent),
                                        Some("latest") => Some(Consistency::Latest),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            };
                            if let Some(consistency) = consistency {
                                self.graph.edges[index].consistency = consistency;
                            } else {
                                self.error(
                                    "E_EDGE_CONSISTENCY",
                                    "consistency must be `consistent` or `latest`",
                                    value.span(),
                                );
                            }
                        }
                        "timeout" => {
                            let timeout = self.duration_argument(value, value.span());
                            if let Some(timeout) = timeout {
                                self.graph.edges[index].timeout = Some(timeout);
                            }
                        }
                        "clock" => {
                            if let Expr::Path { segments, .. } = value {
                                let clock = ClockId::new(segments.join("::"));
                                if self.clocks.contains(&clock) {
                                    self.graph.edges[index].clock = Some(clock);
                                } else {
                                    self.error(
                                        "E_UNKNOWN_CLOCK",
                                        format!("edge names undeclared clock `{clock}`"),
                                        value.span(),
                                    );
                                }
                            } else {
                                self.error(
                                    "E_EDGE_CLOCK",
                                    "edge clock must name a declared clock",
                                    value.span(),
                                );
                            }
                        }
                        "fallback" => self.warning(
                            "E_UNSUPPORTED_EDGE_PROPERTY",
                            "fallback is parsed but not lowered in v1",
                            value.span(),
                        ),
                        _ => self.warning(
                            "E_UNKNOWN_EDGE_PROPERTY",
                            format!("unknown edge property `{name}`"),
                            value.span(),
                        ),
                    }
                }
            }
            DeployStmt::Unsupported { keyword, span } => self.error(
                "E_UNSUPPORTED_DEPLOY",
                format!("deploy `{keyword}` is not lowered in v1"),
                *span,
            ),
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> Option<Symbol> {
        match expr {
            Expr::Path { segments, span } => {
                let name = segments.join(".");
                if let Some(symbol) = self.symbols.get(&name) {
                    return Some(symbol.clone());
                }
                if segments.len() == 2 {
                    let operator = OperatorId::new(&segments[0]);
                    if let Some(instance) = self.graph.operator(&operator) {
                        let port = &segments[1];
                        if let Some(schema_port) = instance.port(port) {
                            if schema_port.direction == Direction::Output {
                                return Some(Symbol {
                                    endpoint: Endpoint::new(operator, port),
                                    schema: schema_port.schema.clone(),
                                });
                            }
                        }
                    }
                }
                self.error(
                    "E_UNKNOWN_SYMBOL",
                    format!("unknown signal `{name}`"),
                    *span,
                );
                None
            }
            Expr::Call { .. } => {
                let id = format!("__expr{}", self.next_generated);
                self.next_generated += 1;
                self.lower_call_expr(expr, &id, None, false)
            }
            Expr::Binary {
                op: BinaryOp::Pipe,
                left,
                right,
                span,
            } => {
                let left = self.lower_expr(left)?;
                let id = format!("__expr{}", self.next_generated);
                self.next_generated += 1;
                self.lower_pipeline_rhs(right, left, &id, None, *span)
            }
            Expr::Literal { span, .. } => {
                self.error(
                    "E_UNSUPPORTED_CONSTANT",
                    "literal expressions are only supported as signal initial values",
                    *span,
                );
                None
            }
            Expr::Unary { span, .. } | Expr::Binary { span, .. } | Expr::Tuple { span, .. } => {
                self.error(
                    "E_UNSUPPORTED_EXPRESSION",
                    "this expression is not lowered in v1",
                    *span,
                );
                None
            }
        }
    }

    fn lower_named_expr(
        &mut self,
        expr: &Expr,
        instance_id: &str,
        placement: Option<&str>,
        allow_effect: bool,
    ) -> Option<Symbol> {
        match expr {
            Expr::Call { .. } => self.lower_call_expr(expr, instance_id, placement, allow_effect),
            Expr::Binary {
                op: BinaryOp::Pipe,
                left,
                right,
                span,
            } => {
                let left = self.lower_expr(left)?;
                self.lower_pipeline_rhs(right, left, instance_id, placement, *span)
            }
            _ => self.lower_expr(expr),
        }
    }

    fn lower_pipeline_rhs(
        &mut self,
        right: &Expr,
        piped: Symbol,
        instance_id: &str,
        placement: Option<&str>,
        span: Span,
    ) -> Option<Symbol> {
        match right {
            Expr::Call { callee, args, .. } => self.lower_call_parts(
                callee,
                args,
                instance_id,
                CallOptions {
                    piped: Some(piped),
                    placement,
                    allow_effect: false,
                },
                span,
            ),
            Expr::Path { segments, span } => {
                let callee = Expr::Path {
                    segments: segments.clone(),
                    span: *span,
                };
                self.lower_call_parts(
                    &callee,
                    &[],
                    instance_id,
                    CallOptions {
                        piped: Some(piped),
                        placement,
                        allow_effect: false,
                    },
                    *span,
                )
            }
            _ => {
                self.error(
                    "E_UNSUPPORTED_PIPELINE",
                    "the right side of `|>` must be an operator call or path",
                    span,
                );
                None
            }
        }
    }

    fn lower_call_expr(
        &mut self,
        expr: &Expr,
        instance_id: &str,
        placement: Option<&str>,
        allow_effect: bool,
    ) -> Option<Symbol> {
        let Expr::Call { callee, args, span } = expr else {
            self.error("E_CALL", "expected an operator call", expr.span());
            return None;
        };
        self.lower_call_parts(
            callee,
            args,
            instance_id,
            CallOptions {
                piped: None,
                placement,
                allow_effect,
            },
            *span,
        )
    }

    /// Resolve and instantiate one operator call.
    ///
    /// `receiver` is already-lowered syntax that has to become the first
    /// positional argument: either the fed value from `|>` or the receiver of
    /// a member call such as `p.play()`. Ordinary module calls pass `None`.
    fn lower_call_parts(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        instance_id: &str,
        options: CallOptions<'_>,
        span: Span,
    ) -> Option<Symbol> {
        let CallOptions {
            piped,
            placement,
            allow_effect,
        } = options;
        let Expr::Path { segments, .. } = callee else {
            self.error("E_CALL", "callee must be an operator path", callee.span());
            return None;
        };
        let (kind, receiver) = self.classify_callee(segments);
        let descriptor = match self.registry.resolve(&kind, None) {
            Ok(descriptor) => descriptor,
            Err(error) => {
                self.error(
                    "E_UNKNOWN_OPERATOR",
                    format!("cannot resolve operator `{kind}`: {error}"),
                    callee.span(),
                );
                return None;
            }
        };
        if let Some(node) = placement {
            if !self.nodes.contains(node) {
                self.error(
                    "E_UNKNOWN_NODE",
                    format!("placement names undeclared node `{node}`"),
                    span,
                );
                return None;
            }
        }
        let id = OperatorId::new(instance_id);
        if self.graph.operator(&id).is_some() {
            self.error(
                "E_DUPLICATE_OPERATOR",
                format!("operator `{id}` already exists"),
                span,
            );
            return None;
        }
        let inputs: Vec<PortSchema> = descriptor
            .ports
            .iter()
            .filter(|port| port.direction == Direction::Input)
            .cloned()
            .collect();
        let outputs: Vec<PortSchema> = descriptor
            .ports
            .iter()
            .filter(|port| port.direction == Direction::Output)
            .cloned()
            .collect();
        if outputs.is_empty() && !allow_effect {
            self.error(
                "E_OPERATOR_PORTS",
                format!("operator `{kind}` has no output port"),
                callee.span(),
            );
            return None;
        }
        let output = outputs.first().cloned();
        let mut params = ParamMap::new();
        if kind == "audio.player" {
            let mut asset = None;
            for arg in args {
                if arg.name.as_deref() != Some("asset") {
                    continue;
                }
                if asset.is_some() {
                    self.error(
                        "E_DUPLICATE_ASSET_ARGUMENT",
                        "asset is specified twice",
                        arg.span,
                    );
                    continue;
                }
                let Expr::Path { segments, .. } = &arg.value else {
                    self.error(
                        "E_ASSET_ARGUMENT",
                        "audio.player `asset` must name an asset declaration",
                        arg.span,
                    );
                    continue;
                };
                let name = segments.join(".");
                if !self.assets.iter().any(|asset| asset.name == name) {
                    self.error(
                        "E_UNKNOWN_ASSET",
                        format!("unknown audio asset `{name}`"),
                        arg.span,
                    );
                } else {
                    asset = Some(name);
                }
            }
            let Some(asset) = asset else {
                self.error(
                    "E_AUDIO_PLAYER_ASSET",
                    "audio.player requires `asset: <name>`",
                    callee.span(),
                );
                return None;
            };
            params.insert("asset", asset);
        }
        self.graph.operators.push(OperatorInstance {
            id: id.clone(),
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
            params,
            ports: descriptor.ports.clone(),
            execution: descriptor.execution.clone(),
            capabilities: descriptor.capabilities.clone(),
            placement: placement.map(NodeName::new),
            externally_driven: false,
            label: None,
            source: None,
        });

        let mut positional = 0usize;
        let mut consumed_named: BTreeSet<String> = BTreeSet::new();
        let mut injected = Vec::new();
        if let Some(receiver) = receiver {
            injected.push(receiver);
        }
        if let Some(piped) = piped {
            injected.push(piped);
        }
        for source in injected {
            let Some(port) = inputs.get(positional).cloned() else {
                self.error(
                    "E_TOO_MANY_ARGUMENTS",
                    format!("operator `{kind}` has too many positional arguments"),
                    span,
                );
                continue;
            };
            positional += 1;
            self.connect_argument(&id, &port, source, span);
        }

        let mut saw_named = false;
        for arg in args {
            if arg.name.is_some() {
                saw_named = true;
            } else if saw_named {
                self.error(
                    "E_ARGUMENT_ORDER",
                    "positional arguments must precede named arguments",
                    arg.span,
                );
                continue;
            }
            if kind == "audio.player" && arg.name.as_deref() == Some("asset") {
                continue;
            }
            if let Some(name) = &arg.name {
                if !inputs.iter().any(|port| &port.name == name) {
                    self.error(
                        "E_UNKNOWN_PORT",
                        format!("operator `{kind}` has no input `{name}`"),
                        arg.span,
                    );
                    continue;
                }
                if !consumed_named.insert(name.clone()) {
                    self.error(
                        "E_DUPLICATE_ARGUMENT",
                        format!("argument `{name}` is repeated"),
                        arg.span,
                    );
                    continue;
                }
            } else if inputs.get(positional).is_none() {
                self.error(
                    "E_TOO_MANY_ARGUMENTS",
                    format!("operator `{kind}` has too many positional arguments"),
                    arg.span,
                );
                continue;
            }
            let Some(source) = self.lower_expr(&arg.value) else {
                continue;
            };
            let port = if let Some(name) = &arg.name {
                inputs
                    .iter()
                    .find(|port| &port.name == name)
                    .expect("argument name was checked above")
                    .clone()
            } else {
                let port = inputs[positional].clone();
                positional += 1;
                port
            };
            self.connect_argument(&id, &port, source, arg.span);
        }
        output.map(|output| Symbol {
            endpoint: Endpoint::new(id, output.name),
            schema: output.schema,
        })
    }

    fn connect_argument(&mut self, id: &OperatorId, port: &PortSchema, source: Symbol, span: Span) {
        if port.direction != Direction::Input {
            return;
        }
        if !port.schema.is_compatible_with(&source.schema) {
            self.error(
                "E_TYPE_MISMATCH",
                format!(
                    "argument for `{}.{}` is {} but port expects {}",
                    id, port.name, source.schema, port.schema
                ),
                span,
            );
            return;
        }
        self.connect(source.endpoint, Endpoint::new(id.clone(), &port.name), span);
    }

    /// A dotted callee is either a module-qualified operator (`audio.rms`) or
    /// a member call on a binding/instance (`p.play`). The latter inserts the
    /// receiver as the first argument, per LANGUAGE_SPEC §3.2.
    fn classify_callee(&self, segments: &[String]) -> (String, Option<Symbol>) {
        if segments.len() >= 2 {
            let receiver = self.receiver_symbol(&segments[0]);
            if receiver.is_some() {
                return (segments[1..].join("."), receiver);
            }
        }
        (segments.join("."), None)
    }

    fn receiver_symbol(&self, name: &str) -> Option<Symbol> {
        if let Some(symbol) = self.symbols.get(name) {
            return Some(symbol.clone());
        }
        let id = OperatorId::new(name);
        let instance = self.graph.operator(&id)?;
        let port = instance
            .ports
            .iter()
            .find(|port| port.direction == Direction::Output)?;
        Some(Symbol {
            endpoint: Endpoint::new(id, &port.name),
            schema: port.schema.clone(),
        })
    }

    fn resolve_target(&mut self, expr: &Expr) -> Option<Endpoint> {
        let Expr::Path { segments, span } = expr else {
            self.error(
                "E_CONNECTION_TARGET",
                "a connection target must be an instance port path",
                expr.span(),
            );
            return None;
        };
        if segments.len() != 2 {
            self.error(
                "E_CONNECTION_TARGET",
                "a connection target must be `instance.port`",
                *span,
            );
            return None;
        }
        let id = OperatorId::new(&segments[0]);
        let Some(instance) = self.graph.operator(&id) else {
            self.error(
                "E_UNKNOWN_OPERATOR",
                format!("connection target names unknown operator `{id}`"),
                *span,
            );
            return None;
        };
        let Some(port) = instance.port(&segments[1]) else {
            self.error(
                "E_UNKNOWN_PORT",
                format!("operator `{id}` has no port `{}`", segments[1]),
                *span,
            );
            return None;
        };
        if port.direction != Direction::Input {
            self.error(
                "E_CONNECTION_TARGET",
                format!("`{id}.{}` is not an input port", segments[1]),
                *span,
            );
            return None;
        }
        Some(Endpoint::new(id, &segments[1]))
    }

    fn connect(&mut self, from: Endpoint, to: Endpoint, span: Span) {
        if let Some(existing) = self.graph.edges.iter().find(|edge| edge.to == to) {
            self.error(
                "E_MULTIPLE_PRODUCERS",
                format!("input `{to}` already has producer `{}`", existing.from),
                span,
            );
            return;
        }
        let id = EdgeId::new(format!("e{}", self.next_edge));
        self.next_edge += 1;
        self.graph.edges.push(Edge {
            id,
            from,
            to,
            consistency: Consistency::Consistent,
            clock: None,
            timeout: None,
            queue: QueuePolicy::default(),
            delay: None,
            label: None,
        });
    }

    fn type_schema(&mut self, ty: &TypeExpr) -> Option<TypeSchema> {
        let TypeExpr::Path { path, args, span } = ty;
        let name = path.join("::");
        match name.as_str() {
            "Unit" => Some(TypeSchema::Unit),
            "Bool" => Some(TypeSchema::Bool),
            "I64" => Some(TypeSchema::I64),
            "F64" => Some(TypeSchema::F64),
            "String" => Some(TypeSchema::String),
            "Duration" => Some(TypeSchema::Duration),
            "Signal" => {
                if args.len() != 1 {
                    self.error("E_TYPE_ARITY", "Signal needs one type argument", *span);
                    return None;
                }
                let inner = self.type_schema(&args[0])?;
                Some(TypeSchema::signal(inner))
            }
            "Event" => {
                self.error(
                    "E_UNSUPPORTED_TYPE",
                    "event types are parsed but not lowered in v1",
                    *span,
                );
                None
            }
            _ => {
                self.error(
                    "E_UNSUPPORTED_TYPE",
                    format!("type `{name}` is not supported in the v1 lowering"),
                    *span,
                );
                None
            }
        }
    }

    fn literal_value(&mut self, literal: &Literal, span: Span) -> Option<Value> {
        match literal {
            Literal::String(value) => Some(Value::String(value.clone())),
            Literal::Bool(value) => Some(Value::Bool(*value)),
            Literal::Unit => Some(Value::Unit),
            Literal::Number { value, unit } => match unit.as_deref() {
                None => Some(Value::F64(*value)),
                Some("ms") => Some(Value::Duration(Duration::from_nanos(
                    (*value * 1_000_000.0) as i64,
                ))),
                Some("s") => Some(Value::Duration(Duration::from_nanos(
                    (*value * 1_000_000_000.0) as i64,
                ))),
                Some(other) => {
                    self.error(
                        "E_UNSUPPORTED_UNIT",
                        format!("unit `{other}` is not supported in the v1 lowering"),
                        span,
                    );
                    None
                }
            },
        }
    }

    fn duration_argument(&mut self, expr: &Expr, span: Span) -> Option<Duration> {
        match expr {
            Expr::Literal {
                value:
                    Literal::Number {
                        value,
                        unit: Some(unit),
                    },
                ..
            } if unit == "ms" || unit == "s" => {
                let factor = if unit == "ms" {
                    1_000_000.0
                } else {
                    1_000_000_000.0
                };
                Some(Duration::from_nanos((*value * factor) as i64))
            }
            _ => {
                self.error(
                    "E_DURATION",
                    "expected a duration literal such as `20ms`",
                    span,
                );
                None
            }
        }
    }

    fn lower_asset(&mut self, asset: &AssetDecl) {
        let TypeExpr::Path { path, .. } = &asset.ty;
        let kind = path.join("::");
        if kind != "Audio" {
            self.error(
                "E_UNSUPPORTED_ASSET_KIND",
                format!("asset `{}` has unsupported kind `{kind}`", asset.name),
                asset.span,
            );
            return;
        }
        if !self.asset_names.insert(asset.name.clone()) {
            self.error(
                "E_DUPLICATE_ASSET",
                format!("asset `{}` is declared twice", asset.name),
                asset.span,
            );
            return;
        }
        self.assets.push(CompiledAsset {
            name: asset.name.clone(),
            kind,
            path: asset.path.clone(),
        });
    }

    fn unsupported_decl(&mut self, unsupported: &UnsupportedDecl) {
        self.error(
            "E_UNSUPPORTED_LOWERING",
            format!(
                "`{}` declarations are parsed but not lowered in v1",
                unsupported.keyword
            ),
            unsupported.span,
        );
    }

    fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .count()
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics
            .push(CompileDiagnostic::error(code, message, Some(span)));
    }

    fn warning(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics
            .push(CompileDiagnostic::warning(code, message, Some(span)));
    }
}

fn schema_element(schema: &TypeSchema) -> Option<TypeSchema> {
    match schema {
        TypeSchema::Signal(inner) => Some((**inner).clone()),
        _ => None,
    }
}

fn constant_literal(expr: &Expr) -> Option<(Literal, Span)> {
    match expr {
        Expr::Literal { value, span } => Some((value.clone(), *span)),
        Expr::Unary {
            op: UnaryOp::Neg,
            value,
            span,
        } => {
            let Expr::Literal {
                value: Literal::Number { value, unit },
                ..
            } = value.as_ref()
            else {
                return None;
            };
            Some((
                Literal::Number {
                    value: -*value,
                    unit: unit.clone(),
                },
                *span,
            ))
        }
        _ => None,
    }
}

fn value_to_param(value: &Value) -> fugue_ir::ParamValue {
    match value {
        Value::Unit => fugue_ir::ParamValue::Unit,
        Value::Bool(value) => fugue_ir::ParamValue::Bool(*value),
        Value::I64(value) => fugue_ir::ParamValue::I64(*value),
        Value::F64(value) => fugue_ir::ParamValue::F64(*value),
        Value::String(value) => fugue_ir::ParamValue::String(value.clone()),
        Value::Duration(value) => fugue_ir::ParamValue::Duration(*value),
    }
}

trait TypeSpan {
    fn span(&self) -> Span;
}

impl TypeSpan for TypeExpr {
    fn span(&self) -> Span {
        match self {
            TypeExpr::Path { span, .. } => *span,
        }
    }
}
