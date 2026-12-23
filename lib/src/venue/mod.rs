//! Venue inventory, logical bindings and deployment resolution.
//!
//! Venue and production documents are Fugue structural descriptors. This
//! crate extracts them from compiled graphs, resolves logical roles to
//! configured venue resources, and provides the deployment boundary used by
//! the CLI. It is deliberately outside `fugue-runtime` and `fugue-compiler`.

use std::collections::{BTreeMap, BTreeSet};

use crate::lighting::{BOUND_FIXTURE_KIND, DIMMABLE_LIGHT_KIND, RGB_LIGHT_KIND};
use fugue_lang_core::compiler::PackageRegistry;
use fugue_lang_core::ir::{AssetRef, Graph, Structure, StructureValue};
use fugue_lang_core::pure::FugueValue;
#[cfg(test)]
mod oracle;
mod policy;
pub use policy::VenuePolicy;
#[cfg(test)]
mod parity;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VenueDiagnostic {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for VenueDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Limits {
    pub min_pan: f64,
    pub max_pan: f64,
    pub min_tilt: f64,
    pub max_tilt: f64,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Node {
    pub id: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Device {
    pub id: String,
    pub kind: String,
    pub endpoint: String,
    pub profile: Option<AssetRef>,
    pub mode: String,
    pub universe: u16,
    pub address: u16,
    pub limits: Option<Limits>,
    pub pin: String,
    pub hardware_address: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct ObservedDevice {
    pub id: String,
    pub kind: String,
    pub endpoint: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Observed {
    pub venue: String,
    pub devices: Vec<ObservedDevice>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Route {
    pub from: String,
    pub to: String,
    pub protocol: String,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
pub struct Venue {
    pub id: String,
    pub version: String,
    pub nodes: Vec<Node>,
    pub devices: Vec<Device>,
    pub routes: Vec<Route>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Role {
    pub id: String,
    pub kind: String,
    pub requirements: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Production {
    pub id: String,
    pub version: String,
    pub roles: Vec<Role>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Binding {
    pub role: String,
    pub resource: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
pub struct Deployment {
    pub production: String,
    pub production_version: String,
    pub venue: String,
    pub venue_version: String,
    pub bindings: Vec<Binding>,
    pub release: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedBinding {
    pub role: Role,
    pub device: Device,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReleasePolicy {
    #[default]
    Stop,
    Hold,
}

impl ReleasePolicy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "stop" => Some(Self::Stop),
            "hold" => Some(Self::Hold),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedDeployment {
    pub production: Production,
    pub venue: Venue,
    pub bindings: BTreeMap<String, ResolvedBinding>,
    pub release: ReleasePolicy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub resource: String,
    pub owner: String,
    pub epoch: u64,
    pub revision: u64,
    pub expires_at_ns: i64,
    pub release: ReleasePolicy,
}

/// Exclusive resource leases with monotonically increasing fencing epochs.
#[derive(Clone, Debug, Default)]
pub struct ResourceManager {
    leases: BTreeMap<String, Lease>,
    next_epoch: u64,
}

impl ResourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn acquire(
        &mut self,
        resource: &str,
        owner: &str,
        revision: u64,
        now_ns: i64,
        ttl_ns: i64,
        release: ReleasePolicy,
    ) -> Result<Lease, VenueDiagnostic> {
        if owner.trim().is_empty() || ttl_ns <= 0 {
            return Err(error(
                "E_VENUE_LEASE",
                "lease requires a non-empty owner and positive ttl",
            ));
        }
        if let Some(current) = self.leases.get(resource)
            && current.expires_at_ns > now_ns
            && current.owner != owner
        {
            return Err(error(
                "E_VENUE_LEASE_CONFLICT",
                format!(
                    "resource `{resource}` is owned by `{}` until {}ns",
                    current.owner, current.expires_at_ns
                ),
            ));
        }
        self.next_epoch = self.next_epoch.saturating_add(1);
        let lease = Lease {
            resource: resource.to_owned(),
            owner: owner.to_owned(),
            epoch: self.next_epoch,
            revision,
            expires_at_ns: now_ns.saturating_add(ttl_ns),
            release,
        };
        self.leases.insert(resource.to_owned(), lease.clone());
        Ok(lease)
    }

    pub fn validate_write(
        &self,
        resource: &str,
        owner: &str,
        epoch: u64,
        now_ns: i64,
    ) -> Result<(), VenueDiagnostic> {
        let Some(lease) = self.leases.get(resource) else {
            return Err(error(
                "E_VENUE_STALE_LEASE",
                format!("resource `{resource}` has no active lease"),
            ));
        };
        if lease.owner != owner || lease.epoch != epoch {
            return Err(error(
                "E_VENUE_STALE_LEASE",
                format!(
                    "resource `{resource}` rejected stale owner `{owner}` epoch {epoch}; current owner is `{}` epoch {}",
                    lease.owner, lease.epoch
                ),
            ));
        }
        if lease.expires_at_ns <= now_ns {
            return Err(error(
                "E_VENUE_LEASE_EXPIRED",
                format!(
                    "resource `{resource}` lease expired at {}ns",
                    lease.expires_at_ns
                ),
            ));
        }
        Ok(())
    }

    pub fn release(
        &mut self,
        resource: &str,
        owner: &str,
        epoch: u64,
    ) -> Result<(), VenueDiagnostic> {
        let Some(lease) = self.leases.get(resource) else {
            return Err(error(
                "E_VENUE_STALE_LEASE",
                format!("resource `{resource}` has no lease"),
            ));
        };
        if lease.owner != owner || lease.epoch != epoch {
            return Err(error(
                "E_VENUE_STALE_LEASE",
                format!("resource `{resource}` lease is owned by another holder"),
            ));
        }
        self.leases.remove(resource);
        Ok(())
    }

    pub fn reserve_deployment(
        &mut self,
        deployment: &ResolvedDeployment,
        owner: &str,
        revision: u64,
        now_ns: i64,
        ttl_ns: i64,
    ) -> Result<Vec<Lease>, Vec<VenueDiagnostic>> {
        let mut leases = Vec::new();
        for binding in deployment.bindings.values() {
            match self.acquire(
                &binding.device.id,
                owner,
                revision,
                now_ns,
                ttl_ns,
                deployment.release,
            ) {
                Ok(lease) => leases.push(lease),
                Err(diagnostic) => {
                    for lease in leases {
                        let _ = self.release(&lease.resource, &lease.owner, lease.epoch);
                    }
                    return Err(vec![diagnostic]);
                }
            }
        }
        Ok(leases)
    }

    pub fn lease(&self, resource: &str) -> Option<&Lease> {
        self.leases.get(resource)
    }
}

fn error(code: &'static str, message: impl Into<String>) -> VenueDiagnostic {
    VenueDiagnostic {
        code,
        message: message.into(),
    }
}

fn find_structure<'a>(
    graph: &'a Graph,
    schemas: &[&str],
    label: &str,
) -> Result<&'a Structure, VenueDiagnostic> {
    graph
        .structures
        .iter()
        .find(|structure| schemas.iter().any(|schema| *schema == structure.schema))
        .ok_or_else(|| {
            error(
                "E_VENUE_DOCUMENT",
                format!("graph has no {label} structure"),
            )
        })
}

fn record<'a>(
    value: &'a StructureValue,
    what: &str,
) -> Result<&'a BTreeMap<String, StructureValue>, VenueDiagnostic> {
    match value {
        StructureValue::Record(fields) => Ok(fields),
        _ => Err(error("E_VENUE_VALUE", format!("{what} must be a record"))),
    }
}

fn string(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<String, VenueDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be a String"),
        )),
        None => Err(error(
            "E_VENUE_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn scalar(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<f64, VenueDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::F64(value)) => Ok(*value),
        Some(StructureValue::I64(value)) => Ok(*value as f64),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be numeric"),
        )),
        None => Err(error(
            "E_VENUE_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn integral_or_zero(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
    maximum: f64,
) -> Result<u16, VenueDiagnostic> {
    let value = match fields.get(name) {
        None | Some(StructureValue::Option(None)) => return Ok(0),
        Some(StructureValue::Option(Some(value))) => value.as_ref(),
        Some(value) => value,
    };
    match value {
        StructureValue::F64(value) => integral_value(*value, name, what, maximum),
        StructureValue::I64(value) => integral_value(*value as f64, name, what, maximum),
        _ => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be numeric"),
        )),
    }
}

fn integral_value(
    value: f64,
    name: &str,
    what: &str,
    maximum: f64,
) -> Result<u16, VenueDiagnostic> {
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value > maximum {
        return Err(error(
            "E_VENUE_RANGE",
            format!(
                "{what} field `{name}` must be an integer in 0..={}",
                maximum as u64
            ),
        ));
    }
    Ok(value as u16)
}

fn strings(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<Vec<String>, VenueDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::List(values)) => values
            .iter()
            .map(|value| match value {
                StructureValue::String(value) => Ok(value.clone()),
                _ => Err(error(
                    "E_VENUE_VALUE",
                    format!("{what} field `{name}` must be a list of Strings"),
                )),
            })
            .collect(),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be a list"),
        )),
        None => Err(error(
            "E_VENUE_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn optional_asset(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<Option<AssetRef>, VenueDiagnostic> {
    match fields.get(name) {
        None => Ok(None),
        Some(StructureValue::Option(None)) => Ok(None),
        Some(StructureValue::Option(Some(value))) => match value.as_ref() {
            StructureValue::Asset(value) => Ok(Some(value.clone())),
            _ => Err(error(
                "E_VENUE_VALUE",
                format!("{what} field `{name}` must be an Asset"),
            )),
        },
        Some(StructureValue::Asset(value)) => Ok(Some(value.clone())),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be an optional Asset"),
        )),
    }
}

fn string_or_empty(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
) -> Result<String, VenueDiagnostic> {
    match fields.get(name) {
        None | Some(StructureValue::Option(None)) => Ok(String::new()),
        Some(StructureValue::String(value)) => Ok(value.clone()),
        Some(StructureValue::Option(Some(value))) => match value.as_ref() {
            StructureValue::String(value) => Ok(value.clone()),
            _ => Err(error(
                "E_VENUE_VALUE",
                format!("field `{name}` must be a String"),
            )),
        },
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("field `{name}` must be a String"),
        )),
    }
}

fn list<'a>(
    fields: &'a BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<&'a [StructureValue], VenueDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::List(values)) => Ok(values),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be a list"),
        )),
        None => Err(error(
            "E_VENUE_VALUE",
            format!("{what} is missing field `{name}`"),
        )),
    }
}

fn parse_limits(value: &StructureValue, what: &str) -> Result<Limits, VenueDiagnostic> {
    let fields = record(value, what)?;
    Ok(Limits {
        min_pan: scalar(fields, "min_pan", what)?,
        max_pan: scalar(fields, "max_pan", what)?,
        min_tilt: scalar(fields, "min_tilt", what)?,
        max_tilt: scalar(fields, "max_tilt", what)?,
    })
}

fn optional_limits(
    fields: &BTreeMap<String, StructureValue>,
    what: &str,
) -> Result<Option<Limits>, VenueDiagnostic> {
    match fields.get("limits") {
        None | Some(StructureValue::Option(None)) => Ok(None),
        Some(StructureValue::Option(Some(value))) => {
            Ok(Some(parse_limits(value, &format!("{what} limits"))?))
        }
        Some(value) => Ok(Some(parse_limits(value, &format!("{what} limits"))?)),
    }
}

pub fn extract_venue(graph: &Graph) -> Result<Venue, VenueDiagnostic> {
    let structure = find_structure(
        graph,
        &["venue::Venue", "venue.Venue", "venue.venue@1"],
        "venue::Venue",
    )?;
    let fields = record(&structure.value, "venue")?;
    let mut nodes = Vec::new();
    for value in list(fields, "nodes", "venue")? {
        let node = record(value, "venue node")?;
        nodes.push(Node {
            id: string(node, "id", "venue node")?,
            capabilities: strings(node, "capabilities", "venue node")?,
        });
    }
    let mut devices = Vec::new();
    for value in list(fields, "devices", "venue")? {
        let device = record(value, "venue device")?;
        let id = string(device, "id", "venue device")?;
        let what = format!("venue device `{id}`");
        devices.push(Device {
            id,
            kind: string(device, "kind", &what)?,
            endpoint: string(device, "endpoint", &what)?,
            profile: optional_asset(device, "profile", &what)?,
            mode: string_or_empty(device, "mode")?,
            universe: integral_or_zero(device, "universe", &what, 63_999.0)?,
            address: integral_or_zero(device, "address", &what, 512.0)?,
            limits: optional_limits(device, &what)?,
            pin: string_or_empty(device, "pin")?,
            hardware_address: string_or_empty(device, "hardware_address")?,
            capabilities: strings(device, "capabilities", &what)?,
        });
    }
    let mut routes = Vec::new();
    for value in list(fields, "routes", "venue")? {
        let route = record(value, "venue route")?;
        routes.push(Route {
            from: string(route, "from", "venue route")?,
            to: string(route, "to", "venue route")?,
            protocol: string(route, "protocol", "venue route")?,
        });
    }
    Ok(Venue {
        id: string(fields, "id", "venue")?,
        version: string(fields, "version", "venue")?,
        nodes,
        devices,
        routes,
    })
}

pub fn extract_observed(graph: &Graph) -> Result<Observed, VenueDiagnostic> {
    let structure = find_structure(
        graph,
        &["venue::Observed", "venue.Observed", "venue.observed@1"],
        "venue::Observed",
    )?;
    let fields = record(&structure.value, "observed inventory")?;
    let mut devices = Vec::new();
    for value in list(fields, "devices", "observed inventory")? {
        let device = record(value, "observed device")?;
        let id = string(device, "id", "observed device")?;
        let what = format!("observed device `{id}`");
        devices.push(ObservedDevice {
            id,
            kind: string(device, "kind", &what)?,
            endpoint: string(device, "endpoint", &what)?,
            capabilities: strings(device, "capabilities", &what)?,
        });
    }
    Ok(Observed {
        venue: string(fields, "venue", "observed inventory")?,
        devices,
    })
}

pub fn extract_production(graph: &Graph) -> Result<Production, VenueDiagnostic> {
    let structure = find_structure(
        graph,
        &[
            "venue::Production",
            "venue.Production",
            "venue.production@1",
        ],
        "venue::Production",
    )?;
    let fields = record(&structure.value, "production")?;
    let mut roles = Vec::new();
    for value in list(fields, "roles", "production")? {
        let role = record(value, "production role")?;
        roles.push(Role {
            id: string(role, "id", "production role")?,
            kind: string(role, "kind", "production role")?,
            requirements: strings(role, "requirements", "production role")?,
        });
    }
    Ok(Production {
        id: string(fields, "id", "production")?,
        version: string(fields, "version", "production")?,
        roles,
    })
}

pub fn extract_deployment(graph: &Graph) -> Result<Deployment, VenueDiagnostic> {
    let structure = find_structure(
        graph,
        &[
            "venue::Deployment",
            "venue.Deployment",
            "venue.deployment@1",
        ],
        "venue::Deployment",
    )?;
    let fields = record(&structure.value, "deployment")?;
    let mut bindings = Vec::new();
    for value in list(fields, "bindings", "deployment")? {
        let binding = record(value, "deployment binding")?;
        bindings.push(Binding {
            role: string(binding, "role", "deployment binding")?,
            resource: string(binding, "resource", "deployment binding")?,
            capabilities: strings(binding, "capabilities", "deployment binding")?,
        });
    }
    Ok(Deployment {
        production: string(fields, "production", "deployment")?,
        production_version: string(fields, "production_version", "deployment")?,
        venue: string(fields, "venue", "deployment")?,
        venue_version: string(fields, "venue_version", "deployment")?,
        bindings,
        release: string(fields, "release", "deployment")?,
    })
}

fn bundled_policy() -> Result<std::sync::MutexGuard<'static, VenuePolicy>, VenueDiagnostic> {
    use std::sync::{Mutex, OnceLock};
    static POLICY: OnceLock<Result<Mutex<VenuePolicy>, VenueDiagnostic>> = OnceLock::new();
    POLICY
        .get_or_init(|| VenuePolicy::load().map(Mutex::new))
        .as_ref()
        .map_err(Clone::clone)?
        .lock()
        .map_err(|_| error("E_VENUE_POLICY", "venue evaluator lock poisoned"))
}

pub fn compare_observed(venue: &Venue, observed: &Observed) -> Vec<VenueDiagnostic> {
    bundled_policy()
        .and_then(|mut policy| policy.compare_observed(venue, observed))
        .unwrap_or_else(|e| vec![e])
}

pub fn resolve(
    production: &Production,
    graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
    bundled_policy()
        .map_err(|e| vec![e])?
        .resolve(production, graph, venue, deployment)
}

pub fn resolve_graph(
    graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
    let production = match extract_production(graph) {
        Ok(production) => production,
        Err(diagnostic) => return Err(vec![diagnostic]),
    };
    resolve(&production, graph, venue, deployment)
}

pub fn bound_fixture_bindings(graph: &Graph) -> Vec<String> {
    let mut bindings = Vec::new();
    for operator in &graph.operators {
        if !matches!(
            operator.kind.as_str(),
            BOUND_FIXTURE_KIND | DIMMABLE_LIGHT_KIND | RGB_LIGHT_KIND
        ) {
            continue;
        }
        let endpoint = fugue_lang_core::ir::Endpoint::new(operator.id.clone(), "binding");
        let Some(edge) = graph.incoming(&endpoint).next() else {
            continue;
        };
        let Some(producer) = graph.operator(&edge.from.operator) else {
            continue;
        };
        if producer.kind == "fugue.core.constant"
            && let Some(value) = producer.params.string("initial")
            && !bindings.iter().any(|binding| binding == value)
        {
            bindings.push(value.to_owned());
        }
    }
    bindings
}

fn lighting_code(code: &str) -> &'static str {
    match code {
        "E_LIGHTING_PATCH" => "E_LIGHTING_PATCH",
        "E_LIGHTING_FIXTURES" => "E_LIGHTING_FIXTURES",
        "E_LIGHTING_FIXTURE" => "E_LIGHTING_FIXTURE",
        "E_LIGHTING_DUPLICATE_ID" => "E_LIGHTING_DUPLICATE_ID",
        "E_LIGHTING_PROFILE" => "E_LIGHTING_PROFILE",
        "E_LIGHTING_MODE" => "E_LIGHTING_MODE",
        "E_LIGHTING_FOOTPRINT" => "E_LIGHTING_FOOTPRINT",
        "E_LIGHTING_OVERLAP" => "E_LIGHTING_OVERLAP",
        "E_LIGHTING_LIMITS" => "E_LIGHTING_LIMITS",
        "E_LIGHTING_ASSET" => "E_LIGHTING_ASSET",
        "E_LIGHTING_ADDRESS" => "E_LIGHTING_ADDRESS",
        _ => "E_VENUE_POLICY",
    }
}

/// Build the synthetic lighting patch view of a venue's fixture devices and
/// run the package-owned lighting validator for profile, mode, footprint,
/// range and limit checks. Non-fixture devices are ignored by this
/// lighting-specific view.
fn validate_venue_patches(
    registry: &PackageRegistry,
    venue: &Venue,
    asset_root: &std::path::Path,
) -> Vec<VenueDiagnostic> {
    let mut fixtures = Vec::new();
    for device in &venue.devices {
        if device.kind != "fixture" {
            continue;
        }
        let (Some(profile), Some(limits)) = (&device.profile, &device.limits) else {
            continue;
        };
        let limits = StructureValue::Record(BTreeMap::from([
            ("min_pan".to_owned(), StructureValue::F64(limits.min_pan)),
            ("max_pan".to_owned(), StructureValue::F64(limits.max_pan)),
            ("min_tilt".to_owned(), StructureValue::F64(limits.min_tilt)),
            ("max_tilt".to_owned(), StructureValue::F64(limits.max_tilt)),
        ]));
        fixtures.push(StructureValue::Record(BTreeMap::from([
            ("id".to_owned(), StructureValue::String(device.id.clone())),
            ("profile".to_owned(), StructureValue::Asset(profile.clone())),
            (
                "universe".to_owned(),
                StructureValue::F64(device.universe as f64),
            ),
            (
                "address".to_owned(),
                StructureValue::F64(device.address as f64),
            ),
            (
                "mode".to_owned(),
                StructureValue::String(device.mode.clone()),
            ),
            ("limits".to_owned(), limits),
        ])));
    }
    let mut graph = Graph::new("venue");
    graph.structures.push(Structure {
        id: venue.id.clone(),
        schema: "lighting::Patch".to_owned(),
        value: StructureValue::Record(BTreeMap::from([(
            "fixtures".to_owned(),
            StructureValue::List(fixtures),
        )])),
    });
    crate::validators::validate(registry, &graph, &[], asset_root)
        .into_iter()
        .map(|diagnostic| VenueDiagnostic {
            code: lighting_code(&diagnostic.code),
            message: format!("venue `{}`: {}", venue.id, diagnostic.message),
        })
        .collect()
}

/// Validate GDTF profile, mode and address semantics for simple lights and
/// check DMX overlap between lights and fixtures. Fixtures are validated by
/// the package lighting validator; this pass only adds the light rules and
/// cross-kind overlap checks.
fn validate_venue_lights(venue: &Venue, asset_root: &std::path::Path) -> Vec<VenueDiagnostic> {
    struct Occupied {
        universe: u16,
        start: u16,
        end: u16,
        id: String,
        kind: String,
    }
    let mut diagnostics = Vec::new();
    let mut occupied: Vec<Occupied> = Vec::new();
    let resolve_path = |locator: &str| {
        let path = std::path::Path::new(locator);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            asset_root.join(path)
        }
    };
    for device in &venue.devices {
        if device.kind != "fixture" && device.kind != "light" {
            continue;
        }
        let Some(profile_ref) = &device.profile else {
            continue;
        };
        if profile_ref.kind != "Gdtf" {
            continue;
        }
        let path = resolve_path(&profile_ref.locator);
        let profile = match crate::gdtf::load_path(&path) {
            Ok(profile) => profile,
            Err(load_error) => {
                if device.kind == "light" {
                    diagnostics.push(error(
                        "E_LIGHTING_PROFILE",
                        format!(
                            "venue `{}`: light `{}`: profile `{}`: {load_error}",
                            venue.id,
                            device.id,
                            path.display()
                        ),
                    ));
                }
                continue;
            }
        };
        let semantics = match profile.semantics(&device.mode) {
            Ok(semantics) => semantics,
            Err(mode_error) => {
                if device.kind == "light" {
                    diagnostics.push(error(
                        "E_LIGHTING_MODE",
                        format!(
                            "venue `{}`: light `{}` mode `{}`: {mode_error}",
                            venue.id, device.id, device.mode
                        ),
                    ));
                }
                continue;
            }
        };
        if device.kind == "light" {
            let has_rgb = device.capabilities.iter().any(|cap| cap == "lighting.rgb");
            let has_dimmer = device
                .capabilities
                .iter()
                .any(|cap| cap == "lighting.dimmer");
            let has_color =
                semantics.red.is_some() && semantics.green.is_some() && semantics.blue.is_some();
            if has_rgb && !has_color {
                diagnostics.push(error(
                    "E_LIGHTING_MODE",
                    format!(
                        "venue `{}`: light `{}` mode `{}` lacks red, green or blue semantics",
                        venue.id, device.id, device.mode
                    ),
                ));
            }
            if has_dimmer && semantics.dimmer.is_none() {
                diagnostics.push(error(
                    "E_LIGHTING_MODE",
                    format!(
                        "venue `{}`: light `{}` mode `{}` lacks dimmer semantics",
                        venue.id, device.id, device.mode
                    ),
                ));
            }
            if !has_rgb && !has_dimmer && semantics.dimmer.is_none() && !has_color {
                diagnostics.push(error(
                    "E_LIGHTING_MODE",
                    format!(
                        "venue `{}`: light `{}` mode `{}` has no dimmer or RGB semantics",
                        venue.id, device.id, device.mode
                    ),
                ));
            }
            if device.universe == 0 || device.address == 0 {
                diagnostics.push(error(
                    "E_LIGHTING_ADDRESS",
                    format!(
                        "venue `{}`: light `{}` has an invalid DMX universe or address",
                        venue.id, device.id
                    ),
                ));
                continue;
            }
            let end = device.address as u32 + semantics.footprint as u32 - 1;
            if end > 512 {
                diagnostics.push(error(
                    "E_LIGHTING_FOOTPRINT",
                    format!(
                        "venue `{}`: light `{}` footprint {} at address {} crosses universe end",
                        venue.id, device.id, semantics.footprint, device.address
                    ),
                ));
            }
        }
        if device.universe == 0 || device.address == 0 || semantics.footprint == 0 {
            continue;
        }
        let end =
            (device.address as u32 + semantics.footprint as u32 - 1).min(u16::MAX as u32) as u16;
        for other in &occupied {
            if other.universe == device.universe
                && device.address <= other.end
                && other.start <= end
                && (device.kind == "light" || other.kind == "light")
            {
                diagnostics.push(error(
                    "E_LIGHTING_OVERLAP",
                    format!(
                        "venue `{}`: light `{}` overlaps `{}` in universe {} at address {}",
                        venue.id, device.id, other.id, device.universe, device.address
                    ),
                ));
            }
        }
        occupied.push(Occupied {
            universe: device.universe,
            start: device.address,
            end,
            id: device.id.clone(),
            kind: device.kind.clone(),
        });
    }
    diagnostics
}

/// Run structural preflight for one production graph, venue and optional
/// deployment. This never opens network connections or physical devices.
pub fn preflight(
    production_graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
    asset_root: &std::path::Path,
) -> Vec<VenueDiagnostic> {
    preflight_and_resolve(production_graph, venue, deployment, asset_root)
        .err()
        .unwrap_or_default()
}

/// Validate the native patch and retain the successful policy result for execution.
pub fn preflight_and_resolve(
    graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
    asset_root: &std::path::Path,
) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
    bundled_policy()
        .map_err(|e| vec![e])?
        .preflight_and_resolve(graph, venue, deployment, asset_root)
}

impl VenuePolicy {
    pub fn preflight_and_resolve(
        &mut self,
        graph: &Graph,
        venue: &Venue,
        deployment: Option<&Deployment>,
        asset_root: &std::path::Path,
    ) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
        let production = extract_production(graph).map_err(|e| vec![e])?;
        let mut diagnostics = validate_venue_patches(&self.registry, venue, asset_root);
        diagnostics.extend(validate_venue_lights(venue, asset_root));
        match self.resolve(&production, graph, venue, deployment) {
            Ok(result) if diagnostics.is_empty() => Ok(result),
            Ok(_) => Err(diagnostics),
            Err(errors) => {
                diagnostics.extend(errors);
                Err(diagnostics)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease_manager() -> ResourceManager {
        ResourceManager::new()
    }

    #[test]
    fn exclusive_leases_reject_a_second_owner() {
        let mut manager = lease_manager();
        let first = manager
            .acquire("stage.dmx-1", "owner-a", 7, 0, 1_000, ReleasePolicy::Stop)
            .unwrap();
        let conflict = manager
            .acquire("stage.dmx-1", "owner-b", 7, 100, 1_000, ReleasePolicy::Stop)
            .unwrap_err();
        assert_eq!(conflict.code, "E_VENUE_LEASE_CONFLICT");
        manager
            .release("stage.dmx-1", "owner-a", first.epoch)
            .unwrap();
        assert!(
            manager
                .acquire("stage.dmx-1", "owner-b", 7, 200, 1_000, ReleasePolicy::Stop)
                .is_ok()
        );
    }

    #[test]
    fn expired_lease_rejects_stale_fencing_epoch() {
        let mut manager = lease_manager();
        let old = manager
            .acquire("stage.dmx-1", "owner-a", 7, 0, 10, ReleasePolicy::Stop)
            .unwrap();
        assert_eq!(
            manager
                .validate_write("stage.dmx-1", "owner-a", old.epoch, 10)
                .unwrap_err()
                .code,
            "E_VENUE_LEASE_EXPIRED"
        );
        let new = manager
            .acquire("stage.dmx-1", "owner-b", 7, 20, 100, ReleasePolicy::Stop)
            .unwrap();
        assert!(new.epoch > old.epoch);
        assert_eq!(
            manager
                .validate_write("stage.dmx-1", "owner-a", old.epoch, 30)
                .unwrap_err()
                .code,
            "E_VENUE_STALE_LEASE"
        );
        manager
            .validate_write("stage.dmx-1", "owner-b", new.epoch, 30)
            .unwrap();
    }

    #[test]
    fn release_policies_are_parsed() {
        assert_eq!(ReleasePolicy::parse("stop"), Some(ReleasePolicy::Stop));
        assert_eq!(ReleasePolicy::parse("hold"), Some(ReleasePolicy::Hold));
        assert_eq!(ReleasePolicy::parse("unknown"), None);
    }
}
