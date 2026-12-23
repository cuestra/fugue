//! The operator registry (LANGUAGE_SPEC.md §10, DESIGN.md §6).
//!
//! A descriptor is what the rest of the system is allowed to know about a
//! native operator: a stable identifier, a version, port schemas, its
//! execution class and the capabilities it needs. The builder copies that
//! information into the IR so a graph stays self-describing, and the runtime
//! uses the factory to instantiate the operator on the node that will run it.
//!
//! Registration is manual in slice 1 on purpose (DESIGN.md §6: "manual
//! registration is sufficient for MVP"; derive macros and a versioned plugin
//! ABI come later).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::ir::{ExecutionClass, ParamMap, PortSchema, TypeSchema, Value, schema::signal_of};

use crate::sdk::traits::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch,
};
use crate::sdk::wire::Wire;

pub type Factory =
    Arc<dyn Fn(&ParamMap) -> Result<Box<dyn ControlOperator>, OperatorError> + Send + Sync>;

/// One typed argument of a named operator action.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionParameter {
    pub name: String,
    pub schema: TypeSchema,
}

impl ActionParameter {
    pub fn new(name: impl Into<String>, schema: TypeSchema) -> Self {
        Self {
            name: name.into(),
            schema,
        }
    }
}

/// A named command an effect operator accepts from a handler or sequence.
/// Actions lower to finite effect plans; they are not native closures.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionDescriptor {
    pub name: String,
    /// Effect label used by the runtime and effect sinks.
    pub label: String,
    pub parameters: Vec<ActionParameter>,
    /// Values supplied by the operator descriptor, not the caller.
    pub fixed: Vec<(String, Value)>,
}

impl ActionDescriptor {
    pub fn new(name: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            parameters: Vec::new(),
            fixed: Vec::new(),
        }
    }

    pub fn parameter(mut self, name: impl Into<String>, schema: TypeSchema) -> Self {
        self.parameters.push(ActionParameter::new(name, schema));
        self
    }

    pub fn fixed(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.fixed.push((name.into(), value.into()));
        self
    }
}

/// A native module's declaration of one immutable asset kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetKindDescriptor {
    pub name: String,
    pub version: String,
    pub summary: String,
}

impl AssetKindDescriptor {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            summary: String::new(),
        }
    }

    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }
}

/// One compile-time asset argument accepted by a native operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetParameter {
    pub name: String,
    pub kind: String,
}

impl AssetParameter {
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
        }
    }
}

#[derive(Clone)]
pub struct OperatorDescriptor {
    /// Stable identifier, e.g. `audio.rms`. Dotted, module-qualified.
    pub kind: String,
    /// Implementation version. Schemas are versioned independently of
    /// implementation (DESIGN.md §4), so this is the *operator* version.
    pub version: String,
    pub ports: Vec<PortSchema>,
    pub execution: ExecutionClass,
    /// Capabilities the deployment must grant before arming.
    pub capabilities: Vec<String>,
    /// Named commands accepted by this operator. Empty for operators that only
    /// react to inputs.
    pub actions: Vec<ActionDescriptor>,
    /// Compile-time asset arguments accepted by this operator.
    pub asset_parameters: Vec<AssetParameter>,
    pub summary: String,
    pub factory: Factory,
}

impl fmt::Debug for OperatorDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OperatorDescriptor")
            .field("kind", &self.kind)
            .field("version", &self.version)
            .field("ports", &self.ports)
            .field("execution", &self.execution)
            .field("capabilities", &self.capabilities)
            .field("actions", &self.actions)
            .finish_non_exhaustive()
    }
}

impl OperatorDescriptor {
    pub fn new(
        kind: impl Into<String>,
        version: impl Into<String>,
        ports: Vec<PortSchema>,
        execution: ExecutionClass,
        factory: Factory,
    ) -> Self {
        Self {
            kind: kind.into(),
            version: version.into(),
            ports,
            execution,
            capabilities: Vec::new(),
            actions: Vec::new(),
            asset_parameters: Vec::new(),
            summary: String::new(),
            factory,
        }
    }

    pub fn with_action(mut self, action: ActionDescriptor) -> Self {
        self.actions.push(action);
        self
    }

    pub fn with_asset_parameter(mut self, parameter: AssetParameter) -> Self {
        self.asset_parameters.push(parameter);
        self
    }

    pub fn requires_capability(mut self, capability: impl Into<String>) -> Self {
        self.capabilities.push(capability.into());
        self
    }

    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    pub fn instantiates(
        &self,
        params: &ParamMap,
    ) -> Result<Box<dyn ControlOperator>, OperatorError> {
        (self.factory)(params)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    Duplicate { kind: String, version: String },
    NotFound { kind: String },
    DuplicateAsset { name: String },
    DuplicatePure { name: String },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::Duplicate { kind, version } => write!(
                f,
                "operator `{kind}` version `{version}` is already registered"
            ),
            RegistryError::NotFound { kind } => {
                write!(f, "no registered operator has kind `{kind}`")
            }
            RegistryError::DuplicateAsset { name } => {
                write!(f, "asset kind `{name}` is already registered")
            }
            RegistryError::DuplicatePure { name } => {
                write!(f, "native pure function `{name}` is already registered")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// Cloning is cheap (the descriptors are behind `Arc`s), which is what lets a
/// builder borrow one while a caller keeps its own.
#[derive(Clone, Debug)]
pub struct Registry {
    descriptors: BTreeMap<(String, String), Arc<OperatorDescriptor>>,
    asset_kinds: BTreeMap<String, AssetKindDescriptor>,
    pure_functions: BTreeMap<String, crate::pure::NativeFunction>,
    modules: Vec<crate::sdk::NativeModuleDescriptor>,
}

impl Default for Registry {
    fn default() -> Self {
        let mut registry = Self {
            descriptors: BTreeMap::new(),
            asset_kinds: BTreeMap::new(),
            pure_functions: BTreeMap::new(),
            modules: Vec::new(),
        };
        registry.asset_kinds.insert(
            "Audio".to_owned(),
            AssetKindDescriptor::new("Audio", "0.1.0").summary("decoded audio asset"),
        );
        registry
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a trusted native pure function.
    pub fn register_pure(
        &mut self,
        function: crate::pure::NativeFunction,
    ) -> Result<(), RegistryError> {
        if self.pure_functions.contains_key(&function.name) {
            return Err(RegistryError::DuplicatePure {
                name: function.name,
            });
        }
        self.pure_functions.insert(function.name.clone(), function);
        Ok(())
    }

    pub fn pure_functions(&self) -> impl Iterator<Item = &crate::pure::NativeFunction> {
        self.pure_functions.values()
    }

    pub fn pure_function(&self, name: &str) -> Option<&crate::pure::NativeFunction> {
        self.pure_functions.get(name)
    }

    pub fn register_module(
        &mut self,
        descriptor: crate::sdk::NativeModuleDescriptor,
        register: impl FnOnce(&mut Registry) -> Result<(), crate::sdk::ModuleError>,
    ) -> Result<(), crate::sdk::ModuleError> {
        if self
            .modules
            .iter()
            .any(|module| module.name == descriptor.name)
        {
            return Err(crate::sdk::ModuleError::new(format!(
                "native module `{}` is already registered",
                descriptor.name
            )));
        }
        let before_ops = self.descriptors.len();
        let before_pure = self.pure_functions.len();
        register(self)?;
        let mut provided_ops: Vec<String> = self
            .descriptors
            .iter()
            .skip(before_ops)
            .map(|((kind, version), _)| format!("{kind}@{version}"))
            .collect();
        provided_ops.sort();
        let mut provided_pure: Vec<String> = self
            .pure_functions
            .keys()
            .skip(before_pure)
            .cloned()
            .collect();
        provided_pure.sort();
        if provided_ops != descriptor.operators || provided_pure != descriptor.pure_functions {
            return Err(crate::sdk::ModuleError::new(format!(
                "native module `{}` provided interfaces do not match its descriptor",
                descriptor.name
            )));
        }
        self.modules.push(descriptor);
        Ok(())
    }

    pub fn modules(&self) -> impl Iterator<Item = &crate::sdk::NativeModuleDescriptor> {
        self.modules.iter()
    }

    pub fn module(&self, name: &str) -> Option<&crate::sdk::NativeModuleDescriptor> {
        self.modules.iter().find(|module| module.name == name)
    }

    /// Register an asset kind supplied by a native module. Source packages can
    /// then declare `asset name: Kind = "locator";` and use it as `Asset<Kind>`.
    pub fn register_asset_kind(
        &mut self,
        descriptor: AssetKindDescriptor,
    ) -> Result<(), RegistryError> {
        if self.asset_kinds.contains_key(&descriptor.name) {
            return Err(RegistryError::DuplicateAsset {
                name: descriptor.name,
            });
        }
        self.asset_kinds.insert(descriptor.name.clone(), descriptor);
        Ok(())
    }

    pub fn asset_kind(&self, name: &str) -> Option<&AssetKindDescriptor> {
        self.asset_kinds.get(name)
    }

    pub fn asset_kinds(&self) -> impl Iterator<Item = &AssetKindDescriptor> {
        self.asset_kinds.values()
    }

    pub fn register(&mut self, descriptor: OperatorDescriptor) -> Result<(), RegistryError> {
        let key = (descriptor.kind.clone(), descriptor.version.clone());
        if self.descriptors.contains_key(&key) {
            return Err(RegistryError::Duplicate {
                kind: key.0,
                version: key.1,
            });
        }
        self.descriptors.insert(key, Arc::new(descriptor));
        Ok(())
    }

    /// Resolve `kind` at the requested version, or the highest registered
    /// version when none is requested. Versions compare numerically by
    /// dot-separated component, which is enough for the `0.1.0` style used in
    /// the design document.
    pub fn resolve(
        &self,
        kind: &str,
        version: Option<&str>,
    ) -> Result<Arc<OperatorDescriptor>, RegistryError> {
        if let Some(version) = version
            && let Some(descriptor) = self.descriptors.get(&(kind.to_owned(), version.to_owned()))
        {
            return Ok(descriptor.clone());
        }
        if version.is_some() {
            return Err(RegistryError::NotFound {
                kind: kind.to_owned(),
            });
        }
        self.descriptors
            .iter()
            .filter(|((registered_kind, _), _)| registered_kind == kind)
            .max_by_key(|((_, registered_version), _)| version_rank(registered_version))
            .map(|(_, descriptor)| descriptor.clone())
            .ok_or_else(|| RegistryError::NotFound {
                kind: kind.to_owned(),
            })
    }

    pub fn contains(&self, kind: &str, version: &str) -> bool {
        self.descriptors
            .contains_key(&(kind.to_owned(), version.to_owned()))
    }

    /// Every registered `(kind, version)`, sorted.
    pub fn entries(&self) -> Vec<(String, String)> {
        self.descriptors.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.descriptors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.descriptors.is_empty()
    }

    /// Register a pure, single-input function lifted over a signal (§5:
    /// "pure functions lift pointwise over signals"). Ports are `x` and `out`.
    ///
    /// Purity is a trusted contract here, as §10 states; a macro that proves it
    /// is not available and would not be sound anyway.
    pub fn register_fn1<A, B, F>(
        &mut self,
        kind: &str,
        version: &str,
        f: F,
    ) -> Result<(), RegistryError>
    where
        A: Wire,
        B: Wire,
        F: Fn(A) -> B + Clone + Send + Sync + 'static,
    {
        let descriptor = OperatorDescriptor::new(
            kind,
            version,
            vec![
                PortSchema::input("x", signal_of::<A>()),
                PortSchema::output("out", signal_of::<B>()),
            ],
            ExecutionClass::Pure,
            Arc::new(move |_params: &ParamMap| Ok(Box::new(Lift1::new(f.clone())))),
        )
        .summary("pure unary function lifted pointwise over a signal");
        self.register(descriptor)
    }

    /// Register a pure binary function lifted over signals. Ports are `a`, `b`
    /// and `out`. The output is recomputed whenever either input changes,
    /// using the *current* value of the other (a pointwise lift over signals,
    /// not over updates).
    pub fn register_fn2<A, B, C, F>(
        &mut self,
        kind: &str,
        version: &str,
        f: F,
    ) -> Result<(), RegistryError>
    where
        A: Wire,
        B: Wire,
        C: Wire,
        F: Fn(A, B) -> C + Clone + Send + Sync + 'static,
    {
        let descriptor = OperatorDescriptor::new(
            kind,
            version,
            vec![
                PortSchema::input("a", signal_of::<A>()),
                PortSchema::input("b", signal_of::<B>()),
                PortSchema::output("out", signal_of::<C>()),
            ],
            ExecutionClass::Pure,
            Arc::new(move |_params: &ParamMap| Ok(Box::new(Lift2::new(f.clone())))),
        )
        .summary("pure binary function lifted pointwise over signals");
        self.register(descriptor)
    }
}

fn version_rank(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

fn port_error(error: impl fmt::Display) -> OperatorError {
    OperatorError::new(format!("operator port contract violated: {error}"))
}

struct Lift1<A, B, F> {
    f: F,
    _marker: std::marker::PhantomData<fn(A) -> B>,
}

impl<A, B, F> Lift1<A, B, F> {
    fn new(f: F) -> Self {
        Self {
            f,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<A, B, F> ControlOperator for Lift1<A, B, F>
where
    A: Wire,
    B: Wire,
    F: Fn(A) -> B + Send,
{
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        match inputs.update::<A>("x").map_err(port_error)? {
            crate::ir::Update::Value(value) => {
                outputs.set("out", (self.f)(value)).map_err(port_error)
            }
            // No input update means no output update: a pure lift is pointwise,
            // it does not re-emit stale values (§5).
            crate::ir::Update::NoChange => Ok(()),
        }
    }
}

struct Lift2<A, B, C, F> {
    f: F,
    _marker: std::marker::PhantomData<fn(A, B) -> C>,
}

impl<A, B, C, F> Lift2<A, B, C, F> {
    fn new(f: F) -> Self {
        Self {
            f,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<A, B, C, F> ControlOperator for Lift2<A, B, C, F>
where
    A: Wire,
    B: Wire,
    C: Wire,
    F: Fn(A, B) -> C + Send,
{
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let a_changed = inputs.changed("a").map_err(port_error)?;
        let b_changed = inputs.changed("b").map_err(port_error)?;
        if !a_changed && !b_changed {
            return Ok(());
        }
        let a = inputs.required::<A>("a").map_err(port_error)?;
        let b = inputs.required::<B>("b").map_err(port_error)?;
        outputs.set("out", (self.f)(a, b)).map_err(port_error)
    }
}

/// Helper for descriptors whose operator needs a concrete element schema.
pub fn element_schema_of<T: Wire>() -> TypeSchema {
    crate::ir::schema::element_schema(&signal_of::<T>()).clone()
}
