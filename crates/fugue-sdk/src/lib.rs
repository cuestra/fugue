//! Fugue SDK: the Rust-facing half of the system (LANGUAGE_SPEC.md §10,
//! DESIGN.md §6).
//!
//! Two things live here, and they are deliberately separable:
//!
//! * [`Registry`] / [`ControlOperator`] — the contract a native operator
//!   implements, plus the descriptor that tells the rest of the system what it
//!   can do (ports, execution class, capabilities).
//! * [`GraphBuilder`] — a typed way to author a [`Graph`] without any text
//!   syntax. DESIGN.md §18 asks for this first so the runtime can be
//!   evaluated independently of a parser.
//!
//! The builder produces IR and nothing else. It never runs an operator, so a
//! graph can be authored, validated and shipped to another node without this
//! crate's code being present there.

pub mod audio;
pub mod builder;
pub mod module;
pub mod registry;
pub mod traits;
pub mod wire;

pub use audio::{
    AudioConfig, AudioContext, AudioPrepareError, AudioProcessor, AudioView, AudioViewMut,
};
pub use builder::{BuildError, GraphBuilder, Instance, Signal, Sink};
pub use registry::{
    ActionDescriptor, ActionParameter, AssetKindDescriptor, AssetParameter, OperatorDescriptor,
    Registry, RegistryError,
};
pub use traits::{
    ControlOperator, EffectBatch, EvalContext, InputError, InputIndex, InputPortRef, InputSnapshot,
    OperatorError, OutputBatch, OutputError, OutputIndex, OutputPortRef, PendingEffect,
};
pub use wire::{Wire, WireError};

pub use module::{ModuleError, NativeModule, NativeModuleDescriptor, register_module};
