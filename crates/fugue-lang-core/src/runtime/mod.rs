//! Fugue local runtime.
//!
//! Today this is the single-node, virtual-time executor from DESIGN.md §7 and
//! milestones 1–2 of §18, plus the resumable-tag primitives milestone 3.2 needs:
//! logical tags, staged writes, commit-then-publish, explicit no-change markers,
//! delayed edges for feedback, queued effects, executable events and `on`
//! handlers, a bounded schedule, recorded-cause replay, and a
//! `begin`/`apply_remote`/`commit` state machine for tags that wait on remote
//! progress.
//!
//! Not here yet, on purpose: transport (milestone 3), assets and audio
//! (milestone 4), clock mapping and the readiness protocol (milestone 5),
//! video and the spatial profile (milestones 7+). The executor is written so
//! those can attach without changing tag semantics: an effect becomes a
//! message, an input cause becomes a received frame, a tick becomes a mapped
//! clock instant.

pub mod core_ops;
pub mod error;
pub mod executor;
pub mod scheduler;
pub mod trace;

pub use crate::pure::EvalLimits;
pub use core_ops::{
    CAPTURE_KIND, CLOCK_EVENT_KIND, CONSTANT_KIND, Capture, ClockEvent, SOURCE_KIND,
};
pub use error::{ExecError, RuntimeDiagnostic};
pub use executor::{CommitRecord, EffectRecord, Executor, ExecutorLimits, RemoteUpdate};
pub use scheduler::Scheduler;
pub use trace::{Trace, TraceCause, TraceEvent};
