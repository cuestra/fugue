//! Process hosts for the QUIC two-process harness.
//!
//! [`CoordinatorHost`] owns the coordinator and one local node (the parent
//! process in the test). [`NodeHost`] owns one remote node (the child process).
//! Both route envelopes by `PeerId`: local actors are handled directly, the
//! other process receives the rest over the QUIC connection.

use std::collections::VecDeque;
use std::time::Duration as StdDuration;

use fugue_ir::{Duration, NodeName, Value};
use fugue_runtime::EffectRecord;
use fugue_sdk::Registry;

use crate::coordinator::Coordinator;
use crate::error::DistError;
use crate::node::NodeRuntime;
use crate::plan::DeploymentPlan;
use crate::protocol::{Envelope, PeerId};
use crate::quic::QuicPeer;

pub struct CoordinatorHost {
    coordinator: Coordinator,
    node_name: NodeName,
    node: NodeRuntime,
    remote_name: NodeName,
    peer: QuicPeer,
    origin: tokio::time::Instant,
}

impl CoordinatorHost {
    pub fn new(
        plan: &DeploymentPlan,
        registry: &Registry,
        peer: QuicPeer,
        node_name: &str,
    ) -> Result<Self, DistError> {
        let node_name = NodeName::new(node_name);
        let node_plan = plan
            .node(node_name.as_str())
            .ok_or_else(|| DistError::UnknownNode(node_name.as_str().to_owned()))?
            .clone();
        let node = NodeRuntime::new(node_plan, registry)?;
        let remote_name = plan
            .nodes
            .iter()
            .find(|plan| plan.node.as_str() != node_name.as_str())
            .map(|plan| plan.node.clone())
            .ok_or_else(|| {
                DistError::Protocol("the coordinator host needs a second node".to_owned())
            })?;
        Ok(Self {
            coordinator: Coordinator::new(plan),
            node_name,
            node,
            remote_name,
            peer,
            origin: tokio::time::Instant::now(),
        })
    }

    pub fn coordinator(&self) -> &Coordinator {
        &self.coordinator
    }

    pub fn node(&self) -> &NodeRuntime {
        &self.node
    }

    /// Drain effects from the local node. The remote node's effects belong to
    /// its own host process.
    pub fn take_effects(&mut self) -> Vec<EffectRecord> {
        self.node.take_effects()
    }

    pub fn fault(&self) -> Option<&str> {
        self.coordinator.faulted().or_else(|| self.node.fault())
    }

    pub async fn start(&mut self) -> Result<(), DistError> {
        self.coordinator.set_now(self.now_ns());
        let out = self.coordinator.start_initial()?;
        self.dispatch(out).await?;
        self.pump().await
    }

    pub async fn submit(
        &mut self,
        at: Duration,
        writes: Vec<(fugue_ir::Endpoint, Value)>,
    ) -> Result<(), DistError> {
        self.coordinator.set_now(self.now_ns());
        let out = self.coordinator.submit(at, writes)?;
        self.dispatch(out).await?;
        self.pump().await
    }

    async fn pump(&mut self) -> Result<(), DistError> {
        loop {
            self.coordinator.set_now(self.now_ns());
            if self.coordinator.faulted().is_some() || self.coordinator.is_idle() {
                return Ok(());
            }

            let now = self.now_ns();
            if let Some(deadline) = self.coordinator.deadline_ns() {
                if now >= deadline {
                    let out = self.coordinator.expire(now);
                    self.dispatch(out).await?;
                    continue;
                }
                let at = self.origin + StdDuration::from_nanos(deadline as u64);
                let received = tokio::select! {
                    envelope = self.peer.recv() => Some(envelope),
                    _ = tokio::time::sleep_until(at) => None,
                };
                match received {
                    Some(Ok(Some(envelope))) => {
                        self.accept_remote(&envelope)?;
                        self.dispatch(vec![envelope]).await?;
                    }
                    Some(Ok(None)) => {
                        return Err(DistError::Protocol("peer closed the connection".to_owned()));
                    }
                    Some(Err(error)) => return Err(error.into()),
                    None => {
                        let out = self.coordinator.expire(self.now_ns());
                        self.dispatch(out).await?;
                    }
                }
            } else {
                let received = self.peer.recv().await?;
                let Some(envelope) = received else {
                    return Err(DistError::Protocol("peer closed the connection".to_owned()));
                };
                self.accept_remote(&envelope)?;
                self.dispatch(vec![envelope]).await?;
            }
        }
    }

    async fn dispatch(&mut self, out: Vec<Envelope>) -> Result<(), DistError> {
        let mut queue: VecDeque<Envelope> = out.into();
        while let Some(envelope) = queue.pop_front() {
            let to = envelope.to.clone();
            match to {
                PeerId::Coordinator => {
                    let out = self.coordinator.handle(envelope)?;
                    queue.extend(out);
                }
                PeerId::Node(name) if name == self.node_name => {
                    let out = self.node.handle(envelope)?;
                    queue.extend(out);
                }
                _ => self.peer.send(&envelope).await?,
            }
        }
        Ok(())
    }

    fn now_ns(&self) -> i64 {
        self.origin.elapsed().as_nanos() as i64
    }

    fn accept_remote(&self, envelope: &Envelope) -> Result<(), DistError> {
        if envelope.from != PeerId::Node(self.remote_name.clone()) {
            return Err(DistError::Protocol(format!(
                "connection authenticated as `{}` carried a frame from `{}`",
                self.remote_name, envelope.from
            )));
        }
        Ok(())
    }

    pub fn close(&self) {
        self.peer.close();
    }
}

pub struct NodeHost {
    node: NodeRuntime,
    remote_name: NodeName,
    peer: QuicPeer,
}

impl NodeHost {
    pub fn new(
        plan: &DeploymentPlan,
        registry: &Registry,
        peer: QuicPeer,
        node_name: &str,
    ) -> Result<Self, DistError> {
        let node_name = NodeName::new(node_name);
        let node_plan = plan
            .node(node_name.as_str())
            .ok_or_else(|| DistError::UnknownNode(node_name.as_str().to_owned()))?
            .clone();
        let remote_name = plan
            .nodes
            .iter()
            .find(|plan| plan.node.as_str() != node_name.as_str())
            .map(|plan| plan.node.clone())
            .ok_or_else(|| DistError::Protocol("the node host needs a second node".to_owned()))?;
        Ok(Self {
            node: NodeRuntime::new(node_plan, registry)?,
            remote_name,
            peer,
        })
    }

    pub fn node(&self) -> &NodeRuntime {
        &self.node
    }

    pub async fn run(&mut self) -> Result<(), DistError> {
        self.run_with_effects(|_| Ok(())).await
    }

    /// Run the node and invoke `on_effects` after each batch of envelopes has
    /// been handled. Effects are drained from committed tags only; this is the
    /// hook the sACN child uses to perform lighting effects.
    pub async fn run_with_effects<F>(&mut self, mut on_effects: F) -> Result<(), DistError>
    where
        F: FnMut(&[EffectRecord]) -> Result<(), DistError>,
    {
        while let Some(envelope) = self.peer.recv().await? {
            if envelope.from != PeerId::Node(self.remote_name.clone())
                && envelope.from != PeerId::Coordinator
            {
                return Err(DistError::Protocol(format!(
                    "connection authenticated as `{}` carried a frame from `{}`",
                    self.remote_name, envelope.from
                )));
            }
            let mut queue = VecDeque::from([envelope]);
            while let Some(envelope) = queue.pop_front() {
                if envelope.to == PeerId::Node(self.node.node().clone()) {
                    let out = self.node.handle(envelope)?;
                    queue.extend(out);
                } else {
                    self.peer.send(&envelope).await?;
                }
            }
            let effects = self.node.take_effects();
            if !effects.is_empty() {
                on_effects(&effects)?;
            }
        }
        Ok(())
    }

    pub fn close(&self) {
        self.peer.close();
    }
}
