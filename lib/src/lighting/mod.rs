//! Fixture profiles, patch semantics and the sACN fixture effect.
//!
//! The native operator in this crate is deliberately small: it turns desired
//! semantic fixture properties into an effect record. GDTF loading, channel
//! encoding and patch validation live behind explicit library APIs so the
//! runtime and compiler stay independent of fixture formats.

use std::sync::Arc;

use fugue_lang_core::ir::{
    AssetRef, ExecutionClass, ParamMap, PortSchema, TypeSchema, Value, schema::signal_of,
};
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch, Registry,
    registry::{AssetKindDescriptor, AssetParameter, OperatorDescriptor},
};

pub const LIGHTING_VERSION: &str = "0.1.0";
pub const FIXTURE_EFFECT_LABEL: &str = "lighting.fixture";
pub const BOUND_FIXTURE_KIND: &str = "lighting.sacn_fixture_binding";
pub const BOUND_FIXTURE_EFFECT_LABEL: &str = "lighting.bound_fixture";
pub const DIMMABLE_LIGHT_KIND: &str = "lighting.dimmable_light";
pub const DIMMABLE_LIGHT_EFFECT_LABEL: &str = "lighting.dimmable";
pub const RGB_LIGHT_KIND: &str = "lighting.rgb_light";
pub const RGB_LIGHT_EFFECT_LABEL: &str = "lighting.rgb";

pub use crate::gdtf;
pub use crate::gdtf::{
    ChannelFunction, GdtfChannel, GdtfError, GdtfMode, GdtfProfile, ModeSemantics,
};

/// Register the fixture adapter's semantic effect operator.
pub fn register_lighting_operators(
    registry: &mut Registry,
) -> Result<(), fugue_lang_core::sdk::RegistryError> {
    registry.register_asset_kind(
        AssetKindDescriptor::new("Gdtf", LIGHTING_VERSION)
            .summary("fixture profile parsed by fugue-gdtf"),
    )?;
    registry.register(
        OperatorDescriptor::new(
            "lighting.sacn_fixture",
            LIGHTING_VERSION,
            vec![
                PortSchema::input("mode", signal_of::<String>()),
                PortSchema::input("universe", signal_of::<f64>()),
                PortSchema::input("address", signal_of::<f64>()),
                PortSchema::input("pan", signal_of::<f64>()),
                PortSchema::input("tilt", signal_of::<f64>()),
                PortSchema::input("intensity", signal_of::<f64>()),
            ],
            ExecutionClass::Effect,
            Arc::new(|params: &ParamMap| {
                let profile = params.asset("profile").cloned().ok_or_else(|| {
                    OperatorError::new("lighting.sacn_fixture requires a Gdtf asset")
                })?;
                Ok(Box::new(Fixture { profile }) as Box<dyn ControlOperator>)
            }),
        )
        .summary("map desired fixture properties to a validated sACN fixture effect")
        .with_asset_parameter(AssetParameter::new("profile", "Gdtf"))
        .requires_capability("dmx.sacn"),
    )?;
    registry.register(
        OperatorDescriptor::new(
            BOUND_FIXTURE_KIND,
            LIGHTING_VERSION,
            vec![
                PortSchema::input("binding", signal_of::<String>()),
                PortSchema::input("pan", signal_of::<f64>()),
                PortSchema::input("tilt", signal_of::<f64>()),
                PortSchema::input("intensity", signal_of::<f64>()),
            ],
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(BoundFixture) as Box<dyn ControlOperator>)),
        )
        .summary("map desired fixture properties to a logical venue binding")
        .requires_capability("dmx.sacn"),
    )?;
    registry.register(
        OperatorDescriptor::new(
            DIMMABLE_LIGHT_KIND,
            LIGHTING_VERSION,
            vec![
                PortSchema::input("binding", signal_of::<String>()),
                PortSchema::input("level", signal_of::<f64>()),
            ],
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(DimmableLight) as Box<dyn ControlOperator>)),
        )
        .summary("drive a role-bound dimmable light without pan, tilt or addressing")
        .requires_capability("dmx.sacn"),
    )?;
    registry.register(
        OperatorDescriptor::new(
            RGB_LIGHT_KIND,
            LIGHTING_VERSION,
            vec![
                PortSchema::input("binding", signal_of::<String>()),
                PortSchema::input("red", signal_of::<f64>()),
                PortSchema::input("green", signal_of::<f64>()),
                PortSchema::input("blue", signal_of::<f64>()),
            ],
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(RgbLight) as Box<dyn ControlOperator>)),
        )
        .summary("drive a role-bound RGB light without pan, tilt or addressing")
        .requires_capability("dmx.sacn"),
    )?;
    Ok(())
}

struct Fixture {
    profile: AssetRef,
}

impl ControlOperator for Fixture {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let names = ["mode", "universe", "address", "pan", "tilt", "intensity"];
        let mut changed = false;
        for name in names {
            changed |= inputs
                .changed(name)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if !changed {
            return Ok(());
        }
        let mode = inputs
            .required::<String>("mode")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let universe = inputs
            .required::<f64>("universe")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let address = inputs
            .required::<f64>("address")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let pan = inputs
            .required::<f64>("pan")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let tilt = inputs
            .required::<f64>("tilt")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let intensity = inputs
            .required::<f64>("intensity")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        effects.emit(
            FIXTURE_EFFECT_LABEL,
            vec![
                (
                    "profile".to_owned(),
                    Value::String(self.profile.locator.clone()),
                ),
                ("mode".to_owned(), Value::String(mode)),
                ("universe".to_owned(), Value::F64(universe)),
                ("address".to_owned(), Value::F64(address)),
                ("pan".to_owned(), Value::F64(pan)),
                ("tilt".to_owned(), Value::F64(tilt)),
                ("intensity".to_owned(), Value::F64(intensity)),
            ],
        );
        Ok(())
    }
}

struct BoundFixture;

impl ControlOperator for BoundFixture {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let names = ["binding", "pan", "tilt", "intensity"];
        let mut changed = false;
        for name in names {
            changed |= inputs
                .changed(name)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if !changed {
            return Ok(());
        }
        let binding = inputs
            .required::<String>("binding")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let pan = inputs
            .required::<f64>("pan")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let tilt = inputs
            .required::<f64>("tilt")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let intensity = inputs
            .required::<f64>("intensity")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        effects.emit(
            BOUND_FIXTURE_EFFECT_LABEL,
            vec![
                ("binding".to_owned(), Value::String(binding)),
                ("pan".to_owned(), Value::F64(pan)),
                ("tilt".to_owned(), Value::F64(tilt)),
                ("intensity".to_owned(), Value::F64(intensity)),
            ],
        );
        Ok(())
    }
}

struct DimmableLight;

impl ControlOperator for DimmableLight {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let names = ["binding", "level"];
        let mut changed = false;
        for name in names {
            changed |= inputs
                .changed(name)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if !changed {
            return Ok(());
        }
        let binding = inputs
            .required::<String>("binding")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let level = inputs
            .required::<f64>("level")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        effects.emit(
            DIMMABLE_LIGHT_EFFECT_LABEL,
            vec![
                ("binding".to_owned(), Value::String(binding)),
                ("level".to_owned(), Value::F64(level)),
            ],
        );
        Ok(())
    }
}

struct RgbLight;

impl ControlOperator for RgbLight {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let names = ["binding", "red", "green", "blue"];
        let mut changed = false;
        for name in names {
            changed |= inputs
                .changed(name)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if !changed {
            return Ok(());
        }
        let binding = inputs
            .required::<String>("binding")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let red = inputs
            .required::<f64>("red")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let green = inputs
            .required::<f64>("green")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let blue = inputs
            .required::<f64>("blue")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        effects.emit(
            RGB_LIGHT_EFFECT_LABEL,
            vec![
                ("binding".to_owned(), Value::String(binding)),
                ("red".to_owned(), Value::F64(red)),
                ("green".to_owned(), Value::F64(green)),
                ("blue".to_owned(), Value::F64(blue)),
            ],
        );
        Ok(())
    }
}

/// The type schema of an optional fixture profile path in a source package.
pub fn profile_schema() -> TypeSchema {
    TypeSchema::String
}

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_lang_core::ir::{
        Edge, EdgeId, ExecutionClass as IrExecution, Graph, OperatorId, PortSchema, QueuePolicy,
        Trigger, schema::signal_of,
    };
    use fugue_lang_core::runtime::Executor;
    use fugue_lang_core::sdk::builder::{CONSTANT_KIND, CORE_VERSION};

    fn add_constant(
        graph: &mut Graph,
        name: &str,
        schema: TypeSchema,
        value: impl Into<fugue_lang_core::ir::ParamValue>,
    ) {
        let id = OperatorId::new(name);
        graph.operators.push(fugue_lang_core::ir::OperatorInstance {
            id: id.clone(),
            kind: CONSTANT_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new().with("initial", value.into()),
            ports: vec![PortSchema::output("out", schema)],
            execution: IrExecution::Pure,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: false,
            label: None,
            source: None,
        });
        let _ = id;
    }

    #[test]
    fn fixture_effect_carries_semantic_values() {
        let mut registry = Registry::new();
        register_lighting_operators(&mut registry).unwrap();
        let descriptor = registry.resolve("lighting.sacn_fixture", None).unwrap();
        let mut graph = Graph::new("fixture");
        add_constant(
            &mut graph,
            "mode",
            signal_of::<String>(),
            "Standard".to_owned(),
        );
        add_constant(&mut graph, "universe", signal_of::<f64>(), 1.0_f64);
        add_constant(&mut graph, "address", signal_of::<f64>(), 101.0_f64);
        add_constant(&mut graph, "pan", signal_of::<f64>(), 0.25_f64);
        add_constant(&mut graph, "tilt", signal_of::<f64>(), -0.5_f64);
        add_constant(&mut graph, "intensity", signal_of::<f64>(), 0.75_f64);
        let effect = OperatorId::new("fixture");
        graph.operators.push(fugue_lang_core::ir::OperatorInstance {
            id: effect.clone(),
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
            params: ParamMap::new().with(
                "profile",
                fugue_lang_core::ir::ParamValue::Asset(AssetRef::new("Gdtf", "spot.gdtf")),
            ),
            ports: descriptor.ports.clone(),
            execution: IrExecution::Effect,
            capabilities: descriptor.capabilities.clone(),
            placement: None,
            externally_driven: false,
            label: None,
            source: None,
        });
        for (from, to) in [
            ("mode", "mode"),
            ("universe", "universe"),
            ("address", "address"),
            ("pan", "pan"),
            ("tilt", "tilt"),
            ("intensity", "intensity"),
        ] {
            let index = graph.edges.len();
            graph.edges.push(Edge {
                id: EdgeId::new(format!("e{index}")),
                from: fugue_lang_core::ir::Endpoint::new(from.to_owned(), "out"),
                to: fugue_lang_core::ir::Endpoint::new(effect.clone(), to.to_owned()),
                consistency: fugue_lang_core::ir::Consistency::Consistent,
                clock: None,
                timeout: None,
                queue: QueuePolicy::default(),
                delay: None,
                label: None,
            });
        }
        let _ = Trigger::OnDirty;
        let mut executor = Executor::new(graph, &registry).unwrap();
        executor.start().unwrap();
        let effects = executor.effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].label, FIXTURE_EFFECT_LABEL);
        assert_eq!(effects[0].payload.len(), 7);
        assert!(
            effects[0]
                .payload
                .iter()
                .any(|(name, value)| name == "intensity" && value.as_f64() == Some(0.75))
        );
    }
}

#[cfg(test)]
pub mod patch {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    use crate::gdtf::{GdtfProfile, ModeSemantics};
    use fugue_lang_core::ir::{AssetRef, Graph, Structure, StructureValue};

    use crate::lighting::GdtfError;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct LightingDiagnostic {
        pub code: &'static str,
        pub message: String,
    }

    impl std::fmt::Display for LightingDiagnostic {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "error[{}]: {}", self.code, self.message)
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct PatchFixture {
        id: String,
        profile: AssetRef,
        universe: u16,
        address: u16,
        mode: String,
        limits: [f64; 4],
    }

    /// Validate every `lighting::Patch` structure against GDTF profiles under
    /// `asset_root`. This is a library validator; the compiler and runtime do
    /// not depend on it.
    pub fn validate_graph(graph: &Graph, asset_root: &Path) -> Vec<LightingDiagnostic> {
        let mut diagnostics = Vec::new();
        for structure in &graph.structures {
            if is_patch(&structure.schema) {
                validate_patch(structure, asset_root, &mut diagnostics);
            }
        }
        diagnostics
    }

    /// Validate declared GDTF assets independently of whether a patch
    /// references them. This keeps a missing `asset spot: Gdtf` visible even
    /// when the graph has no `lighting::Patch` structure.
    pub fn validate_assets(assets: &[AssetRef], asset_root: &Path) -> Vec<LightingDiagnostic> {
        let mut diagnostics = Vec::new();
        for asset in assets {
            if asset.kind != "Gdtf" {
                continue;
            }
            let resolved = resolve_profile(&asset.locator, asset_root);
            if let Err(gdtf_error) = crate::gdtf::load_path(&resolved) {
                diagnostics.push(error(
                    "E_LIGHTING_ASSET",
                    format!(
                        "cannot load GDTF asset `{}`: {gdtf_error}",
                        resolved.display()
                    ),
                ));
            }
        }
        diagnostics
    }

    pub fn is_patch(schema: &str) -> bool {
        matches!(
            schema,
            "lighting::Patch" | "lighting.Patch" | "lighting.patch@1"
        )
    }

    fn validate_patch(
        structure: &Structure,
        asset_root: &Path,
        diagnostics: &mut Vec<LightingDiagnostic>,
    ) {
        let StructureValue::Record(fields) = &structure.value else {
            diagnostics.push(error(
                "E_LIGHTING_PATCH",
                format!("patch `{}` must be a record", structure.id),
            ));
            return;
        };
        let Some(StructureValue::List(fixtures)) = fields.get("fixtures") else {
            diagnostics.push(error(
                "E_LIGHTING_FIXTURES",
                format!("patch `{}` must contain a `fixtures` list", structure.id),
            ));
            return;
        };
        let mut ids = BTreeSet::new();
        let mut profiles: BTreeMap<String, Result<GdtfProfile, String>> = BTreeMap::new();
        let mut occupied: BTreeMap<u16, Vec<(u16, u16, String)>> = BTreeMap::new();
        for (index, fixture) in fixtures.iter().enumerate() {
            let fixture = match parse_fixture(fixture) {
                Ok(fixture) => fixture,
                Err(message) => {
                    diagnostics.push(error(
                        "E_LIGHTING_FIXTURE",
                        format!("patch `{}` fixture {index}: {message}", structure.id),
                    ));
                    continue;
                }
            };
            if !ids.insert(fixture.id.clone()) {
                diagnostics.push(error(
                    "E_LIGHTING_DUPLICATE_ID",
                    format!(
                        "patch `{}` declares fixture `{}` twice",
                        structure.id, fixture.id
                    ),
                ));
            }
            if fixture.profile.kind != "Gdtf" {
                diagnostics.push(error(
                    "E_LIGHTING_PROFILE",
                    format!(
                        "fixture `{}` uses asset kind `{}`, expected `Gdtf`",
                        fixture.id, fixture.profile.kind
                    ),
                ));
                continue;
            }
            let profile = load_profile(&fixture.profile.locator, asset_root, &mut profiles);
            let profile = match profile {
                Ok(profile) => profile,
                Err(message) => {
                    diagnostics.push(error(
                        "E_LIGHTING_PROFILE",
                        format!("fixture `{}`: {message}", fixture.id),
                    ));
                    continue;
                }
            };
            let semantics: ModeSemantics = match profile.semantics(&fixture.mode) {
                Ok(semantics) => semantics,
                Err(gdtf_error) => {
                    diagnostics.push(error(
                        "E_LIGHTING_MODE",
                        format!("fixture `{}`: {gdtf_error}", fixture.id),
                    ));
                    continue;
                }
            };
            if semantics.pan.is_none() || semantics.tilt.is_none() || semantics.dimmer.is_none() {
                diagnostics.push(error(
                    "E_LIGHTING_MODE",
                    format!(
                        "fixture `{}` mode `{}` lacks pan, tilt or dimmer semantics",
                        fixture.id, fixture.mode
                    ),
                ));
                continue;
            }
            let end = fixture.address as u32 + semantics.footprint as u32 - 1;
            if end > 512 {
                diagnostics.push(error(
                    "E_LIGHTING_FOOTPRINT",
                    format!(
                        "fixture `{}` footprint {} at address {} crosses universe end",
                        fixture.id, semantics.footprint, fixture.address
                    ),
                ));
            }
            let ranges = occupied.entry(fixture.universe).or_default();
            if let Some((_, _, other)) = ranges.iter().find(|(start, end, _)| {
                fixture.address <= *end && start <= &(fixture.address + semantics.footprint - 1)
            }) {
                diagnostics.push(error(
                    "E_LIGHTING_OVERLAP",
                    format!(
                        "fixture `{}` overlaps fixture `{}` in universe {} at address {}",
                        fixture.id, other, fixture.universe, fixture.address
                    ),
                ));
            }
            ranges.push((
                fixture.address,
                fixture.address + semantics.footprint - 1,
                fixture.id.clone(),
            ));
            let [min_pan, max_pan, min_tilt, max_tilt] = fixture.limits;
            if !(min_pan.is_finite()
                && max_pan.is_finite()
                && min_tilt.is_finite()
                && max_tilt.is_finite())
                || min_pan >= max_pan
                || min_tilt >= max_tilt
            {
                diagnostics.push(error(
                    "E_LIGHTING_LIMITS",
                    format!(
                        "fixture `{}` has invalid pan/tilt limits ({min_pan}..{max_pan}, {min_tilt}..{max_tilt})",
                        fixture.id
                    ),
                ));
            } else if let Some(mode_data) = profile.mode(&fixture.mode) {
                for (label, offset, minimum, maximum) in [
                    ("pan", semantics.pan, min_pan, max_pan),
                    ("tilt", semantics.tilt, min_tilt, max_tilt),
                ] {
                    let Some(offset) = offset else {
                        continue;
                    };
                    let Some(channel) = mode_data
                        .channels
                        .iter()
                        .find(|channel| channel.offset == offset)
                    else {
                        continue;
                    };
                    let (Some(profile_minimum), Some(profile_maximum)) =
                        (channel.minimum, channel.maximum)
                    else {
                        continue;
                    };
                    if minimum < profile_minimum - 1e-9 || maximum > profile_maximum + 1e-9 {
                        diagnostics.push(error(
                            "E_LIGHTING_LIMITS",
                            format!(
                                "fixture `{}` {label} limits {minimum}..{maximum} exceed profile range {profile_minimum}..{profile_maximum}",
                                fixture.id
                            ),
                        ));
                    }
                }
            }
        }
    }

    fn parse_fixture(value: &StructureValue) -> Result<PatchFixture, String> {
        let StructureValue::Record(fields) = value else {
            return Err("fixture entry must be a record".to_owned());
        };
        let id = string(fields, "id")?;
        let profile = asset(fields, "profile")?;
        let universe = scalar(fields, "universe")?;
        let address = scalar(fields, "address")?;
        let mode = string(fields, "mode")?;
        if id.trim().is_empty() {
            return Err("fixture id is empty".to_owned());
        }
        if profile.locator.trim().is_empty() {
            return Err(format!("fixture `{id}` has an empty profile locator"));
        }
        if mode.trim().is_empty() {
            return Err(format!("fixture `{id}` has an empty mode"));
        }
        let universe = integral(universe, "universe", 1.0, 63_999.0)? as u16;
        let address = integral(address, "address", 1.0, 512.0)? as u16;
        let StructureValue::Record(limits) = fields
            .get("limits")
            .ok_or_else(|| format!("fixture `{id}` has no `limits` record"))?
        else {
            return Err(format!("fixture `{id}` limits must be a record"));
        };
        Ok(PatchFixture {
            id,
            profile,
            universe,
            address,
            mode,
            limits: [
                scalar(limits, "min_pan")?,
                scalar(limits, "max_pan")?,
                scalar(limits, "min_tilt")?,
                scalar(limits, "max_tilt")?,
            ],
        })
    }

    fn load_profile<'a>(
        path: &str,
        asset_root: &Path,
        cache: &'a mut BTreeMap<String, Result<GdtfProfile, String>>,
    ) -> Result<&'a GdtfProfile, String> {
        if !cache.contains_key(path) {
            let resolved = resolve_profile(path, asset_root);
            let result = crate::gdtf::load_path(&resolved).map_err(|error| match error {
                GdtfError::Io(message) => {
                    format!("cannot load profile `{}`: {message}", resolved.display())
                }
                other => format!("profile `{}`: {other}", resolved.display()),
            });
            cache.insert(path.to_owned(), result);
        }
        cache
            .get(path)
            .expect("profile was inserted")
            .as_ref()
            .map_err(Clone::clone)
    }

    fn resolve_profile(path: &str, asset_root: &Path) -> PathBuf {
        let path = Path::new(path);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            asset_root.join(path)
        }
    }

    fn asset(fields: &BTreeMap<String, StructureValue>, name: &str) -> Result<AssetRef, String> {
        match fields.get(name) {
            Some(StructureValue::Asset(value)) => Ok(value.clone()),
            Some(_) => Err(format!("field `{name}` must be an Asset")),
            None => Err(format!("missing field `{name}`")),
        }
    }

    fn string(fields: &BTreeMap<String, StructureValue>, name: &str) -> Result<String, String> {
        match fields.get(name) {
            Some(StructureValue::String(value)) => Ok(value.clone()),
            Some(_) => Err(format!("field `{name}` must be a string")),
            None => Err(format!("missing field `{name}`")),
        }
    }

    fn scalar(fields: &BTreeMap<String, StructureValue>, name: &str) -> Result<f64, String> {
        match fields.get(name) {
            Some(StructureValue::F64(value)) => Ok(*value),
            Some(StructureValue::I64(value)) => Ok(*value as f64),
            Some(_) => Err(format!("field `{name}` must be numeric")),
            None => Err(format!("missing field `{name}`")),
        }
    }

    fn integral(value: f64, name: &str, min: f64, max: f64) -> Result<u64, String> {
        if !value.is_finite() || value.fract() != 0.0 || value < min || value > max {
            return Err(format!(
                "field `{name}` must be an integer in {}..={}",
                min as u64, max as u64
            ));
        }
        Ok(value as u64)
    }

    fn error(code: &'static str, message: String) -> LightingDiagnostic {
        LightingDiagnostic { code, message }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use fugue_lang_core::ir::{Graph, Structure, StructureValue};

        fn graph(profile: &str, universe: f64, address: f64) -> Graph {
            let mut graph = Graph::new("patch");
            let mut fields = BTreeMap::new();
            fields.insert("id".to_owned(), StructureValue::String("spot".to_owned()));
            fields.insert(
                "profile".to_owned(),
                StructureValue::Asset(AssetRef::new("Gdtf", profile)),
            );
            fields.insert("universe".to_owned(), StructureValue::F64(universe));
            fields.insert("address".to_owned(), StructureValue::F64(address));
            fields.insert(
                "mode".to_owned(),
                StructureValue::String("Standard".to_owned()),
            );
            let mut limits = BTreeMap::new();
            limits.insert("min_pan".to_owned(), StructureValue::F64(0.0));
            limits.insert("max_pan".to_owned(), StructureValue::F64(9.42));
            limits.insert("min_tilt".to_owned(), StructureValue::F64(0.0));
            limits.insert("max_tilt".to_owned(), StructureValue::F64(4.71));
            fields.insert("limits".to_owned(), StructureValue::Record(limits));
            graph.structures.push(Structure {
                id: "rig".to_owned(),
                schema: "lighting::Patch".to_owned(),
                value: StructureValue::Record(BTreeMap::from([(
                    "fixtures".to_owned(),
                    StructureValue::List(vec![StructureValue::Record(fields)]),
                )])),
            });
            graph
        }

        #[test]
        fn validates_declared_gdtf_assets() {
            let assets = vec![AssetRef::new("Gdtf", "fixtures/spot.gdtf")];
            let diagnostics = validate_assets(
                &assets,
                Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")),
            );
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            let diagnostics = validate_assets(
                &[AssetRef::new("Gdtf", "fixtures/missing.gdtf")],
                Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")),
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|item| item.code == "E_LIGHTING_ASSET"),
                "{diagnostics:?}"
            );
        }

        #[test]
        fn validates_a_profile_patch() {
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"));
            let diagnostics = validate_graph(&graph("fixtures/spot.gdtf", 1.0, 101.0), root);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }

        #[test]
        fn rejects_limits_outside_the_profile_range() {
            let mut graph = graph("fixtures/spot.gdtf", 1.0, 101.0);
            let StructureValue::Record(fields) = &mut graph.structures[0].value else {
                unreachable!()
            };
            let StructureValue::List(fixtures) = fields.get_mut("fixtures").unwrap() else {
                unreachable!()
            };
            let StructureValue::Record(fixture) = &mut fixtures[0] else {
                unreachable!()
            };
            let StructureValue::Record(limits) = fixture.get_mut("limits").unwrap() else {
                unreachable!()
            };
            limits.insert("max_pan".to_owned(), StructureValue::F64(20.0));
            let diagnostics = validate_graph(
                &graph,
                Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")),
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|item| item.code == "E_LIGHTING_LIMITS"),
                "{diagnostics:?}"
            );
        }

        #[test]
        fn rejects_address_overlap() {
            let mut graph = graph("fixtures/spot.gdtf", 1.0, 101.0);
            let StructureValue::Record(fields) = &mut graph.structures[0].value else {
                unreachable!()
            };
            let StructureValue::List(fixtures) = fields.get_mut("fixtures").unwrap() else {
                unreachable!()
            };
            let StructureValue::Record(mut second) = fixtures[0].clone() else {
                unreachable!()
            };
            second.insert("id".to_owned(), StructureValue::String("wash".to_owned()));
            second.insert("address".to_owned(), StructureValue::F64(104.0));
            fixtures.push(StructureValue::Record(second));
            let diagnostics = validate_graph(
                &graph,
                Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")),
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|item| item.code == "E_LIGHTING_OVERLAP")
            );
        }
    }
}

pub mod encode {
    use super::{GdtfChannel, GdtfError, GdtfProfile, ModeSemantics};

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ChannelValue {
        pub channel: u16,
        pub value: u8,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum FixtureError {
        Profile(GdtfError),
        Mode(String),
        Address(String),
        Value(String),
    }

    impl std::fmt::Display for FixtureError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                FixtureError::Profile(error) => write!(f, "{error}"),
                FixtureError::Mode(error) => write!(f, "fixture mode: {error}"),
                FixtureError::Address(error) => write!(f, "fixture address: {error}"),
                FixtureError::Value(error) => write!(f, "fixture value: {error}"),
            }
        }
    }

    impl std::error::Error for FixtureError {}

    impl From<GdtfError> for FixtureError {
        fn from(error: GdtfError) -> Self {
            FixtureError::Profile(error)
        }
    }

    /// Encode semantic pan/tilt (radians) and intensity (0..=1) into the
    /// channels selected by one GDTF mode. Channels are returned in ascending
    /// DMX order and do not include untouched profile channels.
    pub fn encode_fixture(
        profile: &GdtfProfile,
        mode: &str,
        address: u16,
        pan: f64,
        tilt: f64,
        intensity: f64,
    ) -> Result<Vec<ChannelValue>, FixtureError> {
        let mode_data = profile
            .mode(mode)
            .ok_or_else(|| FixtureError::Mode(format!("profile has no `{mode}` mode")))?;
        let semantics = profile.semantics(mode)?;
        validate_address(address, &semantics, mode)?;
        let mut channels = Vec::new();
        encode_axis(
            mode_data.channels.as_slice(),
            semantics.pan,
            semantics.pan_fine,
            address,
            pan,
            -std::f64::consts::PI,
            std::f64::consts::PI,
            "pan",
            &mut channels,
        )?;
        encode_axis(
            mode_data.channels.as_slice(),
            semantics.tilt,
            semantics.tilt_fine,
            address,
            tilt,
            -std::f64::consts::FRAC_PI_2,
            std::f64::consts::FRAC_PI_2,
            "tilt",
            &mut channels,
        )?;
        encode_axis(
            mode_data.channels.as_slice(),
            semantics.dimmer,
            semantics.dimmer_fine,
            address,
            intensity,
            0.0,
            1.0,
            "intensity",
            &mut channels,
        )?;
        channels.sort_by_key(|channel| channel.channel);
        Ok(channels)
    }

    /// Encode only the dimmer channel of a profile mode. This is the simple
    /// dimmable-light path: pan and tilt do not appear in the effect or show
    /// logic, and untouched channels are not emitted in the fixture's frame.
    pub fn encode_dimmer(
        profile: &GdtfProfile,
        mode: &str,
        address: u16,
        level: f64,
    ) -> Result<Vec<ChannelValue>, FixtureError> {
        let mode_data = profile
            .mode(mode)
            .ok_or_else(|| FixtureError::Mode(format!("profile has no `{mode}` mode")))?;
        let semantics = profile.semantics(mode)?;
        validate_address(address, &semantics, mode)?;
        let mut channels = Vec::new();
        encode_axis(
            mode_data.channels.as_slice(),
            semantics.dimmer,
            semantics.dimmer_fine,
            address,
            level,
            0.0,
            1.0,
            "intensity",
            &mut channels,
        )?;
        channels.sort_by_key(|channel| channel.channel);
        Ok(channels)
    }

    /// Encode the red, green and blue channels of a color profile mode.
    pub fn encode_rgb(
        profile: &GdtfProfile,
        mode: &str,
        address: u16,
        red: f64,
        green: f64,
        blue: f64,
    ) -> Result<Vec<ChannelValue>, FixtureError> {
        let mode_data = profile
            .mode(mode)
            .ok_or_else(|| FixtureError::Mode(format!("profile has no `{mode}` mode")))?;
        let semantics = profile.semantics(mode)?;
        validate_address(address, &semantics, mode)?;
        let mut channels = Vec::new();
        for (label, coarse, value) in [
            ("red", semantics.red, red),
            ("green", semantics.green, green),
            ("blue", semantics.blue, blue),
        ] {
            let Some(offset) = coarse else {
                return Err(FixtureError::Mode(format!(
                    "mode `{mode}` has no {label} channel"
                )));
            };
            encode_axis(
                mode_data.channels.as_slice(),
                Some(offset),
                None,
                address,
                value,
                0.0,
                1.0,
                label,
                &mut channels,
            )?;
        }
        channels.sort_by_key(|channel| channel.channel);
        Ok(channels)
    }

    fn validate_address(
        address: u16,
        semantics: &ModeSemantics,
        mode: &str,
    ) -> Result<(), FixtureError> {
        if address == 0 || semantics.footprint == 0 {
            return Err(FixtureError::Address(
                "address and footprint must be non-zero".to_owned(),
            ));
        }
        if address as u32 + semantics.footprint as u32 - 1 > 512 {
            return Err(FixtureError::Address(format!(
                "mode `{mode}` footprint {} at address {address} crosses the universe",
                semantics.footprint
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_axis(
        channels: &[GdtfChannel],
        coarse: Option<u16>,
        fine: Option<u16>,
        address: u16,
        value: f64,
        default_minimum: f64,
        default_maximum: f64,
        label: &str,
        output: &mut Vec<ChannelValue>,
    ) -> Result<(), FixtureError> {
        let Some(coarse_offset) = coarse else {
            return Err(FixtureError::Mode(format!("no coarse {label} channel")));
        };
        if !value.is_finite() {
            return Err(FixtureError::Value(format!("{label} is not finite")));
        }
        let channel = channels
            .iter()
            .find(|channel| channel.offset == coarse_offset)
            .ok_or_else(|| {
                FixtureError::Mode(format!("{label} offset {coarse_offset} is not in the mode"))
            })?;
        let minimum = channel.minimum.unwrap_or(default_minimum);
        let maximum = channel.maximum.unwrap_or(default_maximum);
        if !(minimum.is_finite() && maximum.is_finite()) || minimum >= maximum {
            return Err(FixtureError::Mode(format!(
                "{label} physical range {minimum}..{maximum} is invalid"
            )));
        }
        let normalized = ((value - minimum) / (maximum - minimum)).clamp(0.0, 1.0);
        if let Some(fine) = fine {
            let raw = (normalized * 65535.0).round() as u16;
            output.push(ChannelValue {
                channel: address + coarse_offset - 1,
                value: (raw >> 8) as u8,
            });
            output.push(ChannelValue {
                channel: address + fine - 1,
                value: raw as u8,
            });
        } else {
            output.push(ChannelValue {
                channel: address + coarse_offset - 1,
                value: (normalized * 255.0).round() as u8,
            });
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn encodes_pan_tilt_and_dimmer_channels() {
            let bytes = include_bytes!("../../tests/fixtures/fixtures/spot.gdtf");
            let profile = crate::gdtf::load_bytes(bytes).unwrap();
            let channels = encode_fixture(&profile, "Standard", 101, 0.0, 0.0, 0.75).unwrap();
            assert_eq!(
                channels,
                vec![
                    ChannelValue {
                        channel: 101,
                        value: 0
                    },
                    ChannelValue {
                        channel: 102,
                        value: 0
                    },
                    ChannelValue {
                        channel: 103,
                        value: 0
                    },
                    ChannelValue {
                        channel: 104,
                        value: 0
                    },
                    ChannelValue {
                        channel: 105,
                        value: 191
                    },
                ]
            );
        }

        #[test]
        fn encodes_only_the_dimmer_and_color_channels() {
            let spot =
                crate::gdtf::load_bytes(include_bytes!("../../tests/fixtures/fixtures/spot.gdtf"))
                    .unwrap();
            let dimmer = encode_dimmer(&spot, "Standard", 101, 0.25).unwrap();
            assert_eq!(
                dimmer,
                vec![ChannelValue {
                    channel: 105,
                    value: 64
                }]
            );

            let rgb =
                crate::gdtf::load_bytes(include_bytes!("../../tests/fixtures/fixtures/rgb.gdtf"))
                    .unwrap();
            let color = encode_rgb(&rgb, "RGB", 11, 0.8, 0.2, 0.4).unwrap();
            assert_eq!(
                color,
                vec![
                    ChannelValue {
                        channel: 11,
                        value: 204
                    },
                    ChannelValue {
                        channel: 12,
                        value: 51
                    },
                    ChannelValue {
                        channel: 13,
                        value: 102
                    },
                ]
            );
        }

        #[test]
        fn rejects_a_footprint_past_the_universe() {
            let bytes = include_bytes!("../../tests/fixtures/fixtures/spot.gdtf");
            let profile = crate::gdtf::load_bytes(bytes).unwrap();
            let error = encode_fixture(&profile, "Standard", 510, 0.0, 0.0, 0.0).unwrap_err();
            assert!(matches!(error, FixtureError::Address(_)), "{error}");
        }
    }
}
