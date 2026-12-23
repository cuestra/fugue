//! Frozen Rust reference for differential tests.
use super::*;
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

fn valid_universe(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && (1.0..=63_999.0).contains(&value)
}

fn valid_address(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && (1.0..=512.0).contains(&value)
}

fn valid_limits(limits: &Limits) -> bool {
    limits.min_pan.is_finite()
        && limits.max_pan.is_finite()
        && limits.min_tilt.is_finite()
        && limits.max_tilt.is_finite()
        && limits.min_pan < limits.max_pan
        && limits.min_tilt < limits.max_tilt
}

fn dmx_errors(device: &Device, diagnostics: &mut Vec<VenueDiagnostic>) {
    if !valid_universe(device.universe as f64) {
        diagnostics.push(error(
            "E_VENUE_DEVICE_CONFIG",
            format!(
                "venue device `{}` field `universe` must be an integer in 1..=63999",
                device.id
            ),
        ));
    }
    if !valid_address(device.address as f64) {
        diagnostics.push(error(
            "E_VENUE_DEVICE_CONFIG",
            format!(
                "venue device `{}` field `address` must be an integer in 1..=512",
                device.id
            ),
        ));
    }
}

fn limits_errors(device: &Device, diagnostics: &mut Vec<VenueDiagnostic>) {
    if let Some(limits) = &device.limits
        && !valid_limits(limits)
    {
        diagnostics.push(error(
            "E_VENUE_LIMITS",
            format!("venue device `{}` has reversed limits", device.id),
        ));
    }
}

fn profile_errors(device: &Device, required: bool, diagnostics: &mut Vec<VenueDiagnostic>) {
    match &device.profile {
        None => {
            if required {
                diagnostics.push(error(
                    "E_VENUE_PROFILE",
                    format!(
                        "venue device `{}` kind `{}` requires a Gdtf profile",
                        device.id, device.kind
                    ),
                ));
            }
        }
        Some(profile) if profile.kind != "Gdtf" => diagnostics.push(error(
            "E_VENUE_PROFILE",
            format!(
                "venue device `{}` profile has kind `{}`, expected `Gdtf`",
                device.id, profile.kind
            ),
        )),
        Some(_) => {}
    }
}

fn has_fixture_fields(device: &Device) -> bool {
    device.profile.is_some()
        || !device.mode.trim().is_empty()
        || device.universe != 0
        || device.address != 0
        || device.limits.is_some()
}

fn check_device_kind(device: &Device, diagnostics: &mut Vec<VenueDiagnostic>) {
    match device.kind.as_str() {
        "fixture" => {
            profile_errors(device, true, diagnostics);
            if device.mode.trim().is_empty() {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!("fixture `{}` needs a non-empty DMX mode", device.id),
                ));
            }
            if device.limits.is_none() {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!("fixture `{}` needs pan/tilt limits", device.id),
                ));
            } else {
                limits_errors(device, diagnostics);
            }
            dmx_errors(device, diagnostics);
        }
        "light" => {
            profile_errors(device, false, diagnostics);
            if device.profile.is_some() {
                if device.mode.trim().is_empty() {
                    diagnostics.push(error(
                        "E_VENUE_DEVICE_CONFIG",
                        format!("light `{}` needs a non-empty DMX mode", device.id),
                    ));
                }
                limits_errors(device, diagnostics);
                dmx_errors(device, diagnostics);
            } else {
                if !device.mode.trim().is_empty() || device.universe != 0 || device.address != 0 {
                    diagnostics.push(error(
                        "E_VENUE_DEVICE_CONFIG",
                        format!(
                            "light `{}` has DMX fields without a Gdtf profile",
                            device.id
                        ),
                    ));
                }
                if device.pin.trim().is_empty() && device.hardware_address.trim().is_empty() {
                    diagnostics.push(error(
                        "E_VENUE_DEVICE_CONFIG",
                        format!(
                            "light `{}` needs a Gdtf profile with DMX addressing, or a pin or hardware address",
                            device.id
                        ),
                    ));
                }
                limits_errors(device, diagnostics);
            }
        }
        "sensor" => {
            if device.pin.trim().is_empty() && device.hardware_address.trim().is_empty() {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!("sensor `{}` needs a pin or hardware address", device.id),
                ));
            }
            if has_fixture_fields(device) {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!(
                        "sensor `{}` must not declare GDTF profile or DMX fields",
                        device.id
                    ),
                ));
            }
        }
        "speaker" | "audio_output" => {
            if device.hardware_address.trim().is_empty() {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!("speaker `{}` needs a hardware address", device.id),
                ));
            }
            if has_fixture_fields(device) || !device.pin.trim().is_empty() {
                diagnostics.push(error(
                    "E_VENUE_DEVICE_CONFIG",
                    format!(
                        "speaker `{}` must not declare GPIO, GDTF profile or DMX fields",
                        device.id
                    ),
                ));
            }
        }
        _ => {
            profile_errors(device, false, diagnostics);
            if device.profile.is_some() {
                dmx_errors(device, diagnostics);
            }
            limits_errors(device, diagnostics);
        }
    }
}

pub(super) fn validate_common(venue: &Venue, production: &Production) -> Vec<VenueDiagnostic> {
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
        check_device_kind(device, &mut diagnostics);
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
    let mut pins: Vec<(String, String)> = Vec::new();
    for device in &venue.devices {
        let pin = device.pin.trim();
        if pin.is_empty() {
            continue;
        }
        if let Some((_, other)) = pins.iter().find(|(used, _)| used == pin) {
            diagnostics.push(error(
                "E_VENUE_PIN_CONFLICT",
                format!(
                    "venue devices `{other}` and `{}` both use pin `{pin}`",
                    device.id
                ),
            ));
        } else {
            pins.push((pin.to_owned(), device.id.clone()));
        }
    }
    let mut addresses: Vec<(String, String)> = Vec::new();
    for device in &venue.devices {
        let address = device.hardware_address.trim();
        if address.is_empty() {
            continue;
        }
        if let Some((_, other)) = addresses.iter().find(|(used, _)| used == address) {
            diagnostics.push(error(
                "E_VENUE_ADDRESS_CONFLICT",
                format!(
                    "venue devices `{other}` and `{}` both use address `{address}`",
                    device.id
                ),
            ));
        } else {
            addresses.push((address.to_owned(), device.id.clone()));
        }
    }
    let mut dmx: Vec<((u16, u16), String)> = Vec::new();
    for device in &venue.devices {
        if !matches!(device.kind.as_str(), "fixture" | "light")
            || device.profile.is_none()
            || !valid_universe(device.universe as f64)
            || !valid_address(device.address as f64)
        {
            continue;
        }
        let key = (device.universe, device.address);
        if let Some((_, other)) = dmx.iter().find(|(used, _)| *used == key) {
            diagnostics.push(error(
                "E_VENUE_ADDRESS_CONFLICT",
                format!(
                    "venue devices `{other}` and `{}` both use universe {} address {}",
                    device.id, device.universe, device.address
                ),
            ));
        } else {
            dmx.push((key, device.id.clone()));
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
