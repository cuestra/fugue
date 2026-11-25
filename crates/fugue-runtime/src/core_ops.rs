//! Built-in core operators.
//!
//! DESIGN.md §5 lowers remote edges to paired send/receive operators, and the
//! plan ships operator *artifacts*. For slice 1 there is exactly one built-in
//! operator the runtime must own itself: effect capture, which turns a
//! committed value into a queued effect and is the skeleton of every adapter
//! to come (OSC, sACN, audio).
//!
//! Host-driven inputs need no operator at all: their port is written by the
//! host (or a test), so there is nothing to evaluate.

use std::sync::Arc;

use fugue_ir::ParamMap;
use fugue_sdk::registry::Factory;
use fugue_sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch,
};

/// Kind of the built-in effect capture operator. The SDK's builder writes
/// instances of this kind; the implementation lives here because an instance
/// is data and the operator is code.
pub const CAPTURE_KIND: &str = "fugue.core.capture";

/// Kind of the host-driven input source instance.
pub const SOURCE_KIND: &str = "fugue.core.source";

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
        _ => None,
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
