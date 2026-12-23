//! One node's half of the control transaction protocol.
//!
//! A node owns an [`Executor`], begins the tag the coordinator sends, streams
//! provisional values for its outgoing consistent edges, feeds incoming markers
//! into the executor, reports Ready when it has all of them, and commits or
//! aborts on the coordinator's decision. Latest edges are cached and sampled at
//! the next Begin, never awaited by the consistent barrier. A marker that
//! arrives before its Begin is buffered; duplicate Begin/Commit and repeated
//! markers are idempotent.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{Consistency, EdgeId, Endpoint, Epoch, NodeName, Tag, Value};
use crate::runtime::{EffectRecord, Executor, RemoteUpdate};
use crate::sdk::Registry;

use crate::dist::error::DistError;
use crate::dist::plan::{NodePlan, OutgoingEdge};
use crate::dist::protocol::{Envelope, Frame, PeerId};

const MAX_EARLY_MARKERS: usize = 1024;

/// A value held by a latest edge's depth-1 cache.
#[derive(Clone, Debug, PartialEq)]
pub struct LatestEntry {
    pub value: Value,
    pub tag: Tag,
    pub sequence: u64,
}

/// The last time a latest edge was sampled into the local graph.
#[derive(Clone, Debug, PartialEq)]
pub struct LatestStatus {
    pub value: Value,
    pub tag: Tag,
    pub sequence: u64,
    pub sampled_at: Tag,
    /// `sampled_at.logical_ns - tag.logical_ns` at the sample.
    pub staleness_ns: i64,
}

/// The runtime for one node plan.
pub struct NodeRuntime {
    node: NodeName,
    epoch: Epoch,
    executor: Executor,
    incoming_consistent: BTreeMap<EdgeId, Endpoint>,
    incoming_latest: BTreeMap<EdgeId, Endpoint>,
    outgoing_consistent: Vec<OutgoingEdge>,
    outgoing_latest: Vec<OutgoingEdge>,
    pending: Option<Tag>,
    sent_provisional: BTreeSet<EdgeId>,
    ready_sent: bool,
    provisional_seq: BTreeMap<EdgeId, u64>,
    latest_seq: BTreeMap<EdgeId, u64>,
    latest_cache: BTreeMap<EdgeId, LatestEntry>,
    latest_sampled: BTreeMap<EdgeId, (Tag, u64)>,
    /// Latest entries sampled by the pending tag. They become the last
    /// committed sample only if the tag commits; an abort must let the next
    /// tag sample the same value again.
    pending_samples: Vec<(EdgeId, LatestEntry, Tag)>,
    latest_status: BTreeMap<EdgeId, LatestStatus>,
    last_committed: Option<Tag>,
    /// Provisional markers that arrived before their Begin. A reordered or
    /// reconnecting transport can deliver a peer's value first; dropping it
    /// would stall the consistent barrier.
    early_provisional: BTreeMap<Tag, Vec<(EdgeId, RemoteUpdate)>>,
    early_count: usize,
    faulted: Option<String>,
}

impl NodeRuntime {
    pub fn new(plan: NodePlan, registry: &Registry) -> Result<Self, DistError> {
        let node = plan.node.clone();
        let mut executor = Executor::new(plan.graph.clone(), registry)?;
        let mut incoming_consistent = BTreeMap::new();
        let mut incoming_latest = BTreeMap::new();
        for edge in &plan.incoming {
            match edge.remote.consistency {
                Consistency::Consistent => {
                    executor.mark_remote_input(&edge.local)?;
                    incoming_consistent.insert(edge.remote.id.clone(), edge.local.clone());
                }
                Consistency::Latest => {
                    incoming_latest.insert(edge.remote.id.clone(), edge.local.clone());
                }
            }
        }
        let mut outgoing_consistent = Vec::new();
        let mut outgoing_latest = Vec::new();
        for edge in plan.outgoing {
            match edge.remote.consistency {
                Consistency::Consistent => outgoing_consistent.push(edge),
                Consistency::Latest => outgoing_latest.push(edge),
            }
        }
        Ok(Self {
            node,
            epoch: Epoch(0),
            executor,
            incoming_consistent,
            incoming_latest,
            outgoing_consistent,
            outgoing_latest,
            pending: None,
            sent_provisional: BTreeSet::new(),
            ready_sent: false,
            provisional_seq: BTreeMap::new(),
            latest_seq: BTreeMap::new(),
            latest_cache: BTreeMap::new(),
            latest_sampled: BTreeMap::new(),
            pending_samples: Vec::new(),
            latest_status: BTreeMap::new(),
            last_committed: None,
            early_provisional: BTreeMap::new(),
            early_count: 0,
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

    /// Drain effects queued by committed tags. The host owns them; an effect is
    /// never observable before its tag commits.
    pub fn take_effects(&mut self) -> Vec<EffectRecord> {
        self.executor.take_effects()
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

    /// The newest value received on a latest edge, whether or not it has been
    /// sampled into the graph yet.
    pub fn latest_cached(&self, edge: &EdgeId) -> Option<&LatestEntry> {
        self.latest_cache.get(edge)
    }

    /// The last latest sample, its tag and the staleness at that sample.
    pub fn latest_status(&self, edge: &EdgeId) -> Option<&LatestStatus> {
        self.latest_status.get(edge)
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
                epoch,
                tag,
                edge,
                sequence,
                value,
            } => Ok(self.on_latest(epoch, tag, edge, sequence, value)),
            Frame::Hello { .. } => {
                Ok(self.fail("a Hello reached the node state machine".to_owned()))
            }
            Frame::Ready { .. } | Frame::Committed { .. } => {
                Ok(self.fail("a node received a coordinator-only frame".to_owned()))
            }
            Frame::Prepare { .. }
            | Frame::Prepared { .. }
            | Frame::Arm { .. }
            | Frame::Armed { .. }
            | Frame::Start { .. }
            | Frame::Started { .. }
            | Frame::Stop { .. }
            | Frame::Stopped { .. }
            | Frame::LifecycleError { .. } => {
                Ok(self.fail("a lifecycle frame reached the tag node runtime".to_owned()))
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
        if let Some(pending) = self.pending {
            if tag == pending {
                return Vec::new();
            }
            return self.fail(format!("Begin({tag}) while {pending} is pending"));
        }
        if self.last_committed.is_some_and(|last| tag <= last) {
            return Vec::new();
        }
        if initial && tag != Tag::start(epoch) {
            return self.fail(format!(
                "initial Begin used tag {tag} instead of logical zero"
            ));
        }
        if initial && !writes.is_empty() {
            return self.fail("the initial tag carries host writes".to_owned());
        }

        let mut local_writes = writes;
        let mut samples: Vec<(EdgeId, LatestEntry, Tag)> = Vec::new();
        if !initial {
            for (edge, local) in &self.incoming_latest {
                if let Some(entry) = self.latest_cache.get(edge) {
                    if self.latest_sampled.get(edge) != Some(&(entry.tag, entry.sequence)) {
                        local_writes.push((local.clone(), entry.value.clone()));
                    }
                    samples.push((edge.clone(), entry.clone(), tag));
                }
            }
        }

        let result = if initial {
            self.executor.begin_initial()
        } else {
            self.executor.begin(tag, local_writes)
        };
        if let Err(error) = result {
            return self.fail(format!("begin {tag}: {error}"));
        }

        self.pending = Some(tag);
        self.sent_provisional.clear();
        self.ready_sent = false;
        self.pending_samples = samples;

        if let Some(early) = self.early_provisional.remove(&tag) {
            self.early_count = self.early_count.saturating_sub(early.len());
            for (edge, update) in early {
                let Some(local) = self.incoming_consistent.get(&edge).cloned() else {
                    return self.fail(format!("early provisional for unknown edge `{edge}`"));
                };
                if let Err(error) = self.executor.apply_remote(&local, update) {
                    return self.fail(format!("remote `{edge}`: {error}"));
                }
            }
        }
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
        if let Some(pending) = self.pending {
            if tag < pending {
                return Vec::new();
            }
            if tag > pending {
                return self.buffer_early(tag, edge, update);
            }
        } else {
            if self.last_committed.is_some_and(|last| tag <= last) {
                return Vec::new();
            }
            return self.buffer_early(tag, edge, update);
        }
        let Some(local) = self.incoming_consistent.get(&edge).cloned() else {
            return self.fail(format!("provisional for unknown edge `{edge}`"));
        };
        if let Err(error) = self.executor.apply_remote(&local, update) {
            return self.fail(format!("remote `{edge}`: {error}"));
        }
        self.pump()
    }

    fn buffer_early(&mut self, tag: Tag, edge: EdgeId, update: RemoteUpdate) -> Vec<Envelope> {
        if self.early_count >= MAX_EARLY_MARKERS {
            return self.fail("early provisional buffer overflow".to_owned());
        }
        self.early_provisional
            .entry(tag)
            .or_default()
            .push((edge, update));
        self.early_count += 1;
        Vec::new()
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

        let mut latest = Vec::new();
        for edge in self.outgoing_latest.clone() {
            match self.executor.staged(&edge.remote.from) {
                Ok(RemoteUpdate::Value(value)) => latest.push((edge, value)),
                Ok(RemoteUpdate::NoChange | RemoteUpdate::Absent) => {}
                Err(error) => {
                    return self.fail(format!(
                        "latest producer `{}` is not settled: {error}",
                        edge.remote.from
                    ));
                }
            }
        }

        if let Err(error) = self.executor.commit() {
            return self.fail(format!("commit {tag}: {error}"));
        }
        for (edge, entry, sampled_at) in std::mem::take(&mut self.pending_samples) {
            self.latest_sampled
                .insert(edge.clone(), (entry.tag, entry.sequence));
            self.latest_status.insert(
                edge,
                LatestStatus {
                    value: entry.value,
                    tag: entry.tag,
                    sequence: entry.sequence,
                    sampled_at,
                    staleness_ns: sampled_at.logical_ns - entry.tag.logical_ns,
                },
            );
        }
        self.pending = None;
        self.sent_provisional.clear();
        self.ready_sent = false;
        self.last_committed = Some(tag);
        self.early_provisional
            .retain(|early_tag, _| *early_tag > tag);
        self.early_count = self.early_provisional.values().map(Vec::len).sum();

        let mut out = vec![Envelope::new(
            self.peer(),
            PeerId::Coordinator,
            Frame::Committed { epoch, tag },
        )];
        for (edge, value) in latest {
            let sequence = bump(&mut self.latest_seq, &edge.remote.id);
            out.push(Envelope::new(
                self.peer(),
                PeerId::Node(edge.target_node),
                Frame::Latest {
                    epoch,
                    tag,
                    edge: edge.remote.id,
                    sequence,
                    value,
                },
            ));
        }
        out
    }

    fn on_abort(&mut self, epoch: Epoch, reason: String) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        if self.pending.take().is_some() {
            let _ = self.executor.abort();
        }
        self.pending_samples.clear();
        self.early_provisional.clear();
        self.early_count = 0;
        self.faulted = Some(reason);
        Vec::new()
    }

    fn on_latest(
        &mut self,
        epoch: Epoch,
        tag: Tag,
        edge: EdgeId,
        sequence: u64,
        value: Value,
    ) -> Vec<Envelope> {
        if epoch != self.epoch {
            return Vec::new();
        }
        if !self.incoming_latest.contains_key(&edge) {
            return self.fail(format!("latest update for unknown edge `{edge}`"));
        }
        let local = self
            .incoming_latest
            .get(&edge)
            .expect("just checked")
            .clone();
        let Some(port) = self.executor.graph().port(&local) else {
            return self.fail(format!("latest edge `{edge}` has no local source port"));
        };
        if !crate::ir::element_schema(&port.schema).is_compatible_with(&value.schema()) {
            return self.fail(format!(
                "latest edge `{edge}` carries `{}`, expected `{}`",
                value.schema(),
                crate::ir::element_schema(&port.schema)
            ));
        }
        let newer = match self.latest_cache.get(&edge) {
            None => true,
            Some(previous) => (tag, sequence) > (previous.tag, previous.sequence),
        };
        if newer {
            self.latest_cache.insert(
                edge,
                LatestEntry {
                    value,
                    tag,
                    sequence,
                },
            );
        }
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
        self.pending_samples.clear();
        self.early_provisional.clear();
        self.early_count = 0;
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
