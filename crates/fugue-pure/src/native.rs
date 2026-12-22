//! Native pure function descriptors and bounded invocation support.

use std::fmt;
use std::sync::Arc;

use fugue_ir::Duration;
use fugue_ir::pure::{NativeRequirement, NativeSignature, PureType, PureValue};

pub type NativeCallback = Arc<dyn Fn(&[PureValue]) -> Result<PureValue, String> + Send + Sync>;

#[derive(Clone)]
pub struct NativeFunction {
    pub name: String,
    pub version: String,
    pub signature: NativeSignature,
    pub interface_digest: u64,
    pub cost: u32,
    pub max_bytes: u32,
    pub max_collection: u32,
    pub reactive: bool,
    pub callback: NativeCallback,
}

impl fmt::Debug for NativeFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeFunction")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("signature", &self.signature)
            .field("interface_digest", &self.interface_digest)
            .field("cost", &self.cost)
            .field("max_bytes", &self.max_bytes)
            .field("max_collection", &self.max_collection)
            .field("reactive", &self.reactive)
            .finish()
    }
}

impl NativeFunction {
    pub fn requirement(&self) -> NativeRequirement {
        NativeRequirement {
            name: self.name.clone(),
            version: self.version.clone(),
            signature: self.signature.clone(),
            interface_digest: self.interface_digest,
            cost: self.cost,
            max_bytes: self.max_bytes,
            max_collection: self.max_collection,
            reactive: self.reactive,
        }
    }
}

pub struct NativeDescriptor {
    name: String,
    version: String,
    signature: NativeSignature,
    cost: u32,
    max_bytes: u32,
    max_collection: u32,
    reactive: bool,
}

impl NativeDescriptor {
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        params: Vec<PureType>,
        return_type: PureType,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            signature: NativeSignature {
                params,
                return_type,
            },
            cost: 100,
            max_bytes: 65_536,
            max_collection: 1_000,
            reactive: false,
        }
    }

    pub fn cost(mut self, cost: u32) -> Self {
        self.cost = cost;
        self
    }
    pub fn max_bytes(mut self, max_bytes: u32) -> Self {
        self.max_bytes = max_bytes;
        self
    }
    pub fn max_collection(mut self, max_collection: u32) -> Self {
        self.max_collection = max_collection;
        self
    }
    pub fn reactive_safe(mut self) -> Self {
        self.reactive = true;
        self
    }
    pub fn host_only(mut self) -> Self {
        self.reactive = false;
        self
    }

    pub fn build<F>(self, callback: F) -> NativeFunction
    where
        F: Fn(&[PureValue]) -> Result<PureValue, String> + Send + Sync + 'static,
    {
        let interface_digest = self.signature.interface_digest(&self.name, &self.version);
        NativeFunction {
            name: self.name,
            version: self.version,
            signature: self.signature,
            interface_digest,
            cost: self.cost,
            max_bytes: self.max_bytes,
            max_collection: self.max_collection,
            reactive: self.reactive,
            callback: Arc::new(callback),
        }
    }
}

/// Convenience helper for simple scalar signatures.
pub fn duration_unit() -> PureType {
    PureType::Duration
}

pub fn value_duration_bytes(_value: &Duration) -> usize {
    0
}
