//! Typed host boundary for the venue source package.
use super::*;
use fugue_compiler::{
    PackageRegistry,
    pure::{EvalLimits, FunctionEnv, PureValue as V},
};

trait Encode {
    fn encode(&self) -> V;
}
impl Encode for String {
    fn encode(&self) -> V {
        V::String(self.clone())
    }
}
impl Encode for f64 {
    fn encode(&self) -> V {
        V::F64(*self)
    }
}
impl Encode for u16 {
    fn encode(&self) -> V {
        V::F64(f64::from(*self))
    }
}
impl Encode for AssetRef {
    fn encode(&self) -> V {
        V::Asset(self.clone())
    }
}
impl<T: Encode> Encode for Vec<T> {
    fn encode(&self) -> V {
        V::List(self.iter().map(Encode::encode).collect())
    }
}
macro_rules! record{
 ($ty:ty,$($field:ident),+) => {
 impl Encode for $ty{fn encode(&self)->V{V::Record(BTreeMap::from([$((stringify!($field).to_owned(), self.$field.encode())),+]))}}
 }
}
record!(Limits, min_pan, max_pan, min_tilt, max_tilt);
record!(Node, id, capabilities);
record!(
    Device,
    id,
    kind,
    endpoint,
    profile,
    mode,
    universe,
    address,
    limits,
    capabilities
);
record!(Route, from, to, protocol);
record!(Venue, id, version, nodes, devices, routes);
record!(Role, id, kind, requirements);
record!(Production, id, version, roles);

fn failure(message: impl Into<String>) -> VenueDiagnostic {
    error("E_VENUE_POLICY", message)
}
fn text<'a>(value: &'a V, key: &str) -> Result<&'a str, VenueDiagnostic> {
    match value.as_record().and_then(|r| r.get(key)) {
        Some(V::String(s)) => Ok(s),
        _ => Err(failure(format!("invalid field {key}"))),
    }
}
fn diagnostics(value: &V) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
    value
        .as_list()
        .ok_or_else(|| failure("expected diagnostics"))?
        .iter()
        .map(|v| {
            let name = text(v, "code")?;
            let code = CODES
                .iter()
                .copied()
                .find(|c| *c == name)
                .ok_or_else(|| failure(format!("unknown venue diagnostic {name}")))?;
            Ok(error(code, text(v, "message")?))
        })
        .collect()
}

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

/// A checked snapshot. Recreate after replacing any package in the registry.
pub struct VenuePolicy {
    env: FunctionEnv,
    limits: EvalLimits,
}
fn inventory(v: &Venue) -> Result<V, VenueDiagnostic> {
    // Reject bad asset kinds before crossing the typed Asset<Gdtf> boundary.
    if let Some(device) = v.devices.iter().find(|d| d.profile.kind != "Gdtf") {
        return Err(error(
            "E_VENUE_PROFILE",
            format!(
                "venue device `{}` profile has kind `{}`, expected `Gdtf`",
                device.id, device.profile.kind
            ),
        ));
    }
    Ok(v.encode())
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
        if !registry.has_package("venue") {
            return Err(failure("missing venue package"));
        }
        let mut env = FunctionEnv::new(registry);
        if let Some(e) = env.check_package("venue").first() {
            return Err(failure(e.to_string()));
        }
        Ok(Self {
            env,
            limits: EvalLimits::default(),
        })
    }
    pub fn with_limits(mut self, limits: EvalLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Require the same boundary types as the bundled policy. Helper functions
    /// and their bodies are intentionally free to vary across productions.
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
            if policy.env.record_fields(&key).map_err(invalid)?
                != reference.env.record_fields(&key).map_err(invalid)?
            {
                return Err(failure(format!("incompatible venue record `{name}`")));
            }
        }
        for name in [
            "validate_inventory",
            "validate_venue",
            "validate_roles",
            "plan_bindings",
            "check_assignments",
            "finish_resolution",
            "resolve",
            "compare_observed",
        ] {
            let key = format!("venue::{name}");
            let actual = policy.env.check_export("venue", &key).map_err(invalid)?;
            let expected = reference.env.check_export("venue", &key).map_err(invalid)?;
            if actual.return_type != expected.return_type
                || !actual
                    .params
                    .iter()
                    .map(|(_, t)| t)
                    .eq(expected.params.iter().map(|(_, t)| t))
            {
                return Err(failure(format!("incompatible venue export `{name}`")));
            }
        }
        Ok(policy)
    }

    fn call(&mut self, name: &str, args: Vec<V>) -> Result<V, VenueDiagnostic> {
        self.env
            .call("venue", name, args, &self.limits)
            .map_err(|e| failure(e.to_string()))
    }
    pub fn validate_inventory(
        &mut self,
        v: &Venue,
        p: &Production,
    ) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
        diagnostics(&self.inventory_errors(v, p)?)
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

record!(Binding, role, resource, capabilities);
record!(
    Deployment,
    production,
    production_version,
    venue,
    venue_version,
    bindings,
    release
);

impl VenuePolicy {
    fn inventory_errors(&mut self, v: &Venue, p: &Production) -> Result<V, VenueDiagnostic> {
        let V::List(mut issues) = self.call("validate_venue", vec![inventory(v)?])? else {
            return Err(failure("invalid inventory diagnostics"));
        };
        let V::List(roles) = self.call("validate_roles", vec![p.encode()])? else {
            return Err(failure("invalid role diagnostics"));
        };
        issues.extend(roles);
        Ok(V::List(issues))
    }
    fn resolution(
        &mut self,
        p: &Production,
        v: &Venue,
        d: Option<&Deployment>,
        required: V,
    ) -> Result<V, VenueDiagnostic> {
        let errors = self.inventory_errors(v, p)?;
        let plan = self.call(
            "plan_bindings",
            vec![
                p.encode(),
                v.encode(),
                V::Option(d.map(|d| Box::new(d.encode()))),
            ],
        )?;
        let candidates = plan
            .as_record()
            .and_then(|r| r.get("candidates"))
            .ok_or_else(|| failure("invalid assignment plan"))?;
        let conflicts = self.call("check_assignments", vec![candidates.clone(), v.encode()])?;
        self.call(
            "finish_resolution",
            vec![plan, v.encode(), required, errors, conflicts],
        )
    }
    pub fn resolve(
        &mut self,
        p: &Production,
        graph: &Graph,
        v: &Venue,
        d: Option<&Deployment>,
    ) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
        let required = bound_fixture_bindings(graph);
        let value = self
            .resolution(p, v, d, required.encode())
            .map_err(|e| vec![e])?;
        match value {
            V::ResultOk(result) => decode(&result, p, v, &required).map_err(|e| vec![e]),
            V::ResultErr(errors) => match diagnostics(&errors) {
                Ok(list) if !list.is_empty() => Err(list),
                _ => Err(vec![failure("invalid resolution diagnostics")]),
            },
            _ => Err(vec![failure("expected resolution result")]),
        }
    }
}

fn decode(
    value: &V,
    p: &Production,
    v: &Venue,
    required: &[String],
) -> Result<ResolvedDeployment, VenueDiagnostic> {
    let release =
        ReleasePolicy::parse(text(value, "release")?).ok_or_else(|| failure("invalid release"))?;
    let rows = value
        .as_record()
        .and_then(|r| r.get("bindings"))
        .and_then(V::as_list)
        .ok_or_else(|| failure("missing bindings"))?;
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
    for row in rows {
        let id = text(row, "role")?;
        let resource = text(row, "resource")?;
        let role = *roles.get(id).ok_or_else(|| failure("unknown role"))?;
        let device = *devices
            .get(resource)
            .ok_or_else(|| failure("unknown resource"))?;
        if !used.insert(resource) || bindings.contains_key(id) {
            return Err(failure("duplicate assignment"));
        }
        bindings.insert(
            id.to_owned(),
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

record!(ObservedDevice, id, kind, endpoint, capabilities);
record!(Observed, venue, devices);

impl VenuePolicy {
    pub fn compare_observed(
        &mut self,
        venue: &Venue,
        observed: &Observed,
    ) -> Result<Vec<VenueDiagnostic>, VenueDiagnostic> {
        diagnostics(&self.call(
            "compare_observed",
            vec![inventory(venue)?, observed.encode()],
        )?)
    }
}
