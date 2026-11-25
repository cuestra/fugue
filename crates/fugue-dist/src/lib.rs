//! Distributed control for Fugue.
//!
//! Today this crate holds the placement planner from milestone 3.1: a
//! validated graph is split into a [`NodePlan`] per declared node, with every
//! cross-node edge recorded on both sides and replaced by a synthetic local
//! source on the destination. Transport, the coordinator and the node runtime
//! arrive in later steps of the same milestone.

pub mod plan;

pub use plan::{
    DEFAULT_NODE, DeploymentPlan, IncomingEdge, NodePlan, OutgoingEdge, PlanError,
    REMOTE_SOURCE_KIND, REMOTE_SOURCE_PREFIX, RemoteEdge, plan,
};
