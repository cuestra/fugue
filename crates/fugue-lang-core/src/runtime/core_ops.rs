//! Built-in core operators.
//!
//! DESIGN.md §5 lowers remote edges to paired send/receive operators, and the
//! plan ships operator *artifacts*. The runtime owns a small set of built-ins:
//! effect capture (the skeleton of every adapter), the host-driven source, and
//! the periodic clock event source used by `time::every`.
//!
//! Host-driven inputs need no operator at all: their port is written by the
//! host (or a test), so there is nothing to evaluate.

use std::sync::Arc;

use crate::ir::{ParamMap, Value};
use crate::sdk::registry::Factory;
use crate::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch,
};

/// Kind of the built-in effect capture operator. The SDK's builder writes
/// instances of this kind; the implementation lives here because an instance
/// is data and the operator is code.
pub const CAPTURE_KIND: &str = "fugue.core.capture";

/// Kind of the host-driven input source instance.
pub const SOURCE_KIND: &str = "fugue.core.source";

/// Kind of the pure constant source used by expression lowering.
pub const CONSTANT_KIND: &str = "fugue.core.constant";

/// Kind of the periodic event source created by `time::every`.
pub const CLOCK_EVENT_KIND: &str = crate::sdk::builder::CLOCK_EVENT_KIND;

pub const CORE_VERSION: &str = "0.1.0";

/// Factories the runtime provides itself, before consulting the registry.
pub fn builtin(kind: &str) -> Option<Factory> {
    match kind {
        CAPTURE_KIND => {
            let factory: Factory = Arc::new(|params: &ParamMap| {
                let label = params.string("label").unwrap_or("capture").to_owned();
                Ok(Box::new(Capture::new(label)) as Box<dyn ControlOperator>)
            });
            Some(factory)
        }
        CLOCK_EVENT_KIND => {
            let factory: Factory =
                Arc::new(|_params: &ParamMap| Ok(Box::new(ClockEvent) as Box<dyn ControlOperator>));
            Some(factory)
        }
        CONSTANT_KIND => {
            let factory: Factory = Arc::new(|params: &ParamMap| {
                let value = params
                    .get("initial")
                    .and_then(crate::ir::ParamValue::to_value)
                    .ok_or_else(|| OperatorError::new("constant requires an initial value"))?;
                Ok(Box::new(Constant(value)) as Box<dyn ControlOperator>)
            });
            Some(factory)
        }
        _ => None,
    }
}

/// Holds one compile-time scalar and exposes it as a signal.
pub struct Constant(Value);

impl ControlOperator for Constant {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        outputs
            .set_raw("out", self.0.clone())
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

/// Emits one `Unit` event each time its `OnClock` trigger runs. The clock and
/// period live in the graph, not in the operator.
pub struct ClockEvent;

impl ControlOperator for ClockEvent {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        outputs
            .set("out", ())
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

/// Records the committed values it is fed as effects. Reads the raw wire value
/// rather than a typed one, so one implementation serves every element type.
pub struct Capture {
    label: String,
}

impl Capture {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

impl ControlOperator for Capture {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let (value, changed) = inputs
            .raw("in")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        if !changed {
            // No update this tag, so nothing to capture. An effect is not a
            // heartbeat (§5: no re-emitting stale values).
            return Ok(());
        }
        let Some(value) = value else {
            return Ok(());
        };
        effects.emit_value(self.label.clone(), "value", value.clone());
        Ok(())
    }
}
