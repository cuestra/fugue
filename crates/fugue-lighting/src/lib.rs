//! Fixture profiles, patch semantics and the sACN fixture effect.
//!
//! The native operator in this crate is deliberately small: it turns desired
//! semantic fixture properties into an effect record. GDTF loading, channel
//! encoding and patch validation live behind explicit library APIs so the
//! runtime and compiler stay independent of fixture formats.

use std::sync::Arc;

use fugue_ir::{ExecutionClass, ParamMap, PortSchema, TypeSchema, Value, schema::signal_of};
use fugue_sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch, Registry,
    registry::OperatorDescriptor,
};

pub const LIGHTING_VERSION: &str = "0.1.0";
pub const FIXTURE_EFFECT_LABEL: &str = "lighting.fixture";

pub use fugue_gdtf::{
    ChannelFunction, GdtfChannel, GdtfError, GdtfMode, GdtfProfile, ModeSemantics,
};

/// Register the fixture adapter's semantic effect operator.
pub fn register_lighting_operators(
    registry: &mut Registry,
) -> Result<(), fugue_sdk::RegistryError> {
    registry.register(
        OperatorDescriptor::new(
            "lighting.sacn_fixture",
            LIGHTING_VERSION,
            vec![
                PortSchema::input("profile", signal_of::<String>()),
                PortSchema::input("mode", signal_of::<String>()),
                PortSchema::input("universe", signal_of::<f64>()),
                PortSchema::input("address", signal_of::<f64>()),
                PortSchema::input("pan", signal_of::<f64>()),
                PortSchema::input("tilt", signal_of::<f64>()),
                PortSchema::input("intensity", signal_of::<f64>()),
            ],
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(SacnFixture) as Box<dyn ControlOperator>)),
        )
        .summary("map desired fixture properties to a validated sACN fixture effect")
        .requires_capability("dmx.sacn"),
    )
}

struct SacnFixture;

impl ControlOperator for SacnFixture {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let names = [
            "profile",
            "mode",
            "universe",
            "address",
            "pan",
            "tilt",
            "intensity",
        ];
        let mut changed = false;
        for name in names {
            changed |= inputs
                .changed(name)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if !changed {
            return Ok(());
        }
        let profile = inputs
            .required::<String>("profile")
            .map_err(|error| OperatorError::new(error.to_string()))?;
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
                ("profile".to_owned(), Value::String(profile)),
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

/// The type schema of an optional fixture profile path in a source package.
pub fn profile_schema() -> TypeSchema {
    TypeSchema::String
}

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_ir::{
        Edge, EdgeId, ExecutionClass as IrExecution, Graph, OperatorId, PortSchema, QueuePolicy,
        Trigger, schema::signal_of,
    };
    use fugue_runtime::Executor;
    use fugue_sdk::builder::{CONSTANT_KIND, CORE_VERSION};

    fn add_constant(
        graph: &mut Graph,
        name: &str,
        schema: TypeSchema,
        value: impl Into<fugue_ir::ParamValue>,
    ) {
        let id = OperatorId::new(name);
        graph.operators.push(fugue_ir::OperatorInstance {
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
            "profile",
            signal_of::<String>(),
            "spot.gdtf".to_owned(),
        );
        add_constant(
            &mut graph,
            "mode",
            signal_of::<String>(),
            "Standard".to_owned(),
        );
        add_constant(&mut graph, "universe", signal_of::<f64>(), 1_i64);
        add_constant(&mut graph, "address", signal_of::<f64>(), 101_i64);
        add_constant(&mut graph, "pan", signal_of::<f64>(), 0.25_f64);
        add_constant(&mut graph, "tilt", signal_of::<f64>(), -0.5_f64);
        add_constant(&mut graph, "intensity", signal_of::<f64>(), 0.75_f64);
        let effect = OperatorId::new("fixture");
        graph.operators.push(fugue_ir::OperatorInstance {
            id: effect.clone(),
            kind: descriptor.kind.clone(),
            version: descriptor.version.clone(),
            params: ParamMap::new(),
            ports: descriptor.ports.clone(),
            execution: IrExecution::Effect,
            capabilities: descriptor.capabilities.clone(),
            placement: None,
            externally_driven: false,
            label: None,
            source: None,
        });
        for (from, to) in [
            ("profile", "profile"),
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
                from: fugue_ir::Endpoint::new(from.to_owned(), "out"),
                to: fugue_ir::Endpoint::new(effect.clone(), to.to_owned()),
                consistency: fugue_ir::Consistency::Consistent,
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
