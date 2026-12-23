//! Transport boundary and the deterministic in-memory carrier.
//!
//! [`Link`] is the small surface the node and coordinator state machines need:
//! send a frame to a peer and receive the next one. The QUIC carrier in
//! milestone 3.6 implements the same surface; [`MemoryNetwork`] implements it
//! with a virtual clock, per-peer inboxes and a scripted fault matrix, so
//! failure tests are deterministic and do not sleep.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::ir::Duration;

use crate::dist::protocol::{Envelope, Frame, PeerId};

/// What a bounded transport queue does when it is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    /// Drop the arriving frame and mark the network overflowed. The coordinator
    /// turns that into an epoch fault on the next pump.
    Fault,
    DropNewest,
    DropOldest,
    /// Reject the send. The caller must retry; this slice's synchronous
    /// callers surface it as a link error.
    Backpressure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    UnknownPeer(PeerId),
    SelfSend(PeerId),
    Full { capacity: usize },
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::UnknownPeer(peer) => write!(f, "peer `{peer}` is not on this network"),
            LinkError::SelfSend(peer) => write!(f, "peer `{peer}` tried to send to itself"),
            LinkError::Full { capacity } => {
                write!(f, "transport queue is full (capacity {capacity})")
            }
        }
    }
}

impl std::error::Error for LinkError {}

/// One endpoint's view of a network.
pub trait Link {
    fn send(&mut self, to: PeerId, frame: Frame) -> Result<(), LinkError>;
    fn recv(&mut self) -> Option<Envelope>;
}

/// A deterministic network with a virtual clock, one FIFO inbox per peer and
/// a small fault script.
#[derive(Clone, Debug)]
pub struct MemoryNetwork {
    inner: Rc<RefCell<NetworkState>>,
}

#[derive(Debug)]
struct NetworkState {
    peers: BTreeSet<PeerId>,
    queues: BTreeMap<PeerId, VecDeque<Envelope>>,
    scheduled: BTreeMap<(i64, u64), Envelope>,
    held: Vec<Held>,
    partitioned: BTreeSet<PeerId>,
    now_ns: i64,
    next_seq: u64,
    delay_ns: i64,
    duplicate: bool,
    drop_all: bool,
    reorder_every: u64,
    reorder_extra_ns: i64,
    sent: u64,
    capacity: usize,
    overflow: Overflow,
    dropped: u64,
    overflowed: bool,
}

#[derive(Debug)]
struct Held {
    due_ns: i64,
    envelope: Envelope,
}

impl Default for NetworkState {
    fn default() -> Self {
        Self {
            peers: BTreeSet::new(),
            queues: BTreeMap::new(),
            scheduled: BTreeMap::new(),
            held: Vec::new(),
            partitioned: BTreeSet::new(),
            now_ns: 0,
            next_seq: 0,
            delay_ns: 0,
            duplicate: false,
            drop_all: false,
            reorder_every: 0,
            reorder_extra_ns: 1_000_000,
            sent: 0,
            capacity: 4096,
            overflow: Overflow::Fault,
            dropped: 0,
            overflowed: false,
        }
    }
}

impl Default for MemoryNetwork {
    fn default() -> Self {
        Self {
            inner: Rc::new(RefCell::new(NetworkState::default())),
        }
    }
}

impl MemoryNetwork {
    pub fn new(peers: impl IntoIterator<Item = PeerId>) -> Self {
        let this = Self::default();
        {
            let mut state = this.inner.borrow_mut();
            for peer in peers {
                state.peers.insert(peer.clone());
                state.queues.entry(peer).or_default();
            }
        }
        this
    }

    /// A link owned by `peer`. The peer must have been registered.
    pub fn link(&self, peer: PeerId) -> Result<MemoryLink, LinkError> {
        if !self.inner.borrow().peers.contains(&peer) {
            return Err(LinkError::UnknownPeer(peer));
        }
        Ok(MemoryLink {
            peer,
            network: self.clone(),
        })
    }

    pub fn now_ns(&self) -> i64 {
        self.inner.borrow().now_ns
    }

    pub fn set_delay(&self, delay: Duration) {
        self.inner.borrow_mut().delay_ns = delay.as_nanos().max(0);
    }

    pub fn set_duplicate(&self, duplicate: bool) {
        self.inner.borrow_mut().duplicate = duplicate;
    }

    pub fn set_drop_all(&self, drop: bool) {
        self.inner.borrow_mut().drop_all = drop;
    }

    /// Every `every`-th frame is held back by `reorder_extra_ns`, enough to let
    /// another peer's frame overtake it.
    pub fn set_reorder_every(&self, every: u64) {
        self.inner.borrow_mut().reorder_every = every;
    }

    pub fn set_reorder_extra(&self, extra: Duration) {
        self.inner.borrow_mut().reorder_extra_ns = extra.as_nanos().max(0);
    }

    pub fn set_capacity(&self, capacity: usize) {
        self.inner.borrow_mut().capacity = capacity.max(1);
    }

    pub fn set_overflow(&self, overflow: Overflow) {
        self.inner.borrow_mut().overflow = overflow;
    }

    pub fn dropped(&self) -> u64 {
        self.inner.borrow().dropped
    }

    pub fn overflowed(&self) -> bool {
        self.inner.borrow().overflowed
    }

    pub fn clear_overflow(&self) {
        self.inner.borrow_mut().overflowed = false;
    }

    pub fn partition(&self, peer: PeerId) {
        self.inner.borrow_mut().partitioned.insert(peer);
    }

    pub fn heal(&self, peer: PeerId) {
        let mut state = self.inner.borrow_mut();
        state.partitioned.remove(&peer);
        let now = state.now_ns;
        let still_partitioned = state.partitioned.clone();
        let mut keep = Vec::new();
        for held in std::mem::take(&mut state.held) {
            let from = &held.envelope.from;
            let to = &held.envelope.to;
            if still_partitioned.contains(from) || still_partitioned.contains(to) {
                keep.push(held);
            } else {
                let due = held.due_ns.max(now);
                let seq = state.next_seq;
                state.next_seq = state.next_seq.saturating_add(1);
                state.scheduled.insert((due, seq), held.envelope);
            }
        }
        state.held = keep;
    }

    pub fn advance_to(&self, at_ns: i64) {
        let mut state = self.inner.borrow_mut();
        if at_ns > state.now_ns {
            state.now_ns = at_ns;
        }
    }

    /// Move every scheduled frame whose due time has arrived into its peer's
    /// inbox. Safe to call repeatedly.
    pub fn release_due(&self) {
        let mut state = self.inner.borrow_mut();
        let now = state.now_ns;
        let future = state.scheduled.split_off(&(now.saturating_add(1), 0));
        let due = std::mem::replace(&mut state.scheduled, future);
        for (_, envelope) in due {
            state
                .queues
                .entry(envelope.to.clone())
                .or_default()
                .push_back(envelope);
        }
    }

    pub fn next_due_ns(&self) -> Option<i64> {
        self.inner
            .borrow()
            .scheduled
            .keys()
            .next()
            .map(|(due, _)| *due)
    }

    pub fn is_empty(&self) -> bool {
        let state = self.inner.borrow();
        state.scheduled.is_empty()
            && state.queues.values().all(VecDeque::is_empty)
            && state.held.is_empty()
    }

    pub fn len(&self) -> usize {
        let state = self.inner.borrow();
        state.scheduled.len()
            + state.queues.values().map(VecDeque::len).sum::<usize>()
            + state.held.len()
    }

    fn send(&self, from: PeerId, to: PeerId, frame: Frame) -> Result<(), LinkError> {
        if from == to {
            return Err(LinkError::SelfSend(from));
        }
        let mut state = self.inner.borrow_mut();
        if !state.peers.contains(&from) {
            return Err(LinkError::UnknownPeer(from));
        }
        if !state.peers.contains(&to) {
            return Err(LinkError::UnknownPeer(to));
        }
        if state.drop_all {
            state.dropped = state.dropped.saturating_add(1);
            return Ok(());
        }

        let due = state.now_ns.saturating_add(state.delay_ns);
        let blocked = state.partitioned.contains(&from) || state.partitioned.contains(&to);
        if blocked {
            if !Self::reserve(&mut state)? {
                return Ok(());
            }
            state.held.push(Held {
                due_ns: due,
                envelope: Envelope::new(from, to, frame),
            });
            return Ok(());
        }

        let mut due = due;
        state.sent = state.sent.saturating_add(1);
        if state.reorder_every > 0 && state.sent.is_multiple_of(state.reorder_every) {
            due = due.saturating_add(state.reorder_extra_ns);
        }
        Self::schedule(
            &mut state,
            due,
            Envelope::new(from.clone(), to.clone(), frame.clone()),
        )?;
        if state.duplicate {
            let duplicate_due = due.saturating_add(1);
            Self::schedule(&mut state, duplicate_due, Envelope::new(from, to, frame))?;
        }
        Ok(())
    }

    fn reserve(state: &mut NetworkState) -> Result<bool, LinkError> {
        let total = state.scheduled.len()
            + state.queues.values().map(VecDeque::len).sum::<usize>()
            + state.held.len();
        if total < state.capacity {
            return Ok(true);
        }
        state.dropped = state.dropped.saturating_add(1);
        match state.overflow {
            Overflow::Fault => {
                state.overflowed = true;
                Ok(false)
            }
            Overflow::DropNewest => Ok(false),
            Overflow::DropOldest => {
                Self::drop_oldest(state);
                Ok(true)
            }
            Overflow::Backpressure => Err(LinkError::Full {
                capacity: state.capacity,
            }),
        }
    }

    fn drop_oldest(state: &mut NetworkState) {
        if state.scheduled.pop_first().is_some() {
            return;
        }
        for queue in state.queues.values_mut() {
            if queue.pop_front().is_some() {
                return;
            }
        }
        if !state.held.is_empty() {
            state.held.remove(0);
        }
    }

    fn schedule(state: &mut NetworkState, due: i64, envelope: Envelope) -> Result<(), LinkError> {
        if !Self::reserve(state)? {
            return Ok(());
        }
        let seq = state.next_seq;
        state.next_seq = state.next_seq.saturating_add(1);
        state.scheduled.insert((due, seq), envelope);
        Ok(())
    }

    fn recv(&self, peer: &PeerId) -> Option<Envelope> {
        self.inner
            .borrow_mut()
            .queues
            .get_mut(peer)
            .and_then(VecDeque::pop_front)
    }
}

/// A [`Link`] handle for one peer on a [`MemoryNetwork`].
#[derive(Clone, Debug)]
pub struct MemoryLink {
    peer: PeerId,
    network: MemoryNetwork,
}

impl MemoryLink {
    pub fn peer(&self) -> &PeerId {
        &self.peer
    }
}

impl Link for MemoryLink {
    fn send(&mut self, to: PeerId, frame: Frame) -> Result<(), LinkError> {
        self.network.send(self.peer.clone(), to, frame)
    }

    fn recv(&mut self) -> Option<Envelope> {
        self.network.recv(&self.peer)
    }
}
