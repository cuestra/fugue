//! Distributed control for Fugue.
//!
//! Today this crate holds the planner (3.1), the resumable-tag executor
//! primitives (3.2), the wire/link/coordinator/node simulation (3.3), the
//! latest-edge cache (3.4), the virtual clock and fault matrix (3.5), and the
//! authenticated QUIC carrier and two-process host (3.6). QUIC link-drop
//! resend/resume is deferred; a drop faults the epoch.

pub mod coordinator;
pub mod delivery;
pub mod error;
pub mod fixture;
pub mod host;
pub mod lifecycle;
pub mod link;
pub mod node;
pub mod plan;
pub mod protocol;
pub mod quic;
pub mod sim;
pub mod trace;
pub mod wire;

pub use crate::runtime::EffectRecord;
pub use coordinator::Coordinator;
pub use error::DistError;
pub use host::{CoordinatorHost, NodeHost};
pub use lifecycle::{
    ClockedLifecycle, DeploymentStartReport, LifecycleError, LifecycleHandler, LifecycleState,
    LifecycleStateMachine, NoopLifecycle, PartialStartReport, StartReport, StartSchedule,
};
pub use link::{Link, LinkError, MemoryLink, MemoryNetwork, Overflow};
pub use node::{LatestEntry, LatestStatus, NodeRuntime};
pub use plan::{
    DEFAULT_NODE, DeploymentPlan, IncomingEdge, NodePlan, OutgoingEdge, PlanError,
    REMOTE_SOURCE_KIND, REMOTE_SOURCE_PREFIX, RemoteEdge, plan,
};
pub use protocol::{ClockReport, Envelope, Frame, LifecycleStage, PeerId};
pub use quic::{QuicError, QuicPeer, TlsFiles, server_endpoint};
pub use sim::Sim;
pub use trace::{SimStep, SimTrace};
pub use wire::{
    MAGIC, MAX_FRAME, PROTOCOL_VERSION, WireError, decode, decode_envelope, encode, encode_envelope,
};
