//! Clock domains, show/local mapping and scheduled-start admission.
//!
//! The control executor stays deterministic and free of wall-clock sleeps. A
//! `ClockService` maps a shared show timeline onto a node's local monotonic
//! clock, reports uncertainty and health, and rejects starts outside the lead
//! budget. `SyntheticClock` makes every clock rule deterministic in tests.
//!
//! No PTP or clock daemon is implemented here. `SystemShowClock` and
//! `MonotonicClock` are development adapters; a later adapter can implement
//! `ClockSource` without changing the service.

use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::ir::{ClockDecl, ClockId, Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockHealth {
    Healthy,
    Degraded,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockDomain {
    pub id: ClockId,
    pub kind: String,
    pub period: Option<Duration>,
    pub domain: Option<String>,
}

impl From<&ClockDecl> for ClockDomain {
    fn from(decl: &ClockDecl) -> Self {
        Self {
            id: decl.id.clone(),
            kind: decl.kind.clone(),
            period: decl.period,
            domain: decl.domain.clone(),
        }
    }
}

pub trait ClockSource: Send + Sync {
    fn now_ns(&self) -> i64;
    fn uncertainty_ns(&self) -> i64;
    fn health(&self) -> ClockHealth {
        ClockHealth::Healthy
    }
}

/// Local monotonic clock. Its zero is process-local and must not be compared
/// directly with another process's zero.
#[derive(Clone, Debug)]
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }

    pub fn elapsed_ns(&self) -> i64 {
        self.origin.elapsed().as_nanos().min(i64::MAX as u128) as i64
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockSource for MonotonicClock {
    fn now_ns(&self) -> i64 {
        self.elapsed_ns()
    }

    fn uncertainty_ns(&self) -> i64 {
        0
    }
}

/// System wall clock. This is a same-host development baseline, not a claim of
/// cross-machine synchronization.
#[derive(Clone, Debug, Default)]
pub struct SystemShowClock;

impl SystemShowClock {
    pub fn new() -> Self {
        Self
    }
}

impl ClockSource for SystemShowClock {
    fn now_ns(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0)
    }

    fn uncertainty_ns(&self) -> i64 {
        1_000_000
    }
}

#[derive(Debug)]
struct SyntheticState {
    now_ns: i64,
    uncertainty_ns: i64,
    drift_ppm: i64,
    jitter_ns: i64,
    seed: u64,
    health: ClockHealth,
}

/// Deterministic clock for tests: advance, drift, jitter, step and invalidate.
#[derive(Clone, Debug)]
pub struct SyntheticClock {
    state: Arc<Mutex<SyntheticState>>,
}

impl SyntheticClock {
    pub fn new(now_ns: i64) -> Self {
        Self {
            state: Arc::new(Mutex::new(SyntheticState {
                now_ns,
                uncertainty_ns: 0,
                drift_ppm: 0,
                jitter_ns: 0,
                seed: 0x9e37_79b9_7f4a_7c15,
                health: ClockHealth::Healthy,
            })),
        }
    }

    pub fn with_uncertainty(self, uncertainty_ns: i64) -> Self {
        self.state
            .lock()
            .expect("synthetic clock lock")
            .uncertainty_ns = uncertainty_ns.max(0);
        self
    }

    pub fn set_drift_ppm(&self, drift_ppm: i64) {
        self.state.lock().expect("synthetic clock lock").drift_ppm = drift_ppm;
    }

    pub fn set_jitter_ns(&self, jitter_ns: i64) {
        self.state.lock().expect("synthetic clock lock").jitter_ns = jitter_ns.max(0);
    }

    pub fn advance_by(&self, real_ns: i64) {
        let mut state = self.state.lock().expect("synthetic clock lock");
        let drift = real_ns.saturating_mul(state.drift_ppm) / 1_000_000;
        let mut jitter = 0;
        if state.jitter_ns > 0 {
            state.seed = state
                .seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let span = state.jitter_ns.saturating_mul(2).saturating_add(1);
            jitter = (state.seed % span as u64) as i64 - state.jitter_ns;
        }
        state.now_ns = state
            .now_ns
            .saturating_add(real_ns)
            .saturating_add(drift)
            .saturating_add(jitter);
    }

    pub fn step_by(&self, delta_ns: i64) {
        let mut state = self.state.lock().expect("synthetic clock lock");
        state.now_ns = state.now_ns.saturating_add(delta_ns);
    }

    pub fn invalidate(&self) {
        self.state.lock().expect("synthetic clock lock").health = ClockHealth::Invalid;
    }
}

impl ClockSource for SyntheticClock {
    fn now_ns(&self) -> i64 {
        self.state.lock().expect("synthetic clock lock").now_ns
    }

    fn uncertainty_ns(&self) -> i64 {
        self.state
            .lock()
            .expect("synthetic clock lock")
            .uncertainty_ns
    }

    fn health(&self) -> ClockHealth {
        self.state.lock().expect("synthetic clock lock").health
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockSnapshot {
    pub show_ns: i64,
    pub local_ns: i64,
    pub offset_ns: i64,
    pub uncertainty_ns: i64,
    pub health: ClockHealth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeadBudget {
    pub delivery_ns: i64,
    pub preparation_ns: i64,
    pub clock_uncertainty_ns: i64,
    pub scheduling_ns: i64,
}

impl Default for LeadBudget {
    fn default() -> Self {
        Self {
            delivery_ns: 5_000_000,
            preparation_ns: 10_000_000,
            clock_uncertainty_ns: 0,
            scheduling_ns: 2_000_000,
        }
    }
}

impl LeadBudget {
    pub fn total_ns(self) -> i64 {
        self.delivery_ns
            .saturating_add(self.preparation_ns)
            .saturating_add(self.clock_uncertainty_ns)
            .saturating_add(self.scheduling_ns)
            .max(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admission {
    pub at_show_ns: i64,
    pub local_deadline_ns: i64,
    pub lead_ns: i64,
    pub uncertainty_ns: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClockError {
    InvalidClock(String),
    InvalidMapping(String),
    ClockStep {
        predicted_ns: i64,
        observed_ns: i64,
        tolerance_ns: i64,
    },
    LeadTooShort {
        requested_ns: i64,
        now_ns: i64,
        required_ns: i64,
    },
}

impl std::fmt::Display for ClockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClockError::InvalidClock(message) => write!(f, "invalid clock: {message}"),
            ClockError::InvalidMapping(message) => write!(f, "invalid clock mapping: {message}"),
            ClockError::ClockStep {
                predicted_ns,
                observed_ns,
                tolerance_ns,
            } => write!(
                f,
                "clock step: predicted {predicted_ns}ns, observed {observed_ns}ns, tolerance {tolerance_ns}ns"
            ),
            ClockError::LeadTooShort {
                requested_ns,
                now_ns,
                required_ns,
            } => write!(
                f,
                "start at {requested_ns}ns is too late: now {now_ns}ns, need {required_ns}ns of lead"
            ),
        }
    }
}

impl std::error::Error for ClockError {}

pub struct ClockService {
    show: Arc<dyn ClockSource>,
    local: Arc<dyn ClockSource>,
    anchor_show_ns: i64,
    anchor_local_ns: i64,
    uncertainty_ns: i64,
    tolerance_ns: i64,
    health: ClockHealth,
}

impl ClockService {
    pub fn new(show: Arc<dyn ClockSource>, local: Arc<dyn ClockSource>) -> Self {
        let anchor_show_ns = show.now_ns();
        let anchor_local_ns = local.now_ns();
        let uncertainty_ns = show
            .uncertainty_ns()
            .saturating_add(local.uncertainty_ns())
            .max(0);
        let tolerance_ns = uncertainty_ns.saturating_mul(4).saturating_add(1_000_000);
        Self {
            show,
            local,
            anchor_show_ns,
            anchor_local_ns,
            uncertainty_ns,
            tolerance_ns,
            health: ClockHealth::Healthy,
        }
    }

    pub fn with_tolerance_ns(mut self, tolerance_ns: i64) -> Self {
        self.tolerance_ns = tolerance_ns.max(1);
        self
    }

    pub fn health(&self) -> ClockHealth {
        self.health
    }

    pub fn uncertainty_ns(&self) -> i64 {
        self.uncertainty_ns
    }

    pub fn now_show_ns(&self) -> i64 {
        self.show.now_ns()
    }

    pub fn now_local_ns(&self) -> i64 {
        self.local.now_ns()
    }

    pub fn snapshot(&self) -> ClockSnapshot {
        let show_ns = self.show.now_ns();
        let local_ns = self.local.now_ns();
        ClockSnapshot {
            show_ns,
            local_ns,
            offset_ns: show_ns.saturating_sub(local_ns),
            uncertainty_ns: self.uncertainty_ns,
            health: self.health,
        }
    }

    /// Sample both sources. A disagreement beyond the tolerance is a clock
    /// step, not a quiet correction: the mapping becomes invalid.
    pub fn sample(&mut self) -> ClockSnapshot {
        let show_ns = self.show.now_ns();
        let local_ns = self.local.now_ns();
        if self.health != ClockHealth::Invalid {
            let predicted = self
                .anchor_show_ns
                .saturating_add(local_ns.saturating_sub(self.anchor_local_ns));
            let error = show_ns.saturating_sub(predicted).abs();
            if error > self.tolerance_ns {
                self.health = ClockHealth::Invalid;
            } else {
                let source_health = self.show.health();
                let local_health = self.local.health();
                self.health = if source_health == ClockHealth::Invalid
                    || local_health == ClockHealth::Invalid
                {
                    ClockHealth::Invalid
                } else if source_health == ClockHealth::Degraded
                    || local_health == ClockHealth::Degraded
                    || error > self.tolerance_ns / 2
                {
                    ClockHealth::Degraded
                } else {
                    ClockHealth::Healthy
                };
                self.uncertainty_ns = self.uncertainty_ns.max(error).max(
                    self.show
                        .uncertainty_ns()
                        .saturating_add(self.local.uncertainty_ns()),
                );
            }
        }
        ClockSnapshot {
            show_ns,
            local_ns,
            offset_ns: show_ns.saturating_sub(local_ns),
            uncertainty_ns: self.uncertainty_ns,
            health: self.health,
        }
    }

    pub fn local_for_show(&self, show_ns: i64) -> Result<i64, ClockError> {
        if self.health == ClockHealth::Invalid {
            return Err(ClockError::InvalidMapping(
                "the show/local mapping is invalid; re-arm is required".to_owned(),
            ));
        }
        let now_show = self.show.now_ns();
        let now_local = self.local.now_ns();
        Ok(now_local.saturating_add(show_ns.saturating_sub(now_show)))
    }

    pub fn show_for_local(&self, local_ns: i64) -> Result<i64, ClockError> {
        if self.health == ClockHealth::Invalid {
            return Err(ClockError::InvalidMapping(
                "the show/local mapping is invalid; re-arm is required".to_owned(),
            ));
        }
        let now_show = self.show.now_ns();
        let now_local = self.local.now_ns();
        Ok(now_show.saturating_add(local_ns.saturating_sub(now_local)))
    }

    pub fn admit(&self, at_show_ns: i64, budget: LeadBudget) -> Result<Admission, ClockError> {
        if self.health == ClockHealth::Invalid {
            return Err(ClockError::InvalidMapping(
                "the show/local mapping is invalid; re-arm is required".to_owned(),
            ));
        }
        let now_ns = self.show.now_ns();
        let lead_ns = at_show_ns.saturating_sub(now_ns);
        let required_ns = budget
            .total_ns()
            .saturating_add(self.uncertainty_ns)
            .saturating_add(budget.clock_uncertainty_ns)
            .max(0);
        if lead_ns < required_ns {
            return Err(ClockError::LeadTooShort {
                requested_ns: at_show_ns,
                now_ns,
                required_ns,
            });
        }
        Ok(Admission {
            at_show_ns,
            local_deadline_ns: self.local_for_show(at_show_ns)?,
            lead_ns,
            uncertainty_ns: self.uncertainty_ns,
        })
    }

    /// Explicitly discard a mapping. A caller must build/arm a new service.
    pub fn invalidate(&mut self) {
        self.health = ClockHealth::Invalid;
    }

    /// Re-anchor a mapping after an explicit re-arm decision.
    pub fn reanchor(&mut self) {
        self.anchor_show_ns = self.show.now_ns();
        self.anchor_local_ns = self.local.now_ns();
        self.health = ClockHealth::Healthy;
        self.uncertainty_ns = self
            .show
            .uncertainty_ns()
            .saturating_add(self.local.uncertainty_ns())
            .max(0);
    }
}
