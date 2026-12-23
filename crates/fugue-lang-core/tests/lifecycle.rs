//! Lifecycle state transitions and report shapes.

use fugue_lang_core::clock::{ClockService, SyntheticClock};
use fugue_lang_core::dist::{
    ClockedLifecycle, DeploymentStartReport, LifecycleError, LifecycleHandler, LifecycleState,
    LifecycleStateMachine, NoopLifecycle, StartReport,
};
use fugue_lang_core::ir::Epoch;
use std::sync::Arc;

#[test]
fn lifecycle_transitions_are_ordered() {
    let mut machine = LifecycleStateMachine::new(Epoch(0), 7);
    assert_eq!(machine.state(), LifecycleState::Idle);
    machine.begin_prepare(Epoch(0), 7).unwrap();
    assert_eq!(machine.state(), LifecycleState::Preparing);
    assert!(matches!(
        machine.begin_arm(),
        Err(LifecycleError::InvalidState { .. })
    ));
    machine.mark_prepared().unwrap();
    machine.begin_arm().unwrap();
    machine.mark_armed().unwrap();
    machine.begin_start().unwrap();
    machine.mark_running().unwrap();
    machine.stop().unwrap();
    assert_eq!(machine.state(), LifecycleState::Stopped);
}

#[test]
fn wrong_epoch_or_revision_is_refused() {
    let mut machine = LifecycleStateMachine::new(Epoch(2), 7);
    assert!(matches!(
        machine.begin_prepare(Epoch(1), 7),
        Err(LifecycleError::WrongEpoch { .. })
    ));
    assert!(matches!(
        machine.begin_prepare(Epoch(2), 8),
        Err(LifecycleError::WrongRevision { .. })
    ));
    machine.begin_prepare(Epoch(2), 7).unwrap();
}

#[test]
fn noop_and_clocked_handlers_produce_start_reports() {
    let mut noop = NoopLifecycle::default();
    noop.prepare(Epoch(0), 0).unwrap();
    noop.arm(Epoch(0)).unwrap();
    noop.schedule_start(Epoch(0), 1_000).unwrap();
    assert_eq!(
        noop.start_due(),
        Some(StartReport {
            requested_show_ns: 1_000,
            actual_show_ns: 1_000,
            local_ns: 0,
            late_ns: 0,
            uncertainty_ns: 0,
        })
    );

    let show = SyntheticClock::new(1_000);
    let local = SyntheticClock::new(0);
    let mut clocked = ClockedLifecycle::new(ClockService::new(
        Arc::new(show.clone()),
        Arc::new(local.clone()),
    ));
    clocked.prepare(Epoch(0), 0).unwrap();
    clocked.arm(Epoch(0)).unwrap();
    clocked.schedule_start(Epoch(0), 100_000_000).unwrap();
    assert!(clocked.start_due().is_none());
    show.advance_by(100_000_000);
    local.advance_by(100_000_000);
    let report = clocked.start_due().unwrap();
    assert!(report.late_ns >= 0);
}

#[test]
fn timing_reports_aggregate_lateness_and_uncertainty() {
    let local = StartReport {
        requested_show_ns: 10,
        actual_show_ns: 12,
        local_ns: 100,
        late_ns: 2,
        uncertainty_ns: 3,
    };
    let remote = StartReport {
        requested_show_ns: 10,
        actual_show_ns: 14,
        local_ns: 200,
        late_ns: 4,
        uncertainty_ns: 5,
    };
    let report = DeploymentStartReport {
        local,
        remote,
        skew_ns: 2,
    };
    assert_eq!(report.max_uncertainty_ns(), 5);
    assert_eq!(report.max_late_ns(), 4);
}
