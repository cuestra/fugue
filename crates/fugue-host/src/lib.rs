//! Host composition boundary for project-native modules.
//!
//! The built-in `fugue` binary remains the command runner in this slice; this
//! crate provides the reusable module-composition API used by project hosts.

use fugue_sdk::{ModuleError, NativeModule, Registry, register_module};

#[derive(Default)]
pub struct Host {
    modules: Vec<Box<dyn NativeModule>>,
}

impl Host {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_module<M: NativeModule + 'static>(mut self, module: M) -> Self {
        self.modules.push(Box::new(module));
        self
    }

    pub fn build_registry(self) -> Result<Registry, ModuleError> {
        let mut registry = Registry::new();
        for module in self.modules {
            register_module(&mut registry, module)?;
        }
        Ok(registry)
    }
}
