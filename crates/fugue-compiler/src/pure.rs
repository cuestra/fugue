//! Typed pure package functions and their bounded evaluator.
//!
//! Functions are checked against package records and functions, lowered to a
//! small typed expression representation, then evaluated by the bounded
//! evaluator below. Nothing here can access the graph executor, clocks,
//! randomness, devices or effects.

use std::collections::BTreeMap;
use std::sync::Arc;

use fugue_ir::Duration;

use crate::ast::{BinaryOp, Expr, Literal, TypeExpr, UnaryOp};
use crate::compiler::PackageRegistry;
use crate::source::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PureType {
    Unit,
    Bool,
    I64,
    F64,
    String,
    Duration,
    Asset(String),
    Record(String),
    List(Box<PureType>),
    Option(Box<PureType>),
    Result(Box<PureType>, Box<PureType>),
    Map(Box<PureType>),
}

impl PureType {
    pub fn name(&self) -> String {
        match self {
            PureType::Unit => "Unit".to_owned(),
            PureType::Bool => "Bool".to_owned(),
            PureType::I64 => "I64".to_owned(),
            PureType::F64 => "F64".to_owned(),
            PureType::String => "String".to_owned(),
            PureType::Asset(kind) => format!("Asset<{kind}>"),
            PureType::Duration => "Duration".to_owned(),
            PureType::Record(name) => name.clone(),
            PureType::List(inner) => format!("List<{}>", inner.name()),
            PureType::Option(inner) => format!("Option<{}>", inner.name()),
            PureType::Result(ok, err) => format!("Result<{}, {}>", ok.name(), err.name()),
            PureType::Map(value) => format!("Map<{}>", value.name()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PureValue {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
    Asset(fugue_ir::AssetRef),
    List(Vec<PureValue>),
    Option(Option<Box<PureValue>>),
    ResultOk(Box<PureValue>),
    ResultErr(Box<PureValue>),
    Map(BTreeMap<String, PureValue>),
    Record(BTreeMap<String, PureValue>),
}

impl PureValue {
    pub fn value_type(&self) -> PureType {
        match self {
            PureValue::Unit => PureType::Unit,
            PureValue::Bool(_) => PureType::Bool,
            PureValue::I64(_) => PureType::I64,
            PureValue::F64(_) => PureType::F64,
            PureValue::String(_) => PureType::String,
            PureValue::Asset(a) => PureType::Asset(a.kind.clone()),
            PureValue::Duration(_) => PureType::Duration,
            PureValue::List(values) => PureType::List(Box::new(
                values
                    .first()
                    .map(PureValue::value_type)
                    .unwrap_or(PureType::Unit),
            )),
            PureValue::Option(Some(value)) => PureType::Option(Box::new(value.value_type())),
            PureValue::Option(None) => PureType::Option(Box::new(PureType::Unit)),
            PureValue::ResultOk(value) => {
                PureType::Result(Box::new(value.value_type()), Box::new(PureType::Unit))
            }
            PureValue::ResultErr(value) => {
                PureType::Result(Box::new(PureType::Unit), Box::new(value.value_type()))
            }
            PureValue::Map(values) => PureType::Map(Box::new(
                values
                    .values()
                    .next()
                    .map(PureValue::value_type)
                    .unwrap_or(PureType::Unit),
            )),
            PureValue::Record(_) => PureType::Record("<record>".to_owned()),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PureValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PureValue::F64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_record(&self) -> Option<&BTreeMap<String, PureValue>> {
        match self {
            PureValue::Record(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[PureValue]> {
        match self {
            PureValue::List(values) => Some(values),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PureError {
    pub code: &'static str,
    pub message: String,
    pub function: Option<String>,
    pub span: Option<Span>,
}

impl std::fmt::Display for PureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        if let Some(function) = &self.function {
            write!(f, " in `{function}`")?;
        }
        if let Some(span) = self.span {
            write!(f, " at bytes {}..{}", span.start, span.end)?;
        }
        Ok(())
    }
}

impl std::error::Error for PureError {}

fn error(code: &'static str, message: impl Into<String>, span: Option<Span>) -> PureError {
    PureError {
        code,
        message: message.into(),
        function: None,
        span,
    }
}

fn pure_error_for(
    code: &'static str,
    message: impl Into<String>,
    span: Option<Span>,
    function: Option<String>,
) -> PureError {
    PureError {
        code,
        message: message.into(),
        function,
        span,
    }
}

#[derive(Clone, Debug)]
pub struct EvalLimits {
    pub max_steps: usize,
    pub max_depth: usize,
    pub max_collection: usize,
    pub max_bytes: usize,
}

impl Default for EvalLimits {
    fn default() -> Self {
        Self {
            max_steps: 100_000,
            max_depth: 64,
            max_collection: 10_000,
            max_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
struct RecordDef {
    name: String,
    package: String,
    fields: BTreeMap<String, TypeExpr>,
}

#[derive(Clone, Debug)]
struct FunctionDef {
    package: String,
    name: String,
    span: Span,
    params: Vec<(String, TypeExpr)>,
    return_type: TypeExpr,
    body: Expr,
}

#[derive(Debug)]
struct World {
    records: BTreeMap<String, RecordDef>,
    functions: BTreeMap<String, FunctionDef>,
}

fn build_world(registry: &PackageRegistry) -> World {
    let mut records = BTreeMap::new();
    for (package, record) in registry.record_decls() {
        let full = format!("{package}::{}", record.name);
        records.insert(
            full.clone(),
            RecordDef {
                name: record.name.clone(),
                package: package.to_owned(),
                fields: record
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            },
        );
        let _ = full;
    }
    let mut functions = BTreeMap::new();
    for (package, function) in registry.function_decls() {
        let full = format!("{package}::{}", function.name);
        functions.insert(
            full.clone(),
            FunctionDef {
                package: package.to_owned(),
                name: function.name.clone(),
                span: function.span,
                params: function
                    .params
                    .iter()
                    .map(|param| (param.name.clone(), param.ty.clone()))
                    .collect(),
                return_type: function.return_type.clone(),
                body: function.body.clone(),
            },
        );
    }
    World { records, functions }
}

#[derive(Clone, Debug)]
enum CallTarget {
    Function(String),
    Builtin(&'static str),
    Some,
    Ok,
    Err,
    NoneOption,
}

#[derive(Clone, Debug)]
struct TypedExpr {
    ty: PureType,
    kind: TypedKind,
    span: Span,
}

#[derive(Clone, Debug)]
enum TypedKind {
    Const(PureValue),
    Var(String),
    Field(Box<TypedExpr>, String),
    Call {
        target: CallTarget,
        args: Vec<TypedExpr>,
    },
    Unary {
        op: UnaryOp,
        value: Box<TypedExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    If {
        condition: Box<TypedExpr>,
        then_branch: Box<TypedExpr>,
        else_branch: Box<TypedExpr>,
    },
    Block {
        bindings: Vec<(String, TypedExpr)>,
        result: Box<TypedExpr>,
    },
    List(Vec<TypedExpr>),
    Record {
        fields: Vec<(String, TypedExpr)>,
    },
}

#[derive(Clone, Debug)]
pub struct CheckedFunction {
    pub package: String,
    pub name: String,
    pub span: Span,
    pub params: Vec<(String, PureType)>,
    pub return_type: PureType,
    body: Arc<TypedExpr>,
}

#[derive(Default)]
struct EvalState {
    steps: usize,
    allocated: usize,
    depth: usize,
    functions: Vec<String>,
    limits: EvalLimits,
}

impl EvalState {
    fn new(limits: EvalLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    fn work(&mut self, amount: usize, span: Span) -> Result<(), PureError> {
        self.steps = self.steps.saturating_add(amount);
        if self.steps > self.limits.max_steps {
            return Err(self.error(
                "E_PURE_BUDGET",
                format!("evaluation exceeded {} steps", self.limits.max_steps),
                span,
            ));
        }
        Ok(())
    }

    fn step(&mut self, span: Span) -> Result<(), PureError> {
        self.work(1, span)
    }

    fn error(&self, code: &'static str, message: impl Into<String>, span: Span) -> PureError {
        let mut error = error(code, message, Some(span));
        error.function = self.functions.last().cloned();
        error
    }

    fn check_collection(&self, len: usize, span: Span) -> Result<(), PureError> {
        if len > self.limits.max_collection {
            return Err(self.error(
                "E_PURE_BUDGET",
                format!(
                    "collection size {len} exceeds limit {}",
                    self.limits.max_collection
                ),
                span,
            ));
        }
        Ok(())
    }

    fn allocate(&mut self, value: &PureValue, span: Span) -> Result<(), PureError> {
        let size = value_bytes(value);
        self.allocated = self.allocated.saturating_add(size);
        if self.allocated > self.limits.max_bytes {
            return Err(self.error(
                "E_PURE_BUDGET",
                format!(
                    "allocated value bytes {} exceed limit {}",
                    self.allocated, self.limits.max_bytes
                ),
                span,
            ));
        }
        Ok(())
    }
}

fn value_bytes(value: &PureValue) -> usize {
    match value {
        PureValue::Unit
        | PureValue::Bool(_)
        | PureValue::I64(_)
        | PureValue::F64(_)
        | PureValue::Duration(_) => 0,
        PureValue::Asset(a) => a.kind.len() + a.locator.len(),
        PureValue::String(value) => value.len(),
        PureValue::List(values) => {
            values.len() * 24 + values.iter().map(value_bytes).sum::<usize>()
        }
        PureValue::Option(value) => value.as_ref().map(|value| value_bytes(value)).unwrap_or(0),
        PureValue::ResultOk(value) | PureValue::ResultErr(value) => value_bytes(value),
        PureValue::Map(values) => {
            values.len() * 48
                + values
                    .iter()
                    .map(|(key, value)| key.len() + value_bytes(value))
                    .sum::<usize>()
        }
        PureValue::Record(fields) => {
            fields.len() * 48
                + fields
                    .iter()
                    .map(|(key, value)| key.len() + value_bytes(value))
                    .sum::<usize>()
        }
    }
}

#[derive(Debug)]
pub struct FunctionEnv {
    world: World,
    checked: BTreeMap<String, CheckedFunction>,
    checking: Vec<String>,
    sources: BTreeMap<String, std::sync::Arc<str>>,
    revision: u64,
}

impl FunctionEnv {
    pub fn new(registry: &PackageRegistry) -> Self {
        Self {
            world: build_world(registry),
            checked: BTreeMap::new(),
            checking: Vec::new(),
            sources: registry.sources.clone(),
            revision: registry.revision(),
        }
    }

    /// The package registry revision this environment was lowered from.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Rebuild the environment when package source changed. Checked exports
    /// and the function lookup table are invalidated together.
    pub fn sync(&mut self, registry: &PackageRegistry) {
        // Independent registries (and forks) may have equal counters. Compare
        // exact source snapshots including all transitive dependencies.
        self.revision = registry.revision();
        if self.sources != registry.sources {
            *self = Self::new(registry);
        }
    }

    /// Type-check every pure function declared by `package`.
    pub fn check_package(&mut self, package: &str) -> Vec<PureError> {
        let prefix = format!("{package}::");
        let keys = self
            .world
            .functions
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        for key in keys {
            if let Err(error) = self.check_function(&key) {
                errors.push(error);
            }
        }
        errors
    }

    /// Type-check every pure function in every registered package.
    pub fn check_all(&mut self) -> Vec<PureError> {
        let keys = self.world.functions.keys().cloned().collect::<Vec<_>>();
        let mut errors = Vec::new();
        for key in keys {
            if let Err(error) = self.check_function(&key) {
                errors.push(error);
            }
        }
        errors
    }

    fn lookup_function(&self, package: &str, name: &str) -> Result<String, PureError> {
        if self.world.functions.contains_key(name) {
            return Ok(name.to_owned());
        }
        let local = format!("{package}::{name}");
        if self.world.functions.contains_key(&local) {
            return Ok(local);
        }
        let matches = self
            .world
            .functions
            .keys()
            .filter(|key| key.rsplit("::").next() == Some(name))
            .cloned()
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(error(
                "E_PURE_UNKNOWN",
                format!("unknown pure function `{name}`"),
                None,
            )),
            _ => Err(error(
                "E_PURE_UNKNOWN",
                format!(
                    "ambiguous pure function `{name}`; qualify it as one of {}",
                    matches.join(", ")
                ),
                None,
            )),
        }
    }

    fn lookup_record(&self, package: &str, name: &str) -> Result<String, PureError> {
        if self.world.records.contains_key(name) {
            return Ok(name.to_owned());
        }
        let local = format!("{package}::{name}");
        if self.world.records.contains_key(&local) {
            return Ok(local);
        }
        let matches = self
            .world
            .records
            .keys()
            .filter(|key| key.rsplit("::").next() == Some(name))
            .cloned()
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(error(
                "E_PURE_UNKNOWN",
                format!("unknown record `{name}`"),
                None,
            )),
            _ => Err(error(
                "E_PURE_UNKNOWN",
                format!(
                    "ambiguous record `{name}`; qualify it as one of {}",
                    matches.join(", ")
                ),
                None,
            )),
        }
    }

    fn resolve_type(&self, package: &str, ty: &TypeExpr) -> Result<PureType, PureError> {
        let TypeExpr::Path { path, args, span } = ty;
        let name = path.join("::");
        let unary = |index: usize| -> Result<PureType, PureError> {
            let arg = args.get(index).ok_or_else(|| {
                error(
                    "E_PURE_TYPE",
                    format!("type `{name}` has the wrong number of arguments"),
                    Some(*span),
                )
            })?;
            self.resolve_type(package, arg)
        };
        match name.as_str() {
            "Unit" => Ok(PureType::Unit),
            "Bool" => Ok(PureType::Bool),
            "I64" => Ok(PureType::I64),
            "F64" => Ok(PureType::F64),
            "String" => Ok(PureType::String),
            "Duration" => Ok(PureType::Duration),
            "Asset" if args.len() == 1 => {
                let TypeExpr::Path {
                    path,
                    args: kind_args,
                    ..
                } = &args[0];
                if path.len() != 1 || !kind_args.is_empty() {
                    return Err(error("E_PURE_TYPE", "expected an asset kind", Some(*span)));
                }
                Ok(PureType::Asset(path[0].clone()))
            }
            "List" if args.len() == 1 => Ok(PureType::List(Box::new(unary(0)?))),
            "Option" if args.len() == 1 => Ok(PureType::Option(Box::new(unary(0)?))),
            "Map" if args.len() == 1 => Ok(PureType::Map(Box::new(unary(0)?))),
            "Result" if args.len() == 2 => {
                Ok(PureType::Result(Box::new(unary(0)?), Box::new(unary(1)?)))
            }
            _ if args.is_empty() => Ok(PureType::Record(
                self.lookup_record(package, &name).map_err(|mut error| {
                    error.span = Some(*span);
                    error
                })?,
            )),
            _ => Err(error(
                "E_PURE_TYPE",
                format!("unsupported pure type `{name}`"),
                Some(*span),
            )),
        }
    }

    fn check_function(&mut self, key: &str) -> Result<CheckedFunction, PureError> {
        if let Some(checked) = self.checked.get(key) {
            return Ok(checked.clone());
        }
        if self.checking.iter().any(|name| name == key) {
            return Err(error(
                "E_PURE_RECURSION",
                format!("recursive pure function call involving `{key}`"),
                None,
            ));
        }
        let definition = self.world.functions.get(key).cloned().ok_or_else(|| {
            error(
                "E_PURE_UNKNOWN",
                format!("unknown pure function `{key}`"),
                None,
            )
        })?;
        let span = definition.span;
        let mut params = Vec::new();
        for (name, ty) in &definition.params {
            if params
                .iter()
                .any(|(existing, _): &(String, PureType)| existing == name)
            {
                return Err(pure_error_for(
                    "E_PURE_TYPE",
                    format!("parameter `{name}` is declared twice"),
                    Some(span),
                    Some(key.to_owned()),
                ));
            }
            let resolved = self
                .resolve_type(&definition.package, ty)
                .map_err(|mut error| {
                    if error.function.is_none() {
                        error.function = Some(key.to_owned());
                    }
                    if error.span.is_none() {
                        error.span = Some(span);
                    }
                    error
                })?;
            params.push((name.clone(), resolved));
        }
        let return_type = self
            .resolve_type(&definition.package, &definition.return_type)
            .map_err(|mut error| {
                if error.function.is_none() {
                    error.function = Some(key.to_owned());
                }
                if error.span.is_none() {
                    error.span = Some(span);
                }
                error
            })?;
        self.checking.push(key.to_owned());
        let mut checker = Checker {
            env: self,
            package: definition.package.clone(),
            function: key.to_owned(),
            locals: params.iter().cloned().collect::<BTreeMap<_, _>>(),
        };
        let body_result = checker.check_expr(&definition.body, Some(&return_type));
        if let Err(mut error) = body_result {
            if error.function.is_none() {
                error.function = Some(key.to_owned());
            }
            self.checking.pop();
            return Err(error);
        }
        let body = body_result.expect("checked above");
        if body.ty != return_type {
            self.checking.pop();
            return Err(pure_error_for(
                "E_PURE_TYPE",
                format!(
                    "function `{key}` returns {} but its body is {}",
                    return_type.name(),
                    body.ty.name()
                ),
                Some(definition.body.span()),
                Some(key.to_owned()),
            ));
        }
        self.checking.pop();
        let checked = CheckedFunction {
            package: definition.package.clone(),
            name: definition.name.clone(),
            span: definition.span,
            params,
            return_type,
            body: Arc::new(body),
        };
        self.checked.insert(key.to_owned(), checked.clone());
        Ok(checked)
    }
}

struct Checker<'a> {
    env: &'a mut FunctionEnv,
    package: String,
    function: String,
    locals: BTreeMap<String, PureType>,
}

impl<'a> Checker<'a> {
    fn error(&self, code: &'static str, message: impl Into<String>, span: Span) -> PureError {
        let mut error = error(code, message, Some(span));
        error.function = Some(self.function.clone());
        error
    }

    fn check_expr(
        &mut self,
        expr: &Expr,
        expected: Option<&PureType>,
    ) -> Result<TypedExpr, PureError> {
        match expr {
            Expr::Literal { value, span } => {
                let (ty, value) = match value {
                    Literal::String(value) => (PureType::String, PureValue::String(value.clone())),
                    Literal::Bool(value) => (PureType::Bool, PureValue::Bool(*value)),
                    Literal::Unit => (PureType::Unit, PureValue::Unit),
                    Literal::Number { value, unit } => match unit.as_deref() {
                        None => (PureType::F64, PureValue::F64(*value)),
                        Some("ms") => (
                            PureType::Duration,
                            PureValue::Duration(Duration::from_nanos(
                                (*value * 1_000_000.0) as i64,
                            )),
                        ),
                        Some("s") => (
                            PureType::Duration,
                            PureValue::Duration(Duration::from_nanos(
                                (*value * 1_000_000_000.0) as i64,
                            )),
                        ),
                        Some(other) => {
                            return Err(self.error(
                                "E_PURE_LITERAL",
                                format!("unsupported unit `{other}` in pure function"),
                                *span,
                            ));
                        }
                    },
                };
                Ok(TypedExpr {
                    ty,
                    kind: TypedKind::Const(value),
                    span: *span,
                })
            }
            Expr::Path { segments, span, .. } => {
                if segments.len() == 1 {
                    let name = &segments[0];
                    if name == "None" {
                        return match expected {
                            Some(PureType::Option(inner)) => Ok(TypedExpr {
                                ty: PureType::Option(inner.clone()),
                                kind: TypedKind::Call {
                                    target: CallTarget::NoneOption,
                                    args: Vec::new(),
                                },
                                span: *span,
                            }),
                            Some(other) => Err(self.error(
                                "E_PURE_TYPE",
                                format!("None is Option but expected {}", other.name()),
                                *span,
                            )),
                            None => Err(self.error(
                                "E_PURE_TYPE",
                                "None needs an expected Option type",
                                *span,
                            )),
                        };
                    }
                    if let Some(ty) = self.locals.get(name) {
                        return Ok(TypedExpr {
                            ty: ty.clone(),
                            kind: TypedKind::Var(name.clone()),
                            span: *span,
                        });
                    }
                    return Err(self.error(
                        "E_PURE_UNKNOWN",
                        format!("unknown pure value `{name}`"),
                        *span,
                    ));
                }
                let base_name = &segments[0];
                let Some(base_ty) = self.locals.get(base_name).cloned() else {
                    return Err(self.error(
                        "E_PURE_UNKNOWN",
                        format!("unknown pure value `{base_name}`"),
                        *span,
                    ));
                };
                let mut expr = TypedExpr {
                    ty: base_ty,
                    kind: TypedKind::Var(base_name.clone()),
                    span: *span,
                };
                for field_name in &segments[1..] {
                    if matches!(expr.ty, PureType::Asset(_))
                        && matches!(field_name.as_str(), "kind" | "locator")
                    {
                        expr = TypedExpr {
                            ty: PureType::String,
                            kind: TypedKind::Field(Box::new(expr), field_name.clone()),
                            span: *span,
                        };
                        continue;
                    }
                    let PureType::Record(record_name) = &expr.ty else {
                        return Err(self.error(
                            "E_PURE_FIELD",
                            format!(
                                "field access `{field_name}` requires a record, found {}",
                                expr.ty.name()
                            ),
                            *span,
                        ));
                    };
                    let record = self
                        .env
                        .world
                        .records
                        .get(record_name)
                        .cloned()
                        .ok_or_else(|| {
                            self.error("E_PURE_UNKNOWN", "record type disappeared", *span)
                        })?;
                    let field_ty = record.fields.get(field_name).ok_or_else(|| {
                        self.error(
                            "E_PURE_FIELD",
                            format!("record `{record_name}` has no field `{field_name}`"),
                            *span,
                        )
                    })?;
                    let ty = self.env.resolve_type(&record.package, field_ty)?;
                    expr = TypedExpr {
                        ty,
                        kind: TypedKind::Field(Box::new(expr), field_name.clone()),
                        span: *span,
                    };
                }
                Ok(expr)
            }
            Expr::Unary { op, value, span } => {
                let value = self.check_expr(value, None)?;
                let ty = match op {
                    UnaryOp::Not if value.ty == PureType::Bool => PureType::Bool,
                    UnaryOp::Neg if matches!(value.ty, PureType::I64 | PureType::F64) => {
                        value.ty.clone()
                    }
                    _ => {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!("unary operator is not valid for {}", value.ty.name()),
                            *span,
                        ));
                    }
                };
                Ok(TypedExpr {
                    ty,
                    kind: TypedKind::Unary {
                        op: *op,
                        value: Box::new(value),
                    },
                    span: *span,
                })
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let left = self.check_expr(left, Some(&PureType::Bool))?;
                    let right = self.check_expr(right, Some(&PureType::Bool))?;
                    if left.ty != PureType::Bool || right.ty != PureType::Bool {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!(
                                "logical operators require Bool operands, found {} and {}",
                                left.ty.name(),
                                right.ty.name()
                            ),
                            *span,
                        ));
                    }
                    return Ok(TypedExpr {
                        ty: PureType::Bool,
                        kind: TypedKind::Binary {
                            op: *op,
                            left: Box::new(left),
                            right: Box::new(right),
                        },
                        span: *span,
                    });
                }
                let left = self.check_expr(left, None)?;
                let right = self.check_expr(right, Some(&left.ty))?;
                let ty = match op {
                    BinaryOp::Eq | BinaryOp::Ne => {
                        if left.ty != right.ty {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "cannot compare {} with {}",
                                    left.ty.name(),
                                    right.ty.name()
                                ),
                                *span,
                            ));
                        }
                        PureType::Bool
                    }
                    BinaryOp::And | BinaryOp::Or => unreachable!(),
                    BinaryOp::Add
                        if left.ty == PureType::String && right.ty == PureType::String =>
                    {
                        PureType::String
                    }
                    BinaryOp::Add
                        if matches!(left.ty, PureType::List(_)) && left.ty == right.ty =>
                    {
                        left.ty.clone()
                    }
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                        if !matches!(left.ty, PureType::F64 | PureType::I64) || left.ty != right.ty
                        {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "arithmetic requires matching numeric types, found {} and {}",
                                    left.ty.name(),
                                    right.ty.name()
                                ),
                                *span,
                            ));
                        }
                        left.ty.clone()
                    }
                    BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                        if !matches!(left.ty, PureType::F64 | PureType::I64) || left.ty != right.ty
                        {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "comparison requires matching numeric types, found {} and {}",
                                    left.ty.name(),
                                    right.ty.name()
                                ),
                                *span,
                            ));
                        }
                        PureType::Bool
                    }
                    BinaryOp::Pipe => {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            "pipeline expressions are not supported in pure functions",
                            *span,
                        ));
                    }
                };
                Ok(TypedExpr {
                    ty,
                    kind: TypedKind::Binary {
                        op: *op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    span: *span,
                })
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => {
                let condition = self.check_expr(condition, Some(&PureType::Bool))?;
                if condition.ty != PureType::Bool {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!("if condition must be Bool, found {}", condition.ty.name()),
                        condition.span,
                    ));
                }
                let then_branch = self.check_expr(then_branch, expected)?;
                let else_branch = self.check_expr(else_branch, Some(&then_branch.ty))?;
                if then_branch.ty != else_branch.ty {
                    return Err(self.error(
                        "E_PURE_BRANCH",
                        format!(
                            "if branches have different types {} and {}",
                            then_branch.ty.name(),
                            else_branch.ty.name()
                        ),
                        *span,
                    ));
                }
                if let Some(expected) = expected
                    && then_branch.ty != *expected
                {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!(
                            "if expression is {} but expected {}",
                            then_branch.ty.name(),
                            expected.name()
                        ),
                        *span,
                    ));
                }
                Ok(TypedExpr {
                    ty: then_branch.ty.clone(),
                    kind: TypedKind::If {
                        condition: Box::new(condition),
                        then_branch: Box::new(then_branch),
                        else_branch: Box::new(else_branch),
                    },
                    span: *span,
                })
            }
            Expr::Block {
                bindings,
                result,
                span,
            } => {
                let saved = self.locals.clone();
                let mut typed_bindings = Vec::new();
                for binding in bindings {
                    let expected_binding = binding
                        .ty
                        .as_ref()
                        .map(|ty| self.env.resolve_type(&self.package, ty))
                        .transpose()?;
                    let value = self.check_expr(&binding.value, expected_binding.as_ref())?;
                    if let Some(explicit) = expected_binding
                        && explicit != value.ty
                    {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!(
                                "local `{}` is {} but initializer is {}",
                                binding.name,
                                explicit.name(),
                                value.ty.name()
                            ),
                            binding.span,
                        ));
                    }
                    self.locals.insert(binding.name.clone(), value.ty.clone());
                    typed_bindings.push((binding.name.clone(), value));
                }
                let result = self.check_expr(result, expected)?;
                self.locals = saved;
                Ok(TypedExpr {
                    ty: result.ty.clone(),
                    kind: TypedKind::Block {
                        bindings: typed_bindings,
                        result: Box::new(result),
                    },
                    span: *span,
                })
            }
            Expr::List { values, span } => {
                let element_expected = match expected {
                    Some(PureType::List(inner)) => Some((**inner).clone()),
                    _ => None,
                };
                let mut typed = Vec::new();
                let mut element_type = element_expected.clone();
                for value in values {
                    let checked = self.check_expr(value, element_type.as_ref())?;
                    if let Some(existing) = &element_type {
                        if existing != &checked.ty {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "list element is {} but expected {}",
                                    checked.ty.name(),
                                    existing.name()
                                ),
                                value.span(),
                            ));
                        }
                    } else {
                        element_type = Some(checked.ty.clone());
                    }
                    typed.push(checked);
                }
                let element_type = element_type.ok_or_else(|| {
                    self.error("E_PURE_TYPE", "empty list needs an expected type", *span)
                })?;
                Ok(TypedExpr {
                    ty: PureType::List(Box::new(element_type)),
                    kind: TypedKind::List(typed),
                    span: *span,
                })
            }
            Expr::Construct { path, fields, span } => {
                let name = path.join("::");
                let record_key =
                    self.env
                        .lookup_record(&self.package, &name)
                        .map_err(|mut e| {
                            e.span = Some(*span);
                            e.function = Some(self.function.clone());
                            e
                        })?;
                let record = self
                    .env
                    .world
                    .records
                    .get(&record_key)
                    .cloned()
                    .ok_or_else(|| {
                        self.error("E_PURE_UNKNOWN", "record type disappeared", *span)
                    })?;
                let mut typed_fields = Vec::new();
                let mut seen = BTreeMap::new();
                for field in fields {
                    if seen.contains_key(&field.name) {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!("field `{}` is specified twice", field.name),
                            field.span,
                        ));
                    }
                    let field_ty_expr = record.fields.get(&field.name).ok_or_else(|| {
                        self.error(
                            "E_PURE_TYPE",
                            format!("record `{}` has no field `{}`", record.name, field.name),
                            field.span,
                        )
                    })?;
                    let field_ty = self.env.resolve_type(&record.package, field_ty_expr)?;
                    let value = self.check_expr(&field.value, Some(&field_ty))?;
                    if value.ty != field_ty {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!(
                                "field `{}` is {} but value is {}",
                                field.name,
                                field_ty.name(),
                                value.ty.name()
                            ),
                            field.span,
                        ));
                    }
                    seen.insert(field.name.clone(), ());
                    typed_fields.push((field.name.clone(), value));
                }
                for name in record.fields.keys() {
                    if !seen.contains_key(name) {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!("record `{}` is missing field `{name}`", record.name),
                            *span,
                        ));
                    }
                }
                Ok(TypedExpr {
                    ty: PureType::Record(record_key),
                    kind: TypedKind::Record {
                        fields: typed_fields,
                    },
                    span: *span,
                })
            }
            Expr::Call { callee, args, span } => self.check_call(callee, args, expected, *span),
            Expr::Tuple { span, .. } => Err(self.error(
                "E_PURE_TYPE",
                "tuples are not supported in pure functions",
                *span,
            )),
            Expr::Action { span, .. } => Err(self.error(
                "E_PURE_EFFECT",
                "actions and effects are not permitted in pure functions",
                *span,
            )),
        }
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[crate::ast::Arg],
        expected: Option<&PureType>,
        span: Span,
    ) -> Result<TypedExpr, PureError> {
        let Expr::Path {
            segments,
            qualified,
            ..
        } = callee
        else {
            return Err(self.error(
                "E_PURE_CALL",
                "pure calls must name a function or builtin",
                span,
            ));
        };
        if args.iter().any(|arg| arg.name.is_some()) {
            return Err(self.error(
                "E_PURE_CALL",
                "pure function calls use positional arguments only",
                span,
            ));
        }
        let name = segments.join(".");
        if segments.len() == 1 && segments[0] == "Some" {
            if args.len() != 1 {
                return Err(self.error("E_PURE_CALL", "Some takes one argument", span));
            }
            let inner_expected = match expected {
                Some(PureType::Option(inner)) => Some((**inner).clone()),
                _ => None,
            };
            let value = self.check_expr(&args[0].value, inner_expected.as_ref())?;
            let ty = match expected {
                Some(PureType::Option(inner)) => PureType::Option(inner.clone()),
                Some(other) => {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!("Some is Option but expected {}", other.name()),
                        span,
                    ));
                }
                None => PureType::Option(Box::new(value.ty.clone())),
            };
            if let Some(PureType::Option(inner)) = expected
                && value.ty != **inner
            {
                return Err(self.error(
                    "E_PURE_TYPE",
                    format!(
                        "Some value is {} but expected {}",
                        value.ty.name(),
                        inner.name()
                    ),
                    args[0].span,
                ));
            }
            return Ok(TypedExpr {
                ty,
                kind: TypedKind::Call {
                    target: CallTarget::Some,
                    args: vec![value],
                },
                span,
            });
        }
        if segments.len() == 1 && (segments[0] == "Ok" || segments[0] == "Err") {
            let is_ok = segments[0] == "Ok";
            if args.len() != 1 {
                return Err(self.error("E_PURE_CALL", "Ok/Err take one argument", span));
            }
            let expected_inner = match expected {
                Some(PureType::Result(ok, err)) if is_ok => Some((**ok).clone()),
                Some(PureType::Result(_, err)) => Some((**err).clone()),
                _ => None,
            };
            let value = self.check_expr(&args[0].value, expected_inner.as_ref())?;
            if let Some(expected_inner) = &expected_inner
                && value.ty != *expected_inner
            {
                return Err(self.error(
                    "E_PURE_TYPE",
                    format!(
                        "{} value is {} but expected {}",
                        if is_ok { "Ok" } else { "Err" },
                        value.ty.name(),
                        expected_inner.name()
                    ),
                    args[0].span,
                ));
            }
            let ty = match expected {
                Some(PureType::Result(ok, err)) => PureType::Result(ok.clone(), err.clone()),
                Some(other) => {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!("Ok/Err is Result but expected {}", other.name()),
                        span,
                    ));
                }
                None if is_ok => {
                    PureType::Result(Box::new(value.ty.clone()), Box::new(PureType::Unit))
                }
                None => PureType::Result(Box::new(PureType::Unit), Box::new(value.ty.clone())),
            };
            return Ok(TypedExpr {
                ty,
                kind: TypedKind::Call {
                    target: if is_ok {
                        CallTarget::Ok
                    } else {
                        CallTarget::Err
                    },
                    args: vec![value],
                },
                span,
            });
        }
        if segments.len() == 1 && segments[0] == "None" {
            let ty = match expected {
                Some(PureType::Option(inner)) => PureType::Option(inner.clone()),
                Some(other) => {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!("None is Option but expected {}", other.name()),
                        span,
                    ));
                }
                None => {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        "None needs an expected Option type",
                        span,
                    ));
                }
            };
            return Ok(TypedExpr {
                ty,
                kind: TypedKind::Call {
                    target: CallTarget::NoneOption,
                    args: Vec::new(),
                },
                span,
            });
        }
        let builtin = match name.as_str() {
            "list.first" => Some("list.first"),
            "list.last" => Some("list.last"),
            "list.map" => Some("list.map"),
            "list.map_with" => Some("list.map_with"),
            "list.flat_map" => Some("list.flat_map"),
            "list.flat_map_with" => Some("list.flat_map_with"),
            "list.flat_map_by" => Some("list.flat_map_by"),
            "list.any" => Some("list.any"),
            "list.all" => Some("list.all"),
            "list.contains" => Some("list.contains"),
            "list.distinct" => Some("list.distinct"),
            "list.group_by" => Some("list.group_by"),
            "map.keys" => Some("map.keys"),
            "string.trim" => Some("string.trim"),
            "list.index_by" => Some("list.index_by"),
            "list.filter_map_with" => Some("list.filter_map_with"),
            "map.values" => Some("map.values"),
            "map.insert" => Some("map.insert"),
            "list.length" => Some("list.length"),
            "list.is_empty" => Some("list.is_empty"),
            "list.append" => Some("list.append"),
            "list.find_with" => Some("list.find_with"),
            "list.filter_with" => Some("list.filter_with"),
            "list.fold_with" => Some("list.fold_with"),
            "map.get" => Some("map.get"),
            "map.contains" => Some("map.contains"),
            "option.is_some" => Some("option.is_some"),
            "option.is_none" => Some("option.is_none"),
            "option.value" => Some("option.value"),
            "result.is_ok" => Some("result.is_ok"),
            "result.is_err" => Some("result.is_err"),
            "result.value" => Some("result.value"),
            "result.error" => Some("result.error"),
            _ => None,
        };
        if let Some(builtin) = builtin {
            return self.check_builtin_inner(builtin, args);
        }
        if !*qualified && segments.len() > 1 {
            return Err(self.error(
                "E_PURE_EFFECT",
                format!(
                    "call `{name}` looks like a graph operator or effect; pure functions may only call pure package functions"
                ),
                span,
            ));
        }
        let name = if *qualified {
            segments.join("::")
        } else {
            segments.join(".")
        };
        let key = self
            .env
            .lookup_function(&self.package, &name)
            .map_err(|mut e| {
                e.span = Some(span);
                e.function = Some(self.function.clone());
                e
            })?;
        let target = self.env.check_function(&key).map_err(|mut e| {
            if e.span.is_none() {
                e.span = Some(span);
            }
            if e.function.is_none() {
                e.function = Some(self.function.clone());
            }
            e
        })?;
        if target.params.len() != args.len() {
            return Err(self.error(
                "E_PURE_CALL",
                format!(
                    "function `{}` expects {} arguments, got {}",
                    target.name,
                    target.params.len(),
                    args.len()
                ),
                span,
            ));
        }
        let mut typed_args = Vec::new();
        for (arg, (_, param_ty)) in args.iter().zip(&target.params) {
            let value = self.check_expr(&arg.value, Some(param_ty))?;
            if value.ty != *param_ty {
                return Err(self.error(
                    "E_PURE_TYPE",
                    format!(
                        "argument for `{}` is {} but parameter is {}",
                        target.name,
                        value.ty.name(),
                        param_ty.name()
                    ),
                    arg.span,
                ));
            }
            typed_args.push(value);
        }
        Ok(TypedExpr {
            ty: target.return_type.clone(),
            kind: TypedKind::Call {
                target: CallTarget::Function(key),
                args: typed_args,
            },
            span,
        })
    }
}

impl<'a> Checker<'a> {
    fn callback(
        &mut self,
        arg: &crate::ast::Arg,
        params: &[PureType],
    ) -> Result<(TypedExpr, PureType), PureError> {
        let name = match &arg.value {
            Expr::Path {
                segments,
                qualified,
                ..
            } if segments.len() == 1 || *qualified => segments.join("::"),
            Expr::Literal {
                value: Literal::String(s),
                ..
            } => s.clone(),
            _ => return Err(self.error("E_PURE_CALL", "expected function name", arg.span)),
        };
        let key = self
            .env
            .lookup_function(&self.package, &name)
            .map_err(|e| self.error(e.code, e.message, arg.span))?;
        let checked = self.env.check_function(&key)?;
        if !checked.params.iter().map(|(_, t)| t).eq(params.iter()) {
            return Err(self.error(
                "E_PURE_TYPE",
                format!("incompatible callback `{name}`"),
                arg.span,
            ));
        }
        Ok((
            TypedExpr {
                ty: PureType::String,
                kind: TypedKind::Const(PureValue::String(key)),
                span: arg.span,
            },
            checked.return_type,
        ))
    }

    fn check_builtin_inner(
        &mut self,
        builtin: &'static str,
        args: &[crate::ast::Arg],
    ) -> Result<TypedExpr, PureError> {
        let span = args
            .first()
            .map(|arg| arg.span)
            .unwrap_or_else(|| Span::new(0, 0));
        let expect_arity = |count: usize| -> Result<(), PureError> {
            if args.len() != count {
                return Err(self.error(
                    "E_PURE_CALL",
                    format!(
                        "builtin `{builtin}` expects {count} arguments, got {}",
                        args.len()
                    ),
                    span,
                ));
            }
            Ok(())
        };
        if matches!(
            builtin,
            "list.map"
                | "list.map_with"
                | "list.flat_map"
                | "list.flat_map_with"
                | "list.flat_map_by"
                | "list.any"
                | "list.all"
                | "list.contains"
                | "list.distinct"
                | "list.group_by"
                | "map.keys"
                | "string.trim"
        ) {
            let by = builtin == "list.flat_map_by";
            let context = by || builtin.ends_with("_with");
            let unary = matches!(builtin, "string.trim" | "map.keys" | "list.distinct");
            expect_arity(if unary {
                1
            } else {
                2 + usize::from(context) + usize::from(by)
            })?;
            let input = self.check_expr(&args[0].value, None)?;
            let mut values = Vec::new();
            let ty = match (builtin, &input.ty) {
                ("string.trim", PureType::String) => PureType::String,
                ("map.keys", PureType::Map(_)) => PureType::List(Box::new(PureType::String)),
                ("list.distinct", PureType::List(_)) => input.ty.clone(),
                ("list.contains", PureType::List(t)) => {
                    let item = self.check_expr(&args[1].value, Some(t))?;
                    if item.ty != **t {
                        return Err(self.error("E_PURE_TYPE", "incompatible list item", span));
                    }
                    values.push(item);
                    PureType::Bool
                }
                (_, PureType::List(t)) if builtin.starts_with("list.") => {
                    let mut params = vec![(**t).clone()];
                    if by {
                        let (key, result) = self.callback(&args[1], &params)?;
                        if result != PureType::String {
                            return Err(self.error("E_PURE_TYPE", "expected String key", span));
                        }
                        values.push(key);
                        params.push(PureType::Bool);
                    }
                    let extra = if context {
                        let value = self.check_expr(&args[args.len() - 1].value, None)?;
                        params.push(value.ty.clone());
                        Some(value)
                    } else {
                        None
                    };
                    let (callback, result) = self.callback(&args[1 + usize::from(by)], &params)?;
                    values.push(callback);
                    values.extend(extra);
                    match (builtin, result) {
                        ("list.any" | "list.all", PureType::Bool) => PureType::Bool,
                        ("list.group_by", PureType::String) => {
                            PureType::Map(Box::new(input.ty.clone()))
                        }
                        ("list.map" | "list.map_with", ty) => PureType::List(Box::new(ty)),
                        (
                            "list.flat_map" | "list.flat_map_with" | "list.flat_map_by",
                            ty @ PureType::List(_),
                        ) => ty,
                        _ => {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                "incompatible callback result",
                                span,
                            ));
                        }
                    }
                }
                _ => {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!("invalid argument to {builtin}"),
                        span,
                    ));
                }
            };
            values.insert(0, input);
            return Ok(TypedExpr {
                ty,
                kind: TypedKind::Call {
                    target: CallTarget::Builtin(builtin),
                    args: values,
                },
                span,
            });
        }
        if matches!(builtin, "list.first" | "list.last") {
            expect_arity(1)?;
            let list = self.check_expr(&args[0].value, None)?;
            let PureType::List(t) = &list.ty else {
                return Err(self.error("E_PURE_TYPE", "expected list", span));
            };
            return Ok(TypedExpr {
                ty: PureType::Option(t.clone()),
                kind: TypedKind::Call {
                    target: CallTarget::Builtin(builtin),
                    args: vec![list],
                },
                span,
            });
        }
        let target = match builtin {
            "list.length" => {
                expect_arity(1)?;
                let list = self.check_expr(&args[0].value, None)?;
                if !matches!(list.ty, PureType::List(_)) {
                    return Err(self.error("E_PURE_TYPE", "list.length expects a list", span));
                }
                (
                    CallTarget::Builtin("list.length"),
                    vec![list],
                    PureType::I64,
                    None,
                )
            }
            "list.is_empty" => {
                expect_arity(1)?;
                let list = self.check_expr(&args[0].value, None)?;
                if !matches!(list.ty, PureType::List(_)) {
                    return Err(self.error("E_PURE_TYPE", "list.is_empty expects a list", span));
                }
                (
                    CallTarget::Builtin("list.is_empty"),
                    vec![list],
                    PureType::Bool,
                    None,
                )
            }
            "list.append" => {
                expect_arity(2)?;
                let list = self.check_expr(&args[0].value, None)?;
                let PureType::List(element) = &list.ty else {
                    return Err(self.error("E_PURE_TYPE", "list.append expects a list", span));
                };
                let value = self.check_expr(&args[1].value, Some(element))?;
                if value.ty != **element {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!(
                            "list.append value is {} but element is {}",
                            value.ty.name(),
                            element.name()
                        ),
                        args[1].span,
                    ));
                }
                let list_ty = list.ty.clone();
                (
                    CallTarget::Builtin("list.append"),
                    vec![list, value],
                    list_ty,
                    None,
                )
            }
            "map.values" | "map.insert" => {
                let insert = builtin == "map.insert";
                expect_arity(if insert { 3 } else { 1 })?;
                let map = self.check_expr(&args[0].value, None)?;
                let PureType::Map(inner) = &map.ty else {
                    return Err(self.error("E_PURE_TYPE", "expected Map", span));
                };
                let ty = if insert {
                    map.ty.clone()
                } else {
                    PureType::List(inner.clone())
                };
                let mut values = vec![];
                if insert {
                    for (arg, expected) in
                        [(&args[1], &PureType::String), (&args[2], inner.as_ref())]
                    {
                        let value = self.check_expr(&arg.value, Some(expected))?;
                        if &value.ty != expected {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                "invalid map insertion",
                                arg.span,
                            ));
                        }
                        values.push(value);
                    }
                }
                values.insert(0, map);
                (CallTarget::Builtin(builtin), values, ty, None)
            }
            "map.get" | "map.contains" => {
                expect_arity(2)?;
                let map = self.check_expr(&args[0].value, None)?;
                let PureType::Map(value_ty) = &map.ty else {
                    return Err(self.error("E_PURE_TYPE", "map operation expects a Map", span));
                };
                let key = self.check_expr(&args[1].value, Some(&PureType::String))?;
                if key.ty != PureType::String {
                    return Err(self.error("E_PURE_TYPE", "map key must be String", args[1].span));
                }
                let ty = if builtin == "map.get" {
                    PureType::Option(value_ty.clone())
                } else {
                    PureType::Bool
                };
                (CallTarget::Builtin(builtin), vec![map, key], ty, None)
            }
            "option.is_some" | "option.is_none" | "option.value" => {
                expect_arity(1)?;
                let value = self.check_expr(&args[0].value, None)?;
                let PureType::Option(inner) = &value.ty else {
                    return Err(self.error("E_PURE_TYPE", "option operation expects Option", span));
                };
                let ty = if builtin == "option.value" {
                    (**inner).clone()
                } else {
                    PureType::Bool
                };
                (CallTarget::Builtin(builtin), vec![value], ty, None)
            }
            "result.is_ok" | "result.is_err" | "result.value" | "result.error" => {
                expect_arity(1)?;
                let value = self.check_expr(&args[0].value, None)?;
                let PureType::Result(ok, err) = &value.ty else {
                    return Err(self.error("E_PURE_TYPE", "result operation expects Result", span));
                };
                let ty = match builtin {
                    "result.value" => (**ok).clone(),
                    "result.error" => (**err).clone(),
                    _ => PureType::Bool,
                };
                (CallTarget::Builtin(builtin), vec![value], ty, None)
            }
            "list.index_by"
            | "list.filter_map_with"
            | "list.fold_with"
            | "list.filter_with"
            | "list.find_with" => {
                let is_fold = builtin == "list.fold_with";
                let index = builtin == "list.index_by";
                expect_arity(if index {
                    2
                } else if is_fold {
                    4
                } else {
                    3
                })?;
                let list = self.check_expr(&args[0].value, None)?;
                let PureType::List(element) = &list.ty else {
                    return Err(self.error("E_PURE_TYPE", "list traversal expects a list", span));
                };
                let function_index = if is_fold { 2 } else { 1 };
                let extra_index = if is_fold { 3 } else { 2 };
                let function_name = match &args[function_index].value {
                    Expr::Path {
                        segments,
                        qualified,
                        ..
                    } if segments.len() == 1 || *qualified => segments.join("::"),
                    Expr::Literal {
                        value: Literal::String(name),
                        ..
                    } => name.clone(),
                    _ => {
                        return Err(self.error(
                            "E_PURE_CALL",
                            "collection function argument must name a function",
                            args[function_index].span,
                        ));
                    }
                };
                let key = self
                    .env
                    .lookup_function(&self.package, &function_name)
                    .map_err(|mut e| {
                        e.span = Some(args[function_index].span);
                        e.function = Some(self.function.clone());
                        e
                    })?;
                let target_fn = self.env.check_function(&key).map_err(|mut e| {
                    if e.span.is_none() {
                        e.span = Some(args[function_index].span);
                    }
                    if e.function.is_none() {
                        e.function = Some(self.function.clone());
                    }
                    e
                })?;
                let expected_arity = if index {
                    1
                } else if is_fold {
                    3
                } else {
                    2
                };
                if target_fn.params.len() != expected_arity {
                    return Err(self.error(
                        "E_PURE_CALL",
                        format!(
                            "collection helper `{function_name}` expects {expected_arity} parameters"
                        ),
                        args[function_index].span,
                    ));
                }
                let helper_param = |index: usize| -> PureType { target_fn.params[index].1.clone() };
                if index {
                    if **element != helper_param(0) || target_fn.return_type != PureType::String {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            "index helper must map an element to String",
                            span,
                        ));
                    }
                    let ty = PureType::Map(element.clone());
                    (
                        CallTarget::Builtin(builtin),
                        vec![list],
                        ty,
                        Some((function_index, key)),
                    )
                } else {
                    let extra = self.check_expr(
                        &args[extra_index].value,
                        Some(&helper_param(expected_arity - 1)),
                    )?;
                    if extra.ty != helper_param(expected_arity - 1) {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            "collection extra argument has the wrong type",
                            args[extra_index].span,
                        ));
                    }
                    if builtin == "list.filter_map_with" {
                        let PureType::Option(inner) = &target_fn.return_type else {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                "filter_map helper must return Option",
                                span,
                            ));
                        };
                        if **element != helper_param(0) {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                "wrong filter_map element",
                                span,
                            ));
                        }
                        (
                            CallTarget::Builtin(builtin),
                            vec![list, extra],
                            PureType::List(inner.clone()),
                            Some((function_index, key)),
                        )
                    } else if is_fold {
                        let initial = self.check_expr(&args[1].value, Some(&helper_param(0)))?;
                        if initial.ty != helper_param(0) {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                "fold initial value has the wrong type",
                                args[1].span,
                            ));
                        }
                        if **element != helper_param(1) {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "collection element is {} but helper expects {}",
                                    element.name(),
                                    helper_param(1).name()
                                ),
                                args[0].span,
                            ));
                        }
                        if target_fn.return_type != helper_param(0) {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "fold helper returns {} but accumulator is {}",
                                    target_fn.return_type.name(),
                                    helper_param(0).name()
                                ),
                                args[function_index].span,
                            ));
                        }
                        (
                            CallTarget::Builtin("list.fold_with"),
                            vec![list, initial, extra],
                            target_fn.return_type.clone(),
                            Some((function_index, key)),
                        )
                    } else {
                        let expected_element = helper_param(0);
                        if **element != expected_element {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "collection element is {} but helper expects {}",
                                    element.name(),
                                    expected_element.name()
                                ),
                                args[0].span,
                            ));
                        }
                        if target_fn.return_type != PureType::Bool {
                            return Err(self.error(
                                "E_PURE_TYPE",
                                format!(
                                    "collection predicate returns {} but must return Bool",
                                    target_fn.return_type.name()
                                ),
                                args[function_index].span,
                            ));
                        }
                        let ty = if builtin == "list.filter_with" {
                            list.ty.clone()
                        } else {
                            PureType::Option(element.clone())
                        };
                        (
                            CallTarget::Builtin(builtin),
                            vec![list, extra],
                            ty,
                            Some((function_index, key)),
                        )
                    }
                }
            }
            _ => {
                return Err(self.error(
                    "E_PURE_CALL",
                    format!("unknown pure builtin `{builtin}`"),
                    span,
                ));
            }
        };
        // Collection calls carry the resolved helper key as a final synthetic
        // string argument for evaluation.
        let (target_kind, mut typed_args, ty, helper_index) = target;
        if let Some((function_index, key)) = helper_index {
            typed_args.insert(
                function_index,
                TypedExpr {
                    ty: PureType::String,
                    kind: TypedKind::Const(PureValue::String(key)),
                    span: args[function_index].span,
                },
            );
        }
        Ok(TypedExpr {
            ty,
            kind: TypedKind::Call {
                target: target_kind,
                args: typed_args,
            },
            span,
        })
    }
}

impl FunctionEnv {
    /// Resolve a fully qualified record schema for host interface validation.
    pub fn record_fields(&self, name: &str) -> Result<BTreeMap<String, PureType>, PureError> {
        let record = self
            .world
            .records
            .get(name)
            .ok_or_else(|| error("E_PURE_UNKNOWN", format!("unknown record `{name}`"), None))?;
        record
            .fields
            .iter()
            .map(|(field, ty)| Ok((field.clone(), self.resolve_type(&record.package, ty)?)))
            .collect()
    }

    pub fn check_export(
        &mut self,
        package: &str,
        name: &str,
    ) -> Result<CheckedFunction, PureError> {
        let key = self.lookup_function(package, name).map_err(|mut error| {
            error.function = Some(format!("{package}::{name}"));
            error
        })?;
        self.check_function(&key)
    }

    fn host_value_matches(&self, value: &PureValue, ty: &PureType) -> Result<(), String> {
        let mismatch = || {
            format!(
                "expects {} but got {}",
                ty.name(),
                self.describe_value(value)
            )
        };
        match (value, ty) {
            (PureValue::Asset(asset), PureType::Asset(kind))
                if asset.kind == *kind && !asset.locator.trim().is_empty() =>
            {
                Ok(())
            }
            (PureValue::Unit, PureType::Unit)
            | (PureValue::Bool(_), PureType::Bool)
            | (PureValue::I64(_), PureType::I64)
            | (PureValue::F64(_), PureType::F64)
            | (PureValue::String(_), PureType::String)
            | (PureValue::Duration(_), PureType::Duration) => Ok(()),
            (PureValue::List(values), PureType::List(element)) => {
                for (index, value) in values.iter().enumerate() {
                    self.host_value_matches(value, element)
                        .map_err(|error| format!("list element {index} {error}"))?;
                }
                Ok(())
            }
            (PureValue::Option(Some(value)), PureType::Option(inner)) => {
                self.host_value_matches(value, inner)
            }
            (PureValue::Option(None), PureType::Option(_)) => Ok(()),
            (PureValue::ResultOk(value), PureType::Result(ok, _)) => {
                self.host_value_matches(value, ok)
            }
            (PureValue::ResultErr(value), PureType::Result(_, err)) => {
                self.host_value_matches(value, err)
            }
            (PureValue::Map(values), PureType::Map(value_ty)) => {
                for (key, value) in values {
                    self.host_value_matches(value, value_ty)
                        .map_err(|error| format!("map entry `{key}` {error}"))?;
                }
                Ok(())
            }
            (PureValue::Record(fields), PureType::Record(record_key)) => {
                let record = self
                    .world
                    .records
                    .get(record_key)
                    .ok_or_else(|| format!("unknown record type `{record_key}`"))?;
                if fields.len() != record.fields.len() {
                    return Err(format!(
                        "expects record `{}` with {} fields, got {}",
                        record.name,
                        record.fields.len(),
                        fields.len()
                    ));
                }
                for (name, field_expr) in &record.fields {
                    let Some(field_value) = fields.get(name) else {
                        return Err(format!(
                            "record `{}` is missing field `{name}`",
                            record.name
                        ));
                    };
                    let field_ty = self
                        .resolve_type(&record.package, field_expr)
                        .map_err(|error| error.to_string())?;
                    self.host_value_matches(field_value, &field_ty)
                        .map_err(|error| format!("field `{name}` {error}"))?;
                }
                Ok(())
            }
            _ => Err(mismatch()),
        }
    }

    fn describe_value(&self, value: &PureValue) -> String {
        match value {
            PureValue::List(values) => {
                if let Some(first) = values.first() {
                    format!("List<{}>", self.describe_value(first))
                } else {
                    "List<?>".to_owned()
                }
            }
            PureValue::Option(Some(value)) => format!("Option<{}>", self.describe_value(value)),
            PureValue::Option(None) => "Option<?>".to_owned(),
            PureValue::ResultOk(value) => {
                format!("Result<{}, ?>", self.describe_value(value))
            }
            PureValue::ResultErr(value) => {
                format!("Result<?, {}>", self.describe_value(value))
            }
            PureValue::Map(values) => match values.values().next() {
                Some(value) => format!("Map<{}>", self.describe_value(value)),
                None => "Map<?>".to_owned(),
            },
            PureValue::Record(fields) => {
                let names = fields.keys().cloned().collect::<Vec<_>>().join(", ");
                format!("record {{ {names} }}")
            }
            other => other.value_type().name(),
        }
    }

    fn validate_host_value(
        &self,
        value: &PureValue,
        ty: &PureType,
        limits: &EvalLimits,
    ) -> Result<(), (&'static str, String)> {
        self.host_value_matches(value, ty)
            .map_err(|error| ("E_PURE_TYPE", error))?;
        self.check_host_bounds(value, limits)
    }

    fn check_host_bounds(
        &self,
        value: &PureValue,
        limits: &EvalLimits,
    ) -> Result<(), (&'static str, String)> {
        let bytes = value_bytes(value);
        if bytes > limits.max_bytes {
            return Err((
                "E_PURE_BUDGET",
                format!(
                    "argument size {bytes} exceeds byte limit {}",
                    limits.max_bytes
                ),
            ));
        }
        match value {
            PureValue::List(values) => {
                if values.len() > limits.max_collection {
                    return Err((
                        "E_PURE_BUDGET",
                        format!(
                            "collection size {} exceeds limit {}",
                            values.len(),
                            limits.max_collection
                        ),
                    ));
                }
                for value in values {
                    self.check_host_bounds(value, limits)?;
                }
            }
            PureValue::Map(values) => {
                if values.len() > limits.max_collection {
                    return Err((
                        "E_PURE_BUDGET",
                        format!(
                            "collection size {} exceeds limit {}",
                            values.len(),
                            limits.max_collection
                        ),
                    ));
                }
                for value in values.values() {
                    self.check_host_bounds(value, limits)?;
                }
            }
            PureValue::Option(Some(value))
            | PureValue::ResultOk(value)
            | PureValue::ResultErr(value) => self.check_host_bounds(value, limits)?,
            PureValue::Record(fields) => {
                if fields.len() > limits.max_collection {
                    return Err((
                        "E_PURE_BUDGET",
                        format!(
                            "collection size {} exceeds limit {}",
                            fields.len(),
                            limits.max_collection
                        ),
                    ));
                }
                for value in fields.values() {
                    self.check_host_bounds(value, limits)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn call(
        &mut self,
        package: &str,
        name: &str,
        args: Vec<PureValue>,
        limits: &EvalLimits,
    ) -> Result<PureValue, PureError> {
        let key = self.lookup_function(package, name).map_err(|mut error| {
            if error.function.is_none() {
                error.function = Some(format!("{package}::{name}"));
            }
            error
        })?;
        let checked = self.check_function(&key)?;
        let context = |code, message| PureError {
            code,
            message,
            function: Some(key.clone()),
            span: Some(checked.span),
        };
        if checked.params.len() != args.len() {
            return Err(context(
                "E_PURE_CALL",
                format!(
                    "function `{}` expects {} arguments, got {}",
                    checked.name,
                    checked.params.len(),
                    args.len()
                ),
            ));
        }
        let mut locals = BTreeMap::new();
        let mut total_bytes = 0usize;
        for ((name, ty), value) in checked.params.iter().zip(args) {
            if let Err((code, message)) = self.validate_host_value(&value, ty, limits) {
                return Err(context(code, format!("argument `{name}` {message}")));
            }
            total_bytes = total_bytes.saturating_add(value_bytes(&value));
            if total_bytes > limits.max_bytes {
                return Err(context(
                    "E_PURE_BUDGET",
                    format!(
                        "arguments total {total_bytes} bytes, exceeding byte limit {}",
                        limits.max_bytes
                    ),
                ));
            }
            locals.insert(name.clone(), Arc::new(value));
        }
        if limits.max_depth == 0 {
            return Err(context(
                "E_PURE_BUDGET",
                format!("call depth exceeds limit {}", limits.max_depth),
            ));
        }
        let mut state = EvalState::new(limits.clone());
        state.depth = 1;
        state.functions.push(key);
        self.eval_expr(&checked.body, &mut locals, &mut state)
    }

    fn eval_function(
        &mut self,
        key: &str,
        args: &[Arc<PureValue>],
        state: &mut EvalState,
        call_span: Span,
    ) -> Result<PureValue, PureError> {
        let checked = self.check_function(key)?;
        if state.depth >= state.limits.max_depth {
            let mut error = state.error(
                "E_PURE_BUDGET",
                format!("call depth exceeds limit {}", state.limits.max_depth),
                call_span,
            );
            error.function = Some(key.to_owned());
            error.span = Some(call_span);
            return Err(error);
        }
        state.depth += 1;
        state.functions.push(key.to_owned());
        let mut locals = BTreeMap::new();
        for ((name, _), value) in checked.params.iter().zip(args) {
            locals.insert(name.clone(), value.clone());
        }
        let result = self.eval_expr(&checked.body, &mut locals, state);
        state.functions.pop();
        state.depth -= 1;
        result
    }

    // Passing a local into another call shares its immutable storage.
    // Charge a fresh allocation only when materialising an owned result.
    fn shared_expr(
        &mut self,
        expr: &TypedExpr,
        locals: &mut BTreeMap<String, Arc<PureValue>>,
        state: &mut EvalState,
    ) -> Result<Arc<PureValue>, PureError> {
        if let TypedKind::Var(name) = &expr.kind {
            state.step(expr.span)?;
            return locals.get(name).cloned().ok_or_else(|| {
                state.error(
                    "E_PURE_UNKNOWN",
                    format!("unbound local `{name}`"),
                    expr.span,
                )
            });
        }
        self.eval_expr(expr, locals, state).map(Arc::new)
    }

    fn eval_expr(
        &mut self,
        expr: &TypedExpr,
        locals: &mut BTreeMap<String, Arc<PureValue>>,
        state: &mut EvalState,
    ) -> Result<PureValue, PureError> {
        state.step(expr.span)?;
        let value = match &expr.kind {
            TypedKind::Const(value) => {
                let value = value.clone();
                state.allocate(&value, expr.span)?;
                value
            }
            TypedKind::Var(name) => {
                let value = locals.get(name).cloned().ok_or_else(|| {
                    state.error(
                        "E_PURE_UNKNOWN",
                        format!("unbound local `{name}`"),
                        expr.span,
                    )
                })?;
                state.allocate(&value, expr.span)?;
                (*value).clone()
            }
            TypedKind::Field(base, name) => {
                let base = self.shared_expr(base, locals, state)?;
                if let PureValue::Asset(asset) = base.as_ref() {
                    let value = PureValue::String(if name == "kind" {
                        asset.kind.clone()
                    } else {
                        asset.locator.clone()
                    });
                    state.allocate(&value, expr.span)?;
                    return Ok(value);
                }
                let PureValue::Record(fields) = base.as_ref() else {
                    return Err(state.error(
                        "E_PURE_FIELD",
                        "field access requires a record",
                        expr.span,
                    ));
                };
                let value = fields.get(name).cloned().ok_or_else(|| {
                    state.error(
                        "E_PURE_FIELD",
                        format!("record has no field `{name}`"),
                        expr.span,
                    )
                })?;
                state.allocate(&value, expr.span)?;
                value
            }
            TypedKind::List(values) => {
                let values = values
                    .iter()
                    .map(|value| self.eval_expr(value, locals, state))
                    .collect::<Result<Vec<_>, _>>()?;
                state.check_collection(values.len(), expr.span)?;
                let value = PureValue::List(values);
                state.allocate(&value, expr.span)?;
                value
            }
            TypedKind::Record { fields } => {
                let mut result = BTreeMap::new();
                for (name, value) in fields {
                    result.insert(name.clone(), self.eval_expr(value, locals, state)?);
                }
                state.check_collection(result.len(), expr.span)?;
                let value = PureValue::Record(result);
                state.allocate(&value, expr.span)?;
                value
            }
            TypedKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition = self.eval_expr(condition, locals, state)?;
                match condition.as_bool() {
                    Some(true) => self.eval_expr(then_branch, locals, state)?,
                    Some(false) => self.eval_expr(else_branch, locals, state)?,
                    None => {
                        return Err(state.error(
                            "E_PURE_TYPE",
                            "if condition must be Bool",
                            expr.span,
                        ));
                    }
                }
            }
            TypedKind::Block { bindings, result } => {
                let saved = locals.clone();
                for (name, value) in bindings {
                    let value = self.shared_expr(value, locals, state)?;
                    locals.insert(name.clone(), value);
                }
                let result = self.eval_expr(result, locals, state)?;
                *locals = saved;
                result
            }
            TypedKind::Unary { op, value } => {
                let value = self.eval_expr(value, locals, state)?;
                match (op, value) {
                    (UnaryOp::Not, PureValue::Bool(value)) => PureValue::Bool(!value),
                    (UnaryOp::Neg, PureValue::F64(value)) => PureValue::F64(-value),
                    (UnaryOp::Neg, PureValue::I64(value)) => {
                        PureValue::I64(value.checked_neg().ok_or_else(|| {
                            state.error("E_PURE_ARITHMETIC", "I64 negation overflow", expr.span)
                        })?)
                    }
                    _ => {
                        return Err(state.error(
                            "E_PURE_TYPE",
                            "invalid unary operation",
                            expr.span,
                        ));
                    }
                }
            }
            TypedKind::Binary { op, left, right } => {
                if matches!(op, BinaryOp::And | BinaryOp::Or) {
                    let left_value = self.eval_expr(left, locals, state)?;
                    let left_bool = left_value.as_bool().ok_or_else(|| {
                        state.error("E_PURE_TYPE", "logical operand must be Bool", left.span)
                    })?;
                    if (*op == BinaryOp::And && !left_bool) || (*op == BinaryOp::Or && left_bool) {
                        PureValue::Bool(left_bool)
                    } else {
                        let right_value = self.eval_expr(right, locals, state)?;
                        PureValue::Bool(right_value.as_bool().ok_or_else(|| {
                            state.error("E_PURE_TYPE", "logical operand must be Bool", right.span)
                        })?)
                    }
                } else if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                    let left_value = self.eval_expr(left, locals, state)?;
                    let right_value = self.eval_expr(right, locals, state)?;
                    let equal = left_value == right_value;
                    PureValue::Bool(if *op == BinaryOp::Eq { equal } else { !equal })
                } else {
                    let left_value = self.eval_expr(left, locals, state)?;
                    let right_value = self.eval_expr(right, locals, state)?;
                    let value = eval_binary(*op, left_value, right_value, expr.span, state)?;
                    state.allocate(&value, expr.span)?;
                    value
                }
            }
            TypedKind::Call { target, args } => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.shared_expr(arg, locals, state)?);
                }
                match target {
                    CallTarget::Some => PureValue::Option(Some(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Some needs one value", expr.span)
                        })?,
                    ))),
                    CallTarget::Ok => PureValue::ResultOk(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Ok needs one value", expr.span)
                        })?,
                    )),
                    CallTarget::Err => PureValue::ResultErr(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Err needs one value", expr.span)
                        })?,
                    )),
                    CallTarget::NoneOption => PureValue::Option(None),
                    CallTarget::Function(key) => {
                        self.eval_function(key, &values, state, expr.span)?
                    }
                    CallTarget::Builtin(name) => {
                        let value = self.eval_builtin(name, &values, state, expr.span)?;
                        state.allocate(&value, expr.span)?;
                        value
                    }
                }
            }
        };
        Ok(value)
    }
}

fn eval_binary(
    op: BinaryOp,
    left: PureValue,
    right: PureValue,
    span: Span,
    state: &mut EvalState,
) -> Result<PureValue, PureError> {
    match (op, left, right) {
        (BinaryOp::Add, PureValue::String(left), PureValue::String(right)) => {
            Ok(PureValue::String(left + &right))
        }
        (BinaryOp::Add, PureValue::List(mut left), PureValue::List(right)) => {
            left.extend(right);
            state.check_collection(left.len(), span)?;
            Ok(PureValue::List(left))
        }
        (BinaryOp::Add, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::F64(left + right))
        }
        (BinaryOp::Sub, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::F64(left - right))
        }
        (BinaryOp::Mul, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::F64(left * right))
        }
        (BinaryOp::Div, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::F64(left / right))
        }
        (BinaryOp::Add, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::I64(left.checked_add(right).ok_or_else(
                || state.error("E_PURE_ARITHMETIC", "invalid or overflowing I64 +", span),
            )?))
        }
        (BinaryOp::Sub, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::I64(left.checked_sub(right).ok_or_else(
                || state.error("E_PURE_ARITHMETIC", "invalid or overflowing I64 -", span),
            )?))
        }
        (BinaryOp::Mul, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::I64(left.checked_mul(right).ok_or_else(
                || state.error("E_PURE_ARITHMETIC", "invalid or overflowing I64 *", span),
            )?))
        }
        (BinaryOp::Div, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::I64(left.checked_div(right).ok_or_else(
                || state.error("E_PURE_ARITHMETIC", "invalid or overflowing I64 /", span),
            )?))
        }
        (BinaryOp::Lt, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::Bool(left < right))
        }
        (BinaryOp::Le, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::Bool(left <= right))
        }
        (BinaryOp::Gt, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::Bool(left > right))
        }
        (BinaryOp::Ge, PureValue::F64(left), PureValue::F64(right)) => {
            Ok(PureValue::Bool(left >= right))
        }
        (BinaryOp::Lt, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::Bool(left < right))
        }
        (BinaryOp::Le, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::Bool(left <= right))
        }
        (BinaryOp::Gt, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::Bool(left > right))
        }
        (BinaryOp::Ge, PureValue::I64(left), PureValue::I64(right)) => {
            Ok(PureValue::Bool(left >= right))
        }
        _ => Err(state.error("E_PURE_TYPE", "invalid binary operation", span)),
    }
}

impl FunctionEnv {
    fn eval_builtin(
        &mut self,
        name: &str,
        args: &[Arc<PureValue>],
        state: &mut EvalState,
        span: Span,
    ) -> Result<PureValue, PureError> {
        let values = args.iter().map(Arc::as_ref).collect::<Vec<_>>();
        match (name, values.as_slice()) {
            ("string.trim", [PureValue::String(s)]) => {
                state.work(s.len(), span)?;
                Ok(PureValue::String(s.trim().into()))
            }
            ("map.keys", [PureValue::Map(m)]) => {
                state.work(m.len(), span)?;
                Ok(PureValue::List(
                    m.keys().cloned().map(PureValue::String).collect(),
                ))
            }
            ("list.contains", [PureValue::List(xs), x]) => {
                state.work(xs.len(), span)?;
                Ok(PureValue::Bool(xs.contains(x)))
            }
            ("list.distinct", [PureValue::List(xs)]) => {
                let mut out = Vec::new();
                for item in xs {
                    state.work(out.len() + 1, span)?;
                    if !out.contains(item) {
                        out.push(item.clone());
                    }
                }
                Ok(PureValue::List(out))
            }
            (
                "list.map" | "list.map_with" | "list.flat_map" | "list.flat_map_with"
                | "list.flat_map_by" | "list.any" | "list.all" | "list.group_by",
                [PureValue::List(xs), PureValue::String(first), ..],
            ) => {
                let mut out = Vec::new();
                let mut groups = BTreeMap::<String, Vec<PureValue>>::new();
                let mut seen = std::collections::BTreeSet::new();
                for item in xs {
                    state.work(1, span)?;
                    let mut params = vec![Arc::new(item.clone())];
                    let callback = if name == "list.flat_map_by" {
                        let PureValue::String(key) =
                            self.eval_function(first, &params, state, span)?
                        else {
                            return Err(state.error("E_PURE_TYPE", "expected key", span));
                        };
                        params.push(Arc::new(PureValue::Bool(!seen.insert(key))));
                        params.push(args[3].clone());
                        let PureValue::String(cb) = args[2].as_ref() else {
                            return Err(state.error("E_PURE_TYPE", "expected callback", span));
                        };
                        cb
                    } else {
                        if let Some(extra) = args.get(2) {
                            params.push(extra.clone());
                        }
                        first
                    };
                    let result = self.eval_function(callback, &params, state, span)?;
                    match (name, result) {
                        ("list.any" | "list.all", PureValue::Bool(b)) => {
                            if b == (name == "list.any") {
                                return Ok(PureValue::Bool(b));
                            }
                        }
                        ("list.group_by", PureValue::String(key)) => {
                            groups.entry(key).or_default().push(item.clone())
                        }
                        ("list.map" | "list.map_with", v) => out.push(v),
                        (_, PureValue::List(v)) => {
                            state.check_collection(out.len() + v.len(), span)?;
                            out.extend(v);
                        }
                        _ => {
                            return Err(state.error("E_PURE_TYPE", "invalid callback value", span));
                        }
                    }
                }
                Ok(match name {
                    "list.any" | "list.all" => PureValue::Bool(name == "list.all"),
                    "list.group_by" => PureValue::Map(
                        groups
                            .into_iter()
                            .map(|(k, v)| (k, PureValue::List(v)))
                            .collect(),
                    ),
                    _ => PureValue::List(out),
                })
            }
            ("list.first" | "list.last", [PureValue::List(xs)]) => {
                let item = if name == "list.first" {
                    xs.first()
                } else {
                    xs.last()
                };
                Ok(PureValue::Option(item.cloned().map(Box::new)))
            }
            ("list.length", [PureValue::List(list)]) => {
                state.work(list.len(), span)?;
                Ok(PureValue::I64(list.len() as i64))
            }
            ("list.is_empty", [PureValue::List(list)]) => {
                state.work(list.len(), span)?;
                Ok(PureValue::Bool(list.is_empty()))
            }
            ("list.append", [PureValue::List(list), value]) => {
                state.work(list.len().saturating_add(1), span)?;
                let mut result = list.clone();
                result.push((*value).clone());
                state.check_collection(result.len(), span)?;
                Ok(PureValue::List(result))
            }
            ("map.insert", [PureValue::Map(map), PureValue::String(key), value]) => {
                state.work(map.len() + 1, span)?;
                state.check_collection(map.len() + usize::from(!map.contains_key(key)), span)?;
                let mut result = map.clone();
                result.insert(key.clone(), (*value).clone());
                Ok(PureValue::Map(result))
            }
            ("map.values", [PureValue::Map(map)]) => {
                state.work(map.len(), span)?;
                Ok(PureValue::List(map.values().cloned().collect()))
            }
            ("list.index_by", [PureValue::List(items), PureValue::String(function)]) => {
                let mut result = BTreeMap::new();
                for item in items {
                    state.work(1, span)?;
                    let PureValue::String(key) =
                        self.eval_function(function, &[Arc::new(item.clone())], state, span)?
                    else {
                        return Err(state.error("E_PURE_TYPE", "expected String key", span));
                    };
                    result.insert(key, item.clone());
                }
                Ok(PureValue::Map(result))
            }
            ("list.filter_map_with", [PureValue::List(items), PureValue::String(function), _]) => {
                let mut result = Vec::new();
                for item in items {
                    state.work(1, span)?;
                    let PureValue::Option(value) = self.eval_function(
                        function,
                        &[Arc::new(item.clone()), args[2].clone()],
                        state,
                        span,
                    )?
                    else {
                        return Err(state.error("E_PURE_TYPE", "expected Option result", span));
                    };
                    if let Some(value) = value {
                        result.push(*value);
                    }
                }
                Ok(PureValue::List(result))
            }
            ("map.get", [PureValue::Map(map), PureValue::String(key)]) => {
                Ok(PureValue::Option(map.get(key).cloned().map(Box::new)))
            }
            ("map.contains", [PureValue::Map(map), PureValue::String(key)]) => {
                Ok(PureValue::Bool(map.contains_key(key)))
            }
            ("option.is_some", [PureValue::Option(value)]) => Ok(PureValue::Bool(value.is_some())),
            ("option.is_none", [PureValue::Option(value)]) => Ok(PureValue::Bool(value.is_none())),
            ("option.value", [PureValue::Option(Some(value))]) => Ok((**value).clone()),
            ("option.value", [PureValue::Option(None)]) => {
                Err(state.error("E_PURE_OPTION", "option.value called on None", span))
            }
            ("result.is_ok", [PureValue::ResultOk(_)]) => Ok(PureValue::Bool(true)),
            ("result.is_ok", [PureValue::ResultErr(_)]) => Ok(PureValue::Bool(false)),
            ("result.is_err", [PureValue::ResultOk(_)]) => Ok(PureValue::Bool(false)),
            ("result.is_err", [PureValue::ResultErr(_)]) => Ok(PureValue::Bool(true)),
            ("result.value", [PureValue::ResultOk(value)]) => Ok((**value).clone()),
            ("result.value", [PureValue::ResultErr(_)]) => {
                Err(state.error("E_PURE_RESULT", "result.value called on Err", span))
            }
            ("result.error", [PureValue::ResultErr(value)]) => Ok((**value).clone()),
            ("result.error", [PureValue::ResultOk(_)]) => {
                Err(state.error("E_PURE_RESULT", "result.error called on Ok", span))
            }
            ("list.filter_with", [PureValue::List(list), PureValue::String(function), _]) => {
                let mut result = Vec::new();
                for item in list {
                    state.work(1, span)?;
                    let keep = self.eval_function(
                        function,
                        &[Arc::new(item.clone()), args.last().unwrap().clone()],
                        state,
                        span,
                    )?;
                    if keep.as_bool() == Some(true) {
                        result.push(item.clone());
                    }
                }
                state.check_collection(result.len(), span)?;
                Ok(PureValue::List(result))
            }
            ("list.find_with", [PureValue::List(list), PureValue::String(function), _]) => {
                for item in list {
                    state.work(1, span)?;
                    let found = self.eval_function(
                        function,
                        &[Arc::new(item.clone()), args.last().unwrap().clone()],
                        state,
                        span,
                    )?;
                    if found.as_bool() == Some(true) {
                        return Ok(PureValue::Option(Some(Box::new(item.clone()))));
                    }
                }
                Ok(PureValue::Option(None))
            }
            (
                "list.fold_with",
                [
                    PureValue::List(list),
                    initial,
                    PureValue::String(function),
                    _,
                ],
            ) => {
                let mut accumulator = (*initial).clone();
                for item in list {
                    state.work(1, span)?;
                    accumulator = self.eval_function(
                        function,
                        &[
                            Arc::new(accumulator),
                            Arc::new(item.clone()),
                            args.last().unwrap().clone(),
                        ],
                        state,
                        span,
                    )?;
                }
                Ok(accumulator)
            }
            _ => Err(state.error(
                "E_PURE_CALL",
                format!("invalid call to builtin `{name}`"),
                span,
            )),
        }
    }
}

pub fn check_function(
    registry: &PackageRegistry,
    package: &str,
    name: &str,
) -> Result<CheckedFunction, PureError> {
    FunctionEnv::new(registry).check_export(package, name)
}

pub fn check_package(registry: &PackageRegistry, package: &str) -> Vec<PureError> {
    FunctionEnv::new(registry).check_package(package)
}

pub fn check_all(registry: &PackageRegistry) -> Vec<PureError> {
    FunctionEnv::new(registry).check_all()
}

pub fn call_function(
    registry: &PackageRegistry,
    package: &str,
    name: &str,
    args: Vec<PureValue>,
    limits: &EvalLimits,
) -> Result<PureValue, PureError> {
    FunctionEnv::new(registry).call(package, name, args, limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::PackageRegistry;

    fn package(source: &str) -> PackageRegistry {
        let mut registry = PackageRegistry::stdlib();
        registry.register_source_package("testpkg", source).unwrap();
        registry
    }

    fn registry() -> PackageRegistry {
        package(
            r#"
record Boxed { value: F64; }

fn matches(boxed: Boxed, id: String) -> Bool {
    boxed.value > 0.5 && id == "yes"
}

fn choose(flag: Bool) -> String {
    if flag { "yes" } else { "no" }
}
"#,
        )
    }

    fn call(
        registry: &PackageRegistry,
        package: &str,
        name: &str,
        args: Vec<PureValue>,
    ) -> Result<PureValue, PureError> {
        call_function(registry, package, name, args, &EvalLimits::default())
    }

    #[test]
    fn checks_and_calls_a_pure_function() {
        let registry = registry();
        let checked = check_function(&registry, "testpkg", "matches").unwrap();
        assert_eq!(checked.return_type, PureType::Bool);
        let args = vec![
            PureValue::Record(BTreeMap::from([("value".to_owned(), PureValue::F64(0.75))])),
            PureValue::String("yes".to_owned()),
        ];
        assert_eq!(
            call(&registry, "testpkg", "matches", args).unwrap(),
            PureValue::Bool(true)
        );
    }

    #[test]
    fn if_evaluates_only_the_selected_branch() {
        let registry = registry();
        let value = call(&registry, "testpkg", "choose", vec![PureValue::Bool(false)]).unwrap();
        assert_eq!(value, PureValue::String("no".to_owned()));
        let error = call(
            &registry,
            "testpkg",
            "choose",
            vec![PureValue::String("not-bool".to_owned())],
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert_eq!(error.function.as_deref(), Some("testpkg::choose"));
        assert!(error.span.is_some());
    }

    #[test]
    fn wrong_argument_types_mismatched_branches_and_return_types_have_spans() {
        let registry = package(
            r#"
fn accepted(value: F64) -> F64 { value }
fn branch(flag: Bool) -> F64 {
    if flag { 1.0 } else { "no" }
}
fn wrong_return() -> String { 1.0 }
fn bad_condition() -> F64 {
    if 1.0 { 1.0 } else { 2.0 }
}
fn bad_logic() -> Bool { 1.0 && true }
"#,
        );
        let error = check_function(&registry, "testpkg", "branch").unwrap_err();
        assert_eq!(error.code, "E_PURE_BRANCH");
        assert!(error.span.is_some());
        assert!(error.function.is_some());
        let error = check_function(&registry, "testpkg", "wrong_return").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = call(
            &registry,
            "testpkg",
            "accepted",
            vec![PureValue::String("bad".to_owned())],
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "bad_condition").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "bad_logic").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
    }

    #[test]
    fn direct_and_mutual_recursion_are_rejected() {
        let registry = package(
            r#"
fn loop(x: F64) -> F64 { loop(x) }
fn first(x: F64) -> F64 { second(x) }
fn second(x: F64) -> F64 { first(x) }
"#,
        );
        let error = check_function(&registry, "testpkg", "loop").unwrap_err();
        assert_eq!(error.code, "E_PURE_RECURSION");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "first").unwrap_err();
        assert_eq!(error.code, "E_PURE_RECURSION");
        assert!(error.span.is_some());
    }

    #[test]
    fn graph_effects_and_action_blocks_are_rejected() {
        let registry = package(
            r#"
fn operator(x: F64) -> F64 {
    demo.sacn(x)
}
fn action(x: F64) -> F64 {
    => { demo.sacn(x); }
}
"#,
        );
        let error = check_function(&registry, "testpkg", "operator").unwrap_err();
        assert_eq!(error.code, "E_PURE_EFFECT");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "action").unwrap_err();
        assert_eq!(error.code, "E_PURE_EFFECT");
        assert!(error.span.is_some());
    }

    #[test]
    fn unknown_calls_and_fields_have_spans() {
        let registry = package(
            r#"
record Boxed { value: F64; }
fn unknown_call() -> F64 { missing(1.0) }
fn unknown_field(boxed: Boxed) -> F64 { boxed.missing }
"#,
        );
        let error = check_function(&registry, "testpkg", "unknown_call").unwrap_err();
        assert_eq!(error.code, "E_PURE_UNKNOWN");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "unknown_field").unwrap_err();
        assert_eq!(error.code, "E_PURE_FIELD");
        assert!(error.span.is_some());
    }

    #[test]
    fn imported_functions_and_records_resolve_across_packages() {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package(
                "base",
                r#"
record Boxed { value: F64; }
fn double(value: F64) -> F64 { value * 2.0 }
"#,
            )
            .unwrap();
        registry
            .register_source_package(
                "consumer",
                r#"
record Wrapped { inner: base::Boxed; }
fn compute(boxed: base::Boxed) -> F64 {
    base::double(boxed.value)
}
fn wrap(value: F64) -> Wrapped {
    Wrapped { inner: base::Boxed { value: value; }; }
}
"#,
            )
            .unwrap();
        assert!(check_all(&registry).is_empty());
        let boxed = PureValue::Record(BTreeMap::from([("value".to_owned(), PureValue::F64(3.0))]));
        assert_eq!(
            call(&registry, "consumer", "compute", vec![boxed]).unwrap(),
            PureValue::F64(6.0)
        );
        let wrapped = call(&registry, "consumer", "wrap", vec![PureValue::F64(4.0)]).unwrap();
        let PureValue::Record(fields) = wrapped else {
            panic!("expected a record");
        };
        let agent = &fields["inner"];
        assert_eq!(agent.as_record().unwrap()["value"], PureValue::F64(4.0));
    }

    #[test]
    fn changing_a_package_body_changes_the_result_without_rust_changes() {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("body", "fn value() -> Bool { true }\n")
            .unwrap();
        let limits = EvalLimits::default();
        let mut env = FunctionEnv::new(&registry);
        let revision = env.revision();
        assert_eq!(
            env.call("body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(true)
        );
        registry
            .register_source_package("body", "fn value() -> Bool { false }\n")
            .unwrap();
        assert_ne!(registry.revision(), revision);
        env.sync(&registry);
        assert_eq!(
            env.call("body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(false)
        );
        assert_eq!(
            call_function(&registry, "body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(false)
        );
    }

    #[test]
    fn malformed_host_records_are_rejected_recursively() {
        let registry = registry();
        let wrong_field = PureValue::Record(BTreeMap::from([(
            "value".to_owned(),
            PureValue::String("no".to_owned()),
        )]));
        for value in [
            PureValue::Record(BTreeMap::new()),
            wrong_field,
            PureValue::Record(BTreeMap::from([
                ("value".to_owned(), PureValue::F64(1.0)),
                ("extra".to_owned(), PureValue::F64(2.0)),
            ])),
        ] {
            let error = call(
                &registry,
                "testpkg",
                "matches",
                vec![value, PureValue::String("yes".to_owned())],
            )
            .unwrap_err();
            assert_eq!(error.code, "E_PURE_TYPE");
            assert_eq!(error.function.as_deref(), Some("testpkg::matches"));
        }
    }

    #[test]
    fn immutable_collections_maps_options_and_results_work() {
        let registry = package(
            r#"
record Signal { port: String; value: F64; }

fn positive(value: F64, threshold: F64) -> Bool {
    value > threshold
}

fn positives(values: List<F64>) -> List<F64> {
    list.filter_with(values, "positive", 0.0)
}

fn add(total: F64, value: F64, ignored: F64) -> F64 {
    total + value
}

fn total(values: List<F64>) -> F64 {
    list.fold_with(values, 0.0, "add", 0.0)
}

fn first_positive(values: List<F64>) -> Option<F64> {
    list.find_with(values, "positive", 0.0)
}

fn missing(current: Map<F64>, port: String) -> Bool {
    option.is_none(map.get(current, port))
}

fn observed_value(current: Map<F64>, port: String) -> Result<F64, String> {
    let observed = map.get(current, port);
    if option.is_none(observed) {
        Err("missing")
    } else {
        Ok(option.value(observed))
    }
}

fn updated(values: List<F64>) -> List<F64> {
    list.append(values, 4.0)
}
"#,
        );
        assert!(check_package(&registry, "testpkg").is_empty());
        let values = vec![
            PureValue::F64(-1.0),
            PureValue::F64(2.0),
            PureValue::F64(3.0),
        ];
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "positives",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::List(vec![PureValue::F64(2.0), PureValue::F64(3.0)])
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "total",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::F64(4.0)
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "first_positive",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::Option(Some(Box::new(PureValue::F64(2.0))))
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "updated",
                vec![PureValue::List(vec![PureValue::F64(1.0)])]
            )
            .unwrap(),
            PureValue::List(vec![PureValue::F64(1.0), PureValue::F64(4.0)])
        );

        let empty = PureValue::Map(BTreeMap::new());
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "missing",
                vec![empty.clone(), PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::Bool(true)
        );
        let zero = PureValue::Map(BTreeMap::from([("port".to_owned(), PureValue::F64(0.0))]));
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "missing",
                vec![zero.clone(), PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::Bool(false)
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "observed_value",
                vec![zero, PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::ResultOk(Box::new(PureValue::F64(0.0)))
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "observed_value",
                vec![empty, PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::ResultErr(Box::new(PureValue::String("missing".to_owned())))
        );
    }

    #[test]
    fn option_and_result_accessors_fail_explicitly_on_the_wrong_variant() {
        let registry = package(
            r#"
fn none_value() -> F64 {
    let value: Option<F64> = None;
    option.value(value)
}
fn bad_result() -> String {
    let value: Result<F64, String> = Ok(1.0);
    result.error(value)
}
"#,
        );
        assert!(check_all(&registry).is_empty());
        let error = call(&registry, "testpkg", "none_value", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert!(error.function.is_some());
        assert!(error.span.is_some());
        let error = call(&registry, "testpkg", "bad_result", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_RESULT");
        assert!(error.function.is_some());
        assert!(error.span.is_some());
    }

    #[test]
    fn arguments_evaluate_left_to_right_and_unselected_branches_do_not_run() {
        let registry = package(
            r#"
fn bad_option() -> F64 {
    let value: Option<F64> = None;
    option.value(value)
}

fn bad_result() -> F64 {
    let value: Result<F64, String> = Err("bad");
    result.value(value)
}

fn result_then_option() -> F64 {
    bad_result() + bad_option()
}

fn option_then_result() -> F64 {
    bad_option() + bad_result()
}

fn branch(flag: Bool) -> F64 {
    if flag { 1.0 } else { bad_option() }
}
"#,
        );
        let error = call(&registry, "testpkg", "result_then_option", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_RESULT");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_result"));
        let error = call(&registry, "testpkg", "option_then_result", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_option"));
        assert_eq!(
            call(&registry, "testpkg", "branch", vec![PureValue::Bool(true)]).unwrap(),
            PureValue::F64(1.0)
        );
        let error = call(&registry, "testpkg", "branch", vec![PureValue::Bool(false)]).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_option"));
    }

    #[test]
    fn budget_steps_are_enforced_at_and_beyond_the_boundary() {
        let registry = package("fn identity(value: F64) -> F64 { value }\n");
        let ok = EvalLimits {
            max_steps: 2,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(
                &registry,
                "testpkg",
                "identity",
                vec![PureValue::F64(1.0)],
                &ok
            )
            .unwrap(),
            PureValue::F64(1.0)
        );
        let exceeded = EvalLimits {
            max_steps: 1,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "identity",
            vec![PureValue::F64(1.0)],
            &exceeded,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::identity"));
        assert!(error.span.is_some());
    }

    #[test]
    fn budget_depth_and_collection_limits_are_enforced() {
        let registry = package(
            r#"
fn depth3(value: F64) -> F64 { value }
fn depth2(value: F64) -> F64 { depth3(value) }
fn depth1(value: F64) -> F64 { depth2(value) }
fn items() -> List<F64> { [1.0, 2.0, 3.0] }
"#,
        );
        let at_depth = EvalLimits {
            max_depth: 3,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(
                &registry,
                "testpkg",
                "depth1",
                vec![PureValue::F64(1.0)],
                &at_depth
            )
            .unwrap(),
            PureValue::F64(1.0)
        );
        let too_shallow = EvalLimits {
            max_depth: 2,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "depth1",
            vec![PureValue::F64(1.0)],
            &too_shallow,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert!(error.function.is_some());
        assert!(error.span.is_some());

        let at_collection = EvalLimits {
            max_collection: 3,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(&registry, "testpkg", "items", Vec::new(), &at_collection).unwrap(),
            PureValue::List(vec![
                PureValue::F64(1.0),
                PureValue::F64(2.0),
                PureValue::F64(3.0)
            ])
        );
        let too_small = EvalLimits {
            max_collection: 2,
            ..EvalLimits::default()
        };
        let error =
            call_function(&registry, "testpkg", "items", Vec::new(), &too_small).unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::items"));
        assert!(error.span.is_some());
    }

    #[test]
    fn budget_byte_limit_and_host_bounds_are_enforced() {
        let registry = package(
            r#"
fn text() -> String { "abcde" }
fn echo_text(value: String) -> String { value }
fn count(values: List<F64>) -> I64 { list.length(values) }
"#,
        );
        let at_bytes = EvalLimits {
            max_bytes: 5,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(&registry, "testpkg", "text", Vec::new(), &at_bytes).unwrap(),
            PureValue::String("abcde".to_owned())
        );
        let too_small = EvalLimits {
            max_bytes: 4,
            ..EvalLimits::default()
        };
        let error =
            call_function(&registry, "testpkg", "text", Vec::new(), &too_small).unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::text"));
        assert!(error.span.is_some());

        let small_collection = EvalLimits {
            max_collection: 1,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "count",
            vec![PureValue::List(vec![
                PureValue::F64(1.0),
                PureValue::F64(2.0),
            ])],
            &small_collection,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::count"));
        let error = call_function(
            &registry,
            "testpkg",
            "echo_text",
            vec![PureValue::String("too long".to_owned())],
            &too_small,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::echo_text"));
    }

    #[test]
    fn integer_errors_are_diagnostics() {
        for (expr, a, b) in [
            ("a+b", i64::MAX, 1),
            ("a-b", i64::MIN, 1),
            ("a*b", i64::MAX, 2),
            ("a/b", 1, 0),
            ("a/b", i64::MIN, -1),
            ("-a", i64::MIN, 0),
        ] {
            let r = package(&format!("fn calc(a: I64, b: I64) -> I64 {{ {expr} }}"));
            let err = FunctionEnv::new(&r)
                .call(
                    "testpkg",
                    "calc",
                    vec![PureValue::I64(a), PureValue::I64(b)],
                    &EvalLimits::default(),
                )
                .unwrap_err();
            assert_eq!(err.code, "E_PURE_ARITHMETIC");
            assert!(err.span.is_some() && err.function.is_some());
        }
    }

    #[test]
    fn independent_registries_invalidate_dependency_bodies() {
        let registry = |flag: bool| {
            let mut r = package("fn run() -> Bool { dep::flag() }");
            r.register_source_package("dep", &format!("fn flag() -> Bool {{ {flag} }}"))
                .unwrap();
            r
        };
        let mut env = FunctionEnv::new(&registry(true));
        for flag in [true, false, true] {
            let r = registry(flag);
            assert_eq!(env.revision(), r.revision());
            env.sync(&r);
            assert_eq!(
                env.call("testpkg", "run", vec![], &EvalLimits::default())
                    .unwrap(),
                PureValue::Bool(flag)
            );
        }
    }

    #[test]
    fn shared_map_reads_do_not_copy_the_payload() {
        let r = package(
            r#"fn has(m: Map<F64>) -> Bool { map.contains(m, "x") }
 fn twice(m: Map<F64>) -> Bool { let local = m; has(local) && has(local) }"#,
        );
        let m = PureValue::Map(BTreeMap::from([("x".into(), PureValue::F64(1.0))]));
        let limits = EvalLimits {
            max_bytes: value_bytes(&m),
            ..Default::default()
        };
        assert_eq!(
            call_function(&r, "testpkg", "twice", vec![m], &limits).unwrap(),
            PureValue::Bool(true)
        );
    }

    #[test]
    fn map_insertion_replaces_without_mutating_the_source() {
        let r = package(
            r#"fn replace(m: Map<F64>) -> List<F64> {
 let updated = map.insert(map.insert(m, "b", 2.0), "a", 3.0);
 map.values(updated) + map.values(m)
 }"#,
        );
        let m = PureValue::Map(BTreeMap::from([("a".into(), PureValue::F64(1.0))]));
        assert_eq!(
            call(&r, "testpkg", "replace", vec![m]).unwrap(),
            PureValue::List(vec![
                PureValue::F64(3.0),
                PureValue::F64(2.0),
                PureValue::F64(1.0)
            ])
        );
    }

    #[test]
    fn branch_locals_and_typed_callbacks_round_trip() {
        let source=crate::format_source("fn yes(v: F64, min: F64) -> Bool { v > min }
 fn run() -> List<F64> { let n=1.0; if true { let values=[n,2.0]; list.filter_with(values, yes, n) } else { [] } }").unwrap();
        assert_eq!(
            call(&package(&source), "testpkg", "run", vec![]).unwrap(),
            PureValue::List(vec![PureValue::F64(2.0)])
        );
        assert!(!check_all(&package(&source.replace("yes, n", "missing, n"))).is_empty());
        assert!(
            !check_all(&package(
                "fn leak() -> F64 { if true { let n=1.0; n } else { n } }"
            ))
            .is_empty()
        );
    }

    #[test]
    fn ordered_collection_helpers() {
        let r = package(
            r#"fn key(s:String)->String { string.trim(s) }
 fn yes(s:String)->Bool { s=="a" }
 fn twice(s:String)->List<String>{[s,s]}
 fn run()->List<String>{
 let xs=list.map([" a ","b","a"],key);
 let keys=map.keys(list.group_by(xs,key));
 if list.any(xs,yes) && !list.all(xs,yes) && list.contains(keys,"b") {
 list.flat_map(list.distinct(xs),twice)
 } else { [] }
 }"#,
        );
        assert_eq!(
            call(&r, "testpkg", "run", vec![]).unwrap(),
            PureValue::List(
                ["a", "a", "b", "b"]
                    .map(|s| PureValue::String(s.into()))
                    .to_vec()
            )
        );
        for src in [
            "fn wrong(x:F64)->Bool{true} fn run()->Bool{list.any([true],wrong)}",
            "fn wrong(x:F64)->Bool{true} fn run()->List<Bool>{list.flat_map([1.0],wrong)}",
        ] {
            assert!(!check_all(&package(src)).is_empty());
        }
    }

    #[test]
    fn assets_are_typed_metadata_only() {
        let r = package(
            "record Lamp { profile: Asset<Gdtf>; } fn read(l: Lamp) -> String { l.profile.kind + l.profile.locator }",
        );
        let run = |kind, path| {
            call(
                &r,
                "testpkg",
                "read",
                vec![PureValue::Record(BTreeMap::from([(
                    "profile".into(),
                    PureValue::Asset(fugue_ir::AssetRef::new(kind, path)),
                )]))],
            )
        };
        assert_eq!(
            run("Gdtf", "absent.gdtf").unwrap(),
            PureValue::String("Gdtfabsent.gdtf".into())
        );
        assert!(run("Audio", "file").is_err());
        assert!(run("Gdtf", " ").is_err());
    }
}
