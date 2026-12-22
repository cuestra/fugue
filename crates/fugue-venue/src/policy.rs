//! Typed host boundary for the venue source package.
use super::*;
use fugue_compiler::pure::{EvalLimits, ExportHandle, FunctionEnv};
use fugue_compiler::{PackageRegistry, ValidatorDeclaration};

mod typed {
    use super::{FugueValue, Role};

    #[derive(Clone, Debug, FugueValue)]
    pub struct Diagnostic {
        pub code: String,
        pub message: String,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct Candidate {
        pub role: Role,
        pub mapped: bool,
        pub resource: String,
        pub capabilities: Vec<String>,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct AssignmentPlan {
        pub candidates: Vec<Candidate>,
        pub errors: Vec<Diagnostic>,
        pub release: String,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct ResolvedBinding {
        pub role: String,
        pub resource: String,
    }

    #[derive(Clone, Debug, FugueValue)]
    pub struct Resolution {
        pub bindings: Vec<ResolvedBinding>,
        pub release: String,
    }
}

const CODES: &[&str] = &[
    "E_VENUE_BINDING",
    "E_VENUE_CAPABILITY",
    "E_VENUE_DEVICE",
    "E_VENUE_DUPLICATE_ID",
    "E_VENUE_DUPLICATE_RESOURCE",
    "E_VENUE_LIMITS",
    "E_VENUE_NODE",
    "E_VENUE_OBSERVED_MISMATCH",
    "E_VENUE_OBSERVED_MISSING",
    "E_VENUE_OBSERVED_UNEXPECTED",
    "E_VENUE_OBSERVED_VENUE",
    "E_VENUE_PROFILE",
    "E_VENUE_RELEASE",
    "E_VENUE_REVISION",
    "E_VENUE_ROLE",
    "E_VENUE_ROUTE",
    "E_VENUE_UNBOUND",
];

pub(super) const SOURCE: &str = concat!(
    include_str!("../../../lib/fugue/venue/inventory.fugue"),
    "\n",
    include_str!("../../../lib/fugue/venue/binding.fugue"),
    "\n",
    include_str!("../../../lib/fugue/venue/validation.fugue"),
    "\n",
    include_str!("../../../lib/fugue/venue/resolution.fugue"),
    "\n",
    include_str!("../../../lib/fugue/venue/observations.fugue")
);

type Checklist = Vec<typed::Diagnostic>;
type ValidateInventory = ExportHandle<(Venue, Production), Checklist>;
type ValidateVenue = ExportHandle<(Venue,), Checklist>;
type ValidateRoles = ExportHandle<(Production,), Checklist>;
type PlanBindings = ExportHandle<(Production, Venue, Option<Deployment>), typed::AssignmentPlan>;
type CheckAssignments = ExportHandle<(Vec<typed::Candidate>, Venue), Checklist>;
type FinishResolution = ExportHandle<
    (
        typed::AssignmentPlan,
        Venue,
        Vec<String>,
        Checklist,
        Checklist,
    ),
    Result<typed::Resolution, Checklist>,
>;
type CompareObserved = ExportHandle<(Venue, Observed), Checklist>;
type ResolveExport = ExportHandle<
    (Production, Venue, Option<Deployment>, Vec<String>),
    Result<typed::Resolution, Checklist>,
>;

const CHECK_SOURCE: &str = include_str!("../../../lib/fugue/check/context.fugue");
const LIGHTING_SOURCE: &str = concat!(
    include_str!("../../../lib/fugue/lighting/profile.fugue"),
    "\n",
    include_str!("../../../lib/fugue/lighting/patch.fugue"),
    "\n",
    include_str!("../../../lib/fugue/lighting/fixture.fugue"),
    "\n",
    include_str!("../../../lib/fugue/lighting/validation.fugue")
);

pub struct VenuePolicy {
    pub(super) registry: PackageRegistry,
    env: FunctionEnv,
    limits: EvalLimits,
    validate_venue: ValidateVenue,
    validate_roles: ValidateRoles,
    plan_bindings: PlanBindings,
    check_assignments: CheckAssignments,
    finish_resolution: FinishResolution,
    compare_observed: CompareObserved,
}

fn failure(message: impl Into<String>) -> VenueDiagnostic {
    error("E_VENUE_POLICY", message)
}

fn ensure_validation_packages(registry: &mut PackageRegistry) -> Result<(), String> {
    if !registry.has_package("check") {
        registry
            .register_source_package("check", CHECK_SOURCE)
            .map_err(|error| format!("check package: {error}"))?;
    }
    if !registry.has_package("lighting") {
        registry
            .register_source_package("lighting", LIGHTING_SOURCE)
            .map_err(|error| format!("lighting package: {error}"))?;
        registry.set_validators(
            "lighting",
            vec![
                ValidatorDeclaration {
                    package: "lighting".to_owned(),
                    name: "lighting.patch".to_owned(),
                    function: "validate_patch".to_owned(),
                    schema: Some("lighting::Patch".to_owned()),
                    asset: Some("Gdtf".to_owned()),
                    order: 20,
                },
                ValidatorDeclaration {
                    package: "lighting".to_owned(),
                    name: "lighting.assets".to_owned(),
                    function: "validate_assets".to_owned(),
                    schema: None,
                    asset: Some("Gdtf".to_owned()),
                    order: 21,
                },
            ],
        );
    }
    Ok(())
}

fn map_diagnostics(list: Vec<typed::Diagnostic>) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
    list.into_iter()
        .map(|item| {
            let code = CODES
                .iter()
                .copied()
                .find(|code| *code == item.code)
                .ok_or_else(|| failure(format!("unknown venue diagnostic {}", item.code)))?;
            Ok(error(code, item.message))
        })
        .collect()
}

fn check_inventory(v: &Venue) -> Result<(), VenueDiagnostic> {
    if let Some(device) = v.devices.iter().find(|d| d.profile.kind != "Gdtf") {
        return Err(error(
            "E_VENUE_PROFILE",
            format!(
                "venue device `{}` profile has kind `{}`, expected `Gdtf`",
                device.id, device.profile.kind
            ),
        ));
    }
    Ok(())
}

impl VenuePolicy {
    pub fn load() -> Result<Self, VenueDiagnostic> {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("venue", SOURCE)
            .map_err(|e| failure(format!("{e:?}")))?;
        Self::checked(&registry)
    }

    fn checked(registry: &PackageRegistry) -> Result<Self, VenueDiagnostic> {
        let mut registry = registry.clone();
        ensure_validation_packages(&mut registry).map_err(failure)?;
        if !registry.has_package("venue") {
            return Err(failure("missing venue package"));
        }
        let mut env = FunctionEnv::new(&registry);
        if let Some(e) = env.check_package("venue").first() {
            return Err(failure(e.to_string()));
        }
        let invalid = |e: fugue_compiler::pure::PureError| failure(e.to_string());
        // Validate the typed boundary handles before exposing a policy.
        let _validate_inventory: ValidateInventory = env
            .resolve_export::<(Venue, Production), Checklist>("venue", "validate_inventory")
            .map_err(invalid)?;
        let _resolve: ResolveExport = env
            .resolve_export::<(Production, Venue, Option<Deployment>, Vec<String>), Result<typed::Resolution, Checklist>>(
                "venue",
                "resolve",
            )
            .map_err(invalid)?;
        let validate_venue = env
            .resolve_export::<(Venue,), Vec<typed::Diagnostic>>("venue", "validate_venue")
            .map_err(invalid)?;
        let validate_roles = env
            .resolve_export::<(Production,), Vec<typed::Diagnostic>>("venue", "validate_roles")
            .map_err(invalid)?;
        let plan_bindings = env
            .resolve_export::<(Production, Venue, Option<Deployment>), typed::AssignmentPlan>(
                "venue",
                "plan_bindings",
            )
            .map_err(invalid)?;
        let check_assignments = env
            .resolve_export::<(Vec<typed::Candidate>, Venue), Vec<typed::Diagnostic>>(
                "venue",
                "check_assignments",
            )
            .map_err(invalid)?;
        let finish_resolution = env
            .resolve_export::<(
                typed::AssignmentPlan,
                Venue,
                Vec<String>,
                Vec<typed::Diagnostic>,
                Vec<typed::Diagnostic>,
            ), Result<typed::Resolution, Vec<typed::Diagnostic>>>(
                "venue", "finish_resolution"
            )
            .map_err(invalid)?;
        let compare_observed = env
            .resolve_export::<(Venue, Observed), Vec<typed::Diagnostic>>(
                "venue",
                "compare_observed",
            )
            .map_err(invalid)?;
        Ok(Self {
            registry,
            env,
            limits: EvalLimits::default(),
            validate_venue,
            validate_roles,
            plan_bindings,
            check_assignments,
            finish_resolution,
            compare_observed,
        })
    }

    pub fn with_limits(mut self, limits: EvalLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Require the same boundary records as the bundled policy. Helper
    /// functions and bodies may vary across productions.
    pub fn from_registry(registry: &PackageRegistry) -> Result<Self, VenueDiagnostic> {
        let mut policy = Self::checked(registry)?;
        let mut reference = Self::load()?;
        let invalid = |e: fugue_compiler::pure::PureError| failure(e.to_string());
        for name in [
            "Venue",
            "Node",
            "Device",
            "Route",
            "Limits",
            "Production",
            "Role",
            "Deployment",
            "Binding",
            "Observed",
            "ObservedDevice",
            "Diagnostic",
            "Candidate",
            "AssignmentPlan",
            "ResolvedBinding",
            "Resolution",
        ] {
            let key = format!("venue::{name}");
            if policy.env_fingerprint(&key).map_err(invalid)?
                != reference.env_fingerprint(&key).map_err(invalid)?
            {
                return Err(failure(format!("incompatible venue record `{name}`")));
            }
        }
        Ok(policy)
    }

    fn env_fingerprint(
        &mut self,
        key: &str,
    ) -> Result<BTreeMap<String, fugue_compiler::pure::PureType>, fugue_compiler::pure::PureError>
    {
        self.env.record_fields(key)
    }

    fn inventory_errors(
        &mut self,
        v: &Venue,
        p: &Production,
    ) -> Result<Vec<typed::Diagnostic>, VenueDiagnostic> {
        check_inventory(v)?;
        let validate_venue = self.validate_venue.clone();
        let validate_roles = self.validate_roles.clone();
        let mut issues = self
            .env
            .call_export(&validate_venue, (v.clone(),), &self.limits)
            .map_err(|e| failure(e.to_string()))?;
        let roles = self
            .env
            .call_export(&validate_roles, (p.clone(),), &self.limits)
            .map_err(|e| failure(e.to_string()))?;
        issues.extend(roles);
        Ok(issues)
    }

    pub fn validate_inventory(
        &mut self,
        v: &Venue,
        p: &Production,
    ) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
        let issues = self.inventory_errors(v, p)?;
        map_diagnostics(issues)
    }

    fn resolution(
        &mut self,
        p: &Production,
        v: &Venue,
        d: Option<&Deployment>,
        required: Vec<String>,
    ) -> Result<Result<typed::Resolution, Vec<typed::Diagnostic>>, VenueDiagnostic> {
        let errors = self.inventory_errors(v, p)?;
        let plan_handle = self.plan_bindings.clone();
        let plan = self
            .env
            .call_export(
                &plan_handle,
                (p.clone(), v.clone(), d.cloned()),
                &self.limits,
            )
            .map_err(|e| failure(e.to_string()))?;
        let check_handle = self.check_assignments.clone();
        let conflicts = self
            .env
            .call_export(
                &check_handle,
                (plan.candidates.clone(), v.clone()),
                &self.limits,
            )
            .map_err(|e| failure(e.to_string()))?;
        let finish_handle = self.finish_resolution.clone();
        self.env
            .call_export(
                &finish_handle,
                (plan, v.clone(), required, errors, conflicts),
                &self.limits,
            )
            .map_err(|e| failure(e.to_string()))
    }

    pub fn resolve(
        &mut self,
        p: &Production,
        graph: &Graph,
        v: &Venue,
        d: Option<&Deployment>,
    ) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
        let required = bound_fixture_bindings(graph);
        let result = self
            .resolution(p, v, d, required.clone())
            .map_err(|e| vec![e])?;
        match result {
            Ok(result) => decode(&result, p, v, &required).map_err(|e| vec![e]),
            Err(errors) => match map_diagnostics(errors) {
                Ok(list) if !list.is_empty() => Err(list),
                _ => Err(vec![failure("invalid resolution diagnostics")]),
            },
        }
    }

    pub fn compare_observed(
        &mut self,
        venue: &Venue,
        observed: &Observed,
    ) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
        check_inventory(venue)?;
        let handle = self.compare_observed.clone();
        let issues = self
            .env
            .call_export(&handle, (venue.clone(), observed.clone()), &self.limits)
            .map_err(|e| failure(e.to_string()))?;
        map_diagnostics(issues)
    }
}

fn decode(
    value: &typed::Resolution,
    p: &Production,
    v: &Venue,
    required: &[String],
) -> Result<ResolvedDeployment, VenueDiagnostic> {
    let release = ReleasePolicy::parse(&value.release).ok_or_else(|| failure("invalid release"))?;
    let roles = p
        .roles
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect::<BTreeMap<_, _>>();
    let devices = v
        .devices
        .iter()
        .map(|d| (d.id.as_str(), d))
        .collect::<BTreeMap<_, _>>();
    let mut used = BTreeSet::new();
    let mut bindings = BTreeMap::new();
    for row in &value.bindings {
        let role = *roles
            .get(row.role.as_str())
            .ok_or_else(|| failure("unknown role"))?;
        let device = *devices
            .get(row.resource.as_str())
            .ok_or_else(|| failure("unknown resource"))?;
        if !used.insert(row.resource.clone()) || bindings.contains_key(&row.role) {
            return Err(failure("duplicate assignment"));
        }
        bindings.insert(
            row.role.clone(),
            ResolvedBinding {
                role: role.clone(),
                device: device.clone(),
            },
        );
    }
    if bindings.len() != p.roles.len()
        || devices.len() != v.devices.len()
        || required.iter().any(|name| !bindings.contains_key(name))
    {
        return Err(failure("incomplete or ambiguous resolution"));
    }
    Ok(ResolvedDeployment {
        production: p.clone(),
        venue: v.clone(),
        bindings,
        release,
    })
}
