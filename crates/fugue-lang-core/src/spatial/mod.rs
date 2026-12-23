//! Spatial math primitives for the Fugue `spatial` package.
//!
//! This crate supplies the small numeric vocabulary that the Fugue spatial
//! library builds on. Transform and aim formulas live in `lib/fugue/spatial`; this
//! crate exposes only ordinary pure operators.

use std::sync::Arc;

use crate::ir::{ExecutionClass, ParamMap, PortSchema, TypeSchema, Value, schema::signal_of};
use crate::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch, Registry,
    registry::OperatorDescriptor,
};

pub const MATH_VERSION: &str = "0.1.0";

/// Register the pure numeric primitives used by Fugue spatial formulas.
pub fn register_math_operators(registry: &mut Registry) -> Result<(), crate::sdk::RegistryError> {
    registry.register_fn2::<f64, f64, f64, _>("math.add", MATH_VERSION, |a, b| a + b)?;
    registry.register_fn2::<f64, f64, f64, _>("math.sub", MATH_VERSION, |a, b| a - b)?;
    registry.register_fn2::<f64, f64, f64, _>("math.mul", MATH_VERSION, |a, b| a * b)?;
    registry.register_fn2::<f64, f64, f64, _>("math.div", MATH_VERSION, |a, b| a / b)?;
    registry.register_fn1::<f64, f64, _>("math.neg", MATH_VERSION, |value| -value)?;
    registry.register_fn1::<f64, f64, _>("math.sin", MATH_VERSION, f64::sin)?;
    registry.register_fn1::<f64, f64, _>("math.cos", MATH_VERSION, f64::cos)?;
    registry.register_fn1::<f64, f64, _>("math.sqrt", MATH_VERSION, f64::sqrt)?;
    registry.register_fn1::<f64, f64, _>("math.abs", MATH_VERSION, f64::abs)?;
    registry.register_fn2::<f64, f64, f64, _>("math.atan2", MATH_VERSION, f64::atan2)?;
    registry.register(
        OperatorDescriptor::new(
            "math.clamp",
            MATH_VERSION,
            vec![
                PortSchema::input("value", signal_of::<f64>()),
                PortSchema::input("min", signal_of::<f64>()),
                PortSchema::input("max", signal_of::<f64>()),
                PortSchema::output("out", TypeSchema::F64),
            ],
            ExecutionClass::Pure,
            Arc::new(|_params: &ParamMap| Ok(Box::new(Clamp) as Box<dyn ControlOperator>)),
        )
        .summary("clamp a scalar between two bounds"),
    )?;
    Ok(())
}

struct Clamp;

impl ControlOperator for Clamp {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let value = inputs
            .required::<f64>("value")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let min = inputs
            .required::<f64>("min")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        let max = inputs
            .required::<f64>("max")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        outputs
            .set("out", value.clamp(min, max))
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

/// A value used by scene descriptors and simulation snapshots.
pub fn f64_value(value: f64) -> Value {
    Value::F64(value)
}
