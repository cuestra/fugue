//! Venue inventory, logical bindings and deployment resolution.
//!
//! Venue and production documents are Fugue structural descriptors. This
//! crate extracts them from compiled graphs, resolves logical roles to
//! configured venue resources, and provides the deployment boundary used by
//! the CLI. It is deliberately outside `fugue-runtime` and `fugue-compiler`.

use std::collections::{BTreeMap, BTreeSet};

use fugue_ir::{AssetRef, Graph, Structure, StructureValue};
use fugue_lighting::BOUND_FIXTURE_KIND;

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

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub min_pan: f64,
    pub max_pan: f64,
    pub min_tilt: f64,
    pub max_tilt: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub kind: String,
    pub endpoint: String,
    pub profile: AssetRef,
    pub mode: String,
    pub universe: u16,
    pub address: u16,
    pub limits: Limits,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObservedDevice {
    pub id: String,
    pub kind: String,
    pub endpoint: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observed {
    pub venue: String,
    pub devices: Vec<ObservedDevice>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub from: String,
    pub to: String,
    pub protocol: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Venue {
    pub id: String,
    pub version: String,
    pub nodes: Vec<Node>,
    pub devices: Vec<Device>,
    pub routes: Vec<Route>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub kind: String,
    pub requirements: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Production {
    pub id: String,
    pub version: String,
    pub roles: Vec<Role>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub role: String,
    pub resource: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

fn integral(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
    minimum: f64,
    maximum: f64,
) -> Result<u16, VenueDiagnostic> {
    let value = scalar(fields, name, what)?;
    if !value.is_finite() || value.fract() != 0.0 || value < minimum || value > maximum {
        return Err(error(
            "E_VENUE_RANGE",
            format!(
                "{what} field `{name}` must be an integer in {}..={}",
                minimum as u64, maximum as u64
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

fn asset(
    fields: &BTreeMap<String, StructureValue>,
    name: &str,
    what: &str,
) -> Result<AssetRef, VenueDiagnostic> {
    match fields.get(name) {
        Some(StructureValue::Asset(value)) => Ok(value.clone()),
        Some(_) => Err(error(
            "E_VENUE_VALUE",
            format!("{what} field `{name}` must be an Asset"),
        )),
        None => Err(error(
            "E_VENUE_VALUE",
            format!("{what} is missing field `{name}`"),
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
            profile: asset(device, "profile", &what)?,
            mode: string(device, "mode", &what)?,
            universe: integral(device, "universe", &what, 1.0, 63_999.0)?,
            address: integral(device, "address", &what, 1.0, 512.0)?,
            limits: parse_limits(
                device.get("limits").ok_or_else(|| {
                    error("E_VENUE_VALUE", format!("{what} is missing field `limits`"))
                })?,
                &format!("{what} limits"),
            )?,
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

pub fn compare_observed(venue: &Venue, observed: &Observed) -> Vec<VenueDiagnostic> {
    let mut diagnostics = Vec::new();
    if observed.venue != venue.id {
        diagnostics.push(error(
            "E_VENUE_OBSERVED_VENUE",
            format!(
                "observed snapshot is for venue `{}`, not configured venue `{}`",
                observed.venue, venue.id
            ),
        ));
    }
    let configured = venue
        .devices
        .iter()
        .map(|device| (device.id.as_str(), device))
        .collect::<BTreeMap<_, _>>();
    let seen = observed
        .devices
        .iter()
        .map(|device| (device.id.as_str(), device))
        .collect::<BTreeMap<_, _>>();
    for device in &venue.devices {
        let Some(found) = seen.get(device.id.as_str()) else {
            diagnostics.push(error(
                "E_VENUE_OBSERVED_MISSING",
                format!("configured device `{}` was not observed", device.id),
            ));
            continue;
        };
        if found.kind != device.kind || found.endpoint != device.endpoint {
            diagnostics.push(error(
                "E_VENUE_OBSERVED_MISMATCH",
                format!(
                    "observed device `{}` is `{}` at `{}`, configured as `{}` at `{}`",
                    device.id, found.kind, found.endpoint, device.kind, device.endpoint
                ),
            ));
        }
        let configured_caps = device.capabilities.iter().cloned().collect::<BTreeSet<_>>();
        let observed_caps = found.capabilities.iter().cloned().collect::<BTreeSet<_>>();
        if configured_caps != observed_caps {
            diagnostics.push(error(
                "E_VENUE_OBSERVED_MISMATCH",
                format!(
                    "observed device `{}` capabilities differ from configured inventory",
                    device.id
                ),
            ));
        }
    }
    for device in &observed.devices {
        if !configured.contains_key(device.id.as_str()) {
            diagnostics.push(error(
                "E_VENUE_OBSERVED_UNEXPECTED",
                format!("unexpected observed device `{}`", device.id),
            ));
        }
    }
    diagnostics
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

fn validate_common(venue: &Venue, production: &Production) -> Vec<VenueDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut node_ids = BTreeSet::new();
    for node in &venue.nodes {
        if node.id.trim().is_empty() {
            diagnostics.push(error("E_VENUE_NODE", "venue node has an empty id"));
        } else if !node_ids.insert(node.id.clone()) {
            diagnostics.push(error(
                "E_VENUE_DUPLICATE_ID",
                format!("venue node `{}` is declared twice", node.id),
            ));
        }
    }
    let mut device_ids = BTreeSet::new();
    for device in &venue.devices {
        if device.id.trim().is_empty() {
            diagnostics.push(error("E_VENUE_DEVICE", "venue device has an empty id"));
        } else if !device_ids.insert(device.id.clone()) {
            diagnostics.push(error(
                "E_VENUE_DUPLICATE_ID",
                format!("venue device `{}` is declared twice", device.id),
            ));
        }
        if device.kind.trim().is_empty() || device.endpoint.trim().is_empty() {
            diagnostics.push(error(
                "E_VENUE_DEVICE",
                format!("venue device `{}` needs a kind and endpoint", device.id),
            ));
        }
        if device.profile.kind != "Gdtf" {
            diagnostics.push(error(
                "E_VENUE_PROFILE",
                format!(
                    "venue device `{}` profile has kind `{}`, expected `Gdtf`",
                    device.id, device.profile.kind
                ),
            ));
        }
        if device.limits.min_pan >= device.limits.max_pan
            || device.limits.min_tilt >= device.limits.max_tilt
        {
            diagnostics.push(error(
                "E_VENUE_LIMITS",
                format!("venue device `{}` has reversed limits", device.id),
            ));
        }
    }
    for route in &venue.routes {
        if !node_ids.contains(&route.from) || !node_ids.contains(&route.to) {
            diagnostics.push(error(
                "E_VENUE_ROUTE",
                format!(
                    "venue route `{}` -> `{}` names an unknown node",
                    route.from, route.to
                ),
            ));
        }
        if route.protocol.trim().is_empty() {
            diagnostics.push(error(
                "E_VENUE_ROUTE",
                format!(
                    "venue route `{}` -> `{}` has no protocol",
                    route.from, route.to
                ),
            ));
        }
    }
    let mut role_ids = BTreeSet::new();
    for role in &production.roles {
        if role.id.trim().is_empty() {
            diagnostics.push(error("E_VENUE_ROLE", "production role has an empty id"));
        } else if !role_ids.insert(role.id.clone()) {
            diagnostics.push(error(
                "E_VENUE_DUPLICATE_ID",
                format!("production role `{}` is declared twice", role.id),
            ));
        }
        if role.kind.trim().is_empty() {
            diagnostics.push(error(
                "E_VENUE_ROLE",
                format!("production role `{}` has an empty kind", role.id),
            ));
        }
    }
    diagnostics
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

pub fn resolve(
    production: &Production,
    graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
) -> Result<ResolvedDeployment, Vec<VenueDiagnostic>> {
    let mut diagnostics = validate_common(venue, production);
    let devices = venue
        .devices
        .iter()
        .map(|device| (device.id.clone(), device.clone()))
        .collect::<BTreeMap<_, _>>();
    let roles = production
        .roles
        .iter()
        .map(|role| (role.id.clone(), role.clone()))
        .collect::<BTreeMap<_, _>>();

    let mut mapping: BTreeMap<String, String> = BTreeMap::new();
    let mut binding_capabilities: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(deployment) = deployment {
        if deployment.production != production.id
            || deployment.production_version != production.version
        {
            diagnostics.push(error(
                "E_VENUE_REVISION",
                format!(
                    "deployment targets production `{}` version `{}`, not `{}` version `{}`",
                    deployment.production,
                    deployment.production_version,
                    production.id,
                    production.version
                ),
            ));
        }
        if deployment.venue != venue.id || deployment.venue_version != venue.version {
            diagnostics.push(error(
                "E_VENUE_REVISION",
                format!(
                    "deployment targets venue `{}` version `{}`, not `{}` version `{}`",
                    deployment.venue, deployment.venue_version, venue.id, venue.version
                ),
            ));
        }
        for binding in &deployment.bindings {
            if !roles.contains_key(&binding.role) {
                diagnostics.push(error(
                    "E_VENUE_BINDING",
                    format!("deployment binds unknown role `{}`", binding.role),
                ));
                continue;
            }
            if mapping
                .insert(binding.role.clone(), binding.resource.clone())
                .is_some()
            {
                diagnostics.push(error(
                    "E_VENUE_BINDING",
                    format!("deployment binds role `{}` twice", binding.role),
                ));
                continue;
            }
            binding_capabilities.insert(binding.role.clone(), binding.capabilities.clone());
        }
    } else {
        for role in &production.roles {
            if devices.contains_key(&role.id) {
                mapping.insert(role.id.clone(), role.id.clone());
            }
        }
    }

    let mut used_resources = BTreeSet::new();
    let mut resolved = BTreeMap::new();
    for role in &production.roles {
        let Some(resource) = mapping.get(&role.id) else {
            diagnostics.push(error(
                "E_VENUE_UNBOUND",
                format!("production role `{}` has no venue binding", role.id),
            ));
            continue;
        };
        let Some(device) = devices.get(resource) else {
            diagnostics.push(error(
                "E_VENUE_BINDING",
                format!(
                    "production role `{}` binds unknown venue resource `{resource}`",
                    role.id
                ),
            ));
            continue;
        };
        if !used_resources.insert(resource.clone()) {
            diagnostics.push(error(
                "E_VENUE_DUPLICATE_RESOURCE",
                format!("venue resource `{resource}` is bound to more than one role"),
            ));
        }
        if role.kind != device.kind {
            diagnostics.push(error(
                "E_VENUE_CAPABILITY",
                format!(
                    "role `{}` expects kind `{}` but resource `{resource}` is `{}`",
                    role.id, role.kind, device.kind
                ),
            ));
        }
        for requirement in &role.requirements {
            if !device.capabilities.contains(requirement) {
                diagnostics.push(error(
                    "E_VENUE_CAPABILITY",
                    format!(
                        "resource `{resource}` lacks required capability `{requirement}` for role `{}`",
                        role.id
                    ),
                ));
            }
        }
        if let Some(capabilities) = binding_capabilities.get(&role.id) {
            for capability in capabilities {
                if !device.capabilities.contains(capability) {
                    diagnostics.push(error(
                        "E_VENUE_CAPABILITY",
                        format!(
                            "resource `{resource}` lacks binding capability `{capability}` for role `{}`",
                            role.id
                        ),
                    ));
                }
            }
        }
        resolved.insert(
            role.id.clone(),
            ResolvedBinding {
                role: role.clone(),
                device: device.clone(),
            },
        );
    }

    for binding in bound_fixture_bindings(graph) {
        if !resolved.contains_key(&binding) {
            diagnostics.push(error(
                "E_VENUE_UNBOUND",
                format!("graph binding `{binding}` has no resolved production role"),
            ));
        }
    }

    let release = match deployment {
        Some(deployment) => match ReleasePolicy::parse(&deployment.release) {
            Some(policy) => policy,
            None => {
                diagnostics.push(error(
                    "E_VENUE_RELEASE",
                    format!("unknown deployment release policy `{}`", deployment.release),
                ));
                ReleasePolicy::Stop
            }
        },
        None => ReleasePolicy::Stop,
    };
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    Ok(ResolvedDeployment {
        production: production.clone(),
        venue: venue.clone(),
        bindings: resolved,
        release,
    })
}

pub fn bound_fixture_bindings(graph: &Graph) -> Vec<String> {
    let mut bindings = Vec::new();
    for operator in &graph.operators {
        if operator.kind != BOUND_FIXTURE_KIND {
            continue;
        }
        let endpoint = fugue_ir::Endpoint::new(operator.id.clone(), "binding");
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

/// Build the synthetic lighting patch view of a venue's fixture devices and
/// reuse the lighting validator for profile, mode, footprint, range and limit
/// checks. Non-fixture devices are ignored by this lighting-specific view.
fn validate_venue_patches(venue: &Venue, asset_root: &std::path::Path) -> Vec<VenueDiagnostic> {
    let mut fixtures = Vec::new();
    for device in &venue.devices {
        if device.kind != "fixture" {
            continue;
        }
        let limits = StructureValue::Record(BTreeMap::from([
            (
                "min_pan".to_owned(),
                StructureValue::F64(device.limits.min_pan),
            ),
            (
                "max_pan".to_owned(),
                StructureValue::F64(device.limits.max_pan),
            ),
            (
                "min_tilt".to_owned(),
                StructureValue::F64(device.limits.min_tilt),
            ),
            (
                "max_tilt".to_owned(),
                StructureValue::F64(device.limits.max_tilt),
            ),
        ]));
        fixtures.push(StructureValue::Record(BTreeMap::from([
            ("id".to_owned(), StructureValue::String(device.id.clone())),
            (
                "profile".to_owned(),
                StructureValue::Asset(device.profile.clone()),
            ),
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
    fugue_lighting::patch::validate_graph(&graph, asset_root)
        .into_iter()
        .map(|diagnostic| VenueDiagnostic {
            code: diagnostic.code,
            message: format!("venue `{}`: {}", venue.id, diagnostic.message),
        })
        .collect()
}

/// Run structural preflight for one production graph, venue and optional
/// deployment. This never opens network connections or physical devices.
pub fn preflight(
    production_graph: &Graph,
    venue: &Venue,
    deployment: Option<&Deployment>,
    asset_root: &std::path::Path,
) -> Vec<VenueDiagnostic> {
    let mut diagnostics = Vec::new();
    match extract_production(production_graph) {
        Ok(production) => {
            diagnostics.extend(validate_venue_patches(venue, asset_root));
            if let Err(errors) = resolve(&production, production_graph, venue, deployment) {
                diagnostics.extend(errors);
            }
        }
        Err(error) => diagnostics.push(error),
    }
    diagnostics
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
