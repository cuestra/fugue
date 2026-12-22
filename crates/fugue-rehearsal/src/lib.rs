//! Rehearsal entry presets and live reconciliation reports.
//!
//! Restoration is state-only. It never re-executes stored actions or physical
//! effects; live reconciliation reports differences for an operator to approve.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct SignalValue {
    pub port: String,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EntryPreset {
    pub id: String,
    pub production: String,
    pub production_version: String,
    pub venue: String,
    pub venue_version: String,
    pub cue: String,
    pub timeline_ns: f64,
    pub signals: Vec<SignalValue>,
    pub virtual_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RehearsalDiagnostic {
    pub code: &'static str,
    pub message: String,
}

fn diagnostic(code: &'static str, message: impl Into<String>) -> RehearsalDiagnostic {
    RehearsalDiagnostic {
        code,
        message: message.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct VirtualState {
    pub preset: String,
    pub cue: String,
    pub timeline_ns: f64,
    pub signals: BTreeMap<String, f64>,
}

pub fn compatibility(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
) -> Result<(), Vec<RehearsalDiagnostic>> {
    let mut diagnostics = Vec::new();
    if preset.production != production || preset.production_version != production_version {
        diagnostics.push(diagnostic(
            "E_REHEARSAL_PRODUCTION",
            format!(
                "preset `{}` targets production `{}` version `{}`, not `{production}` version `{production_version}`",
                preset.id, preset.production, preset.production_version
            ),
        ));
    }
    if preset.venue != venue || preset.venue_version != venue_version {
        diagnostics.push(diagnostic(
            "E_REHEARSAL_VENUE",
            format!(
                "preset `{}` targets venue `{}` version `{}`, not `{venue}` version `{venue_version}`",
                preset.id, preset.venue, preset.venue_version
            ),
        ));
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics)
    }
}

/// Restore a preset into virtual state. No action or physical command is
/// replayed. Live presets require an explicit reconciliation boundary.
pub fn restore_virtual(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
) -> Result<VirtualState, Vec<RehearsalDiagnostic>> {
    compatibility(preset, production, production_version, venue, venue_version)?;
    if !preset.virtual_only {
        return Err(vec![diagnostic(
            "E_REHEARSAL_LIVE_PRESET",
            format!(
                "preset `{}` is not virtual-only; use live reconciliation",
                preset.id
            ),
        )]);
    }
    let signals = preset
        .signals
        .iter()
        .map(|signal| (signal.port.clone(), signal.value))
        .collect();
    Ok(VirtualState {
        preset: preset.id.clone(),
        cue: preset.cue.clone(),
        timeline_ns: preset.timeline_ns,
        signals,
    })
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LiveReconciliation {
    pub preset: String,
    pub compatible: bool,
    pub differences: BTreeMap<String, (Option<f64>, f64)>,
}

pub fn reconcile_live(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
    current: &BTreeMap<String, f64>,
) -> LiveReconciliation {
    let compatible =
        compatibility(preset, production, production_version, venue, venue_version).is_ok();
    let mut differences = BTreeMap::new();
    if compatible {
        for signal in &preset.signals {
            let actual = current.get(&signal.port).copied();
            if actual != Some(signal.value) {
                differences.insert(signal.port.clone(), (actual, signal.value));
            }
        }
    }
    LiveReconciliation {
        preset: preset.id.clone(),
        compatible,
        differences,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset() -> EntryPreset {
        EntryPreset {
            id: "opening".to_owned(),
            production: "show".to_owned(),
            production_version: "1".to_owned(),
            venue: "house".to_owned(),
            venue_version: "2".to_owned(),
            cue: "cue-1".to_owned(),
            timeline_ns: 0.0,
            signals: vec![SignalValue {
                port: "level.out".to_owned(),
                value: 0.5,
            }],
            virtual_only: true,
        }
    }

    #[test]
    fn virtual_restore_returns_state_without_effects() {
        let state = restore_virtual(&preset(), "show", "1", "house", "2").unwrap();
        assert_eq!(state.cue, "cue-1");
        assert_eq!(state.signals.get("level.out"), Some(&0.5));
    }

    #[test]
    fn mismatched_revisions_fail_closed() {
        let error = restore_virtual(&preset(), "show", "2", "house", "2").unwrap_err();
        assert!(
            error
                .iter()
                .any(|item| item.code == "E_REHEARSAL_PRODUCTION")
        );
    }

    #[test]
    fn live_reconciliation_reports_differences_only() {
        let mut current = BTreeMap::new();
        current.insert("level.out".to_owned(), 0.25);
        let report = reconcile_live(&preset(), "show", "1", "house", "2", &current);
        assert!(report.compatible);
        assert_eq!(
            report.differences.get("level.out"),
            Some(&(Some(0.25), 0.5))
        );
    }

    #[test]
    fn compatibility_reports_both_errors_in_stable_order() {
        let errors = compatibility(&preset(), "other", "9", "other-house", "9").unwrap_err();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].code, "E_REHEARSAL_PRODUCTION");
        assert_eq!(errors[1].code, "E_REHEARSAL_VENUE");
    }

    #[test]
    fn compatibility_precedes_live_only_check() {
        let mut live = preset();
        live.virtual_only = false;
        let error = restore_virtual(&live, "wrong", "1", "house", "2").unwrap_err();
        assert_eq!(error[0].code, "E_REHEARSAL_PRODUCTION");
        let error = restore_virtual(&live, "show", "1", "house", "2").unwrap_err();
        assert_eq!(error[0].code, "E_REHEARSAL_LIVE_PRESET");
    }

    #[test]
    fn missing_observation_is_distinct_from_zero_and_unrelated_ports_are_ignored() {
        let mut current = BTreeMap::new();
        current.insert("other".to_owned(), 0.0);
        let report = reconcile_live(&preset(), "show", "1", "house", "2", &current);
        assert_eq!(report.differences.get("level.out"), Some(&(None, 0.5)));
        assert!(!report.differences.contains_key("other"));
    }

    #[test]
    fn duplicate_requested_ports_keep_last_difference() {
        let mut duplicate = preset();
        duplicate.signals = vec![
            SignalValue {
                port: "level.out".to_owned(),
                value: 0.25,
            },
            SignalValue {
                port: "level.out".to_owned(),
                value: 0.5,
            },
        ];
        let state = restore_virtual(&duplicate, "show", "1", "house", "2").unwrap();
        assert_eq!(state.signals.get("level.out"), Some(&0.5));

        let mut current = BTreeMap::new();
        current.insert("level.out".to_owned(), 0.25);
        let report = reconcile_live(&duplicate, "show", "1", "house", "2", &current);
        assert_eq!(
            report.differences.get("level.out"),
            Some(&(Some(0.25), 0.5))
        );

        let matching = BTreeMap::from([("level.out".to_owned(), 0.5)]);
        let report = reconcile_live(&duplicate, "show", "1", "house", "2", &matching);
        assert_eq!(
            report.differences.get("level.out"),
            Some(&(Some(0.5), 0.25))
        );
    }
}
