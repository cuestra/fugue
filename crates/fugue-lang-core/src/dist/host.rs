//! Process hosts for the QUIC two-process harness.
//!
//! [`CoordinatorHost`] owns the coordinator, one local node and one remote
//! lifecycle peer. [`NodeHost`] owns one remote node. Tag dispatch is unchanged;
//! the lifecycle path adds PREPARE/ARM/START/STOP acknowledgements and a local
//! deadline loop without blocking the control receive path.

use std::collections::VecDeque;
use std::time::Duration as StdDuration;

use crate::ir::{Duration, NodeName, Value};
use crate::runtime::EffectRecord;
use crate::sdk::Registry;
use tokio::time::Instant as TokioInstant;

use crate::dist::coordinator::Coordinator;
use crate::dist::error::DistError;
use crate::dist::lifecycle::{
    DeploymentStartReport, LifecycleHandler, LifecycleState, LifecycleStateMachine, NoopLifecycle,
    PartialStartReport, StartReport,
};
use crate::dist::node::NodeRuntime;
use crate::dist::plan::DeploymentPlan;
use crate::dist::protocol::{ClockReport, Envelope, Frame, LifecycleStage, PeerId};
use crate::dist::quic::QuicPeer;

pub struct CoordinatorHost {
    coordinator: Coordinator,
    node_name: NodeName,
    node: NodeRuntime,
    remote_name: NodeName,
    peer: QuicPeer,
    origin: tokio::time::Instant,
    lifecycle: LifecycleStateMachine,
    local_lifecycle: Box<dyn LifecycleHandler>,
    start_report: Option<DeploymentStartReport>,
    partial_start_report: Option<PartialStartReport>,
    prepared_clock: Option<ClockReport>,
    armed_clock: Option<ClockReport>,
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
            lifecycle: LifecycleStateMachine::new(crate::ir::Epoch(0), plan.revision()),
            local_lifecycle: Box::new(NoopLifecycle::default()),
            start_report: None,
            partial_start_report: None,
            prepared_clock: None,
            armed_clock: None,
        })
    }

    pub fn coordinator(&self) -> &Coordinator {
        &self.coordinator
    }

    pub fn node(&self) -> &NodeRuntime {
        &self.node
    }

    pub fn take_effects(&mut self) -> Vec<EffectRecord> {
        self.node.take_effects()
    }

    pub fn fault(&self) -> Option<&str> {
        self.coordinator.faulted().or_else(|| self.node.fault())
    }

    pub fn lifecycle_state(&self) -> LifecycleState {
        self.lifecycle.state()
    }

    pub fn start_report(&self) -> Option<&DeploymentStartReport> {
        self.start_report.as_ref()
    }

    pub fn partial_start_report(&self) -> Option<&PartialStartReport> {
        self.partial_start_report.as_ref()
    }

    pub fn prepared_clock(&self) -> Option<ClockReport> {
        self.prepared_clock
    }

    pub fn armed_clock(&self) -> Option<ClockReport> {
        self.armed_clock
    }

    /// Install the local node A resource handler. The default is a no-op.
    pub fn set_local_lifecycle(&mut self, handler: Box<dyn LifecycleHandler>) {
        self.local_lifecycle = handler;
    }

    pub async fn prepare(&mut self) -> Result<ClockReport, DistError> {
        let result = self.prepare_inner().await;
        if result.is_err() {
            self.lifecycle.fail();
        }
        result
    }

    async fn prepare_inner(&mut self) -> Result<ClockReport, DistError> {
        let epoch = self.lifecycle.epoch();
        let revision = self.lifecycle.revision();
        self.lifecycle.begin_prepare(epoch, revision)?;
        let local = self
            .local_lifecycle
            .prepare(epoch, revision)
            .map_err(DistError::Protocol)?;
        self.send_remote(Frame::Prepare { epoch, revision }).await?;
        let remote = self
            .wait_remote(|frame| matches!(frame, Frame::Prepared { .. }))
            .await?;
        let Frame::Prepared { clock, .. } = remote else {
            unreachable!("wait_remote checked the variant")
        };
        self.lifecycle.mark_prepared()?;
        self.prepared_clock = Some(local);
        let _ = clock;
        Ok(local)
    }

    pub async fn arm(&mut self) -> Result<ClockReport, DistError> {
        let result = self.arm_inner().await;
        if result.is_err() {
            self.lifecycle.fail();
        }
        result
    }

    async fn arm_inner(&mut self) -> Result<ClockReport, DistError> {
        let epoch = self.lifecycle.epoch();
        self.lifecycle.begin_arm()?;
        let local = self
            .local_lifecycle
            .arm(epoch)
            .map_err(DistError::Protocol)?;
        self.send_remote(Frame::Arm { epoch }).await?;
        let remote = self
            .wait_remote(|frame| matches!(frame, Frame::Armed { .. }))
            .await?;
        let Frame::Armed { clock, .. } = remote else {
            unreachable!("wait_remote checked the variant")
        };
        self.lifecycle.mark_armed()?;
        self.armed_clock = Some(local);
        let _ = clock;
        Ok(local)
    }

    pub async fn start_at(&mut self, at_show_ns: i64) -> Result<DeploymentStartReport, DistError> {
        let result = self.start_inner(at_show_ns).await;
        if result.is_err() {
            self.lifecycle.fail();
        }
        result
    }

    async fn start_inner(&mut self, at_show_ns: i64) -> Result<DeploymentStartReport, DistError> {
        let epoch = self.lifecycle.epoch();
        self.lifecycle.begin_start()?;
        let schedule = self
            .local_lifecycle
            .schedule_start(epoch, at_show_ns)
            .map_err(DistError::Protocol)?;
        self.send_remote(Frame::Start { epoch, at_show_ns }).await?;

        let delay_ns = schedule
            .local_deadline_ns
            .saturating_sub(schedule.local_now_ns)
            .max(0);
        if delay_ns > 0 {
            tokio::time::sleep(StdDuration::from_nanos(delay_ns as u64)).await;
        }
        let local = self
            .local_lifecycle
            .start_due()
            .ok_or_else(|| DistError::Protocol("local start was not due".to_owned()))?;

        let remote = match self
            .wait_remote(|frame| matches!(frame, Frame::Started { .. }))
            .await
        {
            Ok(remote) => remote,
            Err(error) => {
                self.partial_start_report = Some(PartialStartReport {
                    local,
                    reason: error.to_string(),
                });
                let _ = self.local_lifecycle.stop("partial start");
                let _ = self
                    .send_remote(Frame::Stop {
                        epoch,
                        reason: "partial start".to_owned(),
                    })
                    .await;
                return Err(error);
            }
        };
        let Frame::Started {
            requested_show_ns,
            actual_show_ns,
            local_ns,
            uncertainty_ns,
            ..
        } = remote
        else {
            unreachable!("wait_remote checked the variant")
        };
        let remote_report = StartReport {
            requested_show_ns,
            actual_show_ns,
            local_ns,
            late_ns: actual_show_ns.saturating_sub(requested_show_ns),
            uncertainty_ns,
        };
        self.lifecycle.mark_running()?;
        let report = DeploymentStartReport {
            local,
            remote: remote_report,
            skew_ns: remote_report
                .actual_show_ns
                .saturating_sub(local.actual_show_ns)
                .abs(),
        };
        self.partial_start_report = None;
        self.start_report = Some(report.clone());
        Ok(report)
    }

    pub async fn stop(&mut self, reason: &str) -> Result<(), DistError> {
        let epoch = self.lifecycle.epoch();
        self.local_lifecycle
            .stop(reason)
            .map_err(DistError::Protocol)?;
        self.send_remote(Frame::Stop {
            epoch,
            reason: reason.to_owned(),
        })
        .await?;
        self.wait_remote(|frame| matches!(frame, Frame::Stopped { .. }))
            .await?;
        self.lifecycle.stop()?;
        Ok(())
    }

    async fn send_remote(&mut self, frame: Frame) -> Result<(), DistError> {
        self.peer
            .send(&Envelope::new(
                PeerId::Coordinator,
                PeerId::Node(self.remote_name.clone()),
                frame,
            ))
            .await?;
        Ok(())
    }

    async fn wait_remote<F>(&mut self, expected: F) -> Result<Frame, DistError>
    where
        F: Fn(&Frame) -> bool,
    {
        let envelope = self
            .peer
            .recv()
            .await?
            .ok_or_else(|| DistError::Protocol("peer closed during lifecycle".to_owned()))?;
        self.accept_remote(&envelope)?;
        if let Frame::LifecycleError { reason, .. } = &envelope.frame {
            return Err(DistError::Protocol(reason.clone()));
        }
        if expected(&envelope.frame) {
            return Ok(envelope.frame);
        }
        Err(DistError::Protocol(
            "unexpected frame during lifecycle".to_owned(),
        ))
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
        writes: Vec<(crate::ir::Endpoint, Value)>,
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
    lifecycle: LifecycleStateMachine,
    lifecycle_handler: Box<dyn LifecycleHandler>,
    start_deadline: Option<TokioInstant>,
    start_report: Option<StartReport>,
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
            lifecycle: LifecycleStateMachine::new(crate::ir::Epoch(0), plan.revision()),
            lifecycle_handler: Box::new(NoopLifecycle::default()),
            start_deadline: None,
            start_report: None,
        })
    }

    pub fn node(&self) -> &NodeRuntime {
        &self.node
    }

    pub fn lifecycle_state(&self) -> LifecycleState {
        self.lifecycle.state()
    }

    pub fn set_lifecycle_handler(&mut self, handler: Box<dyn LifecycleHandler>) {
        self.lifecycle_handler = handler;
    }

    pub fn start_report(&self) -> Option<&StartReport> {
        self.start_report.as_ref()
    }

    pub async fn run(&mut self) -> Result<(), DistError> {
        self.run_with_effects(|_| Ok(())).await
    }

    /// Run the node and invoke `on_effects` after each batch of envelopes.
    /// Lifecycle frames are handled before tag frames; a scheduled start is a
    /// timer in this loop, not a blocking sleep in the receive path.
    pub async fn run_with_effects<F>(&mut self, mut on_effects: F) -> Result<(), DistError>
    where
        F: FnMut(&[EffectRecord]) -> Result<(), DistError>,
    {
        loop {
            let received = if let Some(deadline) = self.start_deadline {
                tokio::select! {
                    envelope = self.peer.recv() => Some(envelope),
                    _ = tokio::time::sleep_until(deadline) => None,
                }
            } else {
                Some(self.peer.recv().await)
            };

            match received {
                Some(Ok(Some(envelope))) => {
                    if envelope.from != PeerId::Node(self.remote_name.clone())
                        && envelope.from != PeerId::Coordinator
                    {
                        return Err(DistError::Protocol(format!(
                            "connection authenticated as `{}` carried a frame from `{}`",
                            self.remote_name, envelope.from
                        )));
                    }
                    if !self.handle_lifecycle(&envelope.frame).await? {
                        let mut queue = VecDeque::from([envelope]);
                        while let Some(envelope) = queue.pop_front() {
                            if envelope.to == PeerId::Node(self.node.node().clone()) {
                                let out = self.node.handle(envelope)?;
                                queue.extend(out);
                            } else {
                                self.peer.send(&envelope).await?;
                            }
                        }
                    }
                    self.maybe_send_started().await?;
                }
                Some(Ok(None)) => break,
                Some(Err(error)) => return Err(error.into()),
                None => self.maybe_send_started().await?,
            }

            let effects = self.node.take_effects();
            if !effects.is_empty() {
                on_effects(&effects)?;
            }
        }
        Ok(())
    }

    async fn handle_lifecycle(&mut self, frame: &Frame) -> Result<bool, DistError> {
        match frame {
            Frame::Prepare { epoch, revision } => {
                if let Err(error) = self.lifecycle.begin_prepare(*epoch, *revision) {
                    self.lifecycle_error(LifecycleStage::Prepare, error.to_string())
                        .await?;
                    return Ok(true);
                }
                match self.lifecycle_handler.prepare(*epoch, *revision) {
                    Ok(clock) => {
                        self.lifecycle.mark_prepared()?;
                        self.send_lifecycle(Frame::Prepared {
                            epoch: *epoch,
                            revision: *revision,
                            clock,
                        })
                        .await?;
                    }
                    Err(error) => {
                        self.lifecycle_error(LifecycleStage::Prepare, error).await?;
                    }
                }
                Ok(true)
            }
            Frame::Arm { epoch } => {
                if let Err(error) = self.lifecycle.begin_arm() {
                    self.lifecycle_error(LifecycleStage::Arm, error.to_string())
                        .await?;
                    return Ok(true);
                }
                match self.lifecycle_handler.arm(*epoch) {
                    Ok(clock) => {
                        self.lifecycle.mark_armed()?;
                        self.send_lifecycle(Frame::Armed {
                            epoch: *epoch,
                            clock,
                        })
                        .await?;
                    }
                    Err(error) => {
                        self.lifecycle_error(LifecycleStage::Arm, error).await?;
                    }
                }
                Ok(true)
            }
            Frame::Start { epoch, at_show_ns } => {
                if let Err(error) = self.lifecycle.begin_start() {
                    self.lifecycle_error(LifecycleStage::Start, error.to_string())
                        .await?;
                    return Ok(true);
                }
                match self.lifecycle_handler.schedule_start(*epoch, *at_show_ns) {
                    Ok(schedule) => {
                        self.start_report = None;
                        let delay_ns = schedule
                            .local_deadline_ns
                            .saturating_sub(schedule.local_now_ns)
                            .max(0);
                        self.start_deadline =
                            Some(TokioInstant::now() + StdDuration::from_nanos(delay_ns as u64));
                    }
                    Err(error) => {
                        self.lifecycle_error(LifecycleStage::Start, error).await?;
                    }
                }
                Ok(true)
            }
            Frame::Stop { epoch, reason } => {
                self.start_deadline = None;
                self.lifecycle_handler
                    .stop(reason)
                    .map_err(DistError::Protocol)?;
                self.lifecycle.stop()?;
                self.send_lifecycle(Frame::Stopped { epoch: *epoch })
                    .await?;
                Ok(true)
            }
            Frame::Prepared { .. }
            | Frame::Armed { .. }
            | Frame::Started { .. }
            | Frame::Stopped { .. }
            | Frame::LifecycleError { .. } => {
                self.lifecycle_error(
                    LifecycleStage::Prepare,
                    "node received a lifecycle acknowledgement".to_owned(),
                )
                .await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn maybe_send_started(&mut self) -> Result<(), DistError> {
        let Some(deadline) = self.start_deadline else {
            return Ok(());
        };
        if TokioInstant::now() < deadline {
            return Ok(());
        }
        let Some(report) = self.lifecycle_handler.start_due() else {
            self.start_deadline = Some(TokioInstant::now() + StdDuration::from_millis(1));
            return Ok(());
        };
        self.lifecycle.mark_running()?;
        self.start_deadline = None;
        self.start_report = Some(report);
        self.send_lifecycle(Frame::Started {
            epoch: self.lifecycle.epoch(),
            requested_show_ns: report.requested_show_ns,
            actual_show_ns: report.actual_show_ns,
            local_ns: report.local_ns,
            uncertainty_ns: report.uncertainty_ns,
            clock: self.lifecycle_handler.clock_report(),
        })
        .await
    }

    async fn lifecycle_error(
        &mut self,
        stage: LifecycleStage,
        reason: String,
    ) -> Result<(), DistError> {
        self.lifecycle.fail();
        self.send_lifecycle(Frame::LifecycleError {
            epoch: self.lifecycle.epoch(),
            stage,
            reason,
        })
        .await
    }

    async fn send_lifecycle(&mut self, frame: Frame) -> Result<(), DistError> {
        self.peer
            .send(&Envelope::new(
                PeerId::Node(self.node.node().clone()),
                PeerId::Coordinator,
                frame,
            ))
            .await?;
        Ok(())
    }

    pub fn close(&self) {
        self.peer.close();
    }
}
