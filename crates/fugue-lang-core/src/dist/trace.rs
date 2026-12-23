//! Deterministic scenario traces for the two-node memory harness.
//!
//! A [`SimTrace`] records the commands and fault-script changes that drove a
//! run, not the individual wire frames. Replaying it creates a fresh [`Sim`]
//! over the same deterministic memory link; because the link, tag assignment
//! and fault script are deterministic, both node histories and commit lists
//! must match. This is the distributed counterpart to the local `Trace` in
//! `fugue-runtime`.

use crate::ir::{Duration, Endpoint, NodeName, Value};
use crate::sdk::Registry;

use crate::dist::error::DistError;
use crate::dist::link::Overflow;
use crate::dist::plan::DeploymentPlan;
use crate::dist::protocol::PeerId;
use crate::dist::sim::Sim;

#[derive(Clone, Debug, PartialEq)]
pub enum SimStep {
    Start,
    Submit {
        at: Duration,
        writes: Vec<(Endpoint, Value)>,
    },
    /// Dispatch a transaction without pumping; used with partition/heal.
    SubmitQuiet {
        at: Duration,
        writes: Vec<(Endpoint, Value)>,
    },
    Run,
    AdvanceTo(i64),
    Duplicate(bool),
    Delay(Duration),
    ReorderEvery(u64),
    DropAll(bool),
    Partition(NodeName),
    Heal(NodeName),
    Capacity(usize),
    Overflow(Overflow),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimTrace {
    pub plan: DeploymentPlan,
    pub steps: Vec<SimStep>,
}

impl SimTrace {
    pub fn new(plan: &DeploymentPlan) -> Self {
        Self {
            plan: plan.clone(),
            steps: Vec::new(),
        }
    }

    pub fn push(&mut self, step: SimStep) -> &mut Self {
        self.steps.push(step);
        self
    }

    /// Replay the scenario into a fresh in-process deployment.
    pub fn run(&self, registry: &Registry) -> Result<Sim, DistError> {
        let mut sim = Sim::new(&self.plan, registry)?;
        for step in &self.steps {
            match step {
                SimStep::Start => sim.start()?,
                SimStep::Submit { at, writes } => sim.submit(*at, writes.clone())?,
                SimStep::SubmitQuiet { at, writes } => sim.submit_quiet(*at, writes.clone())?,
                SimStep::Run => sim.run()?,
                SimStep::AdvanceTo(at) => sim.network().advance_to(*at),
                SimStep::Duplicate(on) => sim.network().set_duplicate(*on),
                SimStep::Delay(delay) => sim.network().set_delay(*delay),
                SimStep::ReorderEvery(every) => sim.network().set_reorder_every(*every),
                SimStep::DropAll(on) => sim.network().set_drop_all(*on),
                SimStep::Partition(node) => sim.network().partition(PeerId::Node(node.clone())),
                SimStep::Heal(node) => sim.network().heal(PeerId::Node(node.clone())),
                SimStep::Capacity(capacity) => sim.network().set_capacity(*capacity),
                SimStep::Overflow(policy) => sim.network().set_overflow(*policy),
            }
        }
        Ok(sim)
    }
}
