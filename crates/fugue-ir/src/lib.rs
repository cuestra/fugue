//! Fugue canonical IR.
//!
//! This crate holds the parts of the system that must be identical on every
//! node and in every frontend (LANGUAGE_SPEC.md §4, DESIGN.md §4):
//!
//! * stable identities ([`OperatorId`], [`EdgeId`], ...),
//! * the logical tag model ([`Tag`], [`Epoch`]),
//! * the runtime value model ([`Value`]) and the per-tag update marker
//!   ([`Update`]),
//! * type schemas ([`TypeSchema`]) with the no-implicit-conversion rule,
//! * the graph itself ([`Graph`]) and its static validation ([`validate`]).
//!
//! Nothing here depends on the Rust operator ABI, on a transport or on a
//! frontend. No external crates are used.

pub mod ast;
pub mod graph;
pub mod ids;
pub mod pure;
pub mod schema;
pub mod span;
pub mod tag;
pub mod update;
pub mod validate;
pub mod value;

pub use graph::{
    AssetRef, ClockDecl, Consistency, Direction, Edge, Endpoint, ExecutionClass, Graph, Handler,
    HandlerAction, HandlerActionTarget, HandlerActionValue, HandlerBinding, HandlerStateVar,
    HandlerStep, ModuleRequirement, NativeModuleRequirement, OperatorInstance, OverflowPolicy,
    ParamMap, ParamValue, PortSchema, QueuePolicy, SourceIndex, SourceSpan, StateDecl, Structure,
    StructureValue, Trigger,
};
pub use ids::{ClockId, EdgeId, HandlerId, ModuleName, NodeName, OperatorId, OriginId};
pub use schema::{Schema, TypeSchema, element_schema};
pub use tag::{Duration, Epoch, Tag};
pub use update::Update;
pub use validate::{Diagnostic, Severity, ValidationReport, attach_sources, validate};
pub use value::Value;

/// Version of the IR schema. Bump when the canonical representation changes in
/// a way that older readers cannot handle; readers must reject versions they do
/// not understand rather than guessing (DESIGN.md §4).
pub const IR_SCHEMA_VERSION: u32 = 7;

pub use pure::{NativeRequirement, NativeSignature};
pub use span::Span;
