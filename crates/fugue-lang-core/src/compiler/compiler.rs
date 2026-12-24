//! Resolver and v1 lowering from the source AST to the canonical graph.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{
    AssetRef, ClockDecl, ClockId, Consistency, Direction, Duration, Edge, EdgeId, Endpoint,
    ExecutionClass, Graph, Handler, HandlerAction, HandlerActionTarget, HandlerActionValue,
    HandlerBinding, HandlerId, HandlerStateVar, HandlerStep, ModuleName, NodeName, OperatorId,
    OperatorInstance, ParamMap, ParamValue, PortSchema, QueuePolicy, Severity, SourceSpan,
    Structure, StructureValue, Trigger, TypeSchema, Value,
};
use crate::sdk::Registry;
use crate::sdk::builder::{CLOCK_EVENT_KIND, CONSTANT_KIND, CORE_VERSION, PURE_KIND, SOURCE_KIND};

use crate::compiler::ast::{
    Arg, AssetDecl, BinaryOp, Binding, BindingKind, ClockDecl as AstClock, Connection,
    ConstructField, DeployStmt, ExpandDecl, Expr, FunctionDecl, HandlerDecl, HandlerStmt, Item,
    Literal, ModuleDecl, ModuleMember, ModulePortDirection, Program, RecordDecl, StructureDecl,
    TypeExpr, UnaryOp, UnsupportedDecl, UseDecl,
};
use crate::compiler::parser::parse_with_recovery;
use crate::compiler::source::{SourceMap, Span};

#[derive(Clone, Debug, PartialEq)]
pub struct CompileDiagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
    /// Source location in the main file or a package file, when known.
    pub location: Option<SourceSpan>,
}

impl CompileDiagnostic {
    fn error(code: &'static str, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            location: None,
        }
    }

    fn warning(code: &'static str, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            message: message.into(),
            span,
            location: None,
        }
    }

    fn with_location(mut self, location: Option<SourceSpan>) -> Self {
        self.location = location;
        self
    }
}

fn source_span_in(source_map: &SourceMap, span: Span) -> SourceSpan {
    let start = source_map.location(span.start);
    let end = source_map.location(span.end.max(span.start));
    SourceSpan {
        file: source_map.file.clone(),
        line: start.line,
        column: start.column,
        end_line: end.line,
        end_column: end.column,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConstructorKind {
    TimeSchedule,
}

/// One validator declared by a source package manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatorDeclaration {
    pub package: String,
    pub name: String,
    pub function: String,
    pub schema: Option<String>,
    pub asset: Option<String>,
    pub order: i64,
    /// Location of the `[[validators]]` entry in its manifest, when known.
    pub source: Option<SourceSpan>,
}

#[derive(Clone, Debug)]
struct PackageSourceFile {
    map: SourceMap,
    start: usize,
}

#[derive(Clone, Debug, Default)]
pub struct PackageRegistry {
    packages: BTreeSet<String>,
    constructors: BTreeMap<String, ConstructorKind>,
    source_modules: Vec<(String, ModuleDecl)>,
    source_records: Vec<(String, RecordDecl)>,
    pub(crate) sources: BTreeMap<String, std::sync::Arc<str>>,
    source_files: BTreeMap<String, Vec<PackageSourceFile>>,
    source_functions: Vec<(String, FunctionDecl)>,
    source_enums: Vec<(String, crate::compiler::ast::EnumDecl)>,
    source_consts: Vec<(String, crate::compiler::ast::ConstDecl)>,
    validators: Vec<ValidatorDeclaration>,
    revision: u64,
}

impl crate::pure::PureRegistry for PackageRegistry {
    fn sources(&self) -> &BTreeMap<String, std::sync::Arc<str>> {
        &self.sources
    }
    fn revision(&self) -> u64 {
        self.revision()
    }
    fn record_decls(&self) -> Vec<(String, crate::compiler::ast::RecordDecl)> {
        self.source_records.clone()
    }
    fn function_decls(&self) -> Vec<(String, crate::compiler::ast::FunctionDecl)> {
        self.source_functions.clone()
    }
    fn enum_decls(&self) -> Vec<(String, crate::compiler::ast::EnumDecl)> {
        self.source_enums.clone()
    }
    fn const_decls(&self) -> Vec<(String, crate::compiler::ast::ConstDecl)> {
        self.source_consts.clone()
    }
}

impl PackageRegistry {
    pub fn stdlib() -> Self {
        let mut registry = Self::default();
        registry.packages.insert("std".to_owned());
        registry.packages.insert("time".to_owned());
        registry
            .constructors
            .insert("time::Schedule".to_owned(), ConstructorKind::TimeSchedule);
        registry
    }

    pub fn register_package(&mut self, name: &str) {
        self.packages.insert(name.to_owned());
        self.revision = self.revision.wrapping_add(1);
    }

    /// Monotonic revision for source-derived caches. Registering a package
    /// replaces its source records, modules and pure functions and advances
    /// this value so derived function environments can be invalidated.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn register_source_package(
        &mut self,
        name: &str,
        source: &str,
    ) -> Result<(), crate::compiler::parser::ParseError> {
        let file = format!("{name}.fugue");
        self.register_source_package_files(name, &[(file, source.to_owned())])
    }

    /// Register a package whose source was read from one or more files.
    /// Offsets in parsed AST nodes stay relative to the combined source, and
    /// the stored layout maps them back to their logical file path.
    pub fn register_source_package_files(
        &mut self,
        name: &str,
        files: &[(String, String)],
    ) -> Result<(), crate::compiler::parser::ParseError> {
        let mut source = String::new();
        let mut layouts = Vec::with_capacity(files.len());
        for (file, text) in files {
            let start = source.len();
            source.push_str(text);
            source.push('\n');
            layouts.push(PackageSourceFile {
                map: SourceMap::new(file.clone(), text.clone()),
                start,
            });
        }
        let parsed = crate::compiler::parser::parse(&source)?;
        self.packages.insert(name.to_owned());
        self.revision = self.revision.wrapping_add(1);
        self.sources.insert(name.to_owned(), source.into());
        self.source_files.insert(name.to_owned(), layouts);
        self.source_modules.retain(|(package, _)| package != name);
        self.source_records.retain(|(package, _)| package != name);
        self.source_functions.retain(|(package, _)| package != name);
        self.source_enums.retain(|(package, _)| package != name);
        self.source_consts.retain(|(package, _)| package != name);
        self.validators
            .retain(|validator| validator.package != name);
        for item in parsed.items {
            match item {
                Item::Enum(declaration) => self.source_enums.push((name.to_owned(), declaration)),
                Item::Module(module) => self.source_modules.push((name.to_owned(), module)),
                Item::Record(record) => self.source_records.push((name.to_owned(), record)),
                Item::Function(function) => self.source_functions.push((name.to_owned(), function)),
                Item::Const(constant) => self.source_consts.push((name.to_owned(), constant)),
                _ => {}
            }
        }
        Ok(())
    }

    /// Resolve a byte span in a package's combined source to a source location.
    pub fn source_span(&self, package: &str, span: Span) -> Option<SourceSpan> {
        let files = self.source_files.get(package)?;
        let locate = |offset: usize| -> Option<(String, crate::compiler::source::Location)> {
            let file = files
                .iter()
                .rev()
                .find(|file| offset >= file.start)
                .or_else(|| files.first())?;
            let local = offset.saturating_sub(file.start).min(file.map.text.len());
            Some((file.map.file.clone(), file.map.location(local)))
        };
        let (file, start) = locate(span.start)?;
        let (_, end) = locate(span.end)?;
        Some(SourceSpan {
            file,
            line: start.line,
            column: start.column,
            end_line: end.line,
            end_column: end.column,
        })
    }

    pub fn has_package(&self, name: &str) -> bool {
        self.packages.contains(name)
    }

    fn modules_for(&self, package: &str) -> impl Iterator<Item = &ModuleDecl> {
        self.source_modules
            .iter()
            .filter(move |(module_package, _)| module_package == package)
            .map(|(_, module)| module)
    }

    fn records_for(&self, package: &str) -> impl Iterator<Item = &RecordDecl> {
        self.source_records
            .iter()
            .filter(move |(record_package, _)| record_package == package)
            .map(|(_, record)| record)
    }

    pub(crate) fn function_decls(&self) -> impl Iterator<Item = (&str, &FunctionDecl)> {
        self.source_functions
            .iter()
            .map(|(package, function)| (package.as_str(), function))
    }

    pub(crate) fn const_decls(
        &self,
    ) -> impl Iterator<Item = (&str, &crate::compiler::ast::ConstDecl)> {
        self.source_consts
            .iter()
            .map(|(package, constant)| (package.as_str(), constant))
    }

    /// Replace the validator declarations registered for one package.
    pub fn set_validators(&mut self, package: &str, validators: Vec<ValidatorDeclaration>) {
        self.validators
            .retain(|validator| validator.package != package);
        self.validators
            .extend(validators.into_iter().map(|mut validator| {
                validator.package = package.to_owned();
                validator
            }));
    }

    pub fn validators(&self) -> &[ValidatorDeclaration] {
        &self.validators
    }

    pub fn register_time_constructors(&mut self) {
        self.constructors
            .insert("time::Schedule".to_owned(), ConstructorKind::TimeSchedule);
    }

    fn constructor(&self, path: &str) -> Option<ConstructorKind> {
        self.constructors.get(path).copied()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledAsset {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub source: Option<SourceSpan>,
}

impl CompiledAsset {
    pub fn asset_ref(&self) -> AssetRef {
        AssetRef::new(self.kind.clone(), self.path.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledModule {
    pub name: String,
    pub parameters: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledAction {
    pub sequence: String,
    pub at: Duration,
    pub action: HandlerAction,
}

#[derive(Clone, Debug)]
pub struct CompileOutput {
    pub source_map: SourceMap,
    pub graph: Option<Graph>,
    pub diagnostics: Vec<CompileDiagnostic>,
    /// Assets referenced by the graph, in declaration order.
    pub assets: Vec<CompiledAsset>,
    /// Module declarations, in declaration order.
    pub modules: Vec<CompiledModule>,
    /// Deterministic sequence actions lowered to future input writes or
    /// effect plans.
    pub schedules: Vec<ScheduledAction>,
}

impl CompileOutput {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

pub fn compile(name: &str, source: &str, registry: &Registry) -> CompileOutput {
    compile_with_packages(name, source, registry, &PackageRegistry::stdlib())
}

pub fn compile_with_packages(
    name: &str,
    source: &str,
    registry: &Registry,
    packages: &PackageRegistry,
) -> CompileOutput {
    compile_source(
        name,
        SourceMap::new("<source>", source),
        source,
        registry,
        packages,
    )
}

pub fn compile_file(
    name: &str,
    file: impl Into<String>,
    source: &str,
    registry: &Registry,
) -> CompileOutput {
    compile_file_with_packages(name, file, source, registry, &PackageRegistry::stdlib())
}

pub fn compile_file_with_packages(
    name: &str,
    file: impl Into<String>,
    source: &str,
    registry: &Registry,
    packages: &PackageRegistry,
) -> CompileOutput {
    compile_source(
        name,
        SourceMap::new(file, source),
        source,
        registry,
        packages,
    )
}

fn compile_source(
    name: &str,
    source_map: SourceMap,
    source: &str,
    registry: &Registry,
    packages: &PackageRegistry,
) -> CompileOutput {
    let parsed = match parse_with_recovery(source) {
        Ok(parsed) => parsed,
        Err(error) => {
            let location = source_span_in(&source_map, error.span);
            return CompileOutput {
                source_map,
                graph: None,
                diagnostics: vec![
                    CompileDiagnostic::error(error.code, error.message, Some(error.span))
                        .with_location(Some(location)),
                ],
                assets: Vec::new(),
                modules: Vec::new(),
                schedules: Vec::new(),
            };
        }
    };
    if !parsed.errors.is_empty() {
        let diagnostics = parsed
            .errors
            .into_iter()
            .map(|error| {
                let location = source_span_in(&source_map, error.span);
                CompileDiagnostic::error(error.code, error.message, Some(error.span))
                    .with_location(Some(location))
            })
            .collect();
        return CompileOutput {
            source_map,
            graph: None,
            diagnostics,
            assets: Vec::new(),
            modules: Vec::new(),
            schedules: Vec::new(),
        };
    }
    compile_program(name, source_map, &parsed.program, registry, packages)
}

fn compile_program(
    name: &str,
    source_map: SourceMap,
    program: &Program,
    registry: &Registry,
    packages: &PackageRegistry,
) -> CompileOutput {
    let mut lowerer = Lowerer::new(name, registry, packages, source_map.clone());
    lowerer.lower_program(program);
    let mut diagnostics = lowerer.diagnostics;
    let assets = lowerer.assets;
    let modules = lowerer.modules;
    let schedules = lowerer.schedules;
    for error in lowerer.pure.check_package("__program") {
        let location = error.span.map(|span| source_span_in(&source_map, span));
        diagnostics.push(
            CompileDiagnostic::error(
                error.code,
                match error.function {
                    Some(function) => format!("{} in `{function}`", error.message),
                    None => error.message,
                },
                error.span,
            )
            .with_location(location),
        );
    }
    let mut checked_packages = BTreeSet::new();
    for item in &program.items {
        let Item::Import(import) = item else {
            continue;
        };
        let Some(package) = import.path.first() else {
            continue;
        };
        if !checked_packages.insert(package.clone()) || !packages.has_package(package) {
            continue;
        }
        let mut package_env = crate::compiler::pure::FunctionEnv::new(packages);
        for function in registry.pure_functions() {
            package_env.add_native(function.clone());
        }
        for error in package_env.check_package(package) {
            let location = error
                .span
                .and_then(|span| packages.source_span(package, span));
            diagnostics.push(
                CompileDiagnostic::error(
                    error.code,
                    match &error.function {
                        Some(function) => format!("{} in `{function}`", error.message),
                        None => error.message,
                    },
                    error.span,
                )
                .with_location(location),
            );
        }
    }
    let graph = if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        None
    } else {
        let report = crate::ir::validate(&lowerer.graph);
        diagnostics.extend(
            report
                .diagnostics
                .iter()
                .map(|diagnostic| CompileDiagnostic {
                    severity: diagnostic.severity,
                    code: diagnostic.code,
                    message: diagnostic.message.clone(),
                    span: None,
                    location: diagnostic.source.clone(),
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
        modules,
        schedules,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Symbol {
    endpoint: Endpoint,
    schema: TypeSchema,
}

#[derive(Clone, Debug)]
enum ElabType {
    Scalar(TypeSchema),
    Action,
    Asset(String),
    Record(String),
    List(Box<ElabType>),
    Option(Box<ElabType>),
}

#[derive(Clone, Debug)]
enum ElabValue {
    Scalar(Value),
    Action(Vec<HandlerAction>),
    Asset(AssetRef),
    Record { fields: BTreeMap<String, ElabValue> },
    List(Vec<ElabValue>),
    Option(Option<Box<ElabValue>>),
}

struct CallOptions<'a> {
    piped: Option<Symbol>,
    placement: Option<&'a str>,
    allow_effect: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionSite {
    Sequence,
    Handler,
}

impl ActionSite {
    fn label(self) -> &'static str {
        match self {
            ActionSite::Sequence => "sequence",
            ActionSite::Handler => "handler",
        }
    }

    fn action_code(self) -> &'static str {
        match self {
            ActionSite::Sequence => "E_SEQUENCE_ACTION",
            ActionSite::Handler => "E_HANDLER_ACTION",
        }
    }

    fn unsupported_code(self) -> &'static str {
        match self {
            ActionSite::Sequence => "E_UNSUPPORTED_SEQUENCE_ACTION",
            ActionSite::Handler => "E_UNSUPPORTED_HANDLER_ACTION",
        }
    }

    fn target_code(self) -> &'static str {
        match self {
            ActionSite::Sequence => "E_SEQUENCE_TARGET",
            ActionSite::Handler => "E_HANDLER_TARGET",
        }
    }

    fn value_code(self) -> &'static str {
        match self {
            ActionSite::Sequence => "E_UNSUPPORTED_SEQUENCE_VALUE",
            ActionSite::Handler => "E_UNSUPPORTED_HANDLER_VALUE",
        }
    }
}

#[derive(Clone, Debug)]
struct ModuleStateInfo {
    id: String,
    ty: crate::compiler::pure::PureType,
}

struct Lowerer<'r> {
    registry: &'r Registry,
    packages: &'r PackageRegistry,
    source_map: SourceMap,
    current_package: Option<String>,
    module_packages: BTreeMap<String, String>,
    pure: crate::compiler::pure::FunctionEnv,
    pure_names: BTreeSet<String>,
    graph: Graph,
    symbols: BTreeMap<String, Symbol>,
    nodes: BTreeSet<String>,
    clocks: BTreeSet<ClockId>,
    diagnostics: Vec<CompileDiagnostic>,
    assets: Vec<CompiledAsset>,
    asset_names: BTreeSet<String>,
    modules: Vec<CompiledModule>,
    module_names: BTreeSet<String>,
    module_decls: BTreeMap<String, ModuleDecl>,
    records: BTreeMap<String, RecordDecl>,
    use_aliases: BTreeMap<String, String>,
    schedules: Vec<ScheduledAction>,
    scope_prefix: String,
    schedule_scope: Option<String>,
    constants: BTreeMap<String, Value>,
    elab_values: BTreeMap<String, ElabValue>,
    module_values: BTreeMap<String, ElabValue>,
    module_pure_params: BTreeMap<String, (crate::pure::PureType, crate::pure::PureValue)>,
    expand_values: BTreeMap<String, ElabValue>,
    const_values: BTreeMap<String, ElabValue>,
    next_edge: u64,
    next_generated: u64,
    next_handler: u64,
    handler_locals: Option<BTreeMap<String, crate::compiler::pure::PureType>>,
    module_states: BTreeMap<String, ModuleStateInfo>,
}

impl<'r> Lowerer<'r> {
    fn new(
        name: &str,
        registry: &'r Registry,
        packages: &'r PackageRegistry,
        source_map: SourceMap,
    ) -> Self {
        Self {
            registry,
            packages,
            source_map,
            current_package: None,
            module_packages: BTreeMap::new(),
            graph: {
                let mut graph = Graph::new(name);
                for module in registry.modules() {
                    graph
                        .native_modules
                        .push(crate::ir::NativeModuleRequirement {
                            name: module.name.clone(),
                            version: module.version.clone(),
                            interface_digest: module.interface_digest,
                        });
                }
                graph
            },
            pure: {
                let mut env = crate::compiler::pure::FunctionEnv::new(packages);
                for function in registry.pure_functions() {
                    env.add_native(function.clone());
                }
                env
            },
            pure_names: BTreeSet::new(),
            symbols: BTreeMap::new(),
            nodes: BTreeSet::new(),
            clocks: BTreeSet::new(),
            diagnostics: Vec::new(),
            assets: Vec::new(),
            asset_names: BTreeSet::new(),
            modules: Vec::new(),
            module_names: BTreeSet::new(),
            module_decls: BTreeMap::new(),
            records: BTreeMap::new(),
            use_aliases: BTreeMap::new(),
            schedules: Vec::new(),
            scope_prefix: String::new(),
            schedule_scope: None,
            constants: BTreeMap::new(),
            elab_values: BTreeMap::new(),
            module_values: BTreeMap::new(),
            module_pure_params: BTreeMap::new(),
            expand_values: BTreeMap::new(),
            const_values: BTreeMap::new(),
            next_edge: 1,
            next_generated: 1,
            next_handler: 1,
            handler_locals: None,
            module_states: BTreeMap::new(),
        }
    }

    fn lower_program(&mut self, program: &Program) {
        if program.items.iter().any(|item| {
            matches!(
                item,
                Item::Function(_) | Item::Record(_) | Item::Enum(_) | Item::Const(_)
            )
        }) {
            let mut local = self.packages.clone();
            for item in &program.items {
                match item {
                    Item::Function(f) => {
                        self.pure_names.insert(f.name.clone());
                        local.source_functions.push(("__program".into(), f.clone()));
                    }
                    Item::Record(r) => local.source_records.push(("__program".into(), r.clone())),
                    Item::Enum(e) => local.source_enums.push(("__program".into(), e.clone())),
                    Item::Const(c) => local.source_consts.push(("__program".into(), c.clone())),
                    _ => {}
                }
            }
            self.pure = crate::compiler::pure::FunctionEnv::new(&local);
            for function in self.registry.pure_functions() {
                self.pure.add_native(function.clone());
            }
        }

        for item in &program.items {
            if let Item::Node(node) = item {
                self.add_node(&node.name, node.span);
            }
        }
        for item in &program.items {
            if let Item::Record(record) = item {
                self.add_record(record, None);
            }
        }
        for item in &program.items {
            if let Item::Asset(asset) = item {
                self.lower_asset(asset);
            }
        }
        for item in &program.items {
            match item {
                Item::Import(import) => {
                    let package = import.path.first().cloned().unwrap_or_default();
                    if !self.packages.has_package(&package) {
                        self.error(
                            "E_UNKNOWN_PACKAGE",
                            format!("package `{package}` is not registered"),
                            import.span,
                        );
                        continue;
                    }
                    for (owner, f) in self.packages.function_decls() {
                        if package == owner {
                            self.pure_names.insert(format!("{owner}::{}", f.name));
                        }
                    }
                    for package_module in self
                        .packages
                        .modules_for(&package)
                        .cloned()
                        .collect::<Vec<_>>()
                    {
                        let name = format!("{package}::{}", package_module.name);
                        self.module_decls
                            .entry(name.clone())
                            .or_insert(package_module);
                        self.module_packages.insert(name, package.clone());
                    }
                    for record in self
                        .packages
                        .records_for(&package)
                        .cloned()
                        .collect::<Vec<_>>()
                    {
                        self.add_record(&record, Some(&package));
                    }
                    let package_consts = self
                        .packages
                        .const_decls()
                        .filter(|(owner, _)| *owner == package)
                        .map(|(_, constant)| constant.clone())
                        .collect::<Vec<_>>();
                    for constant in package_consts {
                        self.register_const_value(&package, &constant);
                    }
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
                        self.graph.modules.push(crate::ir::ModuleRequirement {
                            module,
                            version: "0.3".to_owned(),
                        });
                    }
                }
                Item::Node(_) => {}
                Item::Record(_) => {}
                Item::Const(constant) => {
                    let package = self
                        .current_package
                        .clone()
                        .unwrap_or_else(|| "__program".to_owned());
                    self.register_const_value(&package, constant);
                }
                Item::Use(use_decl) => self.lower_use(use_decl),
                Item::Clock(clock) => self.lower_clock(clock),
                Item::Binding(binding) => self.lower_binding(binding),
                Item::Connection(connection) => self.lower_connection(connection),
                Item::Handler(handler) => self.lower_handler(handler),
                Item::Deploy(statements) => {
                    for statement in statements {
                        self.lower_deploy(statement);
                    }
                }
                Item::Asset(_) => {}
                Item::Module(module) => self.lower_module(module),
                Item::Function(_) => {}
                Item::Test(_) => {}
                Item::Enum(_) => {}
                Item::Structure(_) => {}
                Item::Unsupported(unsupported) => self.unsupported_decl(unsupported),
            }
        }
        for item in &program.items {
            if let Item::Structure(structure) = item {
                self.lower_structure(structure);
            }
        }
    }

    fn register_const_value(&mut self, package: &str, constant: &crate::compiler::ast::ConstDecl) {
        let outer_package = self.current_package.replace(package.to_owned());
        let value = self
            .elab_type(&constant.ty)
            .and_then(|ty| self.elab_value(&ty, &constant.expr, constant.span));
        self.current_package = outer_package;
        if let Some(value) = value {
            self.const_values
                .insert(format!("{}::{}", package, constant.name), value);
        }
    }

    fn lookup_const_elab(&self, segments: &[String]) -> Option<&ElabValue> {
        match segments {
            [name] => {
                let package = self.current_package.as_deref().unwrap_or("__program");
                self.const_values
                    .get(&format!("{package}::{name}"))
                    .or_else(|| self.const_values.get(name))
            }
            [package, name] => self.const_values.get(&format!("{package}::{name}")),
            _ => None,
        }
    }

    fn lower_structure(&mut self, structure: &StructureDecl) {
        let Some(ty) = self.elab_type(&structure.ty) else {
            return;
        };
        let Some(value) = self.elab_value(&ty, &structure.expr, structure.span) else {
            return;
        };
        let Some(value) = structure_value(value, structure.span, self) else {
            return;
        };
        let TypeExpr::Path { path, .. } = &structure.ty;
        let schema = path.join("::");
        if self
            .graph
            .structures
            .iter()
            .any(|item| item.id == structure.name)
        {
            self.error(
                "E_DUPLICATE_STRUCTURE",
                format!("structure `{}` is declared twice", structure.name),
                structure.span,
            );
            return;
        }
        self.graph.structures.push(Structure {
            id: structure.name.clone(),
            schema,
            value,
        });
        self.graph
            .sources
            .structures
            .insert(structure.name.clone(), self.source_span(structure.span));
    }

    fn add_record(&mut self, record: &RecordDecl, package: Option<&str>) {
        let full = package
            .map(|package| format!("{package}::{}", record.name))
            .unwrap_or_else(|| record.name.clone());
        if let Some(existing) = self.records.get(&full)
            && existing != record
        {
            self.error(
                "E_DUPLICATE_RECORD",
                format!("record `{full}` is declared twice"),
                record.span,
            );
            return;
        }
        self.records.insert(full, record.clone());
        self.records
            .entry(record.name.clone())
            .or_insert_with(|| record.clone());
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
            id: id.clone(),
            kind,
            period,
            domain,
        });
        self.graph
            .sources
            .clocks
            .insert(id, self.source_span(clock.span));
    }

    fn lower_action_items(
        &mut self,
        site: ActionSite,
        expr: &Expr,
        span: Span,
        payload: Option<(&str, &TypeSchema)>,
    ) -> Vec<HandlerAction> {
        if let Expr::Path { segments, .. } = expr
            && segments.len() == 1
            && let Some(ElabValue::Action(actions)) = self.elab_values.get(&segments[0])
        {
            return actions.clone();
        }
        if let Expr::Action { statements, .. } = expr {
            let statements = statements.clone();
            return statements
                .iter()
                .filter_map(|statement| {
                    self.lower_action(site, &statement.expr, statement.span, payload)
                })
                .collect();
        }
        if let Expr::Path { segments, .. } = expr
            && segments.len() == 2
            && let Some(ElabValue::Record { fields, .. }) = self.expand_values.get(&segments[0])
            && let Some(ElabValue::Action(actions)) = fields.get(&segments[1])
        {
            return actions.clone();
        }
        self.lower_action(site, expr, span, payload)
            .into_iter()
            .collect()
    }

    fn lower_action(
        &mut self,
        site: ActionSite,
        expr: &Expr,
        span: Span,
        payload: Option<(&str, &TypeSchema)>,
    ) -> Option<HandlerAction> {
        let label = site.label();
        let Expr::Call { callee, args, span } = expr else {
            self.error(
                site.action_code(),
                format!("v1 {label} actions must be calls"),
                span,
            );
            return None;
        };
        let Expr::Path { segments, .. } = callee.as_ref() else {
            self.error(
                site.action_code(),
                format!("the {label} action target must be a path"),
                callee.span(),
            );
            return None;
        };

        let builtin_path = self.apply_use_path(&segments.join("::"));
        if builtin_path == "time::schedule_after" {
            if args.len() != 2 {
                self.error(
                    "E_ACTION_ARGUMENT",
                    "`time::schedule_after` takes `delay` and `action`",
                    *span,
                );
                return None;
            }
            let delay_arg = args
                .iter()
                .find(|arg| arg.name.as_deref() == Some("delay"))
                .or_else(|| args.first())?;
            let action_arg = args
                .iter()
                .find(|arg| arg.name.as_deref() == Some("action"))
                .or_else(|| args.get(1))?;
            let delay = self.duration_argument(&delay_arg.value, delay_arg.span)?;
            let actions =
                self.lower_action_items(site, &action_arg.value, action_arg.span, payload);
            let scope = self
                .schedule_scope
                .clone()
                .unwrap_or_else(|| "global".to_owned());
            return Some(HandlerAction {
                target: HandlerActionTarget::Schedule {
                    scope,
                    delay,
                    actions,
                },
                arguments: Vec::new(),
            });
        }
        if builtin_path == "time::cancel_scope" {
            if !args.is_empty() {
                self.error(
                    "E_ACTION_ARGUMENT",
                    "`time::cancel_scope` takes no arguments",
                    *span,
                );
                return None;
            }
            let scope = self
                .schedule_scope
                .clone()
                .unwrap_or_else(|| "global".to_owned());
            return Some(HandlerAction {
                target: HandlerActionTarget::CancelScope { scope },
                arguments: Vec::new(),
            });
        }
        if segments.len() >= 2 && segments.last().map(String::as_str) == Some("emit") {
            let target = segments[..segments.len() - 1].join(".");
            if let Some(state) = self.module_states.get(&target).cloned() {
                if args.len() != 1 {
                    self.error(
                        site.action_code(),
                        "`emit` takes exactly one value argument",
                        *span,
                    );
                    return None;
                }
                let arg = &args[0];
                if arg.name.as_deref().is_some_and(|name| name != "value") {
                    self.error(
                        site.action_code(),
                        "`emit` accepts only the named argument `value`",
                        arg.span,
                    );
                    return None;
                }
                if site != ActionSite::Handler || self.handler_locals.is_none() {
                    self.error(
                        site.action_code(),
                        "module state can only be updated by module handlers",
                        *span,
                    );
                    return None;
                }
                let locals = self.handler_locals.clone().unwrap_or_default();
                let transformed = self.transform_handler_expr(&arg.value, &locals);
                return match self.pure.check_expression(
                    "__handler",
                    "handler",
                    locals,
                    &transformed,
                    Some(&state.ty),
                ) {
                    Ok(checked) => {
                        self.add_pure_expression(&checked);
                        return Some(HandlerAction {
                            target: HandlerActionTarget::State { state: state.id },
                            arguments: vec![(
                                "value".to_owned(),
                                HandlerActionValue::Expression(checked),
                            )],
                        });
                    }
                    Err(error) => {
                        self.error(error.code, error.message, error.span.unwrap_or(arg.span));
                        None
                    }
                };
            }
            let endpoint = self
                .graph
                .inputs
                .iter()
                .find(|endpoint| {
                    endpoint.to_string() == target || endpoint.operator.as_str() == target
                })
                .cloned()
                .or_else(|| {
                    let symbol = self.symbols.get(&target)?;
                    self.graph
                        .is_input(&symbol.endpoint)
                        .then(|| symbol.endpoint.clone())
                });
            if let Some(endpoint) = endpoint {
                if args.len() != 1 {
                    self.error(
                        site.action_code(),
                        "`emit` takes exactly one value argument",
                        *span,
                    );
                    return None;
                }
                let arg = &args[0];
                if arg.name.as_deref().is_some_and(|name| name != "value") {
                    self.error(
                        site.action_code(),
                        "`emit` accepts only the named argument `value`",
                        arg.span,
                    );
                    return None;
                }
                let (value, offered, value_span) =
                    self.lower_action_value(site, &arg.value, arg.span, payload)?;
                let schema = self.graph.port(&endpoint).map(|port| port.schema.clone());
                let Some(schema) = schema else {
                    self.error(
                        site.target_code(),
                        format!("input `{endpoint}` has no schema"),
                        *span,
                    );
                    return None;
                };
                let Some(payload_schema) = schema_payload(&schema) else {
                    self.error(
                        site.target_code(),
                        format!("input `{endpoint}` is not a Signal<T> or Event<T>"),
                        *span,
                    );
                    return None;
                };
                if !payload_schema.is_compatible_with(&offered) {
                    self.error(
                        "E_TYPE_MISMATCH",
                        format!("{label} value is {offered} but input expects {payload_schema}"),
                        value_span,
                    );
                    return None;
                }
                return Some(HandlerAction {
                    target: HandlerActionTarget::Input { endpoint },
                    arguments: vec![("value".to_owned(), value)],
                });
            }
        }

        if segments.len() < 2 {
            self.error(
                site.unsupported_code(),
                format!(
                    "v1 {label} actions support `<input>.emit(value)` or                      `<operator>.<action>(...)`"
                ),
                callee.span(),
            );
            return None;
        }
        let target = &segments[0];
        let action_name = segments[1..].join(".");
        let Some(instance) = self.graph.operator(&OperatorId::new(target)).cloned() else {
            self.error(
                site.target_code(),
                format!("{label} action target `{target}` is not a declared operator"),
                *span,
            );
            return None;
        };
        let descriptor = match self
            .registry
            .resolve(&instance.kind, Some(&instance.version))
        {
            Ok(descriptor) => descriptor,
            Err(error) => {
                self.error(
                    "E_UNKNOWN_ACTION",
                    format!(
                        "cannot resolve actions for operator `{target}` (`{}`): {error}",
                        instance.kind
                    ),
                    callee.span(),
                );
                return None;
            }
        };
        let Some(action) = descriptor
            .actions
            .iter()
            .find(|action| action.name == action_name)
            .cloned()
        else {
            self.error(
                "E_UNKNOWN_ACTION",
                format!(
                    "operator `{target}` (`{}`) has no action `{action_name}`",
                    instance.kind
                ),
                callee.span(),
            );
            return None;
        };
        let mut arguments = Vec::new();
        let mut seen = BTreeSet::new();
        let mut positional = 0usize;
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
            let parameter = if let Some(name) = &arg.name {
                let Some(parameter) = action
                    .parameters
                    .iter()
                    .find(|parameter| &parameter.name == name)
                else {
                    self.error(
                        "E_UNKNOWN_ACTION_ARGUMENT",
                        format!("action `{target}.{action_name}` has no parameter `{name}`"),
                        arg.span,
                    );
                    continue;
                };
                parameter
            } else {
                let Some(parameter) = action.parameters.get(positional) else {
                    self.error(
                        "E_ACTION_ARGUMENT",
                        format!("action `{target}.{action_name}` has too many arguments"),
                        arg.span,
                    );
                    continue;
                };
                positional += 1;
                parameter
            };
            if !seen.insert(parameter.name.clone()) {
                self.error(
                    "E_DUPLICATE_ACTION_ARGUMENT",
                    format!("action argument `{}` is repeated", parameter.name),
                    arg.span,
                );
                continue;
            }
            let (value, offered, value_span) =
                self.lower_action_value(site, &arg.value, arg.span, payload)?;
            if !parameter.schema.is_compatible_with(&offered) {
                self.error(
                    "E_TYPE_MISMATCH",
                    format!(
                        "action parameter `{}` expects {} but value is {offered}",
                        parameter.name, parameter.schema
                    ),
                    value_span,
                );
                continue;
            }
            arguments.push((parameter.name.clone(), value));
        }
        for parameter in &action.parameters {
            if !seen.contains(&parameter.name) {
                self.error(
                    "E_ACTION_ARGUMENT",
                    format!(
                        "action `{target}.{action_name}` requires parameter `{}`",
                        parameter.name
                    ),
                    callee.span(),
                );
            }
        }
        Some(HandlerAction {
            target: HandlerActionTarget::Effect {
                operator: instance.id.clone(),
                action: action.name.clone(),
                label: action.label.clone(),
                fixed: action.fixed.clone(),
            },
            arguments,
        })
    }

    fn lower_action_value(
        &mut self,
        site: ActionSite,
        expr: &Expr,
        span: Span,
        payload: Option<(&str, &TypeSchema)>,
    ) -> Option<(HandlerActionValue, TypeSchema, Span)> {
        if let Some((payload_name, payload_schema)) = payload
            && let Expr::Path {
                segments,
                span: path_span,
                ..
            } = expr
            && segments.len() == 1
            && segments[0] == payload_name
        {
            return Some((
                HandlerActionValue::EventPayload,
                (*payload_schema).clone(),
                *path_span,
            ));
        }
        let handled_locals = if site == ActionSite::Handler {
            self.handler_locals.clone()
        } else {
            None
        };
        if let Some(locals) = handled_locals {
            let uses_local = expression_uses_local(expr, &locals);
            if !uses_local
                && !expression_contains_call(expr)
                && let Some((value, value_span)) = self.constant_value(expr)
            {
                let schema = value.schema();
                return Some((HandlerActionValue::Constant(value), schema, value_span));
            }
            let transformed = self.transform_handler_expr(expr, &locals);
            return match self.pure.check_expression(
                "__handler",
                "handler",
                locals,
                &transformed,
                None,
            ) {
                Ok(checked) => {
                    let Some(schema) = schema_from_pure_type(&checked.ty) else {
                        self.error(
                            "E_PURE_TYPE",
                            format!(
                                "handler action values must be scalar, found {}",
                                checked.ty.name()
                            ),
                            expr.span(),
                        );
                        return None;
                    };
                    self.add_pure_expression(&checked);
                    Some((HandlerActionValue::Expression(checked), schema, expr.span()))
                }
                Err(error) => {
                    self.error(error.code, error.message, error.span.unwrap_or(expr.span()));
                    None
                }
            };
        }
        let Some((value, value_span)) = self.constant_value(expr) else {
            self.error(
                site.value_code(),
                match site {
                    ActionSite::Sequence => "sequence values must be constants in v1",
                    ActionSite::Handler => {
                        "handler values must be constants or the event payload in v1"
                    }
                },
                span,
            );
            return None;
        };
        let schema = value.schema();
        Some((HandlerActionValue::Constant(value), schema, value_span))
    }

    fn split_priority(&mut self, args: &[Arg], span: Span) -> Option<(i64, Vec<Arg>)> {
        let mut priority = 0i64;
        let mut rest = Vec::new();
        for arg in args {
            if arg.name.as_deref() == Some("priority") {
                match self.constant_value(&arg.value) {
                    Some((Value::I64(value), _)) => priority = value,
                    Some((Value::F64(value), _))
                        if value.fract() == 0.0
                            && value >= i64::MIN as f64
                            && value <= i64::MAX as f64 =>
                    {
                        priority = value as i64;
                    }
                    _ => {
                        self.error(
                            "E_EVENT_PRIORITY",
                            "`priority` must be an integer constant",
                            arg.span,
                        );
                        return None;
                    }
                }
            } else {
                rest.push(arg.clone());
            }
        }
        let _ = span;
        Some((priority, rest))
    }

    fn expression_references_runtime(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Path { segments, .. } => segments
                .first()
                .is_some_and(|name| self.symbols.contains_key(name)),
            Expr::Literal { .. } | Expr::Action { .. } => false,
            Expr::Call { args, .. } => args
                .iter()
                .any(|arg| self.expression_references_runtime(&arg.value)),
            Expr::Unary { value, .. } => self.expression_references_runtime(value),
            Expr::Binary { left, right, .. } => {
                self.expression_references_runtime(left)
                    || self.expression_references_runtime(right)
            }
            Expr::Tuple { values, .. } | Expr::List { values, .. } => values
                .iter()
                .any(|value| self.expression_references_runtime(value)),
            Expr::Construct { fields, .. } => fields
                .iter()
                .any(|field| self.expression_references_runtime(&field.value)),
            Expr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.expression_references_runtime(condition)
                    || self.expression_references_runtime(then_branch)
                    || self.expression_references_runtime(else_branch)
            }
            Expr::Block {
                bindings, result, ..
            } => {
                bindings
                    .iter()
                    .any(|binding| self.expression_references_runtime(&binding.value))
                    || self.expression_references_runtime(result)
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.expression_references_runtime(scrutinee)
                    || arms
                        .iter()
                        .any(|arm| self.expression_references_runtime(&arm.body))
            }
        }
    }

    fn lower_pure_lift(
        &mut self,
        path: &str,
        expr: &Expr,
        id: &OperatorId,
        placement: Option<&str>,
        span: Span,
    ) -> Option<Symbol> {
        let Expr::Call { args, .. } = expr else {
            return None;
        };
        if let Some(node) = placement
            && !self.nodes.contains(node)
        {
            self.error(
                "E_UNKNOWN_NODE",
                format!("placement names undeclared node `{node}`"),
                span,
            );
            return None;
        }
        let (package, name) = path.rsplit_once("::").unwrap_or(("__program", path));
        let checked = match self.pure.check_export(package, name) {
            Ok(checked) => checked,
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(span));
                return None;
            }
        };
        if args.len() != checked.params.len() {
            self.error(
                "E_PURE_CALL",
                format!(
                    "function `{path}` expects {} arguments, got {}",
                    checked.params.len(),
                    args.len()
                ),
                span,
            );
            return None;
        }
        let Some(return_schema) = schema_from_pure_type(&checked.return_type) else {
            self.error(
                "E_PURE_TYPE",
                format!(
                    "lifted function `{path}` must return a scalar signal element, found {}",
                    checked.return_type.name()
                ),
                span,
            );
            return None;
        };
        let mut ports = Vec::new();
        for (param_name, param_type) in &checked.params {
            let Some(element) = schema_from_pure_type(param_type) else {
                self.error(
                    "E_PURE_TYPE",
                    format!(
                        "lifted function `{path}` parameter `{param_name}` must be scalar, found {}",
                        param_type.name()
                    ),
                    span,
                );
                return None;
            };
            ports.push(PortSchema {
                name: param_name.clone(),
                direction: Direction::Input,
                schema: TypeSchema::Signal(Box::new(element)),
            });
        }
        ports.push(PortSchema::output(
            "out",
            TypeSchema::Signal(Box::new(return_schema.clone())),
        ));
        let key = format!("{}::{}", checked.package, checked.name);
        match self.pure.closure([key.clone()]) {
            Ok(functions) => {
                for function in &functions {
                    if !self.graph.pure_functions.iter().any(|existing| {
                        existing.package == function.package && existing.name == function.name
                    }) {
                        self.graph.pure_functions.push(function.clone());
                    }
                }
                match self.pure.required_natives_for_functions(&functions) {
                    Ok(requirements) => {
                        if let Some(host_only) = requirements
                            .iter()
                            .find(|requirement| !requirement.reactive)
                        {
                            self.error(
                                "E_NATIVE_REACTIVE",
                                format!(
                                    "native function `{}` is host-only and cannot be used in a lifted operator",
                                    host_only.name
                                ),
                                span,
                            );
                            return None;
                        }
                        self.add_native_requirements(requirements);
                    }
                    Err(error) => {
                        self.error(error.code, error.message, error.span.unwrap_or(span));
                        return None;
                    }
                }
            }
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(span));
                return None;
            }
        }
        if !self
            .graph
            .pure_functions
            .iter()
            .any(|f| format!("{}::{}", f.package, f.name) == key)
        {
            self.error(
                "E_PURE_UNKNOWN",
                format!("lifted function `{path}` has no checked body to attach"),
                span,
            );
            return None;
        }
        self.graph.operators.push(OperatorInstance {
            id: id.clone(),
            kind: PURE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new().with("function", key),
            ports: ports.clone(),
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: placement.map(NodeName::new),
            externally_driven: false,
            label: None,
            source: Some(self.source_span(span)),
        });
        for (arg, port) in args.iter().zip(ports.iter()) {
            if arg.name.is_some() {
                self.error(
                    "E_PURE_CALL",
                    "pure function calls use positional arguments only",
                    arg.span,
                );
                continue;
            }
            let Some(source) = self.lower_expr(&arg.value) else {
                continue;
            };
            self.connect_argument(id, port, source, arg.span);
        }
        Some(Symbol {
            endpoint: Endpoint::new(id.clone(), "out"),
            schema: TypeSchema::Signal(Box::new(return_schema)),
        })
    }

    fn lower_host_event(
        &mut self,
        name: &str,
        args: &[Arg],
        placement: Option<&str>,
        schema: TypeSchema,
        span: Span,
    ) -> Option<Symbol> {
        for arg in args {
            if arg.name.as_deref() != Some("priority") {
                self.error(
                    "E_EVENT_ARGUMENT",
                    "`host::event` accepts only the named argument `priority`",
                    arg.span,
                );
                return None;
            }
        }
        let priority = {
            let mut value = 0i64;
            for arg in args {
                if arg.name.as_deref() != Some("priority") {
                    continue;
                }
                match self.constant_value(&arg.value) {
                    Some((Value::I64(number), _)) => value = number,
                    Some((Value::F64(number), _))
                        if number.fract() == 0.0
                            && number >= i64::MIN as f64
                            && number <= i64::MAX as f64 =>
                    {
                        value = number as i64;
                    }
                    _ => {
                        self.error(
                            "E_EVENT_PRIORITY",
                            "`priority` must be an integer constant",
                            arg.span,
                        );
                        return None;
                    }
                }
            }
            value
        };
        if let Some(node) = placement
            && !self.nodes.contains(node)
        {
            self.error(
                "E_UNKNOWN_NODE",
                format!("placement names undeclared node `{node}`"),
                span,
            );
            return None;
        }
        let id = OperatorId::new(name);
        let endpoint = Endpoint::new(id.clone(), "out");
        self.graph.operators.push(OperatorInstance {
            id,
            kind: SOURCE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new().with("priority", priority),
            ports: vec![PortSchema::output("out", schema.clone())],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: placement.map(NodeName::new),
            externally_driven: true,
            label: None,
            source: Some(self.source_span(span)),
        });
        self.graph.inputs.push(endpoint.clone());
        Some(Symbol { endpoint, schema })
    }

    fn lower_time_every(
        &mut self,
        name: &str,
        args: &[Arg],
        placement: Option<&str>,
        span: Span,
    ) -> Option<Symbol> {
        let (priority, args) = self.split_priority(args, span)?;
        if args.len() != 1 {
            self.error(
                "E_EVENT_PERIOD",
                "`time::every` takes exactly one period argument",
                span,
            );
            return None;
        }
        let arg = &args[0];
        if arg.name.as_deref().is_some_and(|name| name != "period") {
            self.error(
                "E_EVENT_PERIOD",
                "`time::every` accepts only the named argument `period`",
                arg.span,
            );
            return None;
        }
        let period = self.duration_argument(&arg.value, arg.span)?;
        if period.as_nanos() <= 0 {
            self.error(
                "E_EVENT_PERIOD",
                "`time::every` needs a positive period",
                arg.span,
            );
            return None;
        }
        if let Some(node) = placement
            && !self.nodes.contains(node)
        {
            self.error(
                "E_UNKNOWN_NODE",
                format!("placement names undeclared node `{node}`"),
                span,
            );
            return None;
        }
        let clock = ClockId::new(format!("{name}.every"));
        if !self.clocks.insert(clock.clone()) {
            self.error(
                "E_DUPLICATE_CLOCK",
                format!("clock `{clock}` is declared twice"),
                span,
            );
            return None;
        }
        self.graph.clocks.push(ClockDecl {
            id: clock.clone(),
            kind: "timer".to_owned(),
            period: Some(period),
            domain: None,
        });
        self.graph
            .sources
            .clocks
            .insert(clock.clone(), self.source_span(span));
        let id = OperatorId::new(name);
        let endpoint = Endpoint::new(id.clone(), "out");
        let schema = TypeSchema::event(TypeSchema::Unit);
        let placement = placement.map(NodeName::new);
        self.graph.operators.push(OperatorInstance {
            id,
            kind: CLOCK_EVENT_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new()
                .with("period", period)
                .with("priority", priority),
            ports: vec![PortSchema::output("out", schema.clone())],
            execution: ExecutionClass::Stateful {
                trigger: Trigger::OnClock(clock),
            },
            capabilities: Vec::new(),
            placement,
            externally_driven: false,
            label: None,
            source: Some(self.source_span(span)),
        });
        Some(Symbol { endpoint, schema })
    }

    fn lower_time_after(
        &mut self,
        name: &str,
        args: &[Arg],
        placement: Option<&str>,
        span: Span,
    ) -> Option<Symbol> {
        let (priority, args) = self.split_priority(args, span)?;
        if args.len() != 1 {
            self.error(
                "E_EVENT_PERIOD",
                "`time::after` takes exactly one delay argument",
                span,
            );
            return None;
        }
        let arg = &args[0];
        if arg.name.as_deref().is_some_and(|name| name != "delay") {
            self.error(
                "E_EVENT_PERIOD",
                "`time::after` accepts only the named argument `delay`",
                arg.span,
            );
            return None;
        }
        let delay = self.duration_argument(&arg.value, arg.span)?;
        if delay.as_nanos() < 0 {
            self.error(
                "E_EVENT_PERIOD",
                "`time::after` needs a non-negative delay",
                arg.span,
            );
            return None;
        }
        if let Some(node) = placement
            && !self.nodes.contains(node)
        {
            self.error(
                "E_UNKNOWN_NODE",
                format!("placement names undeclared node `{node}`"),
                span,
            );
            return None;
        }
        let id = OperatorId::new(name);
        let endpoint = Endpoint::new(id.clone(), "out");
        let schema = TypeSchema::event(TypeSchema::Unit);
        self.graph.operators.push(OperatorInstance {
            id,
            kind: SOURCE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new().with("priority", priority),
            ports: vec![PortSchema::output("out", schema.clone())],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: placement.map(NodeName::new),
            externally_driven: true,
            label: None,
            source: Some(self.source_span(span)),
        });
        self.graph.inputs.push(endpoint.clone());
        self.schedules.push(ScheduledAction {
            sequence: format!("{name}.after"),
            at: delay,
            action: HandlerAction {
                target: HandlerActionTarget::Input {
                    endpoint: endpoint.clone(),
                },
                arguments: vec![(
                    "value".to_owned(),
                    HandlerActionValue::Constant(Value::Unit),
                )],
            },
        });
        Some(Symbol { endpoint, schema })
    }

    fn lower_construct(&mut self, expr: &Expr, name: Option<&str>) -> Option<Symbol> {
        let Expr::Construct { path, fields, span } = expr else {
            return None;
        };
        let path = self.apply_use_path(&path.join("::"));
        match self.packages.constructor(&path) {
            Some(ConstructorKind::TimeSchedule) => {
                self.lower_time_schedule(name.unwrap_or("time::Schedule"), fields, *span);
                None
            }
            None => {
                if let Some(module) = self.module_decls.get(&path).cloned() {
                    let package = self.module_packages.get(&path).cloned();
                    self.lower_module_instance(&module, fields, name, *span, package.as_deref());
                } else {
                    self.error(
                        "E_UNKNOWN_CONSTRUCTOR",
                        format!("no constructor `{path}` is registered"),
                        *span,
                    );
                }
                None
            }
        }
    }

    fn elab_type(&mut self, ty: &TypeExpr) -> Option<ElabType> {
        let TypeExpr::Path { path, args, span } = ty;
        let name = path.join("::");
        match name.as_str() {
            "List" => {
                if args.len() != 1 {
                    self.error("E_ELAB_TYPE", "List needs one type argument", *span);
                    return None;
                }
                let element = self.elab_type(&args[0])?;
                Some(ElabType::List(Box::new(element)))
            }
            "Action" => {
                if !args.is_empty() {
                    self.error("E_ELAB_TYPE", "Action takes no type arguments", *span);
                    return None;
                }
                Some(ElabType::Action)
            }
            "Option" => {
                if args.len() != 1 {
                    self.error("E_ELAB_TYPE", "Option needs one type argument", *span);
                    return None;
                }
                let inner = self.elab_type(&args[0])?;
                Some(ElabType::Option(Box::new(inner)))
            }
            "Asset" => {
                if args.len() != 1 {
                    self.error("E_ELAB_TYPE", "Asset needs one kind argument", *span);
                    return None;
                }
                let TypeExpr::Path { path, .. } = &args[0];
                let kind = path.join("::");
                if self.registry.asset_kind(&kind).is_none() {
                    self.error(
                        "E_UNSUPPORTED_ELAB_TYPE",
                        format!("asset kind `{kind}` is not registered"),
                        args[0].span(),
                    );
                    return None;
                }
                Some(ElabType::Asset(kind))
            }
            "Unit" => Some(ElabType::Scalar(TypeSchema::Unit)),
            "Bool" => Some(ElabType::Scalar(TypeSchema::Bool)),
            "I64" => Some(ElabType::Scalar(TypeSchema::I64)),
            "F64" => Some(ElabType::Scalar(TypeSchema::F64)),
            "String" => Some(ElabType::Scalar(TypeSchema::String)),
            "Duration" => Some(ElabType::Scalar(TypeSchema::Duration)),
            _ => {
                if !args.is_empty() {
                    self.error(
                        "E_UNSUPPORTED_ELAB_TYPE",
                        format!("record type `{name}` takes no type arguments"),
                        *span,
                    );
                    return None;
                }
                if self.records.contains_key(&name)
                    || self
                        .records
                        .contains_key(name.rsplit("::").next().unwrap_or(&name))
                {
                    Some(ElabType::Record(name))
                } else {
                    self.error(
                        "E_UNSUPPORTED_ELAB_TYPE",
                        format!("elaboration type `{name}` is not declared"),
                        *span,
                    );
                    None
                }
            }
        }
    }

    fn elab_value(&mut self, ty: &ElabType, expr: &Expr, span: Span) -> Option<ElabValue> {
        match ty {
            ElabType::Scalar(schema) => {
                let (value, value_span) = self.constant_value(expr)?;
                if !schema.is_compatible_with(&value.schema()) {
                    self.error(
                        "E_TYPE_MISMATCH",
                        format!(
                            "expected {schema} but elaboration value is {}",
                            value.schema()
                        ),
                        value_span,
                    );
                    return None;
                }
                Some(ElabValue::Scalar(value))
            }
            ElabType::Asset(kind) => {
                if let Expr::Path { segments, .. } = expr
                    && segments.len() == 1
                {
                    if let Some(ElabValue::Asset(asset)) = self
                        .module_values
                        .get(&segments[0])
                        .or_else(|| self.elab_values.get(&segments[0]))
                    {
                        if asset.kind == *kind {
                            return Some(ElabValue::Asset(asset.clone()));
                        }
                        self.error(
                            "E_ASSET_KIND",
                            format!(
                                "asset `{}` has kind `{}`, expected `{kind}`",
                                segments[0], asset.kind
                            ),
                            span,
                        );
                        return None;
                    }
                    if let Some(asset) = self.assets.iter().find(|asset| asset.name == segments[0])
                    {
                        if asset.kind == *kind {
                            return Some(ElabValue::Asset(asset.asset_ref()));
                        }
                        self.error(
                            "E_ASSET_KIND",
                            format!(
                                "asset `{}` has kind `{}`, expected `{kind}`",
                                segments[0], asset.kind
                            ),
                            span,
                        );
                        return None;
                    }
                }
                self.error(
                    "E_ELAB_TYPE",
                    format!("expected an `Asset<{kind}>` declaration name"),
                    span,
                );
                None
            }
            ElabType::Action => match expr {
                Expr::Action { .. } => {
                    let actions = self.lower_action_items(ActionSite::Handler, expr, span, None);
                    Some(ElabValue::Action(actions))
                }
                Expr::Path { segments, .. } if segments.len() == 1 => {
                    match self.elab_values.get(&segments[0]) {
                        Some(ElabValue::Action(actions)) => {
                            Some(ElabValue::Action(actions.clone()))
                        }
                        _ => {
                            self.error(
                                "E_ELAB_TYPE",
                                format!("`{}` is not an Action value", segments[0]),
                                span,
                            );
                            None
                        }
                    }
                }
                _ => {
                    self.error("E_ELAB_TYPE", "expected a `=> { ... }` action value", span);
                    None
                }
            },
            ElabType::Record(name) => {
                if let Expr::Path { segments, .. } = expr
                    && let Some(value) = self
                        .lookup_const_elab(segments)
                        .or_else(|| {
                            (segments.len() == 1).then(|| {
                                self.elab_values
                                    .get(&segments[0])
                                    .or_else(|| self.module_values.get(&segments[0]))
                            })?
                        })
                        .cloned()
                {
                    return Some(value);
                }
                self.elab_record(name, expr, span)
            }
            ElabType::List(element) => {
                if let Expr::Path { segments, .. } = expr
                    && let Some(value) = self
                        .lookup_const_elab(segments)
                        .or_else(|| {
                            (segments.len() == 1).then(|| {
                                self.elab_values
                                    .get(&segments[0])
                                    .or_else(|| self.module_values.get(&segments[0]))
                            })?
                        })
                        .cloned()
                {
                    return Some(value);
                }
                let Expr::List { values, .. } = expr else {
                    self.error(
                        "E_ELAB_TYPE",
                        "expected a list literal for a List parameter",
                        span,
                    );
                    return None;
                };
                let mut items = Vec::with_capacity(values.len());
                for value in values {
                    if let Some(value) = self.elab_value(element, value, value.span()) {
                        items.push(value);
                    }
                }
                Some(ElabValue::List(items))
            }
            ElabType::Option(inner) => {
                if let Expr::Path { segments, .. } = expr
                    && segments.len() == 1
                    && segments[0] == "None"
                {
                    return Some(ElabValue::Option(None));
                }
                if let Expr::Call { callee, args, .. } = expr
                    && let Expr::Path { segments, .. } = callee.as_ref()
                    && segments.len() == 1
                    && segments[0] == "Some"
                {
                    if args.len() != 1 {
                        self.error("E_ELAB_TYPE", "Some takes one argument", span);
                        return None;
                    }
                    let value = self.elab_value(inner, &args[0].value, args[0].span)?;
                    return Some(ElabValue::Option(Some(Box::new(value))));
                }
                // Direct values in an Option field are treated as `Some(value)`
                // so existing fixture venue documents keep working while new
                // hardware kinds can omit the field with its default.
                let value = self.elab_value(inner, expr, span)?;
                Some(ElabValue::Option(Some(Box::new(value))))
            }
        }
    }

    fn elab_record(&mut self, name: &str, expr: &Expr, span: Span) -> Option<ElabValue> {
        let Some(record) = self.records.get(name).cloned() else {
            self.error(
                "E_ELAB_TYPE",
                format!("record `{name}` is not declared"),
                span,
            );
            return None;
        };
        let (path, fields, span) = match expr {
            Expr::Construct { path, fields, span } => (path.join("::"), fields.clone(), *span),
            Expr::Call { callee, args, span } => {
                let Expr::Path { segments, .. } = callee.as_ref() else {
                    self.error(
                        "E_ELAB_TYPE",
                        format!("expected a `{}` record constructor", record.name),
                        *span,
                    );
                    return None;
                };
                let mut fields = Vec::new();
                for (positional, arg) in args.iter().enumerate() {
                    if arg.name.is_some() {
                        self.error(
                            "E_CONSTRUCTOR_ARGUMENT",
                            format!(
                                "record `{}` constructor takes positional arguments only; use `{} {{ field: value; }}` for named fields",
                                record.name, record.name
                            ),
                            arg.span,
                        );
                        continue;
                    }
                    let Some(field) = record.fields.get(positional) else {
                        self.error(
                            "E_TOO_MANY_ARGUMENTS",
                            format!(
                                "record `{}` constructor has no positional field {positional}",
                                record.name
                            ),
                            arg.span,
                        );
                        continue;
                    };
                    fields.push(ConstructField {
                        name: field.name.clone(),
                        value: arg.value.clone(),
                        span: arg.span,
                    });
                }
                (segments.join("::"), fields, *span)
            }
            _ => {
                self.error(
                    "E_ELAB_TYPE",
                    format!("expected a `{}` record constructor", record.name),
                    expr.span(),
                );
                return None;
            }
        };
        let path = self.apply_use_path(&path);
        let expected = record.name.rsplit("::").next().unwrap_or(&record.name);
        let found = path.rsplit("::").next().unwrap_or(&path);
        if found != expected {
            self.error(
                "E_ELAB_TYPE",
                format!(
                    "expected a `{}` record constructor, found `{path}`",
                    record.name
                ),
                span,
            );
            return None;
        }
        let mut values = BTreeMap::new();
        for field in fields {
            if values.contains_key(&field.name) {
                self.error(
                    "E_ELAB_TYPE",
                    format!("record field `{}` is specified twice", field.name),
                    field.span,
                );
                continue;
            }
            let Some(definition) = record.fields.iter().find(|item| item.name == field.name) else {
                self.error(
                    "E_ELAB_TYPE",
                    format!("record `{}` has no field `{}`", record.name, field.name),
                    field.span,
                );
                continue;
            };
            let Some(ty) = self.elab_type(&definition.ty) else {
                continue;
            };
            if let Some(value) = self.elab_value(&ty, &field.value, field.span) {
                values.insert(field.name.clone(), value);
            }
        }
        for field in &record.fields {
            if !values.contains_key(&field.name) {
                if let Some(default) = &field.default
                    && let Some(ty) = self.elab_type(&field.ty)
                    && let Some(value) = self.elab_value(&ty, default, field.span)
                {
                    values.insert(field.name.clone(), value);
                    continue;
                }
                self.error(
                    "E_ELAB_TYPE",
                    format!("record `{}` is missing field `{}`", record.name, field.name),
                    span,
                );
            }
        }
        Some(ElabValue::Record { fields: values })
    }

    fn lower_expand(&mut self, expand: &ExpandDecl) {
        let values = match &expand.list {
            Expr::Path { segments, .. } if segments.len() == 1 => {
                match self
                    .module_values
                    .get(&segments[0])
                    .or_else(|| self.elab_values.get(&segments[0]))
                {
                    Some(ElabValue::List(values)) => values.clone(),
                    _ => {
                        self.error(
                            "E_EXPAND_LIST",
                            "`expand` source is not a typed list parameter",
                            expand.list.span(),
                        );
                        return;
                    }
                }
            }
            _ => {
                self.error(
                    "E_EXPAND_LIST",
                    "`expand` source must be a typed compile-time list",
                    expand.list.span(),
                );
                return;
            }
        };
        for (index, item) in values.iter().enumerate() {
            let outer_prefix = std::mem::take(&mut self.scope_prefix);
            self.scope_prefix = format!("{outer_prefix}__step{index}");
            let outer_symbols = self.symbols.clone();
            let outer_constants = self.constants.clone();
            let outer_elab = self.elab_values.clone();
            let prior_binding = self.expand_values.insert(expand.item.clone(), item.clone());
            let prior_index = expand.index.as_ref().and_then(|name| {
                self.constants
                    .insert(name.clone(), Value::F64(index as f64))
            });

            for member in &expand.body {
                match member {
                    ModuleMember::Port { span, .. } => self.error(
                        "E_EXPAND_BODY",
                        "ports are not allowed inside `expand`",
                        *span,
                    ),
                    ModuleMember::State {
                        name,
                        ty,
                        expr,
                        span,
                    } => self.lower_module_state(name, ty, expr, *span),
                    ModuleMember::Expand(nested) => self.lower_expand(nested),
                    ModuleMember::Item(Item::Binding(binding)) => self.lower_binding(binding),
                    ModuleMember::Item(Item::Connection(connection)) => {
                        self.lower_connection(connection)
                    }
                    ModuleMember::Item(Item::Handler(handler)) => self.lower_handler(handler),
                    ModuleMember::Item(item) => self.error(
                        "E_EXPAND_BODY",
                        "this module member is not supported inside `expand`",
                        item_span(item),
                    ),
                }
            }

            match prior_binding {
                Some(binding) => {
                    self.expand_values.insert(expand.item.clone(), binding);
                }
                None => {
                    self.expand_values.remove(&expand.item);
                }
            }
            if let Some(name) = &expand.index {
                match prior_index {
                    Some(value) => {
                        self.constants.insert(name.clone(), value);
                    }
                    None => {
                        self.constants.remove(name);
                    }
                }
            }
            self.symbols = outer_symbols;
            self.constants = outer_constants;
            self.elab_values = outer_elab;
            self.scope_prefix = outer_prefix;
        }
    }

    fn lower_module_state(&mut self, name: &str, ty: &TypeExpr, expr: &Expr, span: Span) {
        if self.symbols.contains_key(name) || self.module_states.contains_key(name) {
            self.error(
                "E_DUPLICATE_BINDING",
                format!("module state `{name}` is declared twice"),
                span,
            );
            return;
        }
        let pure_ty = match self.pure.resolve_source_type("__handler", ty) {
            Ok(ty) => ty,
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(ty.span()));
                return;
            }
        };
        if !self.state_type_supported(&pure_ty, &mut BTreeSet::new()) {
            self.error(
                "E_UNSUPPORTED_STATE_TYPE",
                "module state must be a scalar or a record of scalar fields in v1",
                ty.span(),
            );
            return;
        }
        let param_locals = self
            .module_pure_params
            .iter()
            .map(|(name, (ty, _))| (name.clone(), ty.clone()))
            .collect::<BTreeMap<_, _>>();
        let param_values = self
            .module_pure_params
            .iter()
            .map(|(name, (_, value))| (name.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>();
        let transformed = self.transform_handler_expr(expr, &param_locals);
        let checked = match self.pure.check_expression(
            "__handler",
            &format!("state {name}"),
            param_locals,
            &transformed,
            Some(&pure_ty),
        ) {
            Ok(checked) => checked,
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(expr.span()));
                return;
            }
        };
        self.add_pure_expression(&checked);
        let initial = match self
            .pure
            .eval_expression(&checked, &param_values, &Default::default())
        {
            Ok(value) => value,
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(expr.span()));
                return;
            }
        };
        let id = OperatorId::new(self.scoped_id(name));
        let state_id = id.to_string();
        let endpoint = schema_from_pure_type(&pure_ty).map(|schema| {
            let endpoint = Endpoint::new(id.clone(), "out");
            let signal_schema = TypeSchema::signal(schema.clone());
            let Some(initial_value) = pure_value_to_value(&initial) else {
                unreachable!("scalar state has a scalar initial value");
            };
            let params = ParamMap::new().with("initial", value_to_param(&initial_value));
            self.graph.operators.push(OperatorInstance {
                id,
                kind: SOURCE_KIND.to_owned(),
                version: CORE_VERSION.to_owned(),
                params,
                ports: vec![PortSchema::output("out", signal_schema.clone())],
                execution: ExecutionClass::Pure,
                capabilities: Vec::new(),
                placement: None,
                externally_driven: true,
                label: None,
                source: Some(self.source_span(span)),
            });
            endpoint
        });
        self.graph.states.push(crate::ir::StateDecl {
            id: state_id.clone(),
            ty: pure_ty.clone(),
            initial,
            endpoint: endpoint.clone(),
        });
        self.graph
            .sources
            .states
            .insert(state_id.clone(), self.source_span(span));
        self.module_states.insert(
            name.to_owned(),
            ModuleStateInfo {
                id: state_id,
                ty: pure_ty.clone(),
            },
        );
        if let Some(endpoint) = endpoint {
            let schema = TypeSchema::signal(schema_from_pure_type(&pure_ty).expect("scalar state"));
            self.symbols
                .insert(name.to_owned(), Symbol { endpoint, schema });
        }
    }

    fn state_type_supported(
        &mut self,
        ty: &crate::compiler::pure::PureType,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        use crate::compiler::pure::PureType;
        match ty {
            PureType::Unit
            | PureType::Bool
            | PureType::I64
            | PureType::F64
            | PureType::String
            | PureType::Duration => true,
            PureType::Record(name) => {
                if !seen.insert(name.clone()) {
                    return true;
                }
                let Ok(fields) = self.pure.record_fields(name) else {
                    return false;
                };
                fields
                    .values()
                    .all(|field| self.state_type_supported(field, seen))
            }
            _ => false,
        }
    }

    fn lower_module_instance(
        &mut self,
        module: &ModuleDecl,
        fields: &[ConstructField],
        name: Option<&str>,
        span: Span,
        package: Option<&str>,
    ) {
        let Some(instance) = name else {
            self.error(
                "E_MODULE_INSTANCE_NAME",
                "a module constructor must be bound with `let`",
                span,
            );
            return;
        };

        let mut consumed = BTreeSet::new();
        let mut module_constants = BTreeMap::new();
        let mut module_values = BTreeMap::new();
        let mut module_pure_params = BTreeMap::new();
        let module_package = package.unwrap_or("__program");
        for parameter in &module.params {
            let Some(field) = fields.iter().find(|field| field.name == parameter.name) else {
                self.error(
                    "E_MODULE_PARAMETER",
                    format!(
                        "module `{}` requires parameter `{}`",
                        module.name, parameter.name
                    ),
                    span,
                );
                continue;
            };
            consumed.insert(field.name.clone());
            let Some(ty) = self.elab_type(&parameter.ty) else {
                continue;
            };
            let Some(value) = self.elab_value(&ty, &field.value, field.span) else {
                self.error(
                    "E_MODULE_PARAMETER",
                    format!(
                        "module `{}` parameter `{}` has the wrong value type",
                        module.name, parameter.name
                    ),
                    field.span,
                );
                continue;
            };
            if let Some(pure_value) = elab_value_to_pure(&value)
                && let Ok(pure_type) = self.pure.resolve_source_type(module_package, &parameter.ty)
            {
                module_pure_params.insert(parameter.name.clone(), (pure_type, pure_value));
            }
            match value {
                ElabValue::Scalar(value) => {
                    module_constants.insert(parameter.name.clone(), value);
                }
                value => {
                    module_values.insert(parameter.name.clone(), value);
                }
            }
        }

        let mut locals = BTreeMap::new();
        for member in &module.members {
            let ModuleMember::Port {
                direction: ModulePortDirection::Input,
                name: port,
                capability,
                ..
            } = member
            else {
                continue;
            };
            let Some(field) = fields.iter().find(|field| &field.name == port) else {
                self.error(
                    "E_MODULE_INPUT",
                    format!("module `{}` requires input `{port}`", module.name),
                    span,
                );
                continue;
            };
            consumed.insert(field.name.clone());
            if let Some(symbol) = self.lower_expr(&field.value) {
                if let Some(capability) = capability
                    && !self.require_capability(&symbol.endpoint, capability, field.span)
                {
                    continue;
                }
                locals.insert(port.clone(), symbol);
            }
        }
        for field in fields {
            if !consumed.contains(&field.name) {
                self.error(
                    "E_MODULE_FIELD",
                    format!(
                        "module `{}` has no input or parameter `{}`",
                        module.name, field.name
                    ),
                    field.span,
                );
            }
        }

        let outer_symbols = std::mem::take(&mut self.symbols);
        let outer_constants = std::mem::take(&mut self.constants);
        let outer_elab = std::mem::take(&mut self.elab_values);
        let outer_values = std::mem::take(&mut self.module_values);
        let outer_pure_params = std::mem::take(&mut self.module_pure_params);
        let outer_expand = std::mem::take(&mut self.expand_values);
        let outer_schedule_scope = std::mem::take(&mut self.schedule_scope);
        let outer_prefix = std::mem::take(&mut self.scope_prefix);
        let outer_states = std::mem::take(&mut self.module_states);
        self.scope_prefix = if outer_prefix.is_empty() {
            instance.to_owned()
        } else {
            format!("{outer_prefix}__{instance}")
        };
        self.schedule_scope = Some(self.scope_prefix.clone());
        let outer_package =
            std::mem::replace(&mut self.current_package, package.map(str::to_owned));
        self.symbols = locals;
        self.constants = module_constants;
        self.module_values = module_values;
        self.module_pure_params = module_pure_params;
        self.expand_values.clear();
        for member in &module.members {
            if let ModuleMember::State {
                name,
                ty,
                expr,
                span,
            } = member
            {
                self.lower_module_state(name, ty, expr, *span);
            }
        }

        let mut outputs: BTreeMap<String, Symbol> = BTreeMap::new();
        for member in &module.members {
            match member {
                ModuleMember::Port { .. } => {}
                ModuleMember::State { .. } => {}
                ModuleMember::Expand(expand) => self.lower_expand(expand),
                ModuleMember::Item(Item::Binding(binding)) => self.lower_binding(binding),
                ModuleMember::Item(Item::Connection(connection)) => {
                    if let Expr::Path { segments, .. } = &connection.target
                        && segments.len() == 1
                        && module.members.iter().any(|member| {
                            matches!(
                                member,
                                ModuleMember::Port {
                                    direction: ModulePortDirection::Output,
                                    name,
                                    ..
                                } if name == &segments[0]
                            )
                        })
                    {
                        let output = segments[0].clone();
                        if let Some(source) = self.lower_expr(&connection.source)
                            && outputs.insert(output.clone(), source).is_some()
                        {
                            self.error(
                                "E_MULTIPLE_PRODUCERS",
                                format!("module output `{output}` has more than one producer"),
                                connection.span,
                            );
                        }
                    } else {
                        self.lower_connection(connection);
                    }
                }
                ModuleMember::Item(Item::Handler(handler)) => self.lower_handler(handler),
                ModuleMember::Item(item) => self.error(
                    "E_UNSUPPORTED_MODULE_BODY",
                    "module body item is parsed but not expanded in v1",
                    item_span(item),
                ),
            }
        }

        self.current_package = outer_package;
        self.symbols = outer_symbols;
        self.constants = outer_constants;
        self.elab_values = outer_elab;
        self.module_values = outer_values;
        self.module_pure_params = outer_pure_params;
        self.expand_values = outer_expand;
        self.schedule_scope = outer_schedule_scope;
        self.scope_prefix = outer_prefix;
        self.module_states = outer_states;
        for member in &module.members {
            if let ModuleMember::Port {
                direction: ModulePortDirection::Output,
                name: output,
                ..
            } = member
            {
                if let Some(symbol) = outputs.get(output) {
                    self.symbols
                        .insert(format!("{instance}.{output}"), symbol.clone());
                } else {
                    self.error(
                        "E_MODULE_OUTPUT",
                        format!(
                            "module `{}` does not produce output `{output}`",
                            module.name
                        ),
                        span,
                    );
                }
            }
        }
    }

    fn lower_time_schedule(&mut self, sequence: &str, fields: &[ConstructField], span: Span) {
        let Some(at) = fields.iter().find(|field| field.name == "at") else {
            self.error("E_SEQUENCE_STEP", "`time::Schedule` requires `at`", span);
            return;
        };
        let Some(at) = self.duration_argument(&at.value, at.span) else {
            return;
        };
        let Some(action) = fields.iter().find(|field| field.name == "action") else {
            self.error(
                "E_SEQUENCE_STEP",
                "`time::Schedule` requires `action`",
                span,
            );
            return;
        };
        let actions =
            self.lower_action_items(ActionSite::Sequence, &action.value, action.span, None);
        for action in actions {
            self.schedules.push(ScheduledAction {
                sequence: sequence.to_owned(),
                at,
                action,
            });
        }
    }

    fn scoped_id(&self, name: &str) -> String {
        if self.scope_prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{}__{name}", self.scope_prefix)
        }
    }

    fn pure_target(&self, expr: &Expr) -> Option<String> {
        let Expr::Call { callee, .. } = expr else {
            return None;
        };
        let Expr::Path {
            segments,
            qualified,
            ..
        } = callee.as_ref()
        else {
            return None;
        };
        if !qualified && segments.len() > 1 {
            return None;
        }
        let path = self.apply_use_path(&segments.join("::"));
        self.pure_names.contains(&path).then_some(path)
    }

    fn constant_value(&mut self, expr: &Expr) -> Option<(Value, Span)> {
        match expr {
            Expr::Call { args, span, .. } => {
                use crate::compiler::pure::PureValue;
                let path = self.pure_target(expr)?;
                let (package, name) = path.rsplit_once("::").unwrap_or(("__program", &path));
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    if arg.name.is_some() {
                        self.error(
                            "E_PURE_CALL",
                            "pure calls use positional arguments",
                            arg.span,
                        );
                        return None;
                    }
                    let Some((value, _)) = self.constant_value(&arg.value) else {
                        self.error(
                            "E_PURE_TYPE",
                            "expected a scalar elaboration constant",
                            arg.span,
                        );
                        return None;
                    };
                    values.push(match value {
                        Value::Unit => PureValue::Unit,
                        Value::Bool(v) => PureValue::Bool(v),
                        Value::I64(v) => PureValue::I64(v),
                        Value::F64(v) => PureValue::F64(v),
                        Value::Duration(v) => PureValue::Duration(v),
                        Value::String(v) => PureValue::String(v),
                    });
                }
                let result = self
                    .pure
                    .call(package, name, values, &Default::default())
                    .map_err(|e| {
                        self.error(e.code, format!("evaluating `{path}`: {}", e.message), *span);
                    })
                    .ok()?;
                let value = match result {
                    PureValue::Unit => Value::Unit,
                    PureValue::Bool(v) => Value::Bool(v),
                    PureValue::I64(v) => Value::I64(v),
                    PureValue::F64(v) => Value::F64(v),
                    PureValue::Duration(v) => Value::Duration(v),
                    PureValue::String(v) => Value::String(v),
                    _ => {
                        self.error("E_PURE_TYPE", "expected a scalar elaboration result", *span);
                        return None;
                    }
                };
                Some((value, *span))
            }
            Expr::Literal { value, span } => {
                self.literal_value(value, *span).map(|value| (value, *span))
            }
            Expr::Path { segments, span, .. }
                if segments.len() == 1 || self.lookup_const_elab(segments).is_some() =>
            {
                self.lookup_const_elab(segments)
                    .and_then(|value| match value {
                        ElabValue::Scalar(value) => Some(value.clone()),
                        _ => None,
                    })
                    .or_else(|| {
                        if segments.len() != 1 {
                            return None;
                        }
                        self.constants
                            .get(&segments[0])
                            .cloned()
                            .or_else(|| match self.expand_values.get(&segments[0]) {
                                Some(ElabValue::Scalar(value)) => Some(value.clone()),
                                _ => None,
                            })
                            .or_else(|| match self.elab_values.get(&segments[0]) {
                                Some(ElabValue::Scalar(value)) => Some(value.clone()),
                                _ => None,
                            })
                    })
                    .map(|value| (value, *span))
            }
            Expr::Path { segments, span, .. } if segments.len() == 2 => {
                let value = match self
                    .expand_values
                    .get(&segments[0])
                    .or_else(|| self.elab_values.get(&segments[0]))
                {
                    Some(ElabValue::Record { fields, .. }) => match fields.get(&segments[1]) {
                        Some(ElabValue::Scalar(value)) => Some(value.clone()),
                        _ => None,
                    },
                    _ => None,
                }?;
                Some((value, *span))
            }
            Expr::Unary {
                op: UnaryOp::Neg,
                value,
                span,
            } => {
                let (value, _) = self.constant_value(value)?;
                let value = match value {
                    Value::F64(value) => Value::F64(-value),
                    Value::I64(value) => Value::I64(value.checked_neg()?),
                    _ => return None,
                };
                Some((value, *span))
            }
            Expr::Binary {
                op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div),
                left,
                right,
                span,
            } => {
                let (left, _) = self.constant_value(left)?;
                let (right, _) = self.constant_value(right)?;
                constant_binary(*op, left, right).map(|value| (value, *span))
            }
            _ => None,
        }
    }

    fn lower_binding(&mut self, binding: &Binding) {
        if binding.capability.is_some() && binding.kind == BindingKind::Let {
            self.error(
                "E_INPUT_CAPABILITY",
                "`capability` is only valid on signal or event sources",
                binding.span,
            );
            return;
        }
        let binding_id = OperatorId::new(self.scoped_id(&binding.name));
        if self.symbols.contains_key(&binding.name)
            || self.elab_values.contains_key(&binding.name)
            || self.graph.operator(&binding_id).is_some()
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
                let explicit = binding.ty.as_ref().and_then(|ty| self.elab_type(ty));
                let inferred = if explicit.is_none()
                    && let Expr::Construct { path, .. } = &binding.expr
                {
                    let path = self.apply_use_path(&path.join("::"));
                    (self.records.contains_key(&path)
                        || self
                            .records
                            .contains_key(path.rsplit("::").next().unwrap_or(&path)))
                    .then_some(ElabType::Record(path))
                } else {
                    None
                };
                if let Some(ty) = explicit.or(inferred) {
                    if let Some(value) = self.elab_value(&ty, &binding.expr, binding.span) {
                        self.elab_values.insert(binding.name.clone(), value);
                    }
                    return;
                }
                if let Some(path) = self.pure_target(&binding.expr) {
                    let runtime = match &binding.expr {
                        Expr::Call { args, .. } => args
                            .iter()
                            .any(|arg| self.expression_references_runtime(&arg.value)),
                        _ => false,
                    };
                    if runtime {
                        if let Some(symbol) = self.lower_pure_lift(
                            &path,
                            &binding.expr,
                            &binding_id,
                            binding.placement.as_deref(),
                            binding.span,
                        ) {
                            self.symbols.insert(binding.name.clone(), symbol);
                        }
                    } else if let Some((value, _)) = self.constant_value(&binding.expr) {
                        self.elab_values
                            .insert(binding.name.clone(), ElabValue::Scalar(value));
                    }
                    return;
                }
                if let Expr::Action { .. } = &binding.expr {
                    let actions = self.lower_action_items(
                        ActionSite::Handler,
                        &binding.expr,
                        binding.span,
                        None,
                    );
                    self.elab_values
                        .insert(binding.name.clone(), ElabValue::Action(actions));
                    return;
                }
                if !matches!(
                    &binding.expr,
                    Expr::Call { .. }
                        | Expr::Unary {
                            op: UnaryOp::Neg,
                            ..
                        }
                        | Expr::Binary {
                            op: BinaryOp::Pipe
                                | BinaryOp::Add
                                | BinaryOp::Sub
                                | BinaryOp::Mul
                                | BinaryOp::Div,
                            ..
                        }
                        | Expr::Construct { .. }
                ) {
                    self.error(
                        "E_BINDING_EXPRESSION",
                        "`let` bindings must instantiate an operator",
                        binding.span,
                    );
                    return;
                }
                let errors_before = self.error_count();
                let symbol = match &binding.expr {
                    Expr::Construct { .. } => {
                        self.lower_construct(&binding.expr, Some(&binding.name));
                        None
                    }
                    _ => self.lower_named_expr(
                        &binding.expr,
                        self.scoped_id(&binding.name).as_str(),
                        binding.placement.as_deref(),
                        matches!(&binding.expr, Expr::Call { .. }),
                    ),
                };
                if let Some(symbol) = symbol {
                    self.symbols.insert(binding.name.clone(), symbol);
                } else if self.error_count() == errors_before {
                    // An effect operator or module constructor has no direct
                    // signal handle under the binding name.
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
                if let Some((value, span)) = self.constant_value(&binding.expr) {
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
                    let id = binding_id.clone();
                    let endpoint = Endpoint::new(id.clone(), "out");
                    let params = ParamMap::new().with("initial", value_to_param(&value));
                    self.graph.operators.push(OperatorInstance {
                        id: id.clone(),
                        kind: SOURCE_KIND.to_owned(),
                        version: CORE_VERSION.to_owned(),
                        params,
                        ports: vec![PortSchema::output("out", schema.clone())],
                        execution: ExecutionClass::Pure,
                        capabilities: binding.capability.iter().cloned().collect(),
                        placement: binding.placement.as_ref().map(NodeName::new),
                        externally_driven: true,
                        label: None,
                        source: Some(self.source_span(span)),
                    });
                    self.graph.inputs.push(endpoint.clone());
                    self.symbols
                        .insert(binding.name.clone(), Symbol { endpoint, schema });
                } else {
                    let symbol = match &binding.expr {
                        Expr::Call { .. }
                        | Expr::Unary {
                            op: UnaryOp::Neg, ..
                        }
                        | Expr::Binary {
                            op:
                                BinaryOp::Pipe
                                | BinaryOp::Add
                                | BinaryOp::Sub
                                | BinaryOp::Mul
                                | BinaryOp::Div,
                            ..
                        } => self.lower_named_expr(
                            &binding.expr,
                            self.scoped_id(&binding.name).as_str(),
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
                    if let Some(capability) = &binding.capability
                        && !self.apply_input_capability(&symbol.endpoint, capability, binding.span)
                    {
                        return;
                    }
                    self.symbols.insert(binding.name.clone(), symbol);
                }
            }
            BindingKind::Event => {
                let Some(ty) = &binding.ty else {
                    self.error(
                        "E_EVENT_TYPE",
                        "`event` bindings need an explicit Event<T> type",
                        binding.span,
                    );
                    return;
                };
                let Some(schema) = self.type_schema(ty) else {
                    return;
                };
                if !matches!(schema, TypeSchema::Event(_)) {
                    self.error(
                        "E_EVENT_TYPE",
                        "an event source must be typed Event<T>",
                        ty.span(),
                    );
                    return;
                }
                if let Expr::Call { callee, args, span } = &binding.expr
                    && let Expr::Path { segments, .. } = callee.as_ref()
                    && self.apply_use_path(&segments.join("::")) == "host::event"
                {
                    let name = self.scoped_id(&binding.name);
                    if let Some(symbol) = self.lower_host_event(
                        &name,
                        args,
                        binding.placement.as_deref(),
                        schema.clone(),
                        *span,
                    ) {
                        if let Some(capability) = &binding.capability
                            && !self.apply_input_capability(
                                &symbol.endpoint,
                                capability,
                                binding.span,
                            )
                        {
                            return;
                        }
                        self.symbols.insert(binding.name.clone(), symbol);
                    }
                    return;
                }
                if let Expr::Call { callee, args, span } = &binding.expr
                    && let Expr::Path { segments, .. } = callee.as_ref()
                    && self.apply_use_path(&segments.join("::")) == "time::every"
                {
                    let name = self.scoped_id(&binding.name);
                    if let Some(symbol) =
                        self.lower_time_every(&name, args, binding.placement.as_deref(), *span)
                    {
                        if !schema.is_compatible_with(&symbol.schema) {
                            self.error(
                                "E_TYPE_MISMATCH",
                                format!(
                                    "declared event type is {schema} but producer is {}",
                                    symbol.schema
                                ),
                                binding.span,
                            );
                        } else {
                            if let Some(capability) = &binding.capability
                                && !self.apply_input_capability(
                                    &symbol.endpoint,
                                    capability,
                                    binding.span,
                                )
                            {
                                return;
                            }
                            self.symbols.insert(binding.name.clone(), symbol);
                        }
                    }
                    return;
                }
                if let Expr::Call { callee, args, span } = &binding.expr
                    && let Expr::Path { segments, .. } = callee.as_ref()
                    && self.apply_use_path(&segments.join("::")) == "time::after"
                {
                    let name = self.scoped_id(&binding.name);
                    if let Some(symbol) =
                        self.lower_time_after(&name, args, binding.placement.as_deref(), *span)
                    {
                        if !schema.is_compatible_with(&symbol.schema) {
                            self.error(
                                "E_TYPE_MISMATCH",
                                format!(
                                    "declared event type is {schema} but producer is {}",
                                    symbol.schema
                                ),
                                binding.span,
                            );
                        } else {
                            if let Some(capability) = &binding.capability
                                && !self.apply_input_capability(
                                    &symbol.endpoint,
                                    capability,
                                    binding.span,
                                )
                            {
                                return;
                            }
                            self.symbols.insert(binding.name.clone(), symbol);
                        }
                    }
                    return;
                }
                let symbol = match &binding.expr {
                    Expr::Call { .. }
                    | Expr::Binary {
                        op: BinaryOp::Pipe, ..
                    } => self.lower_named_expr(
                        &binding.expr,
                        self.scoped_id(&binding.name).as_str(),
                        binding.placement.as_deref(),
                        false,
                    ),
                    _ => {
                        self.error(
                            "E_EVENT_EXPRESSION",
                            "an event source must instantiate an operator returning Event<T>",
                            binding.span,
                        );
                        None
                    }
                };
                let Some(symbol) = symbol else {
                    return;
                };
                if !schema.is_compatible_with(&symbol.schema) {
                    self.error(
                        "E_TYPE_MISMATCH",
                        format!(
                            "declared event type is {schema} but producer is {}",
                            symbol.schema
                        ),
                        binding.span,
                    );
                    return;
                }
                if let Some(capability) = &binding.capability
                    && !self.apply_input_capability(&symbol.endpoint, capability, binding.span)
                {
                    return;
                }
                self.symbols.insert(binding.name.clone(), symbol);
            }
        }
    }

    fn apply_input_capability(
        &mut self,
        endpoint: &Endpoint,
        capability: &str,
        span: Span,
    ) -> bool {
        let Some(operator) = self
            .graph
            .operators
            .iter_mut()
            .find(|operator| operator.id == endpoint.operator)
        else {
            self.error(
                "E_INPUT_CAPABILITY",
                "a capability can only be attached to a host-driven input",
                span,
            );
            return false;
        };
        if !operator.externally_driven {
            self.error(
                "E_INPUT_CAPABILITY",
                "a capability can only be attached to a host-driven input",
                span,
            );
            return false;
        }
        operator.capabilities.push(capability.to_owned());
        true
    }

    /// Propagate a module input's required capability to the host-driven
    /// source(s) that feed the bound expression. Constants need no grant;
    /// a pure/stateful operator with no host source cannot satisfy the
    /// requirement and is rejected.
    fn require_capability(&mut self, endpoint: &Endpoint, capability: &str, span: Span) -> bool {
        let mut pending = vec![endpoint.clone()];
        let mut seen = BTreeSet::new();
        let mut valid = true;
        while let Some(endpoint) = pending.pop() {
            if !seen.insert(endpoint.clone()) {
                continue;
            }
            let Some(operator) = self.graph.operator(&endpoint.operator) else {
                self.error(
                    "E_INPUT_CAPABILITY",
                    format!("capability source `{endpoint}` is not a declared operator"),
                    span,
                );
                valid = false;
                continue;
            };
            if operator.externally_driven {
                if let Some(operator) = self
                    .graph
                    .operators
                    .iter_mut()
                    .find(|candidate| candidate.id == endpoint.operator)
                    && !operator.capabilities.iter().any(|item| item == capability)
                {
                    operator.capabilities.push(capability.to_owned());
                }
                continue;
            }
            if operator.kind == CONSTANT_KIND {
                continue;
            }
            let input_endpoints = operator
                .inputs()
                .map(|port| Endpoint::new(operator.id.clone(), &port.name))
                .collect::<Vec<_>>();
            let mut has_producer = false;
            for input in input_endpoints {
                for edge in self.graph.incoming(&input) {
                    has_producer = true;
                    pending.push(edge.from.clone());
                }
            }
            if !has_producer {
                self.error(
                    "E_INPUT_CAPABILITY",
                    format!(
                        "module input requiring `{capability}` is fed by `{}`, which has no host source",
                        endpoint.operator
                    ),
                    span,
                );
                valid = false;
            }
        }
        valid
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
        if !matches!(
            expr,
            Expr::Binary {
                op: BinaryOp::Pipe,
                ..
            }
        ) && let Some((value, span)) = self.constant_value(expr)
        {
            return Some(self.constant_symbol(value, span));
        }
        match expr {
            Expr::Path { segments, span, .. } => {
                let name = segments.join(".");
                if let Some(symbol) = self.symbols.get(&name) {
                    return Some(symbol.clone());
                }
                if segments.len() == 2 {
                    let operator = self
                        .symbols
                        .get(&segments[0])
                        .map(|symbol| symbol.endpoint.operator.clone())
                        .unwrap_or_else(|| OperatorId::new(&segments[0]));
                    if let Some(instance) = self.graph.operator(&operator)
                        && let Some(schema_port) = instance.port(&segments[1])
                        && schema_port.direction == Direction::Output
                    {
                        return Some(Symbol {
                            endpoint: Endpoint::new(operator, &segments[1]),
                            schema: schema_port.schema.clone(),
                        });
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
            Expr::Unary {
                op: UnaryOp::Neg,
                value,
                span,
            } => self.lower_unary_neg(value, *span, None),
            Expr::Binary {
                op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div),
                left,
                right,
                span,
            } => self.lower_arithmetic(*op, left, right, *span, None),
            Expr::Construct { .. } => self.lower_construct(expr, None),
            Expr::List { span, .. } => {
                self.error(
                    "E_UNSUPPORTED_LIST",
                    "list literals are only supported by constructors in v1",
                    *span,
                );
                None
            }
            Expr::Action { span, .. } => {
                self.error(
                    "E_UNSUPPORTED_ACTION",
                    "action values are only supported inside sequence constructors in v1",
                    *span,
                );
                None
            }
            Expr::If { span, .. } | Expr::Block { span, .. } | Expr::Match { span, .. } => {
                self.error(
                    "E_UNSUPPORTED_EXPRESSION",
                    "pure function expressions are only supported inside `fn` declarations",
                    *span,
                );
                None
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

    fn constant_symbol(&mut self, value: Value, span: Span) -> Symbol {
        let id = OperatorId::new(format!("__const{}", self.next_generated));
        self.next_generated += 1;
        let schema = TypeSchema::Signal(Box::new(value.schema()));
        let endpoint = Endpoint::new(id.clone(), "out");
        let params = ParamMap::new().with("initial", value_to_param(&value));
        self.graph.operators.push(OperatorInstance {
            id,
            kind: CONSTANT_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params,
            ports: vec![PortSchema::output("out", schema.clone())],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: false,
            label: None,
            source: Some(self.source_span(span)),
        });
        Symbol { endpoint, schema }
    }

    fn lower_unary_neg(
        &mut self,
        value: &Expr,
        span: Span,
        instance_id: Option<&str>,
    ) -> Option<Symbol> {
        let value = self.lower_expr(value)?;
        self.lower_numeric_operator("math.neg", &[value], span, instance_id)
    }

    fn lower_arithmetic(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        span: Span,
        instance_id: Option<&str>,
    ) -> Option<Symbol> {
        let left = self.lower_expr(left)?;
        let right = self.lower_expr(right)?;
        let kind = match op {
            BinaryOp::Add => "math.add",
            BinaryOp::Sub => "math.sub",
            BinaryOp::Mul => "math.mul",
            BinaryOp::Div => "math.div",
            _ => return None,
        };
        self.lower_numeric_operator(kind, &[left, right], span, instance_id)
    }

    fn lower_numeric_operator(
        &mut self,
        kind: &str,
        operands: &[Symbol],
        span: Span,
        instance_id: Option<&str>,
    ) -> Option<Symbol> {
        let descriptor = match self.registry.resolve(kind, None) {
            Ok(descriptor) => descriptor,
            Err(error) => {
                self.error(
                    "E_UNKNOWN_OPERATOR",
                    format!("cannot resolve numeric operator `{kind}`: {error}"),
                    span,
                );
                return None;
            }
        };
        let inputs = descriptor
            .ports
            .iter()
            .filter(|port| port.direction == Direction::Input)
            .cloned()
            .collect::<Vec<_>>();
        let outputs = descriptor
            .ports
            .iter()
            .filter(|port| port.direction == Direction::Output)
            .cloned()
            .collect::<Vec<_>>();
        if inputs.len() != operands.len() {
            self.error(
                "E_OPERATOR_PORTS",
                format!(
                    "numeric operator `{kind}` expects {} inputs, got {}",
                    inputs.len(),
                    operands.len()
                ),
                span,
            );
            return None;
        }
        let id = match instance_id {
            Some(id) => OperatorId::new(id),
            None => {
                let id = OperatorId::new(format!("__expr{}", self.next_generated));
                self.next_generated += 1;
                id
            }
        };
        self.graph.operators.push(OperatorInstance {
            id: id.clone(),
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
            params: ParamMap::new(),
            ports: descriptor.ports.clone(),
            execution: descriptor.execution.clone(),
            capabilities: descriptor.capabilities.clone(),
            placement: None,
            externally_driven: false,
            label: None,
            source: Some(self.source_span(span)),
        });
        for (operand, port) in operands.iter().cloned().zip(inputs.iter()) {
            self.connect_argument(&id, port, operand, span);
        }
        outputs.first().cloned().map(|output| Symbol {
            endpoint: Endpoint::new(id, output.name),
            schema: output.schema,
        })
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
            Expr::Construct { .. } => self.lower_construct(expr, Some(instance_id)),
            Expr::Unary {
                op: UnaryOp::Neg,
                value,
                span,
            } => self.lower_unary_neg(value, *span, Some(instance_id)),
            Expr::Binary {
                op: op @ (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div),
                left,
                right,
                span,
            } => self.lower_arithmetic(*op, left, right, *span, Some(instance_id)),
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
            Expr::Path { segments, span, .. } => {
                let callee = Expr::Path {
                    segments: segments.clone(),
                    qualified: segments.len() > 1,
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
        if let Some(node) = placement
            && !self.nodes.contains(node)
        {
            self.error(
                "E_UNKNOWN_NODE",
                format!("placement names undeclared node `{node}`"),
                span,
            );
            return None;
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
        let asset_parameters = descriptor.asset_parameters.clone();
        let mut supplied_assets = BTreeSet::new();
        for arg in args {
            let Some(name) = &arg.name else {
                continue;
            };
            let Some(parameter) = asset_parameters
                .iter()
                .find(|parameter| &parameter.name == name)
            else {
                continue;
            };
            if !supplied_assets.insert(name.clone()) {
                self.error(
                    "E_DUPLICATE_ARGUMENT",
                    format!("argument `{name}` is repeated"),
                    arg.span,
                );
                continue;
            }
            if let Some(ElabValue::Asset(asset)) = self.elab_value(
                &ElabType::Asset(parameter.kind.clone()),
                &arg.value,
                arg.span,
            ) {
                params.insert(name.clone(), ParamValue::Asset(asset));
            }
        }
        for parameter in &asset_parameters {
            if !supplied_assets.contains(&parameter.name) {
                self.error(
                    "E_ASSET_ARGUMENT",
                    format!(
                        "operator `{kind}` requires asset argument `{}: Asset<{}>`",
                        parameter.name, parameter.kind
                    ),
                    span,
                );
            }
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
            source: Some(self.source_span(span)),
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
            if arg.name.as_deref().is_some_and(|name| {
                asset_parameters
                    .iter()
                    .any(|parameter| parameter.name == name)
            }) {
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
        let Expr::Path { segments, span, .. } = expr else {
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
            id: id.clone(),
            from,
            to,
            consistency: Consistency::Consistent,
            clock: None,
            timeout: None,
            queue: QueuePolicy::default(),
            delay: None,
            label: None,
        });
        self.graph.sources.edges.insert(id, self.source_span(span));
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
                if args.len() != 1 {
                    self.error("E_TYPE_ARITY", "Event needs one type argument", *span);
                    return None;
                }
                let inner = self.type_schema(&args[0])?;
                Some(TypeSchema::event(inner))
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
            Literal::Integer(value) => Some(Value::I64(*value)),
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
        if let Some((Value::Duration(duration), _)) = self.constant_value(expr) {
            return Some(duration);
        }
        self.error(
            "E_DURATION",
            "expected a duration literal such as `20ms`",
            span,
        );
        None
    }

    fn lower_use(&mut self, use_decl: &UseDecl) {
        let prefix = use_decl.path.join("::");
        if use_decl.glob {
            let mut candidates = self
                .module_decls
                .keys()
                .chain(self.records.keys())
                .chain(self.pure_names.iter())
                .filter(|name| name.starts_with(&format!("{prefix}::")))
                .cloned()
                .collect::<Vec<_>>();
            candidates.sort();
            candidates.dedup();
            if candidates.is_empty() {
                self.error(
                    "E_UNKNOWN_USE",
                    format!("no package module, record or function matches `{prefix}::*`"),
                    use_decl.span,
                );
                return;
            }
            for target in candidates {
                let alias = target.rsplit("::").next().unwrap_or(&target).to_owned();
                self.insert_use_alias(alias, target, use_decl.span);
            }
            return;
        }
        if use_decl.names.is_empty() {
            let target = prefix;
            let alias = use_decl
                .alias
                .clone()
                .or_else(|| target.rsplit("::").next().map(str::to_owned))
                .unwrap_or_default();
            self.insert_use_alias(alias, target, use_decl.span);
            return;
        }
        for name in &use_decl.names {
            let target = format!("{prefix}::{}", name.name);
            let alias = name.alias.clone().unwrap_or_else(|| name.name.clone());
            self.insert_use_alias(alias, target, name.span);
        }
    }

    fn insert_use_alias(&mut self, alias: String, target: String, span: Span) {
        if !self.module_decls.contains_key(&target)
            && !self.records.contains_key(&target)
            && !self.pure_names.contains(&target)
        {
            self.error(
                "E_UNKNOWN_USE",
                format!("use target `{target}` is not an imported module, record or function"),
                span,
            );
            return;
        }
        if let Some(existing) = self.use_aliases.get(&alias) {
            if existing != &target {
                self.error(
                    "E_DUPLICATE_USE",
                    format!("use alias `{alias}` already refers to `{existing}`"),
                    span,
                );
            }
            return;
        }
        self.use_aliases.insert(alias, target);
    }

    fn apply_use_path(&self, path: &str) -> String {
        if let Some(target) = self.use_aliases.get(path) {
            return target.clone();
        }
        let mut parts = path.split("::");
        let first = parts.next().unwrap_or_default();
        if let Some(target) = self.use_aliases.get(first) {
            let rest = parts.collect::<Vec<_>>().join("::");
            if rest.is_empty() {
                target.clone()
            } else {
                format!("{target}::{rest}")
            }
        } else {
            path.to_owned()
        }
    }

    fn lower_handler(&mut self, handler: &HandlerDecl) {
        let Expr::Path { segments, span, .. } = &handler.event else {
            self.error(
                "E_HANDLER_EVENT",
                "an `on` handler must name an event binding",
                handler.event.span(),
            );
            return;
        };
        let name = segments.join(".");
        let Some(symbol) = self.symbols.get(&name).cloned() else {
            self.error(
                "E_HANDLER_EVENT",
                format!("handler event `{name}` is not a declared event"),
                *span,
            );
            return;
        };
        if !matches!(symbol.schema, TypeSchema::Event(_)) {
            self.error(
                "E_HANDLER_EVENT",
                format!("`{name}` is {}; a handler needs an Event<T>", symbol.schema),
                *span,
            );
            return;
        }
        let payload_schema = match &symbol.schema {
            TypeSchema::Event(inner) => (**inner).clone(),
            _ => unreachable!("event schema was checked above"),
        };
        let id = HandlerId::new(format!("handler{}", self.next_handler));
        self.next_handler += 1;
        let mut locals: BTreeMap<String, crate::compiler::pure::PureType> = BTreeMap::new();
        let mut state_vars = Vec::new();
        for (state_name, info) in &self.module_states {
            locals.insert(state_name.clone(), info.ty.clone());
            state_vars.push(HandlerStateVar {
                name: state_name.clone(),
                state: info.id.clone(),
            });
        }
        let mut bindings = Vec::new();
        for (name, (ty, value)) in self.module_pure_params.clone() {
            if locals.contains_key(&name) {
                self.error(
                    "E_DUPLICATE_BINDING",
                    format!("module parameter `{name}` conflicts with a state or payload"),
                    handler.span,
                );
                continue;
            }
            locals.insert(name.clone(), ty.clone());
            bindings.push(HandlerBinding {
                name: name.clone(),
                ty: ty.clone(),
                value: crate::pure::PureExpr {
                    ty,
                    kind: crate::pure::PureKind::Const(value),
                    span: handler.span,
                },
            });
        }
        if let Some(payload) = handler.payload.as_deref() {
            match pure_type_from_schema(&payload_schema) {
                Some(ty) => {
                    locals.insert(payload.to_owned(), ty);
                }
                None => {
                    self.error(
                        "E_HANDLER_PAYLOAD",
                        format!(
                            "handler payload `{payload}` has unsupported pure type {payload_schema}"
                        ),
                        handler.span,
                    );
                    return;
                }
            }
        }
        for binding in &handler.bindings {
            if locals.contains_key(&binding.name) {
                self.error(
                    "E_DUPLICATE_BINDING",
                    format!("handler local `{}` is declared twice", binding.name),
                    binding.span,
                );
                continue;
            }
            let explicit = binding.ty.as_ref().and_then(|ty| {
                match self.pure.resolve_source_type("__handler", ty) {
                    Ok(ty) => Some(ty),
                    Err(error) => {
                        self.error(
                            error.code,
                            error.message,
                            error.span.unwrap_or(binding.span),
                        );
                        None
                    }
                }
            });
            if binding.ty.is_some() && explicit.is_none() {
                continue;
            }
            let transformed = self.transform_handler_expr(&binding.value, &locals);
            match self.pure.check_expression(
                "__handler",
                &id.to_string(),
                locals.clone(),
                &transformed,
                explicit.as_ref(),
            ) {
                Ok(expr) => {
                    let ty = expr.ty.clone();
                    self.add_pure_expression(&expr);
                    bindings.push(HandlerBinding {
                        name: binding.name.clone(),
                        ty: ty.clone(),
                        value: expr,
                    });
                    locals.insert(binding.name.clone(), ty);
                }
                Err(error) => {
                    self.error(
                        error.code,
                        error.message,
                        error.span.unwrap_or(binding.span),
                    );
                }
            }
        }
        let outer_locals = self.handler_locals.replace(locals.clone());
        let payload = handler
            .payload
            .as_deref()
            .map(|name| (name, &payload_schema));
        let has_guards = handler
            .statements
            .iter()
            .any(|statement| matches!(statement, HandlerStmt::If { .. }));
        let mut actions = Vec::new();
        let steps = if has_guards {
            self.lower_handler_steps(&handler.statements, &locals, payload, &id)
        } else {
            for statement in &handler.actions {
                for action in self.lower_action_items(
                    ActionSite::Handler,
                    &statement.expr,
                    statement.span,
                    payload,
                ) {
                    if actions
                        .iter()
                        .any(|existing: &HandlerAction| existing.target == action.target)
                    {
                        self.error(
                            "E_DUPLICATE_HANDLER_TARGET",
                            format!("handler targets `{}` more than once", action.target),
                            statement.span,
                        );
                        continue;
                    }
                    actions.push(action);
                }
            }
            Vec::new()
        };
        self.handler_locals = outer_locals;
        self.graph
            .sources
            .handlers
            .insert(id.clone(), self.source_span(handler.span));
        let handler = Handler {
            id,
            event: symbol.endpoint,
            payload_name: handler.payload.clone(),
            state_vars,
            bindings,
            actions,
            steps,
        };
        let mut reactive_exprs: Vec<crate::compiler::pure::PureExpr> = handler
            .bindings
            .iter()
            .map(|binding| binding.value.clone())
            .collect();
        fn collect_action_exprs(
            action: &HandlerAction,
            out: &mut Vec<crate::compiler::pure::PureExpr>,
        ) {
            for (_, value) in &action.arguments {
                if let HandlerActionValue::Expression(expr) = value {
                    out.push(expr.clone());
                }
            }
            if let HandlerActionTarget::Schedule { actions, .. } = &action.target {
                for action in actions {
                    collect_action_exprs(action, out);
                }
            }
        }
        fn collect_step_exprs(
            steps: &[HandlerStep],
            out: &mut Vec<crate::compiler::pure::PureExpr>,
        ) {
            for step in steps {
                match step {
                    HandlerStep::Action(action) => collect_action_exprs(action, out),
                    HandlerStep::If {
                        condition,
                        then_branch,
                        else_branch,
                    } => {
                        out.push(condition.clone());
                        collect_step_exprs(then_branch, out);
                        collect_step_exprs(else_branch, out);
                    }
                }
            }
        }
        for action in &handler.actions {
            collect_action_exprs(action, &mut reactive_exprs);
        }
        collect_step_exprs(&handler.steps, &mut reactive_exprs);
        for expr in &reactive_exprs {
            if let Some(host_only) = self
                .expression_native_requirements(expr)
                .into_iter()
                .find(|requirement| !requirement.reactive)
            {
                self.error(
                    "E_NATIVE_REACTIVE",
                    format!(
                        "native function `{}` is host-only and cannot be called from a handler",
                        host_only.name
                    ),
                    expr.span,
                );
            }
        }
        self.graph.handlers.push(handler);
    }

    fn lower_handler_steps(
        &mut self,
        statements: &[HandlerStmt],
        locals: &BTreeMap<String, crate::compiler::pure::PureType>,
        payload: Option<(&str, &TypeSchema)>,
        handler_id: &HandlerId,
    ) -> Vec<HandlerStep> {
        let mut steps = Vec::new();
        let mut action_targets: Vec<HandlerAction> = Vec::new();
        for statement in statements {
            match statement {
                HandlerStmt::Action(action_stmt) => {
                    for action in self.lower_action_items(
                        ActionSite::Handler,
                        &action_stmt.expr,
                        action_stmt.span,
                        payload,
                    ) {
                        if action_targets
                            .iter()
                            .any(|existing| existing.target == action.target)
                        {
                            self.error(
                                "E_DUPLICATE_HANDLER_TARGET",
                                format!("handler targets `{}` more than once", action.target),
                                action_stmt.span,
                            );
                            continue;
                        }
                        action_targets.push(action.clone());
                        steps.push(HandlerStep::Action(action));
                    }
                }
                HandlerStmt::If {
                    condition,
                    then_branch,
                    else_branch,
                    span,
                } => {
                    let transformed = self.transform_handler_expr(condition, locals);
                    let checked = match self.pure.check_expression(
                        "__handler",
                        &handler_id.to_string(),
                        locals.clone(),
                        &transformed,
                        Some(&crate::compiler::pure::PureType::Bool),
                    ) {
                        Ok(checked) => checked,
                        Err(error) => {
                            self.error(
                                error.code,
                                error.message,
                                error.span.unwrap_or(condition.span()),
                            );
                            continue;
                        }
                    };
                    self.add_pure_expression(&checked);
                    let then_branch =
                        self.lower_handler_steps(then_branch, locals, payload, handler_id);
                    let else_branch =
                        self.lower_handler_steps(else_branch, locals, payload, handler_id);
                    if then_branch.is_empty() && else_branch.is_empty() {
                        self.error(
                            "E_HANDLER_GUARD",
                            "a handler guard needs at least one action in a branch",
                            *span,
                        );
                        continue;
                    }
                    steps.push(HandlerStep::If {
                        condition: checked,
                        then_branch,
                        else_branch,
                    });
                }
            }
        }
        steps
    }

    fn add_pure_expression(&mut self, expr: &crate::compiler::pure::PureExpr) {
        let roots = crate::compiler::pure::function_dependencies(expr);
        let functions = if roots.is_empty() {
            Vec::new()
        } else {
            match self.pure.closure(roots) {
                Ok(functions) => functions,
                Err(error) => {
                    self.error(error.code, error.message, error.span.unwrap_or(expr.span));
                    Vec::new()
                }
            }
        };
        for function in &functions {
            if !self.graph.pure_functions.iter().any(|existing| {
                existing.package == function.package && existing.name == function.name
            }) {
                self.graph.pure_functions.push(function.clone());
            }
        }
        let mut requirements = match self.pure.required_natives(expr) {
            Ok(requirements) => requirements,
            Err(error) => {
                self.error(error.code, error.message, error.span.unwrap_or(expr.span));
                Vec::new()
            }
        };
        match self.pure.required_natives_for_functions(&functions) {
            Ok(found) => requirements.extend(found),
            Err(error) => self.error(error.code, error.message, error.span.unwrap_or(expr.span)),
        }
        self.add_native_requirements(requirements);
    }

    fn add_native_requirements(&mut self, requirements: Vec<crate::ir::NativeRequirement>) {
        for requirement in requirements {
            if !self.graph.native_requirements.iter().any(|existing| {
                existing.name == requirement.name
                    && existing.version == requirement.version
                    && existing.interface_digest == requirement.interface_digest
            }) {
                self.graph.native_requirements.push(requirement);
            }
        }
    }

    fn expression_native_requirements(
        &mut self,
        expr: &crate::compiler::pure::PureExpr,
    ) -> Vec<crate::ir::NativeRequirement> {
        let mut requirements = self.pure.required_natives(expr).unwrap_or_default();
        let roots = crate::compiler::pure::function_dependencies(expr);
        if !roots.is_empty()
            && let Ok(functions) = self.pure.closure(roots)
            && let Ok(found) = self.pure.required_natives_for_functions(&functions)
        {
            requirements.extend(found);
        }
        requirements
    }

    fn transform_handler_expr(
        &mut self,
        expr: &Expr,
        locals: &BTreeMap<String, crate::compiler::pure::PureType>,
    ) -> Expr {
        match expr {
            Expr::Path { segments, span, .. } => {
                if segments
                    .first()
                    .is_some_and(|root| locals.contains_key(root))
                {
                    return expr.clone();
                }
                if let Some((value, _)) = self.constant_value(expr)
                    && let Some(literal) = value_to_literal(&value)
                {
                    return Expr::Literal {
                        value: literal,
                        span: *span,
                    };
                }
                expr.clone()
            }
            Expr::Literal { .. } | Expr::Action { .. } | Expr::Tuple { .. } => expr.clone(),
            Expr::Call { callee, args, span } => Expr::Call {
                callee: callee.clone(),
                args: args
                    .iter()
                    .map(|arg| Arg {
                        name: arg.name.clone(),
                        value: self.transform_handler_expr(&arg.value, locals),
                        span: arg.span,
                    })
                    .collect(),
                span: *span,
            },
            Expr::Unary { op, value, span } => Expr::Unary {
                op: *op,
                value: Box::new(self.transform_handler_expr(value, locals)),
                span: *span,
            },
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => Expr::Binary {
                op: *op,
                left: Box::new(self.transform_handler_expr(left, locals)),
                right: Box::new(self.transform_handler_expr(right, locals)),
                span: *span,
            },
            Expr::List { values, span } => Expr::List {
                values: values
                    .iter()
                    .map(|value| self.transform_handler_expr(value, locals))
                    .collect(),
                span: *span,
            },
            Expr::Construct { path, fields, span } => Expr::Construct {
                path: path.clone(),
                fields: fields
                    .iter()
                    .map(|field| ConstructField {
                        name: field.name.clone(),
                        value: self.transform_handler_expr(&field.value, locals),
                        span: field.span,
                    })
                    .collect(),
                span: *span,
            },
            Expr::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => Expr::If {
                condition: Box::new(self.transform_handler_expr(condition, locals)),
                then_branch: Box::new(self.transform_handler_expr(then_branch, locals)),
                else_branch: Box::new(self.transform_handler_expr(else_branch, locals)),
                span: *span,
            },
            Expr::Match {
                scrutinee,
                arms,
                span,
            } => Expr::Match {
                scrutinee: Box::new(self.transform_handler_expr(scrutinee, locals)),
                arms: arms
                    .iter()
                    .map(|arm| crate::compiler::ast::MatchArm {
                        pattern: arm.pattern.clone(),
                        body: self.transform_handler_expr(&arm.body, locals),
                        span: arm.span,
                    })
                    .collect(),
                span: *span,
            },
            Expr::Block {
                bindings,
                result,
                span,
            } => {
                let mut inner = locals.clone();
                let mut new_bindings = Vec::new();
                for binding in bindings {
                    let value = self.transform_handler_expr(&binding.value, &inner);
                    // Nested pure blocks are checked by the pure checker; keep
                    // their binding names visible to elaboration substitution.
                    if let Some(ty) = binding
                        .ty
                        .as_ref()
                        .and_then(|ty| self.pure.resolve_source_type("__handler", ty).ok())
                    {
                        inner.insert(binding.name.clone(), ty);
                    } else if let Expr::Literal { value, .. } = &value {
                        inner.insert(binding.name.clone(), pure_type_from_literal(value));
                    }
                    new_bindings.push(crate::compiler::ast::LocalBinding {
                        name: binding.name.clone(),
                        ty: binding.ty.clone(),
                        value,
                        span: binding.span,
                    });
                }
                Expr::Block {
                    bindings: new_bindings,
                    result: Box::new(self.transform_handler_expr(result, &inner)),
                    span: *span,
                }
            }
        }
    }

    fn lower_module(&mut self, module: &ModuleDecl) {
        if !self.module_names.insert(module.name.clone()) {
            self.error(
                "E_DUPLICATE_MODULE",
                format!("module `{}` is declared twice", module.name),
                module.span,
            );
            return;
        }
        let mut parameters = Vec::new();
        let mut parameter_names = BTreeSet::new();
        for parameter in &module.params {
            if !parameter_names.insert(parameter.name.clone()) {
                self.error(
                    "E_DUPLICATE_MODULE_PARAMETER",
                    format!(
                        "module `{}` parameter `{}` is declared twice",
                        module.name, parameter.name
                    ),
                    parameter.span,
                );
            } else {
                parameters.push(parameter.name.clone());
            }
        }
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut port_names = BTreeSet::new();
        for member in &module.members {
            if let ModuleMember::Port {
                direction,
                name,
                span,
                ..
            } = member
            {
                if !port_names.insert(name.clone()) {
                    self.error(
                        "E_DUPLICATE_PORT",
                        format!("module `{}` port `{name}` is declared twice", module.name),
                        *span,
                    );
                    continue;
                }
                match direction {
                    ModulePortDirection::Input => inputs.push(name.clone()),
                    ModulePortDirection::Output => outputs.push(name.clone()),
                }
            }
        }
        self.modules.push(CompiledModule {
            name: module.name.clone(),
            parameters,
            inputs,
            outputs,
        });
        self.module_decls
            .insert(module.name.clone(), module.clone());
    }

    fn lower_asset(&mut self, asset: &AssetDecl) {
        let TypeExpr::Path { path, .. } = &asset.ty;
        let kind = path.join("::");
        if self.registry.asset_kind(&kind).is_none() {
            self.error(
                "E_UNSUPPORTED_ASSET_KIND",
                format!(
                    "asset `{}` has unregistered kind `{kind}`; native modules must register asset kinds"
                , asset.name),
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
            source: Some(self.source_span(asset.span)),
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

    fn source_span(&self, span: Span) -> SourceSpan {
        if let Some(package) = &self.current_package
            && let Some(location) = self.packages.source_span(package, span)
        {
            return location;
        }
        let start = self.source_map.location(span.start);
        let end = self.source_map.location(span.end.max(span.start));
        SourceSpan {
            file: self.source_map.file.clone(),
            line: start.line,
            column: start.column,
            end_line: end.line,
            end_column: end.column,
        }
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        let location = self.source_span(span);
        self.diagnostics.push(
            CompileDiagnostic::error(code, message, Some(span)).with_location(Some(location)),
        );
    }

    fn warning(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        let location = self.source_span(span);
        self.diagnostics.push(
            CompileDiagnostic::warning(code, message, Some(span)).with_location(Some(location)),
        );
    }
}

fn pure_type_from_schema(schema: &TypeSchema) -> Option<crate::compiler::pure::PureType> {
    use crate::compiler::pure::PureType;
    match schema {
        TypeSchema::Unit => Some(PureType::Unit),
        TypeSchema::Bool => Some(PureType::Bool),
        TypeSchema::I64 => Some(PureType::I64),
        TypeSchema::F64 => Some(PureType::F64),
        TypeSchema::String => Some(PureType::String),
        TypeSchema::Duration => Some(PureType::Duration),
        _ => None,
    }
}

fn schema_from_pure_type(ty: &crate::compiler::pure::PureType) -> Option<TypeSchema> {
    use crate::compiler::pure::PureType;
    match ty {
        PureType::Unit => Some(TypeSchema::Unit),
        PureType::Bool => Some(TypeSchema::Bool),
        PureType::I64 => Some(TypeSchema::I64),
        PureType::F64 => Some(TypeSchema::F64),
        PureType::String => Some(TypeSchema::String),
        PureType::Duration => Some(TypeSchema::Duration),
        _ => None,
    }
}

fn elab_value_to_pure(value: &ElabValue) -> Option<crate::compiler::pure::PureValue> {
    use crate::compiler::pure::PureValue;
    match value {
        ElabValue::Scalar(value) => match value {
            Value::Unit => Some(PureValue::Unit),
            Value::Bool(value) => Some(PureValue::Bool(*value)),
            Value::I64(value) => Some(PureValue::I64(*value)),
            Value::F64(value) => Some(PureValue::F64(*value)),
            Value::String(value) => Some(PureValue::String(value.clone())),
            Value::Duration(value) => Some(PureValue::Duration(*value)),
        },
        ElabValue::Action(_) => None,
        ElabValue::Asset(asset) => Some(PureValue::Asset(asset.clone())),
        ElabValue::Record { fields } => fields
            .iter()
            .map(|(name, value)| Some((name.clone(), elab_value_to_pure(value)?)))
            .collect::<Option<BTreeMap<_, _>>>()
            .map(PureValue::Record),
        ElabValue::List(values) => values
            .iter()
            .map(elab_value_to_pure)
            .collect::<Option<Vec<_>>>()
            .map(PureValue::List),
        ElabValue::Option(value) => match value {
            None => Some(PureValue::Option(None)),
            Some(value) => Some(PureValue::Option(Some(Box::new(elab_value_to_pure(
                value,
            )?)))),
        },
    }
}

fn pure_value_to_value(value: &crate::compiler::pure::PureValue) -> Option<Value> {
    use crate::compiler::pure::PureValue;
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

fn value_to_literal(value: &Value) -> Option<Literal> {
    match value {
        Value::Unit => Some(Literal::Unit),
        Value::Bool(value) => Some(Literal::Bool(*value)),
        Value::F64(value) => Some(Literal::Number {
            value: *value,
            unit: None,
        }),
        Value::String(value) => Some(Literal::String(value.clone())),
        Value::I64(value) => Some(Literal::Integer(*value)),
        Value::Duration(duration) => Some(Literal::Number {
            value: duration.as_nanos() as f64 / 1_000_000_000.0,
            unit: Some("s".to_owned()),
        }),
    }
}

fn pure_type_from_literal(literal: &Literal) -> crate::compiler::pure::PureType {
    use crate::compiler::pure::PureType;
    match literal {
        Literal::Integer(_) => crate::compiler::pure::PureType::I64,
        Literal::Number { unit: Some(_), .. } => PureType::Duration,
        Literal::Number { .. } => PureType::F64,
        Literal::String(_) => PureType::String,
        Literal::Bool(_) => PureType::Bool,
        Literal::Unit => PureType::Unit,
    }
}

fn expression_contains_call(expr: &Expr) -> bool {
    match expr {
        Expr::Call { .. } => true,
        Expr::Literal { .. } | Expr::Path { .. } | Expr::Action { .. } => false,
        Expr::Unary { value, .. } => expression_contains_call(value),
        Expr::Binary { left, right, .. } => {
            expression_contains_call(left) || expression_contains_call(right)
        }
        Expr::Tuple { values, .. } | Expr::List { values, .. } => {
            values.iter().any(expression_contains_call)
        }
        Expr::Construct { fields, .. } => fields
            .iter()
            .any(|field| expression_contains_call(&field.value)),
        Expr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            expression_contains_call(condition)
                || expression_contains_call(then_branch)
                || expression_contains_call(else_branch)
        }
        Expr::Block {
            bindings, result, ..
        } => {
            bindings
                .iter()
                .any(|binding| expression_contains_call(&binding.value))
                || expression_contains_call(result)
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            expression_contains_call(scrutinee)
                || arms.iter().any(|arm| expression_contains_call(&arm.body))
        }
    }
}

fn expression_uses_local(
    expr: &Expr,
    locals: &BTreeMap<String, crate::compiler::pure::PureType>,
) -> bool {
    match expr {
        Expr::Path { segments, .. } => segments
            .first()
            .is_some_and(|root| locals.contains_key(root)),
        Expr::Literal { .. } | Expr::Action { .. } => false,
        Expr::Call { args, .. } => args
            .iter()
            .any(|arg| expression_uses_local(&arg.value, locals)),
        Expr::Unary { value, .. } => expression_uses_local(value, locals),
        Expr::Binary { left, right, .. } => {
            expression_uses_local(left, locals) || expression_uses_local(right, locals)
        }
        Expr::Tuple { values, .. } | Expr::List { values, .. } => values
            .iter()
            .any(|value| expression_uses_local(value, locals)),
        Expr::Construct { fields, .. } => fields
            .iter()
            .any(|field| expression_uses_local(&field.value, locals)),
        Expr::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            expression_uses_local(condition, locals)
                || expression_uses_local(then_branch, locals)
                || expression_uses_local(else_branch, locals)
        }
        Expr::Block {
            bindings, result, ..
        } => {
            bindings
                .iter()
                .any(|binding| expression_uses_local(&binding.value, locals))
                || expression_uses_local(result, locals)
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            expression_uses_local(scrutinee, locals)
                || arms
                    .iter()
                    .any(|arm| expression_uses_local(&arm.body, locals))
        }
    }
}

fn structure_value(
    value: ElabValue,
    span: Span,
    lowerer: &mut Lowerer<'_>,
) -> Option<StructureValue> {
    match value {
        ElabValue::Scalar(value) => Some(StructureValue::from_value(value)),
        ElabValue::Record { fields } => {
            let mut result = BTreeMap::new();
            for (name, value) in fields {
                result.insert(name, structure_value(value, span, lowerer)?);
            }
            Some(StructureValue::Record(result))
        }
        ElabValue::List(values) => values
            .into_iter()
            .map(|value| structure_value(value, span, lowerer))
            .collect::<Option<Vec<_>>>()
            .map(StructureValue::List),
        ElabValue::Option(value) => match value {
            Some(value) => Some(StructureValue::Option(Some(Box::new(structure_value(
                *value, span, lowerer,
            )?)))),
            None => Some(StructureValue::Option(None)),
        },
        ElabValue::Asset(asset) => Some(StructureValue::Asset(asset)),
        ElabValue::Action(_) => {
            lowerer.error(
                "E_STRUCTURE_VALUE",
                "action values cannot appear in a structure descriptor",
                span,
            );
            None
        }
    }
}

fn item_span(item: &Item) -> Span {
    match item {
        Item::Import(value) => value.span,
        Item::Use(value) => value.span,
        Item::Asset(value) => value.span,
        Item::Clock(value) => value.span,
        Item::Node(value) => value.span,
        Item::Binding(value) => value.span,
        Item::Connection(value) => value.span,
        Item::Record(value) => value.span,
        Item::Enum(value) => value.span,
        Item::Const(value) => value.span,
        Item::Structure(value) => value.span,
        Item::Handler(value) => value.span,
        Item::Module(value) => value.span,
        Item::Function(value) => value.span,
        Item::Test(value) => value.span,
        Item::Unsupported(value) => value.span,
        Item::Deploy(statements) => statements
            .first()
            .map(|statement| match statement {
                DeployStmt::Place { span, .. }
                | DeployStmt::Edge { span, .. }
                | DeployStmt::Unsupported { span, .. } => *span,
            })
            .unwrap_or(Span::new(0, 0)),
    }
}

fn schema_element(schema: &TypeSchema) -> Option<TypeSchema> {
    match schema {
        TypeSchema::Signal(inner) => Some((**inner).clone()),
        _ => None,
    }
}

fn schema_payload(schema: &TypeSchema) -> Option<TypeSchema> {
    match schema {
        TypeSchema::Signal(inner) | TypeSchema::Event(inner) => Some((**inner).clone()),
        _ => None,
    }
}

fn constant_binary(op: BinaryOp, left: Value, right: Value) -> Option<Value> {
    match (left, right) {
        (Value::F64(left), Value::F64(right)) => Some(Value::F64(match op {
            BinaryOp::Add => left + right,
            BinaryOp::Sub => left - right,
            BinaryOp::Mul => left * right,
            BinaryOp::Div => left / right,
            _ => return None,
        })),
        (Value::I64(left), Value::I64(right)) => Some(Value::I64(match op {
            BinaryOp::Add => left.checked_add(right)?,
            BinaryOp::Sub => left.checked_sub(right)?,
            BinaryOp::Mul => left.checked_mul(right)?,
            BinaryOp::Div => left.checked_div(right)?,
            _ => return None,
        })),
        _ => None,
    }
}

fn value_to_param(value: &Value) -> crate::ir::ParamValue {
    match value {
        Value::Unit => crate::ir::ParamValue::Unit,
        Value::Bool(value) => crate::ir::ParamValue::Bool(*value),
        Value::I64(value) => crate::ir::ParamValue::I64(*value),
        Value::F64(value) => crate::ir::ParamValue::F64(*value),
        Value::String(value) => crate::ir::ParamValue::String(value.clone()),
        Value::Duration(value) => crate::ir::ParamValue::Duration(*value),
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
