//! Control frames exchanged by the coordinator and node runtimes.
//!
//! The protocol is deliberately small and synchronous in the 3.3 slice: a tag
//! is begun, provisional consistent values travel peer to peer, nodes report
//! ready, the coordinator commits or aborts, and latest values are fire-and-
//! forget. Transport framing and routing live in [`crate::dist::wire`] and
//! [`crate::dist::link`].

use crate::clock::ClockHealth;
use crate::ir::{EdgeId, Endpoint, Epoch, NodeName, Tag, Value};
use crate::runtime::RemoteUpdate;

/// Who sent or should receive a frame.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PeerId {
    Coordinator,
    Node(NodeName),
}

impl PeerId {
    pub fn node(name: impl Into<NodeName>) -> Self {
        Self::Node(name.into())
    }
}

impl std::fmt::Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeerId::Coordinator => f.write_str("coordinator"),
            PeerId::Node(node) => write!(f, "node:{node}"),
        }
    }
}

/// A frame plus its routing envelope. Routing is transport-level; the frame
/// codec in [`crate::dist::wire`] encodes only [`Frame`].
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    pub from: PeerId,
    pub to: PeerId,
    pub frame: Frame,
}

impl Envelope {
    pub fn new(from: PeerId, to: PeerId, frame: Frame) -> Self {
        Self { from, to, frame }
    }
}

/// A node's clock state as reported during lifecycle acknowledgements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockReport {
    pub health: ClockHealth,
    pub offset_ns: i64,
    pub uncertainty_ns: i64,
}

impl ClockReport {
    pub fn healthy() -> Self {
        Self {
            health: ClockHealth::Healthy,
            offset_ns: 0,
            uncertainty_ns: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleStage {
    Prepare,
    Arm,
    Start,
    Stop,
}

/// One control message.
#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// Start a tag. `initial` asks the receiver to seed tag zero instead of
    /// applying `writes`. The coordinator sends only the writes belonging to
    /// the receiving node.
    Begin {
        epoch: Epoch,
        tag: Tag,
        initial: bool,
        writes: Vec<(Endpoint, Value)>,
    },
    /// A provisional consistent value or no-change/absence marker. Sent before
    /// commit; a node may use it, but nothing is published until Commit.
    Provisional {
        epoch: Epoch,
        tag: Tag,
        edge: EdgeId,
        sequence: u64,
        update: RemoteUpdate,
    },
    /// The node has evaluated everything it can and has every incoming
    /// consistent marker for the tag.
    Ready { epoch: Epoch, tag: Tag },
    /// The coordinator's commit decision.
    Commit { epoch: Epoch, tag: Tag },
    /// The node committed and published the tag.
    Committed { epoch: Epoch, tag: Tag },
    /// Discard the tag and stop the epoch.
    Abort {
        epoch: Epoch,
        tag: Tag,
        reason: String,
    },
    /// A node-side failure; the coordinator turns it into an Abort.
    Fault {
        epoch: Epoch,
        tag: Option<Tag>,
        reason: String,
    },
    /// Fire-and-forget latest telemetry. It is cached, not applied, until the
    /// receiver's next Begin samples it.
    Latest {
        epoch: Epoch,
        tag: Tag,
        edge: EdgeId,
        sequence: u64,
        value: Value,
    },
    /// Validate the revision, local capabilities and required resources.
    Prepare { epoch: Epoch, revision: u64 },
    /// The node completed preparation.
    Prepared {
        epoch: Epoch,
        revision: u64,
        clock: ClockReport,
    },
    /// Pin resources and confirm clock health.
    Arm { epoch: Epoch },
    /// The node armed its resources.
    Armed { epoch: Epoch, clock: ClockReport },
    /// Schedule a presentation start at a show instant.
    Start { epoch: Epoch, at_show_ns: i64 },
    /// The node reached its scheduled start.
    Started {
        epoch: Epoch,
        requested_show_ns: i64,
        actual_show_ns: i64,
        local_ns: i64,
        uncertainty_ns: i64,
        clock: ClockReport,
    },
    /// Cancel pending lifecycle work and apply the host's output policy.
    Stop { epoch: Epoch, reason: String },
    /// The node stopped lifecycle work.
    Stopped { epoch: Epoch },
    /// A lifecycle command failed on a node.
    LifecycleError {
        epoch: Epoch,
        stage: LifecycleStage,
        reason: String,
    },
    /// Transport handshake. Sent once after the QUIC/mTLS connection opens; it
    /// identifies the process's node and the deployment revision.
    Hello {
        protocol: u8,
        epoch: Epoch,
        node: NodeName,
        revision: u64,
    },
}
