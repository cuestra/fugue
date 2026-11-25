//! In-process driver for the coordinator and node state machines.
//!
//! [`Sim`] owns the deterministic memory network and pumps envelopes until
//! every queue is empty. It is the 3.3/3.4 integration harness; the QUIC
//! carrier in 3.6 drives the same state machines over real connections.

use std::collections::BTreeMap;

use fugue_ir::{Duration, Endpoint, NodeName, Value};
use fugue_sdk::Registry;

use crate::coordinator::Coordinator;
use crate::error::DistError;
use crate::link::{Link, MemoryLink, MemoryNetwork};
use crate::node::NodeRuntime;
use crate::plan::DeploymentPlan;
use crate::protocol::{Envelope, Frame, PeerId};

pub struct Sim {
    network: MemoryNetwork,
    links: BTreeMap<PeerId, MemoryLink>,
    coordinator: Coordinator,
    nodes: BTreeMap<NodeName, NodeRuntime>,
}

impl Sim {
    pub fn new(plan: &DeploymentPlan, registry: &Registry) -> Result<Self, DistError> {
        let peers: Vec<PeerId> = std::iter::once(PeerId::Coordinator)
            .chain(
                plan.nodes
                    .iter()
                    .map(|node| PeerId::Node(node.node.clone())),
            )
            .collect();
        let network = MemoryNetwork::new(peers.clone());
        let mut links = BTreeMap::new();
        for peer in peers {
            links.insert(peer.clone(), network.link(peer)?);
        }

        let mut nodes = BTreeMap::new();
        for node_plan in &plan.nodes {
            nodes.insert(
                node_plan.node.clone(),
                NodeRuntime::new(node_plan.clone(), registry)?,
            );
        }

        Ok(Self {
            network,
            links,
            coordinator: Coordinator::new(plan),
            nodes,
        })
    }

    pub fn coordinator(&self) -> &Coordinator {
        &self.coordinator
    }

    pub fn node(&self, name: &str) -> Option<&NodeRuntime> {
        self.nodes.get(&NodeName::new(name))
    }

    pub fn node_names(&self) -> Vec<&NodeName> {
        self.nodes.keys().collect()
    }

    pub fn fault(&self) -> Option<&str> {
        self.coordinator
            .faulted()
            .or_else(|| self.nodes.values().find_map(|node| node.fault()))
    }

    pub fn is_idle(&self) -> bool {
        self.network.is_empty()
            && self.coordinator.is_idle()
            && self.nodes.values().all(|node| node.pending_tag().is_none())
    }

    pub fn start(&mut self) -> Result<(), DistError> {
        let out = self.coordinator.start_initial()?;
        self.dispatch(out)?;
        self.run()
    }

    pub fn submit(
        &mut self,
        at: Duration,
        writes: Vec<(Endpoint, Value)>,
    ) -> Result<(), DistError> {
        let out = self.coordinator.submit(at, writes)?;
        self.dispatch(out)?;
        self.run()
    }

    /// Queue a frame directly. Used by tests to inject old, duplicate or
    /// latest messages; normal operation goes through the state machines.
    pub fn send_frame(&mut self, from: PeerId, to: PeerId, frame: Frame) -> Result<(), DistError> {
        let link = self
            .links
            .get_mut(&from)
            .ok_or_else(|| DistError::Protocol(format!("no link for `{from}`")))?;
        link.send(to, frame)?;
        Ok(())
    }

    /// Run until every peer's queue is empty.
    pub fn run(&mut self) -> Result<(), DistError> {
        loop {
            let mut progressed = false;

            while let Some(envelope) = self
                .links
                .get_mut(&PeerId::Coordinator)
                .expect("coordinator link exists")
                .recv()
            {
                let out = self.coordinator.handle(envelope)?;
                self.dispatch(out)?;
                progressed = true;
            }

            let names: Vec<NodeName> = self.nodes.keys().cloned().collect();
            for name in names {
                let peer = PeerId::Node(name.clone());
                while let Some(envelope) =
                    self.links.get_mut(&peer).expect("node link exists").recv()
                {
                    let out = self
                        .nodes
                        .get_mut(&name)
                        .expect("node exists")
                        .handle(envelope)?;
                    self.dispatch(out)?;
                    progressed = true;
                }
            }

            if !progressed {
                break;
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, out: Vec<Envelope>) -> Result<(), DistError> {
        for envelope in out {
            let Envelope { from, to, frame } = envelope;
            let link = self
                .links
                .get_mut(&from)
                .ok_or_else(|| DistError::Protocol(format!("no link for `{from}`")))?;
            link.send(to, frame)?;
        }
        Ok(())
    }
}
