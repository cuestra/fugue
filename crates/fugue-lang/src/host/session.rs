//! Embeddable simulation session and in-memory compilation.
//!
//! This module owns the run loop orchestration without owning clocks, devices
//! or output. Callers supply a [`Registry`] and explicit capabilities, compile
//! source packages from memory, start the session, inject authorized inputs,
//! advance logical time, drain effects/diagnostics/trace entries, and read
//! committed values. Wall-clock pacing, transport and printing stay with the
//! caller.

use std::collections::BTreeMap;

use fugue_lang_core::compiler::{
    CompileOutput, PackageRegistry, ScheduledAction, compile_file_with_packages,
};
use fugue_lang_core::ir::{Duration, Endpoint, Graph, Tag, TypeSchema, Value, element_schema};
use fugue_lang_core::runtime::{
    CommitRecord, EffectRecord, ExecError, Executor, RuntimeDiagnostic, Trace, TraceEvent,
};
use fugue_lang_core::sdk::{NativeModuleDescriptor, Registry};

pub use crate::host::packages::MemoryPackage;

/// A project whose entry source and packages live in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProject {
    /// Logical path of the main source, used in diagnostics.
    pub path: String,
    /// Main source text.
    pub source: String,
    /// Source packages compiled before the main source.
    pub packages: Vec<MemoryPackage>,
}

impl MemoryProject {
    pub fn new(path: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            source: source.into(),
            packages: Vec::new(),
        }
    }

    pub fn with_package(mut self, package: MemoryPackage) -> Self {
        self.packages.push(package);
        self
    }

    pub fn with_package_source(
        mut self,
        name: impl Into<String>,
        path: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        self.packages.push(MemoryPackage::file(name, path, source));
        self
    }

    /// Resolve packages and compile the project without filesystem access.
    pub fn compile(
        &self,
        registry: &Registry,
        modules: &[NativeModuleDescriptor],
    ) -> Result<CompiledProject, String> {
        let packages = crate::host::packages::load_memory(&self.packages, modules)?;
        let output = compile_file_with_packages(
            "fugue",
            self.path.clone(),
            &self.source,
            registry,
            &packages,
        );
        Ok(CompiledProject { output, packages })
    }
}

/// The structured result of compiling a [`MemoryProject`].
#[derive(Clone, Debug)]
pub struct CompiledProject {
    pub output: CompileOutput,
    pub packages: PackageRegistry,
}

impl CompiledProject {
    pub fn has_errors(&self) -> bool {
        self.output.has_errors()
    }

    /// Build a session from the compiled output using `registry` and explicit
    /// capability grants.
    pub fn session(
        &self,
        registry: &Registry,
        capabilities: &[String],
    ) -> Result<SimulationSession, SessionError> {
        SimulationSession::from_output(&self.output, registry, capabilities)
    }

    pub fn into_session(
        self,
        registry: &Registry,
        capabilities: &[String],
    ) -> Result<SimulationSession, SessionError> {
        SimulationSession::from_output(&self.output, registry, capabilities)
    }
}

/// A structured session failure.
#[derive(Clone, Debug)]
pub enum SessionError {
    Compile(String),
    Exec(Box<ExecError>),
    Observe {
        endpoint: Endpoint,
        source: Box<ExecError>,
    },
    Schedule {
        sequence: String,
        at: Duration,
        source: Box<ExecError>,
    },
    UnknownInput {
        name: String,
        declared: Vec<Endpoint>,
    },
    AmbiguousInput {
        name: String,
    },
    MissingInputSchema {
        name: String,
    },
    InvalidInputValue {
        name: String,
        raw: String,
        schema: TypeSchema,
        message: String,
    },
    UnauthorizedInput {
        endpoint: Endpoint,
        capability: String,
    },
    Injection {
        endpoint: Endpoint,
        message: String,
    },
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Compile(message) => formatter.write_str(message),
            Self::Exec(error) => write!(formatter, "{error}"),
            Self::Observe { endpoint, source } => {
                write!(formatter, "cannot observe {endpoint}: {source}")
            }
            Self::Schedule {
                sequence,
                at,
                source,
            } => write!(
                formatter,
                "cannot schedule sequence `{sequence}` at {at}: {source}"
            ),
            Self::UnknownInput { name, declared } => write!(
                formatter,
                "unknown input `{name}`; declared inputs are {}",
                declared
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::AmbiguousInput { name } => {
                write!(
                    formatter,
                    "input name `{name}` is ambiguous; use a full endpoint"
                )
            }
            Self::MissingInputSchema { name } => {
                write!(formatter, "input `{name}` has no declared port schema")
            }
            Self::InvalidInputValue { name, message, .. } => {
                write!(formatter, "input `{name}`: {message}")
            }
            Self::UnauthorizedInput {
                endpoint,
                capability,
            } => write!(
                formatter,
                "input `{endpoint}` requires capability `{capability}`; pass `--capability {capability}`"
            ),
            Self::Injection { endpoint, message } => {
                write!(formatter, "input `{endpoint}` {message}")
            }
        }
    }
}

impl SessionError {
    pub(crate) fn exec(error: ExecError) -> Self {
        Self::Exec(Box::new(error))
    }
}

impl std::error::Error for SessionError {}

/// An embeddable simulation session for one compiled graph.
///
/// The session owns the [`Executor`] and compiled schedules, records a trace
/// after [`SimulationSession::start`], and enforces input capabilities. It
/// never sleeps, opens a device or prints.
pub struct SimulationSession {
    graph: Graph,
    registry: Registry,
    schedules: Vec<ScheduledAction>,
    capabilities: Vec<String>,
    executor: Executor,
    diagnostics_seen: usize,
    trace_seen: usize,
    /// Whether to observe every output and record a trace.
    recording: bool,
}

impl SimulationSession {
    /// Build a session from compiled output, including its scheduled actions.
    pub fn from_output(
        output: &CompileOutput,
        registry: &Registry,
        capabilities: &[String],
    ) -> Result<Self, SessionError> {
        let graph = output
            .graph
            .clone()
            .ok_or_else(|| SessionError::Compile("compiled output has no graph".to_owned()))?;
        Self::with_schedules(
            graph,
            registry,
            output.schedules.clone(),
            capabilities.to_vec(),
        )
    }

    /// Build a session from a pinned graph with no compiled schedules.
    pub fn from_graph(
        graph: Graph,
        registry: &Registry,
        capabilities: &[String],
    ) -> Result<Self, SessionError> {
        Self::with_schedules(graph, registry, Vec::new(), capabilities.to_vec())
    }

    /// Compile an in-memory project and build a session from it.
    pub fn from_project(
        project: &MemoryProject,
        registry: &Registry,
        modules: &[NativeModuleDescriptor],
        capabilities: &[String],
    ) -> Result<Self, SessionError> {
        let compiled = project
            .compile(registry, modules)
            .map_err(SessionError::Compile)?;
        Self::from_output(&compiled.output, registry, capabilities)
    }

    /// Build a session for a run with no end. It observes no outputs and
    /// records no trace, and [`SimulationSession::discard_records`] drops what
    /// the executor still keeps, so memory use does not grow with time.
    pub fn unrecorded(
        graph: Graph,
        registry: &Registry,
        schedules: Vec<ScheduledAction>,
        capabilities: &[String],
    ) -> Result<Self, SessionError> {
        Self::build(graph, registry, schedules, capabilities.to_vec(), false)
    }

    fn with_schedules(
        graph: Graph,
        registry: &Registry,
        schedules: Vec<ScheduledAction>,
        capabilities: Vec<String>,
    ) -> Result<Self, SessionError> {
        Self::build(graph, registry, schedules, capabilities, true)
    }

    fn build(
        graph: Graph,
        registry: &Registry,
        schedules: Vec<ScheduledAction>,
        capabilities: Vec<String>,
        recording: bool,
    ) -> Result<Self, SessionError> {
        let executor = build_executor(&graph, registry, recording)?;
        Ok(Self {
            graph,
            registry: registry.clone(),
            schedules,
            capabilities,
            executor,
            diagnostics_seen: 0,
            trace_seen: 0,
            recording,
        })
    }

    fn rebuild_executor(&self) -> Result<Executor, SessionError> {
        build_executor(&self.graph, &self.registry, self.recording)
    }

    /// Start the session at logical zero and schedule compiled actions.
    ///
    /// Trace recording starts here. The initial commit is reconstructible by
    /// replaying `start`, so it is not itself a trace entry.
    pub fn start(&mut self) -> Result<(), SessionError> {
        if self.recording {
            self.executor.start_recording();
        }
        self.executor.start().map_err(SessionError::exec)?;
        for schedule in &self.schedules {
            if let Err(source) = self
                .executor
                .schedule_action(schedule.action.clone(), schedule.at)
            {
                return Err(SessionError::Schedule {
                    sequence: schedule.sequence.clone(),
                    at: schedule.at,
                    source: Box::new(source),
                });
            }
        }
        Ok(())
    }

    /// Return the session to its pre-start state with the same graph, registry,
    /// schedules and capability grants.
    pub fn reset(&mut self) -> Result<(), SessionError> {
        let executor = self.rebuild_executor()?;
        self.executor = executor;
        self.diagnostics_seen = 0;
        self.trace_seen = 0;
        Ok(())
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn schedules(&self) -> &[ScheduledAction] {
        &self.schedules
    }

    pub fn current_instant(&self) -> i64 {
        self.executor.current_instant()
    }

    pub fn now(&self) -> Duration {
        self.executor.now()
    }

    pub fn next_clock_deadline_ns(&self) -> Option<i64> {
        self.executor.next_clock_deadline_ns()
    }

    /// When anything is next due without new input: a clock tick or a
    /// scheduled input or action.
    pub fn next_deadline_ns(&self) -> Option<i64> {
        self.executor.next_deadline_ns()
    }

    /// Forget the commits, observed changes and diagnostics recorded so far.
    pub fn discard_records(&mut self) {
        self.executor.take_commits();
        self.executor.take_history();
        self.executor.take_diagnostics();
        self.diagnostics_seen = 0;
    }

    pub fn tag(&self) -> Tag {
        self.executor.tag()
    }

    /// Committed values for every port that has one.
    pub fn committed_values(&self) -> BTreeMap<Endpoint, Value> {
        let mut values = BTreeMap::new();
        for operator in &self.graph.operators {
            for port in operator.outputs() {
                let endpoint = Endpoint::new(operator.id.clone(), &port.name);
                if let Some(value) = self.executor.latest(&endpoint) {
                    values.insert(endpoint, value.clone());
                }
            }
        }
        values
    }

    /// The current committed value of one port, if it has one.
    pub fn committed(&self, endpoint: &Endpoint) -> Option<&Value> {
        self.executor.latest(endpoint)
    }

    /// Every observed committed change recorded so far, in commit order.
    pub fn committed_history(&self) -> &[CommitRecord] {
        self.executor.commit_records()
    }

    /// Tags that committed, in order.
    pub fn commits(&self) -> &[Tag] {
        self.executor.commits()
    }

    /// Runtime diagnostics accumulated by the executor.
    pub fn diagnostics(&self) -> &[RuntimeDiagnostic] {
        self.executor.diagnostics()
    }

    /// The recorded trace, if recording has started.
    pub fn trace(&self) -> Option<Trace> {
        self.executor.trace()
    }

    /// Resolve an input name to its endpoint using the same exact-endpoint or
    /// unique-operator-name rules as the CLI.
    pub fn resolve_input(&self, name: &str) -> Result<Endpoint, SessionError> {
        let mut matches =
            self.graph.inputs.iter().filter(|endpoint| {
                endpoint.to_string() == name || endpoint.operator.as_str() == name
            });
        let Some(first) = matches.next() else {
            return Err(SessionError::UnknownInput {
                name: name.to_owned(),
                declared: self.graph.inputs.clone(),
            });
        };
        if matches.next().is_some() {
            return Err(SessionError::AmbiguousInput {
                name: name.to_owned(),
            });
        }
        Ok(first.clone())
    }

    /// Parse a textual input value against the declared port schema.
    pub fn parse_input(&self, name: &str, raw: &str) -> Result<(Endpoint, Value), SessionError> {
        let endpoint = self.resolve_input(name)?;
        let schema = self
            .graph
            .port(&endpoint)
            .map(|port| port.schema.clone())
            .ok_or_else(|| SessionError::MissingInputSchema {
                name: name.to_owned(),
            })?;
        let value =
            parse_input_value(&schema, raw).map_err(|message| SessionError::InvalidInputValue {
                name: name.to_owned(),
                raw: raw.to_owned(),
                schema: schema.clone(),
                message,
            })?;
        Ok((endpoint, value))
    }

    /// Inject a runtime value into an authorized input named by endpoint or
    /// unique source operator name.
    pub fn inject_input(&mut self, name: &str, value: Value) -> Result<(), SessionError> {
        let endpoint = self.resolve_input(name)?;
        self.inject_input_endpoint(&endpoint, value)
    }

    /// Parse and inject a textual input value into an authorized input.
    pub fn inject_raw_input(&mut self, name: &str, raw: &str) -> Result<(), SessionError> {
        let (endpoint, value) = self.parse_input(name, raw)?;
        self.inject_input_endpoint(&endpoint, value)
    }

    /// Inject a runtime value into a specific input endpoint after checking
    /// that every declared capability has been granted to this session.
    pub fn inject_input_endpoint(
        &mut self,
        endpoint: &Endpoint,
        value: Value,
    ) -> Result<(), SessionError> {
        self.authorize_input(endpoint)?;
        emit_value(&mut self.executor, endpoint, value).map_err(SessionError::exec)
    }

    fn authorize_input(&self, endpoint: &Endpoint) -> Result<(), SessionError> {
        let Some(operator) = self.graph.operator(&endpoint.operator) else {
            return Err(SessionError::Injection {
                endpoint: endpoint.clone(),
                message: "has no source operator".to_owned(),
            });
        };
        for capability in &operator.capabilities {
            if !self.capabilities.iter().any(|item| item == capability) {
                return Err(SessionError::UnauthorizedInput {
                    endpoint: endpoint.clone(),
                    capability: capability.clone(),
                });
            }
        }
        Ok(())
    }

    /// Advance logical time by `delta`, processing all due causes.
    pub fn advance_by(&mut self, delta: Duration) -> Result<Duration, SessionError> {
        self.executor
            .advance_by(delta)
            .map_err(SessionError::exec)?;
        Ok(self.executor.now())
    }

    /// Advance to an absolute logical instant, processing all due causes.
    pub fn advance_to(&mut self, at: Duration) -> Result<Duration, SessionError> {
        self.executor
            .advance_to(at.as_nanos())
            .map_err(SessionError::exec)?;
        Ok(self.executor.now())
    }

    /// Effects produced since the previous drain, in commit order.
    pub fn drain_effects(&mut self) -> Vec<EffectRecord> {
        self.executor.take_effects()
    }

    /// Diagnostics produced since the previous drain.
    pub fn drain_diagnostics(&mut self) -> Vec<RuntimeDiagnostic> {
        let diagnostics = self.executor.diagnostics();
        let start = self.diagnostics_seen.min(diagnostics.len());
        let drained = diagnostics[start..].to_vec();
        self.diagnostics_seen = diagnostics.len();
        drained
    }

    /// Trace entries recorded since the previous drain.
    pub fn drain_trace(&mut self) -> Vec<TraceEvent> {
        let Some(trace) = self.executor.trace() else {
            return Vec::new();
        };
        let start = self.trace_seen.min(trace.events.len());
        let drained = trace.events[start..].to_vec();
        self.trace_seen = trace.events.len();
        drained
    }
}

fn build_executor(
    graph: &Graph,
    registry: &Registry,
    observe: bool,
) -> Result<Executor, SessionError> {
    let mut executor = Executor::new(graph.clone(), registry).map_err(SessionError::exec)?;
    if !observe {
        return Ok(executor);
    }
    // The text frontend does not infer exports, so observe every output to
    // expose committed values without changing execution.
    for operator in &graph.operators {
        for port in operator.outputs() {
            let endpoint = Endpoint::new(operator.id.clone(), &port.name);
            executor
                .observe(&endpoint)
                .map_err(|source| SessionError::Observe {
                    endpoint,
                    source: Box::new(source),
                })?;
        }
    }
    Ok(executor)
}

fn parse_input_value(schema: &TypeSchema, raw: &str) -> Result<Value, String> {
    match element_schema(schema) {
        TypeSchema::Unit => {
            if raw == "()" || raw == "unit" {
                Ok(Value::Unit)
            } else {
                Err("expected `()` or `unit`".to_owned())
            }
        }
        TypeSchema::Bool => raw
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| "expected `true` or `false`".to_owned()),
        TypeSchema::I64 => raw
            .parse::<i64>()
            .map(Value::I64)
            .map_err(|_| "expected an integer".to_owned()),
        TypeSchema::F64 => raw
            .parse::<f64>()
            .map(Value::F64)
            .map_err(|_| "expected a floating-point number".to_owned()),
        TypeSchema::String => Ok(Value::String(raw.to_owned())),
        TypeSchema::Duration => parse_duration(raw)
            .map(Value::Duration)
            .ok_or_else(|| "expected a duration such as `100ms` or `1s`".to_owned()),
        other => Err(format!("input type `{other}` is not runnable")),
    }
}

fn parse_duration(raw: &str) -> Option<Duration> {
    let raw = raw.trim();
    let (number, factor) = if let Some(number) = raw.strip_suffix("ns") {
        (number, 1.0)
    } else if let Some(number) = raw.strip_suffix("us") {
        (number, 1_000.0)
    } else if let Some(number) = raw.strip_suffix("ms") {
        (number, 1_000_000.0)
    } else {
        (raw.strip_suffix('s')?, 1_000_000_000.0)
    };
    let value = number.trim().parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let nanos = value * factor;
    if nanos > i64::MAX as f64 {
        return None;
    }
    Some(Duration::from_nanos(nanos.round() as i64))
}

fn emit_value(exec: &mut Executor, endpoint: &Endpoint, value: Value) -> Result<(), ExecError> {
    match value {
        Value::Unit => exec.emit(endpoint, ()),
        Value::Bool(value) => exec.emit(endpoint, value),
        Value::I64(value) => exec.emit(endpoint, value),
        Value::F64(value) => exec.emit(endpoint, value),
        Value::String(value) => exec.emit(endpoint, value),
        Value::Duration(value) => exec.emit(endpoint, value),
    }
}
