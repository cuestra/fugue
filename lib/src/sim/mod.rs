//! Headless virtual devices for spatial simulation.
//!
//! `sim.moving_head` consumes desired pan/tilt signals and exposes measured
//! pan/tilt outputs. It deliberately models only a small slew limit; it never
//! touches a device or a renderer.

use std::sync::Arc;

use fugue_lang_core::ir::{ExecutionClass, ParamMap, PortSchema, Trigger, schema::signal_of};
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch, Registry,
    registry::OperatorDescriptor,
};

pub const SIM_VERSION: &str = "0.1.0";
const MAX_STEP_RADIANS: f64 = 0.25;

pub fn register_sim_operators(
    registry: &mut Registry,
) -> Result<(), fugue_lang_core::sdk::RegistryError> {
    registry.register(
        OperatorDescriptor::new(
            "sim.moving_head",
            SIM_VERSION,
            vec![
                PortSchema::input("desired_pan", signal_of::<f64>()),
                PortSchema::input("desired_tilt", signal_of::<f64>()),
                PortSchema::output("measured_pan", signal_of::<f64>()),
                PortSchema::output("measured_tilt", signal_of::<f64>()),
            ],
            ExecutionClass::Stateful {
                trigger: Trigger::OnDirty,
            },
            Arc::new(|_params: &ParamMap| {
                Ok(Box::new(MovingHead::default()) as Box<dyn ControlOperator>)
            }),
        )
        .summary("virtual moving head with a bounded slew rate"),
    )
}

#[derive(Default)]
struct MovingHead {
    pan: f64,
    tilt: f64,
}

impl ControlOperator for MovingHead {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let desired_pan = inputs
            .value::<f64>("desired_pan")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(self.pan);
        let desired_tilt = inputs
            .value::<f64>("desired_tilt")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(self.tilt);
        self.pan = slew(self.pan, desired_pan, MAX_STEP_RADIANS);
        self.tilt = slew(self.tilt, desired_tilt, MAX_STEP_RADIANS);
        outputs
            .set("measured_pan", self.pan)
            .map_err(|error| OperatorError::new(error.to_string()))?;
        outputs
            .set("measured_tilt", self.tilt)
            .map_err(|error| OperatorError::new(error.to_string()))?;
        Ok(())
    }
}

fn slew(current: f64, desired: f64, maximum_step: f64) -> f64 {
    current + (desired - current).clamp(-maximum_step, maximum_step)
}
