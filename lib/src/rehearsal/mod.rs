//! Rehearsal entry presets and live reconciliation reports.
//!
//! Restoration is state-only. It never re-executes stored actions or physical
//! effects; live reconciliation reports differences for an operator to approve.

use std::collections::BTreeMap;
use std::sync::Mutex;

use fugue_lang_core::compiler::PackageRegistry;
use fugue_lang_core::compiler::pure::{EvalLimits, ExportHandle, FunctionEnv, PureError};
use fugue_lang_core::pure::FugueValue;

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct SignalValue {
    pub port: String,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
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

/// Reference implementation retained as a test oracle during rollout.
///
/// New hosts must use [`FuguePolicy`], which evaluates the package exports
/// and surfaces package, schema, budget and evaluation failures.
#[cfg(any(test, feature = "oracle"))]
pub mod oracle {
    use super::{EntryPreset, LiveReconciliation, RehearsalDiagnostic, VirtualState, diagnostic};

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

    use std::collections::BTreeMap;
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LiveReconciliation {
    pub preset: String,
    pub compatible: bool,
    pub differences: BTreeMap<String, (Option<f64>, f64)>,
}

fn bundled_policy() -> Result<&'static FuguePolicy, String> {
    static POLICY: std::sync::OnceLock<Result<FuguePolicy, String>> = std::sync::OnceLock::new();
    POLICY
        .get_or_init(FuguePolicy::load)
        .as_ref()
        .map_err(Clone::clone)
}

fn policy_failure(error: String) -> Vec<RehearsalDiagnostic> {
    vec![diagnostic("E_REHEARSAL_EVAL", error)]
}

/// Check production and venue pins through the bundled Fugue package.
///
/// This is the supported host entry point; the equivalent implementation in
/// [`oracle::compatibility`] is retained only as a rollout test oracle.
pub fn compatibility(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
) -> Result<(), Vec<RehearsalDiagnostic>> {
    let policy = bundled_policy().map_err(policy_failure)?;
    policy.compatibility(preset, production, production_version, venue, venue_version)
}

/// Restore a preset into virtual state through the bundled Fugue package. No
/// action or physical command is replayed.
pub fn restore_virtual(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
) -> Result<VirtualState, Vec<RehearsalDiagnostic>> {
    let policy = bundled_policy().map_err(policy_failure)?;
    policy.restore_virtual(preset, production, production_version, venue, venue_version)
}

/// Fallible read-only live reconciliation through the bundled Fugue package.
pub fn reconcile_live_checked(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
    current: &BTreeMap<String, f64>,
) -> Result<LiveReconciliation, Vec<RehearsalDiagnostic>> {
    let policy = bundled_policy().map_err(policy_failure)?;
    policy.reconcile_live(
        preset,
        production,
        production_version,
        venue,
        venue_version,
        current,
    )
}

/// Existing infallible host signature. Evaluation failures panic instead of
/// silently falling back to the Rust oracle; new hosts should use
/// [`FuguePolicy::reconcile_live`] or [`reconcile_live_checked`].
pub fn reconcile_live(
    preset: &EntryPreset,
    production: &str,
    production_version: &str,
    venue: &str,
    venue_version: &str,
    current: &BTreeMap<String, f64>,
) -> LiveReconciliation {
    reconcile_live_checked(
        preset,
        production,
        production_version,
        venue,
        venue_version,
        current,
    )
    .unwrap_or_else(|errors| {
        let detail = errors
            .into_iter()
            .map(|error| format!("{}: {}", error.code, error.message))
            .collect::<Vec<_>>()
            .join("; ");
        panic!("rehearsal live reconciliation failed: {detail}");
    })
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

/// A fresh, state-only virtual adapter. Rehearsal restoration may write to it
/// only once and never issues device or network commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FreshVirtualAdapter {
    state: Option<VirtualState>,
}

impl FreshVirtualAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_fresh(&self) -> bool {
        self.state.is_none()
    }

    pub fn state(&self) -> Option<&VirtualState> {
        self.state.as_ref()
    }

    pub fn signals(&self) -> Option<&BTreeMap<String, f64>> {
        self.state.as_ref().map(|state| &state.signals)
    }

    /// Apply one already validated virtual state to a fresh adapter.
    pub fn apply(&mut self, state: VirtualState) -> Result<(), RehearsalDiagnostic> {
        if self.state.is_some() {
            return Err(diagnostic(
                "E_REHEARSAL_ADAPTER",
                "virtual adapter is not fresh; create a new virtual adapter before restoring",
            ));
        }
        self.state = Some(state);
        Ok(())
    }
}

mod typed {
    use super::{FugueValue, SignalValue};

    #[derive(Clone, Debug, FugueValue)]
    pub struct Diagnostic {
        pub code: String,
        pub message: String,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct VirtualState {
        pub preset: String,
        pub cue: String,
        pub timeline_ns: f64,
        pub signals: Vec<SignalValue>,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct Difference {
        pub port: String,
        pub observed_present: bool,
        pub observed: f64,
        pub expected: f64,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct LiveReport {
        pub preset: String,
        pub compatible: bool,
        pub differences: Vec<Difference>,
    }
}

/// Host adapter that evaluates the `rehearsal` package's pure exports.
///
/// The policy owns a checked snapshot of the registered package source. It
/// evaluates off any real-time executor thread and returns fallible results;
/// it never falls back to the Rust reference implementation.
type PresetCall = (EntryPreset, String, String, String, String);
type CompatibilityHandle = ExportHandle<PresetCall, Vec<typed::Diagnostic>>;
type RestoreHandle = ExportHandle<PresetCall, Result<typed::VirtualState, Vec<typed::Diagnostic>>>;
type ReconcileCall = (
    EntryPreset,
    String,
    String,
    String,
    String,
    BTreeMap<String, f64>,
);
type ReconcileHandle = ExportHandle<ReconcileCall, typed::LiveReport>;

#[derive(Debug)]
pub struct FuguePolicy {
    env: Mutex<FunctionEnv>,
    limits: EvalLimits,
    compatibility: CompatibilityHandle,
    restore_virtual: RestoreHandle,
    reconcile_live: ReconcileHandle,
}

impl FuguePolicy {
    pub fn from_source(source: &str) -> Result<Self, String> {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("rehearsal", source)
            .map_err(|error| error.to_string())?;
        Self::from_registry(&registry, "rehearsal")
    }

    pub fn load() -> Result<Self, String> {
        Self::from_source(crate::stdlib::require("rehearsal/preset.fugue"))
    }

    /// Construct a host policy from an already loaded package registry. The
    /// package must exist, type-check and export the expected typed signatures
    /// before any invocation is allowed.
    pub fn from_registry(registry: &PackageRegistry, package: &str) -> Result<Self, String> {
        if !registry.has_package(package) {
            return Err(format!("package `{package}` is not registered"));
        }
        let mut env = FunctionEnv::new(registry);
        let errors = env.check_package(package);
        if !errors.is_empty() {
            return Err(errors
                .into_iter()
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
                .join("; "));
        }
        let invalid = |error: PureError| error.to_string();
        let compatibility: CompatibilityHandle = env
            .resolve_export::<PresetCall, Vec<typed::Diagnostic>>(package, "compatibility_errors")
            .map_err(invalid)?;
        let restore_virtual: RestoreHandle = env
            .resolve_export::<PresetCall, Result<typed::VirtualState, Vec<typed::Diagnostic>>>(
                package,
                "restore_virtual",
            )
            .map_err(invalid)?;
        let reconcile_live: ReconcileHandle = env
            .resolve_export::<ReconcileCall, typed::LiveReport>(package, "reconcile_live")
            .map_err(invalid)?;
        Ok(Self {
            env: Mutex::new(env),
            limits: EvalLimits::default(),
            compatibility,
            restore_virtual,
            reconcile_live,
        })
    }

    /// Override evaluator budgets for this policy.
    pub fn with_limits(mut self, limits: EvalLimits) -> Self {
        self.limits = limits;
        self
    }

    fn lock_env(&self) -> Result<std::sync::MutexGuard<'_, FunctionEnv>, Vec<RehearsalDiagnostic>> {
        self.env.lock().map_err(|_| {
            vec![diagnostic(
                "E_REHEARSAL_EVAL",
                "rehearsal policy evaluator lock was poisoned",
            )]
        })
    }

    pub fn compatibility(
        &self,
        preset: &EntryPreset,
        production: &str,
        production_version: &str,
        venue: &str,
        venue_version: &str,
    ) -> Result<(), Vec<RehearsalDiagnostic>> {
        let handle = self.compatibility.clone();
        let mut env = self.lock_env()?;
        let diagnostics = env
            .call_export(
                &handle,
                (
                    preset.clone(),
                    production.to_owned(),
                    production_version.to_owned(),
                    venue.to_owned(),
                    venue_version.to_owned(),
                ),
                &self.limits,
            )
            .map_err(eval_diagnostic)?;
        drop(env);
        let diagnostics = diagnostics_from_typed(diagnostics).map_err(|error| vec![error])?;
        if diagnostics.is_empty() {
            Ok(())
        } else {
            Err(diagnostics)
        }
    }

    pub fn restore_virtual(
        &self,
        preset: &EntryPreset,
        production: &str,
        production_version: &str,
        venue: &str,
        venue_version: &str,
    ) -> Result<VirtualState, Vec<RehearsalDiagnostic>> {
        let handle = self.restore_virtual.clone();
        let mut env = self.lock_env()?;
        let value = env
            .call_export(
                &handle,
                (
                    preset.clone(),
                    production.to_owned(),
                    production_version.to_owned(),
                    venue.to_owned(),
                    venue_version.to_owned(),
                ),
                &self.limits,
            )
            .map_err(eval_diagnostic)?;
        drop(env);
        match value {
            Ok(state) => {
                let mut signals = BTreeMap::new();
                for signal in state.signals {
                    signals.insert(signal.port, signal.value);
                }
                Ok(VirtualState {
                    preset: state.preset,
                    cue: state.cue,
                    timeline_ns: state.timeline_ns,
                    signals,
                })
            }
            Err(diagnostics) => {
                Err(diagnostics_from_typed(diagnostics).map_err(|error| vec![error])?)
            }
        }
    }

    /// Validate the complete result and apply it only to a fresh virtual
    /// adapter. A failed restore leaves the adapter untouched.
    pub fn restore_virtual_into(
        &self,
        preset: &EntryPreset,
        production: &str,
        production_version: &str,
        venue: &str,
        venue_version: &str,
        adapter: &mut FreshVirtualAdapter,
    ) -> Result<VirtualState, Vec<RehearsalDiagnostic>> {
        let state =
            self.restore_virtual(preset, production, production_version, venue, venue_version)?;
        adapter.apply(state.clone()).map_err(|error| vec![error])?;
        Ok(state)
    }

    pub fn reconcile_live(
        &self,
        preset: &EntryPreset,
        production: &str,
        production_version: &str,
        venue: &str,
        venue_version: &str,
        current: &BTreeMap<String, f64>,
    ) -> Result<LiveReconciliation, Vec<RehearsalDiagnostic>> {
        let handle = self.reconcile_live.clone();
        let mut env = self.lock_env()?;
        let report = env
            .call_export(
                &handle,
                (
                    preset.clone(),
                    production.to_owned(),
                    production_version.to_owned(),
                    venue.to_owned(),
                    venue_version.to_owned(),
                    current.clone(),
                ),
                &self.limits,
            )
            .map_err(eval_diagnostic)?;
        drop(env);
        let mut differences = BTreeMap::new();
        for difference in report.differences {
            differences.insert(
                difference.port,
                (
                    difference.observed_present.then_some(difference.observed),
                    difference.expected,
                ),
            );
        }
        Ok(LiveReconciliation {
            preset: report.preset,
            compatible: report.compatible,
            differences,
        })
    }

    /// The evaluator budgets in force for this policy.
    pub fn limits(&self) -> &EvalLimits {
        &self.limits
    }
}

fn eval_diagnostic(error: PureError) -> Vec<RehearsalDiagnostic> {
    vec![RehearsalDiagnostic {
        code: "E_REHEARSAL_EVAL",
        message: error.to_string(),
    }]
}

fn leak_code(code: &str) -> Result<&'static str, RehearsalDiagnostic> {
    match code {
        "E_REHEARSAL_PRODUCTION" => Ok("E_REHEARSAL_PRODUCTION"),
        "E_REHEARSAL_VENUE" => Ok("E_REHEARSAL_VENUE"),
        "E_REHEARSAL_LIVE_PRESET" => Ok("E_REHEARSAL_LIVE_PRESET"),
        other => Err(diagnostic(
            "E_REHEARSAL_EVAL",
            format!("unexpected rehearsal diagnostic code `{other}`"),
        )),
    }
}

fn diagnostics_from_typed(
    diagnostics: Vec<typed::Diagnostic>,
) -> Result<Vec<RehearsalDiagnostic>, RehearsalDiagnostic> {
    diagnostics
        .into_iter()
        .map(|item| {
            Ok(RehearsalDiagnostic {
                code: leak_code(&item.code)?,
                message: item.message,
            })
        })
        .collect()
}

#[cfg(test)]
mod fugue_policy_tests {
    use super::*;

    fn preset() -> EntryPreset {
        EntryPreset {
            id: "opening".to_owned(),
            production: "show".to_owned(),
            production_version: "1".to_owned(),
            venue: "house".to_owned(),
            venue_version: "2".to_owned(),
            cue: "cue-1".to_owned(),
            timeline_ns: 12.0,
            signals: vec![
                SignalValue {
                    port: "level.out".to_owned(),
                    value: 0.5,
                },
                SignalValue {
                    port: "color.out".to_owned(),
                    value: 0.0,
                },
            ],
            virtual_only: true,
        }
    }

    fn assert_parity(
        policy: &FuguePolicy,
        preset: &EntryPreset,
        production: &str,
        production_version: &str,
        venue: &str,
        venue_version: &str,
        current: &BTreeMap<String, f64>,
    ) {
        assert_eq!(
            policy.compatibility(preset, production, production_version, venue, venue_version),
            oracle::compatibility(preset, production, production_version, venue, venue_version),
            "compatibility mismatch for preset `{}`",
            preset.id
        );
        assert_eq!(
            policy.restore_virtual(preset, production, production_version, venue, venue_version),
            oracle::restore_virtual(preset, production, production_version, venue, venue_version),
            "restore mismatch for preset `{}`",
            preset.id
        );
        assert_eq!(
            policy
                .reconcile_live(
                    preset,
                    production,
                    production_version,
                    venue,
                    venue_version,
                    current
                )
                .unwrap(),
            oracle::reconcile_live(
                preset,
                production,
                production_version,
                venue,
                venue_version,
                current
            ),
            "live mismatch for preset `{}`",
            preset.id
        );
    }

    #[test]
    fn fugue_policy_matches_rust_reference_across_the_acceptance_matrix() {
        let policy = FuguePolicy::load().expect("rehearsal package loads");
        let base = preset();
        let mut live = base.clone();
        live.virtual_only = false;
        let mut empty = base.clone();
        empty.signals.clear();
        let mut duplicate = base.clone();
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
        let mut current = BTreeMap::new();
        current.insert("level.out".to_owned(), 0.25);
        current.insert("color.out".to_owned(), 0.0);
        current.insert("unrelated".to_owned(), 9.0);
        let empty_map = BTreeMap::new();
        let equal = BTreeMap::from([("level.out".to_owned(), 0.5), ("color.out".to_owned(), 0.0)]);
        let matching_duplicate = BTreeMap::from([("level.out".to_owned(), 0.5)]);
        let missing = BTreeMap::from([("unrelated".to_owned(), 0.0)]);

        for (preset, production, production_version, venue, venue_version, observed) in [
            (&base, "show", "1", "house", "2", &current),
            (&base, "show", "1", "house", "2", &equal),
            (&base, "show", "1", "house", "2", &missing),
            (&base, "show", "1", "house", "2", &empty_map),
            (&base, "other", "1", "house", "2", &current),
            (&base, "show", "9", "house", "2", &current),
            (&base, "show", "1", "other", "2", &current),
            (&base, "show", "1", "house", "9", &current),
            (&base, "other", "9", "other-house", "9", &current),
            (&base, "show", "1", "house", "2", &current),
            (&live, "show", "1", "house", "2", &current),
            (&live, "other", "9", "other-house", "9", &current),
            (&empty, "show", "1", "house", "2", &current),
            (&duplicate, "show", "1", "house", "2", &current),
            (&duplicate, "show", "1", "house", "2", &matching_duplicate),
        ] {
            assert_parity(
                &policy,
                preset,
                production,
                production_version,
                venue,
                venue_version,
                observed,
            );
        }

        let errors = policy
            .compatibility(&base, "other", "9", "other-house", "9")
            .unwrap_err();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].code, "E_REHEARSAL_PRODUCTION");
        assert_eq!(errors[1].code, "E_REHEARSAL_VENUE");
        assert_eq!(
            errors[0].message,
            "preset `opening` targets production `show` version `1`, not `other` version `9`"
        );
        assert_eq!(
            errors[1].message,
            "preset `opening` targets venue `house` version `2`, not `other-house` version `9`"
        );

        let state = policy
            .restore_virtual(&base, "show", "1", "house", "2")
            .unwrap();
        assert_eq!(state.preset, "opening");
        assert_eq!(state.cue, "cue-1");
        assert_eq!(state.timeline_ns, 12.0);
        assert_eq!(state.signals.get("level.out"), Some(&0.5));
        assert_eq!(state.signals.get("color.out"), Some(&0.0));
        let duplicate_state = policy
            .restore_virtual(&duplicate, "show", "1", "house", "2")
            .unwrap();
        assert_eq!(duplicate_state.signals.get("level.out"), Some(&0.5));

        let missing_report = policy
            .reconcile_live(&base, "show", "1", "house", "2", &missing)
            .unwrap();
        assert_eq!(
            missing_report.differences.get("level.out"),
            Some(&(None, 0.5))
        );
        assert!(!missing_report.differences.contains_key("unrelated"));
        let incompatible_report = policy
            .reconcile_live(&base, "other", "9", "other-house", "9", &current)
            .unwrap();
        assert!(!incompatible_report.compatible);
        assert!(incompatible_report.differences.is_empty());
    }

    #[test]
    fn restore_applies_only_to_a_fresh_adapter_and_live_is_read_only() {
        let policy = FuguePolicy::load().unwrap();
        let base = preset();
        let mut adapter = FreshVirtualAdapter::new();
        assert!(adapter.is_fresh());
        let state = policy
            .restore_virtual_into(&base, "show", "1", "house", "2", &mut adapter)
            .unwrap();
        assert_eq!(adapter.state(), Some(&state));
        assert!(!adapter.is_fresh());
        assert_eq!(adapter.signals().unwrap().get("level.out"), Some(&0.5));

        let before = adapter.clone();
        let error = policy
            .restore_virtual_into(&base, "show", "1", "house", "2", &mut adapter)
            .unwrap_err();
        assert_eq!(error[0].code, "E_REHEARSAL_ADAPTER");
        assert_eq!(adapter, before);

        let mut fresh = FreshVirtualAdapter::new();
        let error = policy
            .restore_virtual_into(&base, "other", "1", "house", "2", &mut fresh)
            .unwrap_err();
        assert_eq!(error[0].code, "E_REHEARSAL_PRODUCTION");
        assert!(fresh.is_fresh());

        let current = BTreeMap::from([("level.out".to_owned(), 0.25)]);
        let snapshot = current.clone();
        let report = policy
            .reconcile_live(&base, "show", "1", "house", "2", &current)
            .unwrap();
        assert_eq!(current, snapshot);
        assert!(report.compatible);
        assert_eq!(
            report.differences.get("level.out"),
            Some(&(Some(0.25), 0.5))
        );
        assert_eq!(adapter, before);
    }

    fn make_preset(count: usize) -> EntryPreset {
        EntryPreset {
            signals: (0..count)
                .map(|index| SignalValue {
                    port: format!("port.{index:04}"),
                    value: index as f64 / 10.0,
                })
                .collect(),
            ..preset()
        }
    }

    fn differing(preset: &EntryPreset) -> BTreeMap<String, f64> {
        preset
            .signals
            .iter()
            .map(|s| (s.port.clone(), s.value + 1.0))
            .collect()
    }

    #[test]
    fn reconciliation_stays_within_linear_work_and_storage_budgets() {
        for count in [100, 250, 500, 1000] {
            let policy = FuguePolicy::load().unwrap().with_limits(EvalLimits {
                max_steps: 500 + 60 * count,
                max_bytes: 8192 + 2500 * count,
                ..Default::default()
            });
            let mut input = make_preset(count);
            let observed = differing(&input);
            // Alternate missing, equal and duplicate ports in a reproducible order.
            for (i, signal) in input.signals.iter_mut().enumerate() {
                match i % 5 {
                    0 => signal.port = format!("missing.{i}"),
                    1 => signal.value += 1.0,
                    2 => signal.port = "port.0003".into(),
                    _ => {}
                }
            }
            for _ in 0..2 {
                assert_parity(&policy, &input, "show", "1", "house", "2", &observed);
            }
        }
    }

    #[test]
    #[ignore = "manual release timing, no machine-dependent CI threshold"]
    fn rehearsal_timings() {
        use std::{hint::black_box, time::Instant};
        fn measure(n: u32, mut f: impl FnMut()) -> std::time::Duration {
            let start = Instant::now();
            for _ in 0..n {
                f();
            }
            start.elapsed() / n
        }
        println!(
            "cold {:?}",
            measure(100, || {
                black_box(FuguePolicy::load().unwrap());
            })
        );
        let policy = FuguePolicy::load().unwrap();
        for count in [0, 8, 106, 250, 500, 1000] {
            let p = make_preset(count);
            let current = differing(&p);
            let n = if count <= 8 { 1000 } else { 50 };
            let restore = measure(n, || {
                black_box(
                    policy
                        .restore_virtual(&p, "show", "1", "house", "2")
                        .unwrap(),
                );
            });
            let live = measure(n, || {
                black_box(
                    policy
                        .reconcile_live(&p, "show", "1", "house", "2", &current)
                        .unwrap(),
                );
            });
            println!("{count} restore {restore:?} live {live:?}");
        }
    }

    #[test]
    fn default_budgets_cover_the_supported_preset_envelope() {
        let policy = FuguePolicy::load().unwrap();
        for count in [0usize, 8, 106, 107, 1000] {
            let preset = make_preset(count);
            let current = differing(&preset);
            let state = policy
                .restore_virtual(&preset, "show", "1", "house", "2")
                .unwrap();
            assert_eq!(state.signals.len(), count);
            let report = policy
                .reconcile_live(&preset, "show", "1", "house", "2", &current)
                .unwrap();
            assert_eq!(report.differences.len(), count);
        }
        let too_large = make_preset(policy.limits().max_collection + 1);
        let current = differing(&too_large);
        let errors = policy
            .reconcile_live(&too_large, "show", "1", "house", "2", &current)
            .unwrap_err();
        assert_eq!(errors[0].code, "E_REHEARSAL_EVAL");
        assert!(errors[0].message.contains("E_PURE_BUDGET"));
    }

    #[test]
    fn policy_loads_through_package_source_changes_and_reports_failures() {
        let base = preset();
        let original = crate::stdlib::require("rehearsal/preset.fugue");
        let changed = original.replace(
            "preset.production == id && preset.production_version == version",
            "false",
        );
        assert_ne!(changed, original);
        let changed_policy = FuguePolicy::from_source(&changed).unwrap();
        assert_eq!(
            changed_policy.compatibility(&base, "show", "1", "house", "2"),
            Err(vec![diagnostic(
                "E_REHEARSAL_PRODUCTION",
                "preset `opening` targets production `show` version `1`, not `show` version `1`"
            )])
        );

        let registry = PackageRegistry::stdlib();
        let missing = FuguePolicy::from_registry(&registry, "rehearsal").unwrap_err();
        assert!(missing.contains("not registered"), "{missing}");

        let bad_signature = original.replace(
            "fn reconcile_live(preset: EntryPreset, production: String, production_version: String, venue: String, venue_version: String, current: Map<F64>) -> LiveReport {",
            "fn reconcile_live(preset: EntryPreset, production: String, production_version: String, venue: String, venue_version: String, current: Map<F64>) -> Bool {",
        );
        assert_ne!(bad_signature, original);
        let schema_error = FuguePolicy::from_source(&bad_signature).unwrap_err();
        assert!(
            schema_error.contains("E_PURE_TYPE") || schema_error.contains("incompatible signature"),
            "{schema_error}"
        );

        let budget_policy = FuguePolicy::load().unwrap().with_limits(EvalLimits {
            max_steps: 1,
            ..EvalLimits::default()
        });
        let errors = budget_policy
            .compatibility(&base, "show", "1", "house", "2")
            .unwrap_err();
        assert_eq!(errors[0].code, "E_REHEARSAL_EVAL");
        assert!(
            errors[0].message.contains("E_PURE_BUDGET"),
            "{}",
            errors[0].message
        );
        assert!(
            errors[0].message.contains("rehearsal::"),
            "{}",
            errors[0].message
        );
        assert!(errors[0].message.contains("bytes"), "{}", errors[0].message);
        let mut adapter = FreshVirtualAdapter::new();
        let errors = budget_policy
            .restore_virtual_into(&base, "show", "1", "house", "2", &mut adapter)
            .unwrap_err();
        assert_eq!(errors[0].code, "E_REHEARSAL_EVAL");
        assert!(adapter.is_fresh());

        let policy = FuguePolicy::load().unwrap();
        for _ in 0..2 {
            assert_eq!(
                policy.compatibility(&base, "show", "1", "house", "2"),
                Ok(())
            );
            assert_eq!(
                policy.restore_virtual(&base, "show", "1", "house", "2"),
                Ok(VirtualState {
                    preset: "opening".to_owned(),
                    cue: "cue-1".to_owned(),
                    timeline_ns: 12.0,
                    signals: BTreeMap::from([
                        ("level.out".to_owned(), 0.5),
                        ("color.out".to_owned(), 0.0),
                    ]),
                })
            );
        }
    }
}
