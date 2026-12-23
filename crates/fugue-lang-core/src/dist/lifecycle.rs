//! Deployment lifecycle: prepare, arm, start and stop.
//!
//! Lifecycle is layered on top of tag sequencing. A node's lifecycle handler
//! owns resources (for example a prepared audio player); the host protocol
//! only carries acknowledgements, clock health and timing reports.

use crate::clock::{ClockHealth, ClockService};
use crate::ir::Epoch;

use crate::dist::protocol::ClockReport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleState {
    Idle,
    Preparing,
    Prepared,
    Arming,
    Armed,
    Starting,
    Running,
    Stopped,
    Faulted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartSchedule {
    pub requested_show_ns: i64,
    pub local_deadline_ns: i64,
    pub local_now_ns: i64,
    pub lead_ns: i64,
    pub uncertainty_ns: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialStartReport {
    pub local: StartReport,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeploymentStartReport {
    pub local: StartReport,
    pub remote: StartReport,
    pub skew_ns: i64,
}

impl DeploymentStartReport {
    pub fn max_uncertainty_ns(&self) -> i64 {
        self.local.uncertainty_ns.max(self.remote.uncertainty_ns)
    }

    pub fn max_late_ns(&self) -> i64 {
        self.local.late_ns.max(self.remote.late_ns)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartReport {
    pub requested_show_ns: i64,
    pub actual_show_ns: i64,
    pub local_ns: i64,
    pub late_ns: i64,
    pub uncertainty_ns: i64,
}

pub trait LifecycleHandler: Send {
    fn prepare(&mut self, epoch: Epoch, revision: u64) -> Result<ClockReport, String>;
    fn arm(&mut self, epoch: Epoch) -> Result<ClockReport, String>;
    fn schedule_start(&mut self, epoch: Epoch, at_show_ns: i64) -> Result<StartSchedule, String>;
    fn start_due(&mut self) -> Option<StartReport>;
    fn stop(&mut self, reason: &str) -> Result<(), String>;

    fn clock_report(&self) -> ClockReport {
        ClockReport::healthy()
    }
}

/// Default handler for lifecycle tests and for deployments without media.
#[derive(Clone, Debug, Default)]
pub struct NoopLifecycle {
    scheduled: Option<i64>,
}

impl LifecycleHandler for NoopLifecycle {
    fn prepare(&mut self, _epoch: Epoch, _revision: u64) -> Result<ClockReport, String> {
        Ok(ClockReport::healthy())
    }

    fn arm(&mut self, _epoch: Epoch) -> Result<ClockReport, String> {
        Ok(ClockReport::healthy())
    }

    fn schedule_start(&mut self, _epoch: Epoch, at_show_ns: i64) -> Result<StartSchedule, String> {
        self.scheduled = Some(at_show_ns);
        Ok(StartSchedule {
            requested_show_ns: at_show_ns,
            local_deadline_ns: 0,
            local_now_ns: 0,
            lead_ns: 0,
            uncertainty_ns: 0,
        })
    }

    fn start_due(&mut self) -> Option<StartReport> {
        let requested = self.scheduled.take()?;
        Some(StartReport {
            requested_show_ns: requested,
            actual_show_ns: requested,
            local_ns: 0,
            late_ns: 0,
            uncertainty_ns: 0,
        })
    }

    fn stop(&mut self, _reason: &str) -> Result<(), String> {
        self.scheduled = None;
        Ok(())
    }
}

/// A helper handler backed by a clock service. It is useful for tests and as a
/// base for host-specific implementations.
pub struct ClockedLifecycle {
    clock: ClockService,
    scheduled: Option<StartSchedule>,
}

impl ClockedLifecycle {
    pub fn new(clock: ClockService) -> Self {
        Self {
            clock,
            scheduled: None,
        }
    }

    pub fn clock(&self) -> &ClockService {
        &self.clock
    }

    pub fn clock_mut(&mut self) -> &mut ClockService {
        &mut self.clock
    }
}

impl LifecycleHandler for ClockedLifecycle {
    fn prepare(&mut self, _epoch: Epoch, _revision: u64) -> Result<ClockReport, String> {
        let snapshot = self.clock.sample();
        Ok(ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        })
    }

    fn arm(&mut self, _epoch: Epoch) -> Result<ClockReport, String> {
        let snapshot = self.clock.sample();
        if snapshot.health == ClockHealth::Invalid {
            return Err("clock mapping is invalid".to_owned());
        }
        Ok(ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        })
    }

    fn schedule_start(&mut self, _epoch: Epoch, at_show_ns: i64) -> Result<StartSchedule, String> {
        let admission = self
            .clock
            .admit(at_show_ns, crate::clock::LeadBudget::default())
            .map_err(|error| error.to_string())?;
        let schedule = StartSchedule {
            requested_show_ns: admission.at_show_ns,
            local_deadline_ns: admission.local_deadline_ns,
            local_now_ns: self.clock.now_local_ns(),
            lead_ns: admission.lead_ns,
            uncertainty_ns: admission.uncertainty_ns,
        };
        self.scheduled = Some(schedule);
        Ok(schedule)
    }

    fn start_due(&mut self) -> Option<StartReport> {
        let scheduled = self.scheduled?;
        let now_show = self.clock.now_show_ns();
        if now_show < scheduled.requested_show_ns {
            return None;
        }
        self.scheduled = None;
        Some(StartReport {
            requested_show_ns: scheduled.requested_show_ns,
            actual_show_ns: now_show,
            local_ns: self.clock.now_local_ns(),
            late_ns: now_show.saturating_sub(scheduled.requested_show_ns),
            uncertainty_ns: scheduled.uncertainty_ns,
        })
    }

    fn stop(&mut self, _reason: &str) -> Result<(), String> {
        self.scheduled = None;
        Ok(())
    }

    fn clock_report(&self) -> ClockReport {
        let snapshot = self.clock.snapshot();
        ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LifecycleError {
    InvalidState {
        expected: LifecycleState,
        found: LifecycleState,
    },
    WrongEpoch {
        expected: Epoch,
        found: Epoch,
    },
    WrongRevision {
        expected: u64,
        found: u64,
    },
}

impl std::fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LifecycleError::InvalidState { expected, found } => {
                write!(f, "lifecycle is {found:?}; expected {expected:?}")
            }
            LifecycleError::WrongEpoch { expected, found } => {
                write!(f, "lifecycle epoch is {found}; expected {expected}")
            }
            LifecycleError::WrongRevision { expected, found } => {
                write!(f, "lifecycle revision is {found}; expected {expected}")
            }
        }
    }
}

impl std::error::Error for LifecycleError {}

/// Pure lifecycle transition checker shared by the coordinator and node hosts.
#[derive(Clone, Debug)]
pub struct LifecycleStateMachine {
    state: LifecycleState,
    epoch: Epoch,
    revision: u64,
}

impl LifecycleStateMachine {
    pub fn new(epoch: Epoch, revision: u64) -> Self {
        Self {
            state: LifecycleState::Idle,
            epoch,
            revision,
        }
    }

    pub fn state(&self) -> LifecycleState {
        self.state
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn begin_prepare(&mut self, epoch: Epoch, revision: u64) -> Result<(), LifecycleError> {
        if epoch != self.epoch {
            return Err(LifecycleError::WrongEpoch {
                expected: self.epoch,
                found: epoch,
            });
        }
        if revision != self.revision {
            return Err(LifecycleError::WrongRevision {
                expected: self.revision,
                found: revision,
            });
        }
        self.expect(LifecycleState::Idle)?;
        self.state = LifecycleState::Preparing;
        Ok(())
    }

    pub fn mark_prepared(&mut self) -> Result<(), LifecycleError> {
        self.expect(LifecycleState::Preparing)?;
        self.state = LifecycleState::Prepared;
        Ok(())
    }

    pub fn begin_arm(&mut self) -> Result<(), LifecycleError> {
        self.expect(LifecycleState::Prepared)?;
        self.state = LifecycleState::Arming;
        Ok(())
    }

    pub fn mark_armed(&mut self) -> Result<(), LifecycleError> {
        self.expect(LifecycleState::Arming)?;
        self.state = LifecycleState::Armed;
        Ok(())
    }

    pub fn begin_start(&mut self) -> Result<(), LifecycleError> {
        self.expect(LifecycleState::Armed)?;
        self.state = LifecycleState::Starting;
        Ok(())
    }

    pub fn mark_running(&mut self) -> Result<(), LifecycleError> {
        self.expect(LifecycleState::Starting)?;
        self.state = LifecycleState::Running;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), LifecycleError> {
        if self.state == LifecycleState::Stopped || self.state == LifecycleState::Faulted {
            return Ok(());
        }
        self.state = LifecycleState::Stopped;
        Ok(())
    }

    pub fn fail(&mut self) {
        self.state = LifecycleState::Faulted;
    }

    fn expect(&self, expected: LifecycleState) -> Result<(), LifecycleError> {
        if self.state == expected {
            Ok(())
        } else {
            Err(LifecycleError::InvalidState {
                expected,
                found: self.state,
            })
        }
    }
}
