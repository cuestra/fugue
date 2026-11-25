//! One node's half of the control transaction protocol.
//!
//! A node owns an [`Executor`], begins the tag the coordinator sends, streams
//! provisional values for its outgoing consistent edges, feeds incoming markers
//! into the executor, reports Ready when it has all of them, and commits or
//! aborts on the coordinator's decision.

use std::collections::{BTreeMap, BTreeSet};

use fugue_ir::{Consistency, EdgeId, Endpoint, Epoch, NodeName, Tag, Value};
use fugue_runtime::{Executor, RemoteUpdate};
use fugue_sdk::Registry;

use crate::error::DistError;
use crate::plan::{NodePlan, OutgoingEdge};
use crate::protocol::{Envelope, Frame, PeerId};

/// The runtime for one node plan.
pub struct NodeRuntime {
    node: NodeName,
    epoch: Epoch,
    executor: Executor,
    incoming_consistent: BTreeMap<EdgeId, Endpoint>,
    outgoing_consistent: Vec<OutgoingEdge>,
    pending: Option<Tag>,
    sent_provisional: BTreeSet<EdgeId>,
    ready_sent: bool,
    provisional_seq: BTreeMap<EdgeId, u64>,
    faulted: Option<String>,
}

impl NodeRuntime {
    pub fn new(plan: NodePlan, registry: &Registry) -> Result<Self, DistError> {
        let node = plan.node.clone();
        let mut executor = Executor::new(plan.graph.clone(), registry)?;
        let mut incoming_consistent = BTreeMap::new();
        for edge in &plan.incoming {
            match edge.remote.consistency {
                Consistency::Consistent => {
                    executor.mark_remote_input(&edge.local)?;
                    incoming_consistent.insert(edge.remote.id.clone(), edge.local.clone());
                }
                Consistency::Latest => {
                    return Err(DistError::Protocol(
                        "latest edges require milestone 3.4".to_owned(),
                    ));
                }
            }
        }
        let mut outgoing_consistent = Vec::new();
        for edge in plan.outgoing {
            match edge.remote.consistency {
                Consistency::Consistent => outgoing_consistent.push(edge),
                Consistency::Latest => {
                    return Err(DistError::Protocol(
                        "latest edges require milestone 3.4".to_owned(),
                    ));
                }
            }
        }
        Ok(Self {
            node,
            epoch: Epoch(0),
            executor,
            incoming_consistent,
            outgoing_consistent,
            pending: None,
            sent_provisional: BTreeSet::new(),
            ready_sent: false,
            provisional_seq: BTreeMap::new(),
            faulted: None,
        })
    }

    pub fn node(&self) -> &NodeName {
        &self.node
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn executor(&self) -> &Executor {
        &self.executor
    }

    pub fn pending_tag(&self) -> Option<Tag> {
        self.pending
    }

    pub fn is_faulted(&self) -> bool {
        self.faulted.is_some()
    }

    pub fn fault(&self) -> Option<&str> {
        self.faulted.as_deref()
    }

    pub fn handle(&mut self, envelope: Envelope) -> Result<Vec<Envelope>, DistError> {
        if envelope.to != PeerId::Node(self.node.clone()) {
            return Err(DistError::Protocol(format!(
                "frame addressed to `{}` arrived at node `{}`",
                envelope.to, self.node
            )));
        }
        if self.faulted.is_some() {
            return Ok(Vec::new());
        }

        match envelope.frame {
            Frame::Begin {
                epoch,
                tag,
                initial,
                writes,
            } => Ok(self.on_begin(epoch, tag, initial, writes)),
            Frame::Provisional {
                epoch,
                tag,
                edge,
                update,
                ..
            } => Ok(self.on_provisional(epoch, tag, edge, update)),
            Frame::Commit { epoch, tag } => Ok(self.on_commit(epoch, tag)),
            Frame::Abort {
                epoch,
                tag: _,
                reason,
            }
            | Frame::Fault {
                epoch,
                tag: _,
                reason,
            } => Ok(self.on_abort(epoch, reason)),
            Frame::Latest {
                epoch: _,
                tag: _,
                edge: _,
                sequence: _,
                value: _,
            } => Ok(self.fail("latest edges require milestone 3.4".to_owned())),
            Frame::Ready { .. } | Frame::Committed { .. } => {
                Ok(self.fail("a node received a coordinator-only frame".to_owned()))
            }
        }
    }

    fn on_begin(
        &mut self,
        epoch: Epoch,
        tag: Tag,
        initial: bool,
        writes: Vec<(Endpoint, Value)>,
    ) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        if self.pending.is_some() {
            return self.fail(format!("Begin({tag}) while another tag is pending"));
        }
        if initial && tag != Tag::start(epoch) {
            return self.fail(format!(
                "initial Begin used tag {tag} instead of logical zero"
            ));
        }
        if initial && !writes.is_empty() {
            return self.fail("the initial tag carries host writes".to_owned());
        }

        let result = if initial {
            self.executor.begin_initial()
        } else {
            self.executor.begin(tag, writes)
        };
        if let Err(error) = result {
            return self.fail(format!("begin {tag}: {error}"));
        }

        self.pending = Some(tag);
        self.sent_provisional.clear();
        self.ready_sent = false;
        self.pump()
    }

    fn on_provisional(
        &mut self,
        epoch: Epoch,
        tag: Tag,
        edge: EdgeId,
        update: RemoteUpdate,
    ) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        let Some(pending) = self.pending else {
            return Vec::new();
        };
        if tag != pending {
            return Vec::new();
        }
        let Some(local) = self.incoming_consistent.get(&edge).cloned() else {
            return self.fail(format!("provisional for unknown edge `{edge}`"));
        };
        if let Err(error) = self.executor.apply_remote(&local, update) {
            return self.fail(format!("remote `{edge}`: {error}"));
        }
        self.pump()
    }

    fn on_commit(&mut self, epoch: Epoch, tag: Tag) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        let Some(pending) = self.pending else {
            return Vec::new();
        };
        if tag != pending {
            return Vec::new();
        }
        if !self.executor.is_ready() {
            return self.fail(format!("Commit({tag}) before the node was ready"));
        }

        if let Err(error) = self.executor.commit() {
            return self.fail(format!("commit {tag}: {error}"));
        }
        self.pending = None;
        self.sent_provisional.clear();
        self.ready_sent = false;

        vec![Envelope::new(
            self.peer(),
            PeerId::Coordinator,
            Frame::Committed { epoch, tag },
        )]
    }

    fn on_abort(&mut self, epoch: Epoch, reason: String) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        if self.pending.take().is_some() {
            let _ = self.executor.abort();
        }
        self.faulted = Some(reason);
        Vec::new()
    }

    /// Send every settled outgoing consistent marker and Ready when possible.
    fn pump(&mut self) -> Vec<Envelope> {
        let Some(tag) = self.pending else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let outgoing = self.outgoing_consistent.clone();
        for edge in outgoing {
            if self.sent_provisional.contains(&edge.remote.id) {
                continue;
            }
            match self.executor.is_settled(&edge.remote.from) {
                Ok(false) => continue,
                Ok(true) => match self.executor.staged(&edge.remote.from) {
                    Ok(update) => {
                        let sequence = bump(&mut self.provisional_seq, &edge.remote.id);
                        out.push(Envelope::new(
                            self.peer(),
                            PeerId::Node(edge.target_node.clone()),
                            Frame::Provisional {
                                epoch: self.epoch,
                                tag,
                                edge: edge.remote.id.clone(),
                                sequence,
                                update,
                            },
                        ));
                        self.sent_provisional.insert(edge.remote.id);
                    }
                    Err(error) => {
                        return self.fail(format!(
                            "outgoing `{}` is not settled: {error}",
                            edge.remote.from
                        ));
                    }
                },
                Err(error) => {
                    return self.fail(format!("outgoing `{}`: {error}", edge.remote.from));
                }
            }
        }

        if !self.ready_sent
            && self.sent_provisional.len() == self.outgoing_consistent.len()
            && self.executor.is_ready()
        {
            self.ready_sent = true;
            out.push(Envelope::new(
                self.peer(),
                PeerId::Coordinator,
                Frame::Ready {
                    epoch: self.epoch,
                    tag,
                },
            ));
        }
        out
    }

    fn fail(&mut self, reason: String) -> Vec<Envelope> {
        if self.faulted.is_some() {
            return Vec::new();
        }
        let tag = self.pending.take();
        if tag.is_some() {
            let _ = self.executor.abort();
        }
        self.faulted = Some(reason.clone());
        vec![Envelope::new(
            self.peer(),
            PeerId::Coordinator,
            Frame::Fault {
                epoch: self.epoch,
                tag,
                reason,
            },
        )]
    }

    fn peer(&self) -> PeerId {
        PeerId::Node(self.node.clone())
    }
}

fn bump(map: &mut BTreeMap<EdgeId, u64>, edge: &EdgeId) -> u64 {
    let next = map.entry(edge.clone()).or_insert(0);
    *next = next.saturating_add(1);
    *next
}
