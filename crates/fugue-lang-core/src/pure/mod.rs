//! Typed pure package functions and their bounded evaluator.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::ir::Duration;
pub use crate::ir::Span;
use crate::pure::ast::{BinaryOp, Expr, Literal, TypeExpr, UnaryOp};
mod native;
mod value;
mod walk;
pub use fugue_lang_derive::FugueValue;
pub use native::{NativeCallback, NativeDescriptor, NativeFunction};
pub use value::{ConversionError, FugueArgs, FugueValue, pure_types_compatible};
pub use walk::function_dependencies;

pub use crate::ir::ast;
pub use crate::ir::pure::{
    CheckedFunction, EvalLimits, NativeRequirement, PureCallTarget, PureError, PureExpr, PureKind,
    PureType, PureValue,
};

/// Read-only view of package sources, records and functions for pure checking.
pub trait PureRegistry {
    fn sources(&self) -> &BTreeMap<String, Arc<str>>;
    fn revision(&self) -> u64;
    fn record_decls(&self) -> Vec<(String, crate::pure::ast::RecordDecl)>;
    fn function_decls(&self) -> Vec<(String, crate::pure::ast::FunctionDecl)>;
    fn enum_decls(&self) -> Vec<(String, crate::pure::ast::EnumDecl)> {
        Vec::new()
    }
    fn const_decls(&self) -> Vec<(String, crate::pure::ast::ConstDecl)> {
        Vec::new()
    }
}

/// A checked typed handle to one source package export.
#[derive(Clone, Debug)]
pub struct ExportHandle<A, R> {
    package: String,
    name: String,
    key: String,
    params: Vec<PureType>,
    return_type: PureType,
    marker: std::marker::PhantomData<fn(A) -> R>,
}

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
struct RecordDef {
    name: String,
    package: String,
    fields: BTreeMap<String, TypeExpr>,
    defaults: BTreeMap<String, Expr>,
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

#[derive(Clone, Debug)]
struct EnumDef {
    name: String,
    package: String,
    variants: BTreeMap<String, BTreeMap<String, TypeExpr>>,
}

#[derive(Clone, Debug)]
struct ConstDef {
    package: String,
    ty: TypeExpr,
    body: Expr,
    span: Span,
}

#[derive(Clone, Debug)]
struct World {
    records: BTreeMap<String, RecordDef>,
    functions: BTreeMap<String, FunctionDef>,
    enums: BTreeMap<String, EnumDef>,
    consts: BTreeMap<String, ConstDef>,
}

fn build_world<R: PureRegistry + ?Sized>(registry: &R) -> World {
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
                defaults: record
                    .fields
                    .iter()
                    .filter_map(|field| {
                        field
                            .default
                            .clone()
                            .map(|default| (field.name.clone(), default))
                    })
                    .collect(),
            },
        );
        let _ = full;
    }
    let mut enums = BTreeMap::new();
    for (package, declaration) in registry.enum_decls() {
        let full = format!("{package}::{}", declaration.name);
        enums.insert(
            full,
            EnumDef {
                name: declaration.name.clone(),
                package: package.to_owned(),
                variants: declaration
                    .variants
                    .iter()
                    .map(|variant| {
                        (
                            variant.name.clone(),
                            variant
                                .fields
                                .iter()
                                .map(|field| (field.name.clone(), field.ty.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
            },
        );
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
    let mut consts = BTreeMap::new();
    for (package, declaration) in registry.const_decls() {
        let full = format!("{package}::{}", declaration.name);
        consts.insert(
            full,
            ConstDef {
                package: package.to_owned(),
                ty: declaration.ty.clone(),
                body: declaration.expr.clone(),
                span: declaration.span,
            },
        );
    }
    World {
        records,
        functions,
        enums,
        consts,
    }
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

pub fn value_bytes(value: &PureValue) -> usize {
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
        PureValue::Record(fields) | PureValue::Enum { fields, .. } => {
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
    checked_consts: BTreeMap<String, (PureType, PureValue)>,
    checking: Vec<String>,
    checking_consts: Vec<String>,
    sources: BTreeMap<String, std::sync::Arc<str>>,
    revision: u64,
    natives: BTreeMap<String, NativeFunction>,
}

impl FunctionEnv {
    pub fn new<R: PureRegistry + ?Sized>(registry: &R) -> Self {
        Self {
            world: build_world(registry),
            checked: BTreeMap::new(),
            checked_consts: BTreeMap::new(),
            checking: Vec::new(),
            checking_consts: Vec::new(),
            sources: registry.sources().clone(),
            revision: registry.revision(),
            natives: BTreeMap::new(),
        }
    }

    /// The package registry revision this environment was lowered from.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Rebuild the environment when package source changed. Checked exports
    /// and the function lookup table are invalidated together.
    pub fn sync<R: PureRegistry + ?Sized>(&mut self, registry: &R) {
        // Independent registries (and forks) may have equal counters. Compare
        // exact source snapshots including all transitive dependencies.
        self.revision = registry.revision();
        if &self.sources != registry.sources() {
            let natives = std::mem::take(&mut self.natives);
            *self = Self::new(registry);
            self.natives = natives;
        }
    }

    /// Type-check every pure constant and function declared by `package`.
    pub fn check_package(&mut self, package: &str) -> Vec<PureError> {
        let prefix = format!("{package}::");
        let const_keys = self
            .world
            .consts
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        let keys = self
            .world
            .functions
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        for key in const_keys {
            if let Err(error) = self.check_const(&key) {
                errors.push(error);
            }
        }
        for key in keys {
            if let Err(error) = self.check_function(&key) {
                errors.push(error);
            }
        }
        errors
    }

    /// Type-check every pure constant and function in every registered package.
    pub fn check_all(&mut self) -> Vec<PureError> {
        let const_keys = self.world.consts.keys().cloned().collect::<Vec<_>>();
        let keys = self.world.functions.keys().cloned().collect::<Vec<_>>();
        let mut errors = Vec::new();
        for key in const_keys {
            if let Err(error) = self.check_const(&key) {
                errors.push(error);
            }
        }
        for key in keys {
            if let Err(error) = self.check_function(&key) {
                errors.push(error);
            }
        }
        errors
    }

    fn lookup_const(&self, package: &str, name: &str) -> Result<String, PureError> {
        if self.world.consts.contains_key(name) {
            return Ok(name.to_owned());
        }
        let local = format!("{package}::{name}");
        if self.world.consts.contains_key(&local) {
            return Ok(local);
        }
        let matches = self
            .world
            .consts
            .keys()
            .filter(|key| key.rsplit("::").next() == Some(name))
            .cloned()
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(error(
                "E_PURE_UNKNOWN",
                format!("unknown constant `{name}`"),
                None,
            )),
            _ => Err(error(
                "E_PURE_UNKNOWN",
                format!(
                    "ambiguous constant `{name}`; qualify it as one of {}",
                    matches.join(", ")
                ),
                None,
            )),
        }
    }

    fn check_const(&mut self, key: &str) -> Result<(PureType, PureValue), PureError> {
        if let Some(cached) = self.checked_consts.get(key) {
            return Ok(cached.clone());
        }
        if self.checking_consts.iter().any(|name| name == key) {
            return Err(error(
                "E_PURE_RECURSION",
                format!("recursive constant definition involving `{key}`"),
                None,
            ));
        }
        let definition =
            self.world.consts.get(key).cloned().ok_or_else(|| {
                error("E_PURE_UNKNOWN", format!("unknown constant `{key}`"), None)
            })?;
        let ty = self
            .resolve_type(&definition.package, &definition.ty)
            .map_err(|mut error| {
                if error.function.is_none() {
                    error.function = Some(key.to_owned());
                }
                if error.span.is_none() {
                    error.span = Some(definition.span);
                }
                error
            })?;
        self.checking_consts.push(key.to_owned());
        let body_result = {
            let mut checker = Checker {
                env: self,
                package: definition.package.clone(),
                function: key.to_owned(),
                locals: BTreeMap::new(),
            };
            checker.check_expr(&definition.body, Some(&ty))
        };
        let body = match body_result {
            Ok(body) => body,
            Err(mut error) => {
                if error.function.is_none() {
                    error.function = Some(key.to_owned());
                }
                if error.span.is_none() {
                    error.span = Some(definition.span);
                }
                self.checking_consts.pop();
                return Err(error);
            }
        };
        if body.ty != ty {
            self.checking_consts.pop();
            return Err(pure_error_for(
                "E_PURE_TYPE",
                format!(
                    "constant `{key}` has type {} but its value is {}",
                    ty.name(),
                    body.ty.name()
                ),
                Some(definition.body.span()),
                Some(key.to_owned()),
            ));
        }
        let value = match self.eval_expression(&body, &BTreeMap::new(), &EvalLimits::default()) {
            Ok(value) => value,
            Err(mut error) => {
                if error.function.is_none() {
                    error.function = Some(key.to_owned());
                }
                if error.span.is_none() {
                    error.span = Some(definition.span);
                }
                self.checking_consts.pop();
                return Err(error);
            }
        };
        self.checking_consts.pop();
        self.checked_consts
            .insert(key.to_owned(), (ty.clone(), value.clone()));
        Ok((ty, value))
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

    fn lookup_enum(&self, package: &str, name: &str) -> Result<String, PureError> {
        if self.world.enums.contains_key(name) {
            return Ok(name.to_owned());
        }
        let local = format!("{package}::{name}");
        if self.world.enums.contains_key(&local) {
            return Ok(local);
        }
        let matches = self
            .world
            .enums
            .keys()
            .filter(|key| key.rsplit("::").next() == Some(name))
            .cloned()
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(error(
                "E_PURE_UNKNOWN",
                format!("unknown enum `{name}`"),
                None,
            )),
            _ => Err(error(
                "E_PURE_UNKNOWN",
                format!(
                    "ambiguous enum `{name}`; qualify it as one of {}",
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
            _ if args.is_empty() => {
                if let Ok(record) = self.lookup_record(package, &name) {
                    Ok(PureType::Record(record))
                } else if let Ok(kind) = self.lookup_enum(package, &name) {
                    Ok(PureType::Enum(kind))
                } else {
                    Err(error(
                        "E_PURE_UNKNOWN",
                        format!("unknown type `{name}`"),
                        Some(*span),
                    ))
                }
            }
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
        let source_name = self
            .sources
            .get(&definition.package)
            .map(|source| source.as_ref())
            .unwrap_or("__program");
        let digest_input = if self.sources.contains_key(&definition.package) {
            source_name.to_owned()
        } else {
            format!(
                "{source_name}:{}:{}:{:?}",
                definition.package, definition.name, definition.body
            )
        };
        let source_digest = fnv1a64(digest_input.as_bytes());
        let checked = CheckedFunction {
            package: definition.package.clone(),
            name: definition.name.clone(),
            source_digest,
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

    fn const_expr(&mut self, key: &str, span: Span) -> Result<PureExpr, PureError> {
        let (ty, value) = self.env.check_const(key).map_err(|mut error| {
            if error.span.is_none() {
                error.span = Some(span);
            }
            if error.function.is_none() {
                error.function = Some(self.function.clone());
            }
            error
        })?;
        Ok(PureExpr {
            ty,
            kind: PureKind::Const(value),
            span,
        })
    }

    fn literal_value(
        &self,
        literal: &Literal,
        span: Span,
    ) -> Result<(PureType, PureValue), PureError> {
        match literal {
            Literal::Integer(value) => Ok((PureType::I64, PureValue::I64(*value))),
            Literal::String(value) => Ok((PureType::String, PureValue::String(value.clone()))),
            Literal::Bool(value) => Ok((PureType::Bool, PureValue::Bool(*value))),
            Literal::Unit => Ok((PureType::Unit, PureValue::Unit)),
            Literal::Number { value, unit } => match unit.as_deref() {
                None => Ok((PureType::F64, PureValue::F64(*value))),
                Some("ms") => Ok((
                    PureType::Duration,
                    PureValue::Duration(Duration::from_nanos((*value * 1_000_000.0) as i64)),
                )),
                Some("s") => Ok((
                    PureType::Duration,
                    PureValue::Duration(Duration::from_nanos((*value * 1_000_000_000.0) as i64)),
                )),
                Some(other) => Err(self.error(
                    "E_PURE_LITERAL",
                    format!("unsupported unit `{other}` in pure function"),
                    span,
                )),
            },
        }
    }

    fn check_expr(
        &mut self,
        expr: &Expr,
        expected: Option<&PureType>,
    ) -> Result<PureExpr, PureError> {
        match expr {
            Expr::Literal { value, span } => {
                let (ty, value) = self.literal_value(value, *span)?;
                Ok(PureExpr {
                    ty,
                    kind: PureKind::Const(value),
                    span: *span,
                })
            }
            Expr::Path { segments, span, .. } => {
                if segments.len() >= 2 {
                    let variant_name = segments.last().cloned().unwrap_or_default();
                    let enum_ref = segments[..segments.len() - 1].join("::");
                    if let Ok(enum_key) = self.env.lookup_enum(&self.package, &enum_ref)
                        && let Some(definition) = self.env.world.enums.get(&enum_key)
                        && definition.variants.contains_key(&variant_name)
                    {
                        return Ok(PureExpr {
                            ty: PureType::Enum(enum_key.clone()),
                            kind: PureKind::Enum {
                                enum_name: enum_key,
                                variant: variant_name,
                                fields: Vec::new(),
                            },
                            span: *span,
                        });
                    }
                }
                if segments.len() == 1 {
                    let name = &segments[0];
                    if name == "None" {
                        return match expected {
                            Some(PureType::Option(inner)) => Ok(PureExpr {
                                ty: PureType::Option(inner.clone()),
                                kind: PureKind::Call {
                                    target: PureCallTarget::NoneOption,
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
                        return Ok(PureExpr {
                            ty: ty.clone(),
                            kind: PureKind::Var(name.clone()),
                            span: *span,
                        });
                    }
                    match self.env.lookup_const(&self.package, name) {
                        Ok(key) => return self.const_expr(&key, *span),
                        Err(error) if error.message.starts_with("unknown constant") => {}
                        Err(error) => {
                            return Err(self.error(error.code, error.message, *span));
                        }
                    }
                    return Err(self.error(
                        "E_PURE_UNKNOWN",
                        format!("unknown pure value `{name}`"),
                        *span,
                    ));
                }
                let base_name = &segments[0];
                let (mut expr, fields_start) =
                    if let Some(base_ty) = self.locals.get(base_name).cloned() {
                        (
                            PureExpr {
                                ty: base_ty,
                                kind: PureKind::Var(base_name.clone()),
                                span: *span,
                            },
                            1,
                        )
                    } else if segments.len() >= 2
                        && self
                            .env
                            .world
                            .consts
                            .contains_key(&format!("{}::{}", segments[0], segments[1]))
                    {
                        let key = format!("{}::{}", segments[0], segments[1]);
                        (self.const_expr(&key, *span)?, 2)
                    } else {
                        match self.env.lookup_const(&self.package, base_name) {
                            Ok(key) => (self.const_expr(&key, *span)?, 1),
                            Err(error) if error.message.starts_with("unknown constant") => {
                                return Err(self.error(
                                    "E_PURE_UNKNOWN",
                                    format!("unknown pure value `{base_name}`"),
                                    *span,
                                ));
                            }
                            Err(error) => {
                                return Err(self.error(error.code, error.message, *span));
                            }
                        }
                    };
                for field_name in &segments[fields_start..] {
                    if matches!(expr.ty, PureType::Asset(_))
                        && matches!(field_name.as_str(), "kind" | "locator")
                    {
                        expr = PureExpr {
                            ty: PureType::String,
                            kind: PureKind::Field(Box::new(expr), field_name.clone()),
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
                    let record_key = self.env.lookup_record(&self.package, record_name).map_err(
                        |mut error| {
                            error.span = Some(*span);
                            error.function = Some(self.function.clone());
                            error
                        },
                    )?;
                    let record = self
                        .env
                        .world
                        .records
                        .get(&record_key)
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
                    expr = PureExpr {
                        ty,
                        kind: PureKind::Field(Box::new(expr), field_name.clone()),
                        span: *span,
                    };
                }
                Ok(expr)
            }
            Expr::Match {
                scrutinee,
                arms,
                span,
            } => self.check_match_expr(scrutinee, arms, *span),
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
                Ok(PureExpr {
                    ty,
                    kind: PureKind::Unary {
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
                    return Ok(PureExpr {
                        ty: PureType::Bool,
                        kind: PureKind::Binary {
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
                        if !matches!(left.ty, PureType::F64 | PureType::I64 | PureType::String)
                            || left.ty != right.ty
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
                        if !matches!(left.ty, PureType::F64 | PureType::I64 | PureType::String)
                            || left.ty != right.ty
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
                Ok(PureExpr {
                    ty,
                    kind: PureKind::Binary {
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
                Ok(PureExpr {
                    ty: then_branch.ty.clone(),
                    kind: PureKind::If {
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
                Ok(PureExpr {
                    ty: result.ty.clone(),
                    kind: PureKind::Block {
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
                Ok(PureExpr {
                    ty: PureType::List(Box::new(element_type)),
                    kind: PureKind::List(typed),
                    span: *span,
                })
            }
            Expr::Construct { path, fields, span } => {
                if path.len() >= 2 {
                    let variant_name = path.last().cloned().unwrap_or_default();
                    let enum_ref = path[..path.len() - 1].join("::");
                    if let Ok(enum_key) = self.env.lookup_enum(&self.package, &enum_ref)
                        && let Some(definition) = self.env.world.enums.get(&enum_key).cloned()
                        && let Some(variant_fields) =
                            definition.variants.get(&variant_name).cloned()
                    {
                        let mut typed_fields = Vec::new();
                        let mut seen_fields = BTreeMap::new();
                        for field in fields {
                            if seen_fields.contains_key(&field.name) {
                                return Err(self.error(
                                    "E_PURE_TYPE",
                                    format!("field `{}` is specified twice", field.name),
                                    field.span,
                                ));
                            }
                            let Some(field_ty_expr) = variant_fields.get(&field.name) else {
                                return Err(self.error(
                                    "E_PURE_TYPE",
                                    format!(
                                        "variant `{variant_name}` has no field `{}`",
                                        field.name
                                    ),
                                    field.span,
                                ));
                            };
                            let field_ty =
                                self.env.resolve_type(&definition.package, field_ty_expr)?;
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
                            seen_fields.insert(field.name.clone(), ());
                            typed_fields.push((field.name.clone(), value));
                        }
                        for field_name in variant_fields.keys() {
                            if !seen_fields.contains_key(field_name) {
                                return Err(self.error(
                                    "E_PURE_TYPE",
                                    format!(
                                        "variant `{variant_name}` is missing field `{field_name}`"
                                    ),
                                    *span,
                                ));
                            }
                        }
                        return Ok(PureExpr {
                            ty: PureType::Enum(enum_key.clone()),
                            kind: PureKind::Enum {
                                enum_name: enum_key,
                                variant: variant_name,
                                fields: typed_fields,
                            },
                            span: *span,
                        });
                    }
                }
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
                for (name, field_ty_expr) in &record.fields {
                    if seen.contains_key(name) {
                        continue;
                    }
                    let Some(default_expr) = record.defaults.get(name) else {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!("record `{}` is missing field `{name}`", record.name),
                            *span,
                        ));
                    };
                    let field_ty = self.env.resolve_type(&record.package, field_ty_expr)?;
                    let value = self.check_expr(default_expr, Some(&field_ty))?;
                    if value.ty != field_ty {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!(
                                "field `{name}` default is {} but field type is {}",
                                value.ty.name(),
                                field_ty.name()
                            ),
                            default_expr.span(),
                        ));
                    }
                    typed_fields.push((name.clone(), value));
                }
                Ok(PureExpr {
                    ty: PureType::Record(record_key),
                    kind: PureKind::Record {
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

    fn check_match_expr(
        &mut self,
        scrutinee: &Expr,
        arms: &[crate::pure::ast::MatchArm],
        span: Span,
    ) -> Result<PureExpr, PureError> {
        let span = &span;
        let scrutinee = self.check_expr(scrutinee, None)?;
        let enum_key = match &scrutinee.ty {
            PureType::Enum(key) => Some(key.clone()),
            PureType::Bool
            | PureType::I64
            | PureType::F64
            | PureType::String
            | PureType::Duration => None,
            other => {
                return Err(self.error(
                    "E_PURE_TYPE",
                    format!("match requires an enum or scalar, found {}", other.name()),
                    *span,
                ));
            }
        };
        let definition =
            match &enum_key {
                Some(key) => {
                    Some(self.env.world.enums.get(key).cloned().ok_or_else(|| {
                        self.error("E_PURE_UNKNOWN", "enum type disappeared", *span)
                    })?)
                }
                None => None,
            };
        let saved = self.locals.clone();
        let mut seen_variants = BTreeSet::new();
        let mut seen_literals: Vec<PureValue> = Vec::new();
        let mut wildcard_seen = false;
        let mut result_ty: Option<PureType> = None;
        let mut typed_arms = Vec::new();
        for arm in arms {
            if wildcard_seen {
                self.locals = saved.clone();
                return Err(self.error(
                    "E_PURE_MATCH",
                    "unreachable match arm after wildcard",
                    arm.span,
                ));
            }
            let (pattern, bindings) = match &arm.pattern {
                crate::pure::ast::Pattern::Wildcard => {
                    wildcard_seen = true;
                    (crate::ir::pure::PurePattern::Wildcard, Vec::new())
                }
                crate::pure::ast::Pattern::Literal { value, span } => {
                    if let Some(definition) = &definition {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!("literal pattern cannot match enum `{}`", definition.name),
                            *span,
                        ));
                    }
                    let (literal_ty, literal_value) = self.literal_value(value, *span)?;
                    if literal_ty != scrutinee.ty {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!(
                                "pattern literal is {} but match scrutinee is {}",
                                literal_ty.name(),
                                scrutinee.ty.name()
                            ),
                            *span,
                        ));
                    }
                    if seen_literals.iter().any(|seen| seen == &literal_value) {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            "duplicate match arm for the same literal",
                            arm.span,
                        ));
                    }
                    seen_literals.push(literal_value.clone());
                    (
                        crate::ir::pure::PurePattern::Literal(literal_value),
                        Vec::new(),
                    )
                }
                crate::pure::ast::Pattern::Variant { path, fields, span } => {
                    let Some((enum_key, definition)) = enum_key.as_ref().zip(definition.as_ref())
                    else {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!(
                                "enum pattern requires an enum, found {}",
                                scrutinee.ty.name()
                            ),
                            *span,
                        ));
                    };
                    let variant_name = path.last().cloned().unwrap_or_default();
                    let enum_ref = path[..path.len().saturating_sub(1)].join("::");
                    if !enum_ref.is_empty() {
                        let expected_short = enum_key.rsplit("::").next().unwrap_or(enum_key);
                        if enum_ref != *enum_key
                            && enum_ref.rsplit("::").next() != Some(expected_short)
                            && enum_ref != definition.name
                        {
                            return Err(self.error(
                                "E_PURE_MATCH",
                                format!(
                                    "pattern for enum `{enum_ref}` does not match `{}`",
                                    definition.name
                                ),
                                *span,
                            ));
                        }
                    }
                    let Some(variant_fields) = definition.variants.get(&variant_name).cloned()
                    else {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!("enum `{}` has no variant `{variant_name}`", definition.name),
                            *span,
                        ));
                    };
                    if !seen_variants.insert(variant_name.clone()) {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!("duplicate match arm for variant `{variant_name}`"),
                            arm.span,
                        ));
                    }
                    if fields.len() != variant_fields.len()
                        || fields
                            .iter()
                            .any(|field| !variant_fields.contains_key(field))
                    {
                        return Err(self.error(
                            "E_PURE_MATCH",
                            format!("variant `{variant_name}` fields do not match its declaration"),
                            *span,
                        ));
                    }
                    let mut bound = Vec::new();
                    for field in fields {
                        let ty = self
                            .env
                            .resolve_type(&definition.package, &variant_fields[field])?;
                        bound.push((field.clone(), ty));
                    }
                    (
                        crate::ir::pure::PurePattern::Variant {
                            enum_name: enum_key.clone(),
                            variant: variant_name,
                            fields: fields.clone(),
                        },
                        bound,
                    )
                }
            };
            self.locals = saved.clone();
            for (name, ty) in &bindings {
                self.locals.insert(name.clone(), ty.clone());
            }
            let body = self.check_expr(&arm.body, result_ty.as_ref())?;
            if let Some(existing) = &result_ty {
                if existing != &body.ty {
                    self.locals = saved;
                    return Err(self.error(
                        "E_PURE_BRANCH",
                        format!(
                            "match arms have different types {} and {}",
                            existing.name(),
                            body.ty.name()
                        ),
                        arm.span,
                    ));
                }
            } else {
                result_ty = Some(body.ty.clone());
            }
            typed_arms.push(crate::ir::pure::PureMatchArm { pattern, body });
        }
        self.locals = saved;
        if !wildcard_seen {
            if let Some(definition) = &definition {
                let missing: Vec<String> = definition
                    .variants
                    .keys()
                    .filter(|name| !seen_variants.contains(*name))
                    .cloned()
                    .collect();
                if !missing.is_empty() {
                    return Err(self.error(
                        "E_PURE_MATCH",
                        format!(
                            "non-exhaustive match; missing variants: {}",
                            missing.join(", ")
                        ),
                        *span,
                    ));
                }
            } else {
                return Err(self.error(
                    "E_PURE_MATCH",
                    format!(
                        "non-exhaustive match; add a `_` arm for {}",
                        scrutinee.ty.name()
                    ),
                    *span,
                ));
            }
        }
        let ty = result_ty.ok_or_else(|| self.error("E_PURE_MATCH", "match has no arms", *span))?;
        Ok(PureExpr {
            ty,
            kind: PureKind::Match {
                scrutinee: Box::new(scrutinee),
                arms: typed_arms,
            },
            span: *span,
        })
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[crate::pure::ast::Arg],
        expected: Option<&PureType>,
        span: Span,
    ) -> Result<PureExpr, PureError> {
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
            return Ok(PureExpr {
                ty,
                kind: PureKind::Call {
                    target: PureCallTarget::Some,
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
            return Ok(PureExpr {
                ty,
                kind: PureKind::Call {
                    target: if is_ok {
                        PureCallTarget::Ok
                    } else {
                        PureCallTarget::Err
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
            return Ok(PureExpr {
                ty,
                kind: PureKind::Call {
                    target: PureCallTarget::NoneOption,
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
            "number.from_f64" => Some("number.from_f64"),
            "number.to_f64" => Some("number.to_f64"),
            "number.is_finite" => Some("number.is_finite"),
            "number.is_integer" => Some("number.is_integer"),
            "string.length" => Some("string.length"),
            "string.is_empty" => Some("string.is_empty"),
            "string.starts_with" => Some("string.starts_with"),
            "string.ends_with" => Some("string.ends_with"),
            "string.contains" => Some("string.contains"),
            "string.join" => Some("string.join"),
            "string.from_i64" => Some("string.from_i64"),
            "string.from_f64" => Some("string.from_f64"),
            "list.index_by" => Some("list.index_by"),
            "list.filter_map_with" => Some("list.filter_map_with"),
            "map.values" => Some("map.values"),
            "map.insert" => Some("map.insert"),
            "list.length" => Some("list.length"),
            "list.is_empty" => Some("list.is_empty"),
            "list.append" => Some("list.append"),
            "list.get" => Some("list.get"),
            "list.get_or" => Some("list.get_or"),
            "list.find_with" => Some("list.find_with"),
            "list.filter_with" => Some("list.filter_with"),
            "list.fold_with" => Some("list.fold_with"),
            "map.get" => Some("map.get"),
            "map.contains" => Some("map.contains"),
            "option.is_some" => Some("option.is_some"),
            "option.is_none" => Some("option.is_none"),
            "option.value" => Some("option.value"),
            "option.value_or" => Some("option.value_or"),
            "result.is_ok" => Some("result.is_ok"),
            "result.is_err" => Some("result.is_err"),
            "result.value" => Some("result.value"),
            "result.error" => Some("result.error"),
            _ => None,
        };
        if let Some(builtin) = builtin {
            return self.check_builtin_inner(builtin, args);
        }
        let qualified_name = if *qualified {
            segments.join("::")
        } else {
            segments.join(".")
        };
        if let Some(native) = self.env.lookup_native(&qualified_name).cloned() {
            if args.iter().any(|arg| arg.name.is_some()) {
                return Err(self.error(
                    "E_PURE_CALL",
                    "native pure function calls use positional arguments only",
                    span,
                ));
            }
            if native.signature.params.len() != args.len() {
                return Err(self.error(
                    "E_PURE_CALL",
                    format!(
                        "native function `{}` expects {} arguments, got {}",
                        native.name,
                        native.signature.params.len(),
                        args.len()
                    ),
                    span,
                ));
            }
            let mut typed_args = Vec::new();
            for (arg, param_ty) in args.iter().zip(&native.signature.params) {
                let value = self.check_expr(&arg.value, Some(param_ty))?;
                if !pure_types_compatible(&value.ty, param_ty) {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!(
                            "argument for native `{}` is {} but parameter is {}",
                            native.name,
                            value.ty.name(),
                            param_ty.name()
                        ),
                        arg.span,
                    ));
                }
                typed_args.push(value);
            }
            return Ok(PureExpr {
                ty: native.signature.return_type.clone(),
                kind: PureKind::Call {
                    target: PureCallTarget::Native {
                        name: native.name.clone(),
                        version: native.version.clone(),
                    },
                    args: typed_args,
                },
                span,
            });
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
        let name = qualified_name;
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
        Ok(PureExpr {
            ty: target.return_type.clone(),
            kind: PureKind::Call {
                target: PureCallTarget::Function(key),
                args: typed_args,
            },
            span,
        })
    }
}

impl<'a> Checker<'a> {
    fn callback(
        &mut self,
        arg: &crate::pure::ast::Arg,
        params: &[PureType],
    ) -> Result<(PureExpr, PureType), PureError> {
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
            PureExpr {
                ty: PureType::String,
                kind: PureKind::Const(PureValue::String(key)),
                span: arg.span,
            },
            checked.return_type,
        ))
    }

    fn check_builtin_inner(
        &mut self,
        builtin: &'static str,
        args: &[crate::pure::ast::Arg],
    ) -> Result<PureExpr, PureError> {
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
            return Ok(PureExpr {
                ty,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin(builtin),
                    args: values,
                },
                span,
            });
        }
        if builtin == "string.length" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::String))?;
            if value.ty != PureType::String {
                return Err(self.error("E_PURE_TYPE", "expected String", span));
            }
            return Ok(PureExpr {
                ty: PureType::I64,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("string.length"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "string.is_empty" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::String))?;
            if value.ty != PureType::String {
                return Err(self.error("E_PURE_TYPE", "expected String", span));
            }
            return Ok(PureExpr {
                ty: PureType::Bool,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("string.is_empty"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "string.starts_with"
            || builtin == "string.ends_with"
            || builtin == "string.contains"
        {
            expect_arity(2)?;
            let text = self.check_expr(&args[0].value, Some(&PureType::String))?;
            let part = self.check_expr(&args[1].value, Some(&PureType::String))?;
            if text.ty != PureType::String || part.ty != PureType::String {
                return Err(self.error("E_PURE_TYPE", "expected String arguments", span));
            }
            return Ok(PureExpr {
                ty: PureType::Bool,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin(builtin),
                    args: vec![text, part],
                },
                span,
            });
        }
        if builtin == "string.join" {
            expect_arity(2)?;
            let items = self.check_expr(
                &args[0].value,
                Some(&PureType::List(Box::new(PureType::String))),
            )?;
            if items.ty != PureType::List(Box::new(PureType::String)) {
                return Err(self.error("E_PURE_TYPE", "expected List<String>", span));
            }
            let sep = self.check_expr(&args[1].value, Some(&PureType::String))?;
            if sep.ty != PureType::String {
                return Err(self.error("E_PURE_TYPE", "expected String separator", span));
            }
            return Ok(PureExpr {
                ty: PureType::String,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("string.join"),
                    args: vec![items, sep],
                },
                span,
            });
        }
        if builtin == "string.from_i64" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::I64))?;
            if value.ty != PureType::I64 {
                return Err(self.error("E_PURE_TYPE", "expected I64", span));
            }
            return Ok(PureExpr {
                ty: PureType::String,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("string.from_i64"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "string.from_f64" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::F64))?;
            if value.ty != PureType::F64 {
                return Err(self.error("E_PURE_TYPE", "expected F64", span));
            }
            return Ok(PureExpr {
                ty: PureType::String,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("string.from_f64"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "number.from_f64" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::F64))?;
            if value.ty != PureType::F64 {
                return Err(self.error("E_PURE_TYPE", "expected F64", span));
            }
            return Ok(PureExpr {
                ty: PureType::I64,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("number.from_f64"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "number.to_f64" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::I64))?;
            if value.ty != PureType::I64 {
                return Err(self.error("E_PURE_TYPE", "expected I64", span));
            }
            return Ok(PureExpr {
                ty: PureType::F64,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin("number.to_f64"),
                    args: vec![value],
                },
                span,
            });
        }
        if builtin == "number.is_finite" || builtin == "number.is_integer" {
            expect_arity(1)?;
            let value = self.check_expr(&args[0].value, Some(&PureType::F64))?;
            if value.ty != PureType::F64 {
                return Err(self.error("E_PURE_TYPE", "expected F64", span));
            }
            return Ok(PureExpr {
                ty: PureType::Bool,
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin(builtin),
                    args: vec![value],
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
            return Ok(PureExpr {
                ty: PureType::Option(t.clone()),
                kind: PureKind::Call {
                    target: PureCallTarget::Builtin(builtin),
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
                    PureCallTarget::Builtin("list.length"),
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
                    PureCallTarget::Builtin("list.is_empty"),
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
                    PureCallTarget::Builtin("list.append"),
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
                (PureCallTarget::Builtin(builtin), values, ty, None)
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
                (PureCallTarget::Builtin(builtin), vec![map, key], ty, None)
            }
            "list.get" | "list.get_or" => {
                expect_arity(if builtin == "list.get" { 2 } else { 3 })?;
                let list = self.check_expr(&args[0].value, None)?;
                let PureType::List(element) = &list.ty else {
                    return Err(self.error("E_PURE_TYPE", "list lookup expects a list", span));
                };
                let element = (**element).clone();
                let index = self.check_expr(&args[1].value, Some(&PureType::I64))?;
                if index.ty != PureType::I64 {
                    return Err(self.error("E_PURE_TYPE", "list index must be I64", args[1].span));
                }
                if builtin == "list.get" {
                    (
                        PureCallTarget::Builtin("list.get"),
                        vec![list, index],
                        PureType::Option(Box::new(element)),
                        None,
                    )
                } else {
                    let default = self.check_expr(&args[2].value, Some(&element))?;
                    if default.ty != element {
                        return Err(self.error(
                            "E_PURE_TYPE",
                            format!(
                                "list.get_or default is {} but element is {}",
                                default.ty.name(),
                                element.name()
                            ),
                            args[2].span,
                        ));
                    }
                    (
                        PureCallTarget::Builtin("list.get_or"),
                        vec![list, index, default],
                        element,
                        None,
                    )
                }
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
                (PureCallTarget::Builtin(builtin), vec![value], ty, None)
            }
            "option.value_or" => {
                expect_arity(2)?;
                let value = self.check_expr(&args[0].value, None)?;
                let PureType::Option(inner) = &value.ty else {
                    return Err(self.error("E_PURE_TYPE", "option operation expects Option", span));
                };
                let inner = (**inner).clone();
                let fallback = self.check_expr(&args[1].value, Some(&inner))?;
                if fallback.ty != inner {
                    return Err(self.error(
                        "E_PURE_TYPE",
                        format!(
                            "option.value_or default is {} but value is {}",
                            fallback.ty.name(),
                            inner.name()
                        ),
                        args[1].span,
                    ));
                }
                (
                    PureCallTarget::Builtin("option.value_or"),
                    vec![value, fallback],
                    inner,
                    None,
                )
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
                (PureCallTarget::Builtin(builtin), vec![value], ty, None)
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
                        PureCallTarget::Builtin(builtin),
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
                            PureCallTarget::Builtin(builtin),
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
                            PureCallTarget::Builtin("list.fold_with"),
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
                            PureCallTarget::Builtin(builtin),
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
                PureExpr {
                    ty: PureType::String,
                    kind: PureKind::Const(PureValue::String(key)),
                    span: args[function_index].span,
                },
            );
        }
        Ok(PureExpr {
            ty,
            kind: PureKind::Call {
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

    pub fn add_native(&mut self, function: NativeFunction) {
        self.natives.insert(function.name.clone(), function);
    }

    pub fn native(&self, name: &str) -> Option<&NativeFunction> {
        self.natives.get(name)
    }

    pub fn lookup_native(&self, name: &str) -> Option<&NativeFunction> {
        if let Some(native) = self.natives.get(name) {
            return Some(native);
        }
        let matches: Vec<&NativeFunction> = self
            .natives
            .values()
            .filter(|native| native.name.rsplit("::").next() == Some(name))
            .collect();
        if matches.len() == 1 {
            matches.into_iter().next()
        } else {
            None
        }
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
            (
                PureValue::Enum {
                    enum_name,
                    variant,
                    fields,
                },
                PureType::Enum(kind),
            ) => {
                let expected = kind.rsplit("::").next().unwrap_or(kind);
                let actual = enum_name.rsplit("::").next().unwrap_or(enum_name);
                if expected != actual {
                    return Err(mismatch());
                }
                if let Some(definition) = self
                    .world
                    .enums
                    .get(enum_name)
                    .or_else(|| self.world.enums.get(kind))
                {
                    let Some(variant_fields) = definition.variants.get(variant) else {
                        return Err(format!("unknown variant `{variant}`"));
                    };
                    if fields.len() != variant_fields.len() {
                        return Err(format!("variant `{variant}` has the wrong field count"));
                    }
                    for (name, field_ty) in variant_fields {
                        let Some(value) = fields.get(name) else {
                            return Err(format!("missing variant field `{name}`"));
                        };
                        let ty = self
                            .resolve_type(&definition.package, field_ty)
                            .map_err(|e| e.to_string())?;
                        self.host_value_matches(value, &ty)?;
                    }
                    Ok(())
                } else {
                    Ok(())
                }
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

    /// Build an evaluator from graph-carried checked functions. Used by the
    /// runtime for handlers and lifted calls; no parsing is needed.
    pub fn from_checked(functions: Vec<CheckedFunction>) -> Self {
        let mut checked = BTreeMap::new();
        for function in functions {
            checked.insert(format!("{}::{}", function.package, function.name), function);
        }
        Self {
            world: World {
                records: BTreeMap::new(),
                functions: BTreeMap::new(),
                enums: BTreeMap::new(),
                consts: BTreeMap::new(),
            },
            checked,
            checked_consts: BTreeMap::new(),
            checking: Vec::new(),
            checking_consts: Vec::new(),
            sources: BTreeMap::new(),
            revision: 0,
            natives: BTreeMap::new(),
        }
    }

    pub fn add_checked(&mut self, function: CheckedFunction) {
        self.checked
            .insert(format!("{}::{}", function.package, function.name), function);
    }

    pub fn checked_function(&mut self, key: &str) -> Result<CheckedFunction, PureError> {
        self.check_function(key)
    }

    /// Resolve a source type in a package context.
    pub fn resolve_source_type(&self, package: &str, ty: &TypeExpr) -> Result<PureType, PureError> {
        self.resolve_type(package, ty)
    }

    /// Type-check an expression in a handler context. The caller supplies
    /// immutable locals (state, payload, earlier bindings).
    pub fn check_expression(
        &mut self,
        package: &str,
        label: &str,
        locals: BTreeMap<String, PureType>,
        expr: &Expr,
        expected: Option<&PureType>,
    ) -> Result<PureExpr, PureError> {
        let mut checker = Checker {
            env: self,
            package: package.to_owned(),
            function: label.to_owned(),
            locals,
        };
        let checked = checker.check_expr(expr, expected).map_err(|mut error| {
            if error.function.is_none() {
                error.function = Some(label.to_owned());
            }
            error
        })?;
        if let Some(expected) = expected
            && checked.ty != *expected
        {
            return Err(error(
                "E_PURE_TYPE",
                format!(
                    "expected {} but expression is {}",
                    expected.name(),
                    checked.ty.name()
                ),
                Some(expr.span()),
            ));
        }
        Ok(checked)
    }

    /// Evaluate a checked expression with values for its free variables.
    pub fn eval_expression(
        &mut self,
        expr: &PureExpr,
        values: &BTreeMap<String, PureValue>,
        limits: &EvalLimits,
    ) -> Result<PureValue, PureError> {
        if limits.max_depth == 0 {
            return Err(error(
                "E_PURE_BUDGET",
                format!("call depth exceeds limit {}", limits.max_depth),
                Some(expr.span),
            ));
        }
        let mut state = EvalState::new(limits.clone());
        state.depth = 1;
        let mut locals = BTreeMap::new();
        for (name, value) in values {
            let size = value_bytes(value);
            state.allocated = state.allocated.saturating_add(size);
            if state.allocated > limits.max_bytes {
                return Err(error(
                    "E_PURE_BUDGET",
                    format!("arguments exceed byte limit {}", limits.max_bytes),
                    Some(expr.span),
                ));
            }
            locals.insert(name.clone(), Arc::new(value.clone()));
        }
        self.eval_expr(expr, &mut locals, &mut state)
    }

    /// Collect every checked function reachable from a list of roots.
    pub fn closure(
        &mut self,
        roots: impl IntoIterator<Item = String>,
    ) -> Result<Vec<CheckedFunction>, PureError> {
        let mut pending: Vec<String> = roots.into_iter().collect();
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        while let Some(key) = pending.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let checked = self.check_function(&key)?;
            pending.extend(function_dependencies(&checked.body));
            result.push(checked);
        }
        result.sort_by(|a, b| {
            (a.package.as_str(), a.name.as_str()).cmp(&(b.package.as_str(), b.name.as_str()))
        });
        Ok(result)
    }

    /// Evaluate a checked function by exact key, using graph-carried
    /// definitions. Used by lifted pure operators.
    pub fn call_checked_key(
        &mut self,
        key: &str,
        args: Vec<PureValue>,
        limits: &EvalLimits,
    ) -> Result<PureValue, PureError> {
        let checked = self.check_function(key)?;
        if checked.params.len() != args.len() {
            return Err(PureError {
                code: "E_PURE_CALL",
                message: format!(
                    "function `{}` expects {} arguments, got {}",
                    checked.name,
                    checked.params.len(),
                    args.len()
                ),
                function: Some(key.to_owned()),
                span: Some(checked.span),
            });
        }
        let mut locals = BTreeMap::new();
        let mut total_bytes = 0usize;
        for ((name, ty), value) in checked.params.iter().zip(args) {
            if let Err((code, message)) = self.validate_host_value(&value, ty, limits) {
                return Err(PureError {
                    code,
                    message: format!("argument `{name}` {message}"),
                    function: Some(key.to_owned()),
                    span: Some(checked.span),
                });
            }
            total_bytes = total_bytes.saturating_add(value_bytes(&value));
            if total_bytes > limits.max_bytes {
                return Err(PureError {
                    code: "E_PURE_BUDGET",
                    message: format!(
                        "arguments total {total_bytes} bytes, exceeding byte limit {}",
                        limits.max_bytes
                    ),
                    function: Some(key.to_owned()),
                    span: Some(checked.span),
                });
            }
            locals.insert(name.clone(), Arc::new(value));
        }
        if limits.max_depth == 0 {
            return Err(PureError {
                code: "E_PURE_BUDGET",
                message: format!("call depth exceeds limit {}", limits.max_depth),
                function: Some(key.to_owned()),
                span: Some(checked.span),
            });
        }
        let mut state = EvalState::new(limits.clone());
        state.depth = 1;
        state.functions.push(key.to_owned());
        self.eval_expr(&checked.body, &mut locals, &mut state)
    }

    /// Resolve and check one typed package export. The signature is compared
    /// to the Rust argument tuple and return type before any call is allowed.
    pub fn resolve_export<A: FugueArgs, R: FugueValue>(
        &mut self,
        package: &str,
        name: &str,
    ) -> Result<ExportHandle<A, R>, PureError> {
        let checked = self.check_export(package, name)?;
        let expected_params = A::pure_types();
        let actual_params: Vec<PureType> =
            checked.params.iter().map(|(_, ty)| ty.clone()).collect();
        let expected_return = R::pure_type();
        let signature_matches = actual_params.len() == expected_params.len()
            && actual_params
                .iter()
                .zip(&expected_params)
                .all(|(actual, expected)| pure_types_compatible(actual, expected))
            && pure_types_compatible(&checked.return_type, &expected_return);
        if !signature_matches {
            let format_types = |types: &[PureType]| {
                types
                    .iter()
                    .map(PureType::name)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(PureError {
                code: "E_EXPORT_SIGNATURE",
                message: format!(
                    "package `{package}` export `{name}` has incompatible signature: expected ({}) -> {}, found ({}) -> {}",
                    format_types(&expected_params),
                    expected_return.name(),
                    format_types(&actual_params),
                    checked.return_type.name()
                ),
                function: Some(format!("{package}::{name}")),
                span: Some(checked.span),
            });
        }
        Ok(ExportHandle {
            package: package.to_owned(),
            name: name.to_owned(),
            key: format!("{}::{}", checked.package, checked.name),
            params: actual_params,
            return_type: checked.return_type,
            marker: std::marker::PhantomData,
        })
    }

    /// Call a typed export handle, converting arguments and the complete
    /// result. A stale handle whose package signature changed is rejected.
    pub fn call_export<A: FugueArgs, R: FugueValue>(
        &mut self,
        handle: &ExportHandle<A, R>,
        args: A,
        limits: &EvalLimits,
    ) -> Result<R, PureError> {
        let checked = self.check_export(&handle.package, &handle.name)?;
        let current_params: Vec<PureType> =
            checked.params.iter().map(|(_, ty)| ty.clone()).collect();
        if current_params != handle.params
            || checked.return_type != handle.return_type
            || format!("{}::{}", checked.package, checked.name) != handle.key
        {
            return Err(PureError {
                code: "E_EXPORT_STALE",
                message: format!(
                    "package `{}` export `{}` changed since the handle was resolved",
                    handle.package, handle.name
                ),
                function: Some(handle.key.clone()),
                span: Some(checked.span),
            });
        }
        let pure_args = args.into_pure();
        let result = self.call(&handle.package, &handle.name, pure_args, limits)?;
        R::from_pure(&result).map_err(|error| PureError {
            code: "E_EXPORT_VALUE",
            message: format!(
                "package `{}` export `{}` returned an invalid value: {}",
                handle.package, handle.name, error
            ),
            function: Some(handle.key.clone()),
            span: Some(checked.span),
        })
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

    fn eval_native(
        &mut self,
        name: &str,
        version: &str,
        args: &[Arc<PureValue>],
        state: &mut EvalState,
        span: Span,
    ) -> Result<PureValue, PureError> {
        let native = self
            .natives
            .get(name)
            .filter(|native| native.version == version)
            .cloned()
            .ok_or_else(|| {
                state.error(
                    "E_NATIVE_UNKNOWN",
                    format!("native function `{name}` version `{version}` is not registered"),
                    span,
                )
            })?;
        if args.len() != native.signature.params.len() {
            return Err(state.error(
                "E_PURE_CALL",
                format!(
                    "native function `{name}` expects {} arguments, got {}",
                    native.signature.params.len(),
                    args.len()
                ),
                span,
            ));
        }
        let mut argument_bytes = 0usize;
        for (value, expected) in args.iter().zip(&native.signature.params) {
            if !self.value_matches_type(value, expected) {
                return Err(state.error(
                    "E_NATIVE_TYPE",
                    format!(
                        "native `{name}` argument is {} but expected {}",
                        value.value_type().name(),
                        expected.name()
                    ),
                    span,
                ));
            }
            if !collection_within(value, native.max_collection) {
                return Err(state.error(
                    "E_NATIVE_BUDGET",
                    format!(
                        "native `{name}` argument exceeds collection limit {}",
                        native.max_collection
                    ),
                    span,
                ));
            }
            argument_bytes = argument_bytes.saturating_add(value_bytes(value));
        }
        if argument_bytes > native.max_bytes as usize {
            return Err(state.error(
                "E_NATIVE_BUDGET",
                format!(
                    "native `{name}` arguments are {argument_bytes} bytes, exceeding limit {}",
                    native.max_bytes
                ),
                span,
            ));
        }
        state.work(native.cost as usize, span)?;
        let owned: Vec<PureValue> = args.iter().map(|value| (**value).clone()).collect();
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (native.callback)(&owned)));
        let result = match outcome {
            Ok(Ok(value)) => value,
            Ok(Err(message)) => {
                return Err(state.error(
                    "E_NATIVE",
                    format!("native function `{name}` failed: {message}"),
                    span,
                ));
            }
            Err(_) => {
                return Err(state.error(
                    "E_NATIVE_PANIC",
                    format!("native function `{name}` panicked"),
                    span,
                ));
            }
        };
        if !self.value_matches_type(&result, &native.signature.return_type) {
            return Err(state.error(
                "E_NATIVE_TYPE",
                format!(
                    "native `{name}` returned {} but expected {}",
                    result.value_type().name(),
                    native.signature.return_type.name()
                ),
                span,
            ));
        }
        if !collection_within(&result, native.max_collection) {
            return Err(state.error(
                "E_NATIVE_BUDGET",
                format!(
                    "native `{name}` result exceeds collection limit {}",
                    native.max_collection
                ),
                span,
            ));
        }
        let result_bytes = value_bytes(&result);
        if result_bytes > native.max_bytes as usize {
            return Err(state.error(
                "E_NATIVE_BUDGET",
                format!(
                    "native `{name}` result is {result_bytes} bytes, exceeding limit {}",
                    native.max_bytes
                ),
                span,
            ));
        }
        state.allocate(&result, span)?;
        Ok(result)
    }

    fn value_matches_type(&self, value: &PureValue, ty: &PureType) -> bool {
        use PureType::*;
        match (value, ty) {
            (PureValue::Unit, Unit)
            | (PureValue::Bool(_), Bool)
            | (PureValue::I64(_), I64)
            | (PureValue::F64(_), F64)
            | (PureValue::String(_), String)
            | (PureValue::Duration(_), Duration) => true,
            (PureValue::Asset(asset), Asset(kind)) => kind.is_empty() || asset.kind == *kind,
            (PureValue::List(values), List(inner)) => values
                .iter()
                .all(|value| self.value_matches_type(value, inner)),
            (PureValue::Option(Some(value)), Option(inner)) => {
                self.value_matches_type(value, inner)
            }
            (PureValue::Option(None), Option(_)) => true,
            (PureValue::Map(values), Map(inner)) => values
                .values()
                .all(|value| self.value_matches_type(value, inner)),
            (PureValue::ResultOk(value), Result(ok, _)) => self.value_matches_type(value, ok),
            (PureValue::ResultErr(value), Result(_, err)) => self.value_matches_type(value, err),
            (
                PureValue::Enum {
                    enum_name,
                    variant,
                    fields,
                },
                Enum(name),
            ) => {
                let expected = name.rsplit("::").next().unwrap_or(name);
                let actual = enum_name.rsplit("::").next().unwrap_or(enum_name);
                if expected != actual {
                    return false;
                }
                let key = self
                    .lookup_enum("__native", name)
                    .unwrap_or_else(|_| enum_name.clone());
                if let Some(definition) = self.world.enums.get(&key) {
                    let Some(variant_fields) = definition.variants.get(variant) else {
                        return false;
                    };
                    if fields.len() != variant_fields.len() {
                        return false;
                    }
                    variant_fields.iter().all(|(field, field_ty)| {
                        let Some(value) = fields.get(field) else {
                            return false;
                        };
                        let Ok(ty) = self.resolve_type(&definition.package, field_ty) else {
                            return false;
                        };
                        self.value_matches_type(value, &ty)
                    })
                } else {
                    true
                }
            }
            (PureValue::Record(fields), Record(name)) => {
                let key = self
                    .lookup_record("__native", name)
                    .unwrap_or_else(|_| name.clone());
                if let Some(record) = self.world.records.get(&key) {
                    if fields.len() != record.fields.len() {
                        return false;
                    }
                    record.fields.iter().all(|(field, field_ty)| {
                        let Some(value) = fields.get(field) else {
                            return false;
                        };
                        let Ok(resolved) = self.resolve_type(&record.package, field_ty) else {
                            return false;
                        };
                        self.value_matches_type(value, &resolved)
                    })
                } else {
                    true
                }
            }
            _ => false,
        }
    }

    /// Native requirements referenced directly by a checked expression.
    pub fn required_natives(&self, expr: &PureExpr) -> Result<Vec<NativeRequirement>, PureError> {
        let mut names = BTreeSet::new();
        collect_native_names(expr, &mut names);
        let mut requirements = Vec::new();
        for (name, version) in names {
            let native = self
                .natives
                .get(&name)
                .filter(|native| native.version == version)
                .ok_or_else(|| PureError {
                    code: "E_NATIVE_UNKNOWN",
                    message: format!(
                        "native function `{name}` version `{version}` is not registered"
                    ),
                    function: None,
                    span: Some(expr.span),
                })?;
            requirements.push(native.requirement());
        }
        Ok(requirements)
    }

    pub fn required_natives_for_functions(
        &self,
        functions: &[CheckedFunction],
    ) -> Result<Vec<NativeRequirement>, PureError> {
        let mut names = BTreeSet::new();
        for function in functions {
            collect_native_names(&function.body, &mut names);
        }
        let mut requirements = Vec::new();
        for (name, version) in names {
            let native = self
                .natives
                .get(&name)
                .filter(|native| native.version == version)
                .ok_or_else(|| PureError {
                    code: "E_NATIVE_UNKNOWN",
                    message: format!(
                        "native function `{name}` version `{version}` is not registered"
                    ),
                    function: None,
                    span: None,
                })?;
            requirements.push(native.requirement());
        }
        Ok(requirements)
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
        expr: &PureExpr,
        locals: &mut BTreeMap<String, Arc<PureValue>>,
        state: &mut EvalState,
    ) -> Result<Arc<PureValue>, PureError> {
        if let PureKind::Var(name) = &expr.kind {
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
        expr: &PureExpr,
        locals: &mut BTreeMap<String, Arc<PureValue>>,
        state: &mut EvalState,
    ) -> Result<PureValue, PureError> {
        state.step(expr.span)?;
        let value = match &expr.kind {
            PureKind::Const(value) => {
                let value = value.clone();
                state.allocate(&value, expr.span)?;
                value
            }
            PureKind::Var(name) => {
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
            PureKind::Field(base, name) => {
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
            PureKind::List(values) => {
                let values = values
                    .iter()
                    .map(|value| self.eval_expr(value, locals, state))
                    .collect::<Result<Vec<_>, _>>()?;
                state.check_collection(values.len(), expr.span)?;
                let value = PureValue::List(values);
                state.allocate(&value, expr.span)?;
                value
            }
            PureKind::Record { fields } => {
                let mut result = BTreeMap::new();
                for (name, value) in fields {
                    result.insert(name.clone(), self.eval_expr(value, locals, state)?);
                }
                state.check_collection(result.len(), expr.span)?;
                let value = PureValue::Record(result);
                state.allocate(&value, expr.span)?;
                value
            }
            PureKind::If {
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
            PureKind::Block { bindings, result } => {
                let saved = locals.clone();
                for (name, value) in bindings {
                    let value = self.shared_expr(value, locals, state)?;
                    locals.insert(name.clone(), value);
                }
                let result = self.eval_expr(result, locals, state)?;
                *locals = saved;
                result
            }
            PureKind::Unary { op, value } => {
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
            PureKind::Binary { op, left, right } => {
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
            PureKind::Enum {
                enum_name,
                variant,
                fields,
            } => {
                let mut evaluated = BTreeMap::new();
                for (name, value) in fields {
                    evaluated.insert(name.clone(), self.eval_expr(value, locals, state)?);
                }
                PureValue::Enum {
                    enum_name: enum_name.clone(),
                    variant: variant.clone(),
                    fields: evaluated,
                }
            }
            PureKind::Match { scrutinee, arms } => {
                let value = self.eval_expr(scrutinee, locals, state)?;
                let fields = match &value {
                    PureValue::Enum { fields, .. } => Some(fields),
                    _ => None,
                };
                let mut selected = None;
                match &value {
                    PureValue::Enum { variant, .. } => {
                        for arm in arms {
                            match &arm.pattern {
                                crate::ir::pure::PurePattern::Wildcard => {
                                    selected = Some((arm, None));
                                    break;
                                }
                                crate::ir::pure::PurePattern::Variant {
                                    variant: arm_variant,
                                    fields: bind_names,
                                    ..
                                } if arm_variant == variant => {
                                    selected = Some((arm, Some(bind_names)));
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {
                        for arm in arms {
                            match &arm.pattern {
                                crate::ir::pure::PurePattern::Wildcard => {
                                    selected = Some((arm, None));
                                    break;
                                }
                                crate::ir::pure::PurePattern::Literal(pattern)
                                    if pattern == &value =>
                                {
                                    selected = Some((arm, None));
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                let Some((arm, bind_names)) = selected else {
                    return Err(state.error("E_PURE_MATCH", "no match arm matched", expr.span));
                };
                let saved = locals.clone();
                if let Some(names) = bind_names {
                    let fields = fields.ok_or_else(|| {
                        state.error(
                            "E_PURE_MATCH",
                            "match bindings require an enum scrutinee",
                            expr.span,
                        )
                    })?;
                    for name in names {
                        let value = fields.get(name).cloned().ok_or_else(|| {
                            state.error(
                                "E_PURE_MATCH",
                                format!("missing field `{name}`"),
                                expr.span,
                            )
                        })?;
                        locals.insert(name.clone(), Arc::new(value));
                    }
                }
                let result = self.eval_expr(&arm.body, locals, state);
                *locals = saved;
                result?
            }
            PureKind::Call { target, args } => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.shared_expr(arg, locals, state)?);
                }
                match target {
                    PureCallTarget::Some => PureValue::Option(Some(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Some needs one value", expr.span)
                        })?,
                    ))),
                    PureCallTarget::Ok => PureValue::ResultOk(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Ok needs one value", expr.span)
                        })?,
                    )),
                    PureCallTarget::Err => PureValue::ResultErr(Box::new(
                        values.pop().map(Arc::unwrap_or_clone).ok_or_else(|| {
                            state.error("E_PURE_CALL", "Err needs one value", expr.span)
                        })?,
                    )),
                    PureCallTarget::NoneOption => PureValue::Option(None),
                    PureCallTarget::Function(key) => {
                        self.eval_function(key, &values, state, expr.span)?
                    }
                    PureCallTarget::Builtin(name) => {
                        let value = self.eval_builtin(name, &values, state, expr.span)?;
                        state.allocate(&value, expr.span)?;
                        value
                    }
                    PureCallTarget::Native { name, version } => {
                        self.eval_native(name, version, &values, state, expr.span)?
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
        (BinaryOp::Lt, PureValue::String(left), PureValue::String(right)) => {
            Ok(PureValue::Bool(left.as_bytes() < right.as_bytes()))
        }
        (BinaryOp::Le, PureValue::String(left), PureValue::String(right)) => {
            Ok(PureValue::Bool(left.as_bytes() <= right.as_bytes()))
        }
        (BinaryOp::Gt, PureValue::String(left), PureValue::String(right)) => {
            Ok(PureValue::Bool(left.as_bytes() > right.as_bytes()))
        }
        (BinaryOp::Ge, PureValue::String(left), PureValue::String(right)) => {
            Ok(PureValue::Bool(left.as_bytes() >= right.as_bytes()))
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
            ("number.from_f64", [PureValue::F64(number)]) => {
                if !number.is_finite()
                    || number.fract() != 0.0
                    || *number < i64::MIN as f64
                    || *number > i64::MAX as f64
                {
                    return Err(state.error(
                        "E_PURE_ARITHMETIC",
                        "number.from_f64 requires a finite integral F64 in I64 range",
                        span,
                    ));
                }
                Ok(PureValue::I64(*number as i64))
            }
            ("number.to_f64", [PureValue::I64(number)]) => Ok(PureValue::F64(*number as f64)),
            ("number.is_finite", [PureValue::F64(number)]) => {
                Ok(PureValue::Bool(number.is_finite()))
            }
            ("number.is_integer", [PureValue::F64(number)]) => {
                Ok(PureValue::Bool(number.is_finite() && number.fract() == 0.0))
            }
            ("string.length", [PureValue::String(s)]) => {
                state.work(s.len(), span)?;
                Ok(PureValue::I64(s.len() as i64))
            }
            ("string.is_empty", [PureValue::String(s)]) => Ok(PureValue::Bool(s.is_empty())),
            ("string.starts_with", [PureValue::String(s), PureValue::String(prefix)]) => {
                state.work(s.len(), span)?;
                Ok(PureValue::Bool(s.starts_with(prefix)))
            }
            ("string.ends_with", [PureValue::String(s), PureValue::String(suffix)]) => {
                state.work(s.len(), span)?;
                Ok(PureValue::Bool(s.ends_with(suffix)))
            }
            ("string.contains", [PureValue::String(s), PureValue::String(part)]) => {
                state.work(s.len(), span)?;
                Ok(PureValue::Bool(s.contains(part)))
            }
            ("string.join", [PureValue::List(items), PureValue::String(sep)]) => {
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    state.work(1, span)?;
                    let PureValue::String(text) = item else {
                        return Err(state.error(
                            "E_PURE_TYPE",
                            "string.join expects strings",
                            span,
                        ));
                    };
                    parts.push(text.as_str());
                }
                let joined = parts.join(sep);
                state.work(joined.len(), span)?;
                Ok(PureValue::String(joined))
            }
            ("string.from_i64", [PureValue::I64(value)]) => {
                Ok(PureValue::String(value.to_string()))
            }
            ("string.from_f64", [PureValue::F64(value)]) => {
                let text = if value.is_nan() {
                    "NaN".to_owned()
                } else if value.is_infinite() {
                    if value.is_sign_positive() {
                        "inf".to_owned()
                    } else {
                        "-inf".to_owned()
                    }
                } else {
                    format!("{value}")
                };
                Ok(PureValue::String(text))
            }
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
            ("list.get", [PureValue::List(list), PureValue::I64(index)]) => {
                state.work(1, span)?;
                let item = usize::try_from(*index)
                    .ok()
                    .and_then(|index| list.get(index));
                Ok(PureValue::Option(item.cloned().map(Box::new)))
            }
            ("list.get_or", [PureValue::List(list), PureValue::I64(index), default]) => {
                state.work(1, span)?;
                let item = usize::try_from(*index)
                    .ok()
                    .and_then(|index| list.get(index));
                Ok(item.cloned().unwrap_or_else(|| (**default).clone()))
            }
            ("option.is_some", [PureValue::Option(value)]) => Ok(PureValue::Bool(value.is_some())),
            ("option.is_none", [PureValue::Option(value)]) => Ok(PureValue::Bool(value.is_none())),
            ("option.value", [PureValue::Option(Some(value))]) => Ok((**value).clone()),
            ("option.value", [PureValue::Option(None)]) => {
                Err(state.error("E_PURE_OPTION", "option.value called on None", span))
            }
            ("option.value_or", [PureValue::Option(Some(value)), _]) => Ok((**value).clone()),
            ("option.value_or", [PureValue::Option(None), default]) => Ok((**default).clone()),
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

pub fn check_function<R: PureRegistry + ?Sized>(
    registry: &R,
    package: &str,
    name: &str,
) -> Result<CheckedFunction, PureError> {
    FunctionEnv::new(registry).check_export(package, name)
}

pub fn check_package<R: PureRegistry + ?Sized>(registry: &R, package: &str) -> Vec<PureError> {
    FunctionEnv::new(registry).check_package(package)
}

pub fn check_all<R: PureRegistry + ?Sized>(registry: &R) -> Vec<PureError> {
    FunctionEnv::new(registry).check_all()
}

pub fn call_function<R: PureRegistry + ?Sized>(
    registry: &R,
    package: &str,
    name: &str,
    args: Vec<PureValue>,
    limits: &EvalLimits,
) -> Result<PureValue, PureError> {
    FunctionEnv::new(registry).call(package, name, args, limits)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn collect_native_names(expr: &PureExpr, out: &mut BTreeSet<(String, String)>) {
    match &expr.kind {
        PureKind::Const(_) | PureKind::Var(_) => {}
        PureKind::Field(base, _) => collect_native_names(base, out),
        PureKind::Call { target, args } => {
            if let PureCallTarget::Native { name, version } = target {
                out.insert((name.clone(), version.clone()));
            }
            for arg in args {
                collect_native_names(arg, out);
            }
        }
        PureKind::Unary { value, .. } => collect_native_names(value, out),
        PureKind::Binary { left, right, .. } => {
            collect_native_names(left, out);
            collect_native_names(right, out);
        }
        PureKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            collect_native_names(condition, out);
            collect_native_names(then_branch, out);
            collect_native_names(else_branch, out);
        }
        PureKind::Block { bindings, result } => {
            for (_, value) in bindings {
                collect_native_names(value, out);
            }
            collect_native_names(result, out);
        }
        PureKind::List(values) => {
            for value in values {
                collect_native_names(value, out);
            }
        }
        PureKind::Record { fields } => {
            for (_, value) in fields {
                collect_native_names(value, out);
            }
        }
        PureKind::Match { scrutinee, arms } => {
            collect_native_names(scrutinee, out);
            for arm in arms {
                collect_native_names(&arm.body, out);
            }
        }
        PureKind::Enum { fields, .. } => {
            for (_, value) in fields {
                collect_native_names(value, out);
            }
        }
    }
}

fn collection_within(value: &PureValue, limit: u32) -> bool {
    match value {
        PureValue::List(values) => {
            values.len() <= limit as usize && values.iter().all(|v| collection_within(v, limit))
        }
        PureValue::Map(values) => {
            values.len() <= limit as usize && values.values().all(|v| collection_within(v, limit))
        }
        PureValue::Record(fields) | PureValue::Enum { fields, .. } => {
            fields.len() <= limit as usize && fields.values().all(|v| collection_within(v, limit))
        }
        PureValue::Option(Some(value)) => collection_within(value, limit),
        PureValue::ResultOk(value) | PureValue::ResultErr(value) => collection_within(value, limit),
        _ => true,
    }
}
