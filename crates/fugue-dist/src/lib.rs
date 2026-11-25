//! Distributed control for Fugue.
//!
//! Today this crate holds the planner (3.1), the wire/link/coordinator/node
//! simulation of the two-phase control transaction (3.3), and the latest-edge
//! cache and resampling boundary (3.4). The QUIC carrier and two-process
//! harness arrive in 3.6; the state machines are transport-independent.

pub mod coordinator;
pub mod error;
pub mod link;
pub mod node;
pub mod plan;
pub mod protocol;
pub mod sim;
pub mod wire;

pub use coordinator::Coordinator;
pub use error::DistError;
pub use link::{Link, LinkError, MemoryLink, MemoryNetwork};
pub use node::{LatestEntry, LatestStatus, NodeRuntime};
pub use plan::{
    DEFAULT_NODE, DeploymentPlan, IncomingEdge, NodePlan, OutgoingEdge, PlanError,
    REMOTE_SOURCE_KIND, REMOTE_SOURCE_PREFIX, RemoteEdge, plan,
};
pub use protocol::{Envelope, Frame, PeerId};
pub use sim::Sim;
pub use wire::{MAGIC, MAX_FRAME, PROTOCOL_VERSION, WireError, decode, encode};
