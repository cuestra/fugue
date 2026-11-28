//! The shared audio/lighting graph.
//!
//! Node A owns the host-driven `rms` input and a clamp. Node B owns an sACN
//! effect operator. The edge is consistent and has an explicit deadline.

use std::sync::Arc;

use fugue_dist::{DeploymentPlan, plan};
use fugue_ir::{
    Duration, Endpoint, ExecutionClass, ParamMap, PortSchema, Trigger, TypeSchema, Value,
    schema::signal_of,
};
use fugue_sdk::{
    ActionDescriptor, ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot,
    OperatorError, OutputBatch, Registry, registry::OperatorDescriptor,
};

pub const SACN_EFFECT_LABEL: &str = "sacn";

#[derive(Clone, Debug)]
pub struct AudioLightingFixture {
    pub plan: DeploymentPlan,
    pub rms: Endpoint,
    pub clamp: Endpoint,
}

pub fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("demo.clamp", "0.1.0", |value| value.clamp(0.0, 1.0))
        .unwrap();
    fugue_media::register_audio_operators(&mut registry).expect("audio operators register once");
    registry
        .register(
            OperatorDescriptor::new(
                "demo.changes",
                "0.1.0",
                vec![
                    PortSchema::input("value", signal_of::<f64>()),
                    PortSchema::output("out", TypeSchema::event(TypeSchema::F64)),
                ],
                ExecutionClass::Stateful {
                    trigger: Trigger::OnDirty,
                },
                Arc::new(|_params: &ParamMap| {
                    Ok(Box::new(Changes::default()) as Box<dyn ControlOperator>)
                }),
            )
            .summary("emit an event when a signal value changes"),
        )
        .unwrap();
    registry
        .register(
            OperatorDescriptor::new(
                "demo.command",
                "0.1.0",
                Vec::new(),
                ExecutionClass::Effect,
                Arc::new(|_params: &ParamMap| {
                    Ok(Box::new(CommandEffect) as Box<dyn ControlOperator>)
                }),
            )
            .summary("execute a named command action as an effect")
            .with_action(
                ActionDescriptor::new("set", "demo.command")
                    .parameter("level", TypeSchema::F64)
                    .fixed("channel", Value::I64(1)),
            ),
        )
        .unwrap();
    registry
        .register(
            OperatorDescriptor::new(
                "demo.sacn",
                "0.1.0",
                vec![PortSchema::input("level", signal_of::<f64>())],
                ExecutionClass::Effect,
                Arc::new(|_params: &ParamMap| Ok(Box::new(SacnEffect) as Box<dyn ControlOperator>)),
            )
            .summary("turn a normalized level into an sACN effect"),
        )
        .unwrap();
    registry
}

pub fn fixture(registry: &Registry) -> AudioLightingFixture {
    let mut builder = GraphBuilder::new("audio-lighting", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let rms = builder.declare_input::<f64>("rms", Some(0.0)).unwrap();
    let clamp = builder
        .fn1::<f64, f64>("clamp", "demo.clamp", &rms)
        .unwrap();
    let effect = builder
        .instantiate("sacn", "demo.sacn", ParamMap::new())
        .unwrap();
    let level = builder.sink::<f64>(&effect, "level").unwrap();
    let edge = builder.connect(&clamp, &level).unwrap();
    builder
        .set_edge_timeout(&edge, Duration::from_millis(500))
        .unwrap();
    builder.place_signal(&rms, "A").unwrap();
    builder.place_signal(&clamp, "A").unwrap();
    builder.place(&effect, "B").unwrap();
    builder.export(&clamp).unwrap();

    let graph = builder.build().unwrap();
    let deployment = plan(&graph).unwrap();
    let rms = graph
        .inputs
        .iter()
        .find(|endpoint| endpoint.operator.as_str() == "rms")
        .expect("rms input")
        .clone();
    let clamp = clamp.endpoint().clone();
    AudioLightingFixture {
        plan: deployment,
        rms,
        clamp,
    }
}

#[derive(Default)]
struct Changes {
    previous: Option<f64>,
}

impl ControlOperator for Changes {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let (value, changed) = inputs
            .raw("value")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        if !changed {
            return Ok(());
        }
        let Some(value) = value else {
            self.previous = None;
            return Ok(());
        };
        let current = value
            .as_f64()
            .ok_or_else(|| OperatorError::new("changes value is not an f64"))?;
        if let Some(previous) = self.previous {
            if previous != current {
                outputs
                    .set_raw("out", Value::F64(current))
                    .map_err(|error| OperatorError::new(error.to_string()))?;
            }
        }
        self.previous = Some(current);
        Ok(())
    }
}

struct CommandEffect;

impl ControlOperator for CommandEffect {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        Ok(())
    }
}

struct SacnEffect;

impl ControlOperator for SacnEffect {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let (value, changed) = inputs
            .raw("level")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        if !changed {
            return Ok(());
        }
        let Some(value) = value else {
            return Ok(());
        };
        let level = value
            .as_f64()
            .ok_or_else(|| OperatorError::new("sACN level is not an f64"))?
            .clamp(0.0, 1.0);
        let byte = (level * 255.0).round() as i64;
        effects.emit(
            SACN_EFFECT_LABEL,
            vec![
                ("universe".to_owned(), Value::I64(1)),
                ("channel".to_owned(), Value::I64(1)),
                ("level".to_owned(), Value::I64(byte)),
                ("priority".to_owned(), Value::I64(100)),
            ],
        );
        Ok(())
    }
}
