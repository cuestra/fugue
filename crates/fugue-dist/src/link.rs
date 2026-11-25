//! Transport boundary and the deterministic in-memory carrier.
//!
//! [`Link`] is the small surface the node and coordinator state machines need:
//! send a frame to a peer and receive the next one. The QUIC carrier in
//! milestone 3.6 implements the same surface; [`MemoryNetwork`] implements it
//! with per-peer FIFO queues and no wall clock, so tests can drive delivery
//! deterministically.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::protocol::{Envelope, Frame, PeerId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    UnknownPeer(PeerId),
    SelfSend(PeerId),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::UnknownPeer(peer) => write!(f, "peer `{peer}` is not on this network"),
            LinkError::SelfSend(peer) => write!(f, "peer `{peer}` tried to send to itself"),
        }
    }
}

impl std::error::Error for LinkError {}

/// One endpoint's view of a network.
pub trait Link {
    fn send(&mut self, to: PeerId, frame: Frame) -> Result<(), LinkError>;
    fn recv(&mut self) -> Option<Envelope>;
}

/// A deterministic network with one FIFO queue per peer.
#[derive(Clone, Debug, Default)]
pub struct MemoryNetwork {
    inner: Rc<RefCell<NetworkState>>,
}

#[derive(Debug, Default)]
struct NetworkState {
    peers: BTreeSet<PeerId>,
    queues: BTreeMap<PeerId, VecDeque<Envelope>>,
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

    pub fn is_empty(&self) -> bool {
        self.inner
            .borrow()
            .queues
            .values()
            .all(|queue| queue.is_empty())
    }

    pub fn len(&self) -> usize {
        self.inner.borrow().queues.values().map(VecDeque::len).sum()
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
        state
            .queues
            .entry(to.clone())
            .or_default()
            .push_back(Envelope::new(from, to, frame));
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
