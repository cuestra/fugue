//! Clock mapping, drift/step detection and admission checks.

use std::sync::Arc;

use fugue_lang_core::clock::{
    Admission, ClockDomain, ClockError, ClockHealth, ClockService, ClockSource, LeadBudget,
    MonotonicClock, SyntheticClock, SystemShowClock,
};
use fugue_lang_core::ir::Duration;

#[test]
fn a_synthetic_mapping_round_trips_show_and_local_time() {
    let show = SyntheticClock::new(1_000_000_000);
    let local = SyntheticClock::new(10_000_000);
    let mut service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()));

    let snapshot = service.sample();
    assert_eq!(snapshot.health, ClockHealth::Healthy);
    assert_eq!(snapshot.show_ns, 1_000_000_000);
    assert_eq!(snapshot.local_ns, 10_000_000);

    show.advance_by(50_000_000);
    local.advance_by(50_000_000);
    assert_eq!(service.local_for_show(1_050_000_000).unwrap(), 60_000_000);
    assert_eq!(service.show_for_local(60_000_000).unwrap(), 1_050_000_000);
}

#[test]
fn a_clock_step_invalidates_the_mapping_until_reanchor() {
    let show = SyntheticClock::new(0);
    let local = SyntheticClock::new(0);
    let mut service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()));
    service.sample();
    assert_eq!(service.health(), ClockHealth::Healthy);

    show.step_by(10_000_000);
    let snapshot = service.sample();
    assert_eq!(snapshot.health, ClockHealth::Invalid);
    assert!(matches!(
        service.local_for_show(1_000_000),
        Err(ClockError::InvalidMapping(_))
    ));
    assert!(service.admit(10_000_000, LeadBudget::default()).is_err());

    service.reanchor();
    assert_eq!(service.health(), ClockHealth::Healthy);
    assert!(service.local_for_show(1_000_000).is_ok());
}

#[test]
fn drift_degrades_the_mapping_and_uncertainty_grows() {
    let show = SyntheticClock::new(0);
    let local = SyntheticClock::new(0);
    show.set_drift_ppm(5_000);
    let mut service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()))
        .with_tolerance_ns(5_000_000);

    show.advance_by(1_000_000_000);
    local.advance_by(1_000_000_000);
    let snapshot = service.sample();
    assert_eq!(snapshot.health, ClockHealth::Degraded);
    assert!(snapshot.uncertainty_ns > 0);
}

#[test]
fn lead_budget_admits_and_rejects_scheduled_starts() {
    let show = SyntheticClock::new(1_000_000_000);
    let local = SyntheticClock::new(0);
    let service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()));

    let too_late = service.admit(
        1_010_000_000,
        LeadBudget {
            delivery_ns: 5_000_000,
            preparation_ns: 5_000_000,
            clock_uncertainty_ns: 0,
            scheduling_ns: 2_000_000,
        },
    );
    assert!(matches!(too_late, Err(ClockError::LeadTooShort { .. })));

    let admission = service
        .admit(
            1_100_000_000,
            LeadBudget {
                delivery_ns: 5_000_000,
                preparation_ns: 5_000_000,
                clock_uncertainty_ns: 0,
                scheduling_ns: 2_000_000,
            },
        )
        .unwrap();
    assert_eq!(admission.at_show_ns, 1_100_000_000);
    assert_eq!(admission.local_deadline_ns, 100_000_000);
}

#[test]
fn a_source_health_failure_propagates() {
    let show = SyntheticClock::new(0);
    let local = SyntheticClock::new(0);
    let mut service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()));
    show.invalidate();
    assert_eq!(service.sample().health, ClockHealth::Invalid);
}

#[test]
fn real_adapters_are_non_decreasing_and_domains_copy_declarations() {
    let system = SystemShowClock::new();
    let a = system.now_ns();
    let b = system.now_ns();
    assert!(b >= a);
    let monotonic = MonotonicClock::new();
    let x = monotonic.now_ns();
    let y = monotonic.now_ns();
    assert!(y >= x);

    let decl = fugue_lang_core::ir::ClockDecl {
        id: fugue_lang_core::ir::ClockId::new("show"),
        kind: "show".to_owned(),
        period: Some(Duration::from_millis(20)),
        domain: None,
    };
    let domain = ClockDomain::from(&decl);
    assert_eq!(domain.kind, "show");
    assert_eq!(domain.period, Some(Duration::from_millis(20)));
}

#[test]
fn admission_carries_uncertainty_and_lead() {
    let show = SyntheticClock::new(0);
    let local = SyntheticClock::new(0);
    let service = ClockService::new(Arc::new(show), Arc::new(local));
    let admission = service
        .admit(
            100_000_000,
            LeadBudget {
                delivery_ns: 1,
                preparation_ns: 1,
                clock_uncertainty_ns: 1,
                scheduling_ns: 1,
            },
        )
        .unwrap();
    let Admission {
        lead_ns,
        uncertainty_ns,
        ..
    } = admission;
    assert!(lead_ns >= 100_000_000);
    assert!(uncertainty_ns >= 0);
}
