//! Static native-module descriptors for Cargo-backed Fugue hosts.

use crate::ir::pure::NativeRequirement;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleError {
    pub message: String,
}

impl ModuleError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ModuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ModuleError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeModuleDescriptor {
    pub name: String,
    pub version: String,
    pub crate_name: Option<String>,
    pub operators: Vec<String>,
    pub pure_functions: Vec<String>,
    pub interface_digest: u64,
}

impl NativeModuleDescriptor {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            crate_name: None,
            operators: Vec::new(),
            pure_functions: Vec::new(),
            interface_digest: 0,
        }
    }
    pub fn crate_name(mut self, crate_name: impl Into<String>) -> Self {
        self.crate_name = Some(crate_name.into());
        self
    }
    pub fn operators(mut self, mut operators: Vec<String>) -> Self {
        operators.sort();
        self.operators = operators;
        self
    }
    pub fn pure_functions(mut self, mut functions: Vec<String>) -> Self {
        functions.sort();
        self.pure_functions = functions;
        self
    }
    pub fn finish(mut self) -> Self {
        let mut hash = 0xcbf29ce484222325u64;
        let mut feed = |text: &str| {
            for byte in text.bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        };
        feed(&self.name);
        feed(&self.version);
        for operator in &self.operators {
            feed(operator);
        }
        for function in &self.pure_functions {
            feed(function);
        }
        self.interface_digest = hash;
        self
    }
    pub fn has_pure(&self, requirement: &NativeRequirement) -> bool {
        self.name == requirement.name && self.version == requirement.version
    }
}

pub trait NativeModule: Send + Sync {
    fn descriptor(&self) -> NativeModuleDescriptor;
    fn register(&self, registry: &mut crate::sdk::Registry) -> Result<(), ModuleError>;
}

pub fn register_module<M: NativeModule>(
    registry: &mut crate::sdk::Registry,
    module: M,
) -> Result<(), ModuleError> {
    let descriptor = module.descriptor();
    registry.register_module(descriptor, |registry| module.register(registry))
}

impl NativeModule for Box<dyn NativeModule> {
    fn descriptor(&self) -> NativeModuleDescriptor {
        self.as_ref().descriptor()
    }
    fn register(&self, registry: &mut crate::sdk::Registry) -> Result<(), ModuleError> {
        self.as_ref().register(registry)
    }
}
