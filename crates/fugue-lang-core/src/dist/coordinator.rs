//! The coordinator's half of the control transaction protocol.
//!
//! It assigns tags, sends Begin to every node, collects Ready and then
//! Committed, and turns any node fault or missed deadline into an Abort for the
//! whole epoch. It carries no signal values. The node runtimes exchange those
//! with each other.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ir::{Consistency, Duration, Endpoint, Epoch, NodeName, Tag, Value};

use crate::dist::error::DistError;
use crate::dist::plan::DeploymentPlan;
use crate::dist::protocol::{Envelope, Frame, PeerId};

const DEFAULT_TAG_TIMEOUT_NS: i64 = 1_000_000_000;

/// The coordinator state machine.
#[derive(Clone, Debug)]
pub struct Coordinator {
    epoch: Epoch,
    nodes: Vec<NodeName>,
    input_node: BTreeMap<Endpoint, NodeName>,
    pending: Option<PendingTag>,
    queue: VecDeque<QueuedTag>,
    last_ns: Option<i64>,
    last_microstep: u32,
    started: bool,
    faulted: Option<String>,
    timeout_ns: i64,
    now_ns: i64,
}

#[derive(Clone, Debug)]
struct PendingTag {
    tag: Tag,
    ready: BTreeSet<NodeName>,
    committed: BTreeSet<NodeName>,
    commit_sent: bool,
    deadline_ns: Option<i64>,
}

#[derive(Clone, Debug)]
struct QueuedTag {
    tag: Tag,
    writes: BTreeMap<NodeName, Vec<(Endpoint, Value)>>,
}

impl Coordinator {
    pub fn new(plan: &DeploymentPlan) -> Self {
        let nodes: Vec<NodeName> = plan.nodes.iter().map(|node| node.node.clone()).collect();
        let mut input_node = BTreeMap::new();
        let mut timeout_ns = DEFAULT_TAG_TIMEOUT_NS;
        for node_plan in &plan.nodes {
            for endpoint in &node_plan.graph.inputs {
                input_node.insert(endpoint.clone(), node_plan.node.clone());
            }
            for edge in node_plan
                .incoming
                .iter()
                .map(|edge| &edge.remote)
                .chain(node_plan.outgoing.iter().map(|edge| &edge.remote))
            {
                if edge.consistency == Consistency::Consistent
                    && let Some(timeout) = edge.timeout
                {
                    timeout_ns = timeout_ns.max(timeout.as_nanos().max(1));
                }
            }
        }
        Self {
            epoch: Epoch(0),
            nodes,
            input_node,
            pending: None,
            queue: VecDeque::new(),
            last_ns: None,
            last_microstep: 0,
            started: false,
            faulted: None,
            timeout_ns,
            now_ns: 0,
        }
    }

    pub fn set_now(&mut self, now_ns: i64) {
        self.now_ns = self.now_ns.max(now_ns);
    }

    pub fn now_ns(&self) -> i64 {
        self.now_ns
    }

    pub fn timeout_ns(&self) -> i64 {
        self.timeout_ns
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout_ns = timeout.as_nanos().max(1);
    }

    /// The pending tag's deadline, if it has one.
    pub fn deadline_ns(&self) -> Option<i64> {
        self.pending
            .as_ref()
            .and_then(|pending| pending.deadline_ns)
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn nodes(&self) -> &[NodeName] {
        &self.nodes
    }

    pub fn pending_tag(&self) -> Option<Tag> {
        self.pending.as_ref().map(|pending| pending.tag)
    }

    pub fn is_idle(&self) -> bool {
        self.started && self.pending.is_none() && self.queue.is_empty() && self.faulted.is_none()
    }

    pub fn faulted(&self) -> Option<&str> {
        self.faulted.as_deref()
    }

    /// Expire the pending tag if the virtual clock has reached its deadline.
    /// The whole epoch stops; this is the conservative M3 fault granularity.
    pub fn expire(&mut self, now_ns: i64) -> Vec<Envelope> {
        let Some(pending) = &self.pending else {
            return Vec::new();
        };
        let Some(deadline) = pending.deadline_ns else {
            return Vec::new();
        };
        if now_ns < deadline || self.faulted.is_some() {
            return Vec::new();
        }
        let tag = pending.tag;
        let reason = format!("tag {tag} missed its {deadline}ns deadline");
        self.faulted = Some(reason.clone());
        self.pending = None;
        self.queue.clear();
        self.broadcast(Frame::Abort {
            epoch: self.epoch,
            tag,
            reason,
        })
    }

    /// Stop the epoch for a reason discovered outside the frame state machine
    /// (for example a saturated transport queue).
    pub fn force_fault(&mut self, reason: String) -> Vec<Envelope> {
        if self.faulted.is_some() {
            return Vec::new();
        }
        let tag = self
            .pending
            .as_ref()
            .map(|pending| pending.tag)
            .unwrap_or(Tag::start(self.epoch));
        self.faulted = Some(reason.clone());
        self.pending = None;
        self.queue.clear();
        self.broadcast(Frame::Abort {
            epoch: self.epoch,
            tag,
            reason,
        })
    }

    /// Begin tag zero. Every node seeds its declared initial state and
    /// exchanges provisional values; no host writes are involved.
    pub fn start_initial(&mut self) -> Result<Vec<Envelope>, DistError> {
        if self.started {
            return Err(DistError::Protocol(
                "the initial tag has already started".to_owned(),
            ));
        }
        if let Some(reason) = &self.faulted {
            return Err(DistError::Faulted(reason.clone()));
        }
        self.started = true;
        self.last_ns = Some(0);
        self.last_microstep = 0;
        let tag = Tag::start(self.epoch);
        let writes = self.empty_writes();
        Ok(self.begin(tag, writes, true))
    }

    /// Assign a tag to a host transaction and queue it behind the current one.
    pub fn submit(
        &mut self,
        at: Duration,
        writes: Vec<(Endpoint, Value)>,
    ) -> Result<Vec<Envelope>, DistError> {
        if !self.started {
            return Err(DistError::NotStarted);
        }
        if let Some(reason) = &self.faulted {
            return Err(DistError::Faulted(reason.clone()));
        }

        let at_ns = at.as_nanos();
        if let Some(last_ns) = self.last_ns
            && at_ns < last_ns
        {
            return Err(DistError::TagRegression { at_ns, last_ns });
        }
        let microstep = if self.last_ns == Some(at_ns) {
            self.last_microstep.saturating_add(1)
        } else {
            0
        };
        let tag = Tag::new(self.epoch, at_ns, microstep);
        self.last_ns = Some(at_ns);
        self.last_microstep = microstep;

        let mut by_node = self.empty_writes();
        for (endpoint, value) in writes {
            let Some(node) = self.input_node.get(&endpoint) else {
                return Err(DistError::Protocol(format!(
                    "`{endpoint}` is not a host input on any node"
                )));
            };
            by_node
                .get_mut(node)
                .expect("every node has a write list")
                .push((endpoint, value));
        }

        if self.pending.is_some() {
            self.queue.push_back(QueuedTag {
                tag,
                writes: by_node,
            });
            Ok(Vec::new())
        } else {
            Ok(self.begin(tag, by_node, false))
        }
    }

    pub fn handle(&mut self, envelope: Envelope) -> Result<Vec<Envelope>, DistError> {
        if envelope.to != PeerId::Coordinator {
            return Err(DistError::Protocol(format!(
                "frame addressed to `{}` arrived at the coordinator",
                envelope.to
            )));
        }
        let from = match envelope.from {
            PeerId::Node(node) => node,
            PeerId::Coordinator => {
                return Err(DistError::Protocol(
                    "the coordinator sent itself a control frame".to_owned(),
                ));
            }
        };
        if !self.nodes.contains(&from) {
            return Err(DistError::UnknownNode(from.as_str().to_owned()));
        }

        match envelope.frame {
            Frame::Ready { epoch, tag } => {
                if epoch != self.epoch {
                    return Ok(Vec::new());
                }
                let Some(pending) = &mut self.pending else {
                    return Ok(Vec::new());
                };
                if pending.tag != tag {
                    return Ok(Vec::new());
                }
                pending.ready.insert(from);
                if pending.ready.len() == self.nodes.len() && !pending.commit_sent {
                    pending.commit_sent = true;
                    return Ok(self.broadcast(Frame::Commit { epoch, tag }));
                }
                Ok(Vec::new())
            }
            Frame::Committed { epoch, tag } => {
                if epoch != self.epoch {
                    return Ok(Vec::new());
                }
                let Some(pending) = &mut self.pending else {
                    return Ok(Vec::new());
                };
                if pending.tag != tag {
                    return Ok(Vec::new());
                }
                if !pending.commit_sent {
                    return Err(DistError::Protocol(format!(
                        "node `{from}` committed {tag} before the coordinator sent Commit"
                    )));
                }
                pending.committed.insert(from);
                if pending.committed.len() == self.nodes.len() {
                    self.pending = None;
                    if let Some(next) = self.queue.pop_front() {
                        return Ok(self.begin(next.tag, next.writes, false));
                    }
                }
                Ok(Vec::new())
            }
            Frame::Fault { epoch, tag, reason } => {
                if epoch != self.epoch {
                    return Ok(Vec::new());
                }
                if self.faulted.is_some() {
                    return Ok(Vec::new());
                }
                let fault_tag = self
                    .pending
                    .as_ref()
                    .map(|pending| pending.tag)
                    .or(tag)
                    .unwrap_or(Tag::start(self.epoch));
                self.faulted = Some(reason.clone());
                self.pending = None;
                self.queue.clear();
                Ok(self.broadcast(Frame::Abort {
                    epoch,
                    tag: fault_tag,
                    reason,
                }))
            }
            Frame::Provisional { .. } | Frame::Latest { .. } | Frame::Begin { .. } => Err(
                DistError::Protocol("a value-bearing frame arrived at the coordinator".to_owned()),
            ),
            Frame::Abort { .. } | Frame::Commit { .. } | Frame::Hello { .. } => Err(
                DistError::Protocol("the coordinator received a coordinator-only frame".to_owned()),
            ),
            Frame::Prepare { .. }
            | Frame::Prepared { .. }
            | Frame::Arm { .. }
            | Frame::Armed { .. }
            | Frame::Start { .. }
            | Frame::Started { .. }
            | Frame::Stop { .. }
            | Frame::Stopped { .. }
            | Frame::LifecycleError { .. } => Err(DistError::Protocol(
                "a lifecycle frame reached the tag coordinator".to_owned(),
            )),
        }
    }

    fn empty_writes(&self) -> BTreeMap<NodeName, Vec<(Endpoint, Value)>> {
        self.nodes
            .iter()
            .map(|node| (node.clone(), Vec::new()))
            .collect()
    }

    fn begin(
        &mut self,
        tag: Tag,
        writes: BTreeMap<NodeName, Vec<(Endpoint, Value)>>,
        initial: bool,
    ) -> Vec<Envelope> {
        self.pending = Some(PendingTag {
            tag,
            ready: BTreeSet::new(),
            committed: BTreeSet::new(),
            commit_sent: false,
            deadline_ns: Some(self.now_ns.saturating_add(self.timeout_ns)),
        });
        self.nodes
            .iter()
            .map(|node| {
                Envelope::new(
                    PeerId::Coordinator,
                    PeerId::Node(node.clone()),
                    Frame::Begin {
                        epoch: self.epoch,
                        tag,
                        initial,
                        writes: writes.get(node).cloned().unwrap_or_default(),
                    },
                )
            })
            .collect()
    }

    fn broadcast(&self, frame: Frame) -> Vec<Envelope> {
        self.nodes
            .iter()
            .map(|node| {
                Envelope::new(
                    PeerId::Coordinator,
                    PeerId::Node(node.clone()),
                    frame.clone(),
                )
            })
            .collect()
    }
}
