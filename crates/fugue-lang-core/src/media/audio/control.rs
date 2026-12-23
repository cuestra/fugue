//! Control-level audio operator descriptors.
//!
//! The control executor never touches samples. `audio.player` is an effect
//! operator: it records the asset and the current gain/play intent after each
//! committed tag. The CLI's audio sink turns that intent into decoder/player
//! and CPAL state.

use std::sync::Arc;

use crate::ir::{ExecutionClass, ParamMap, PortSchema, TypeSchema, Value};
use crate::sdk::{
    ActionDescriptor, ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError,
    OutputBatch, Registry,
    registry::{OperatorDescriptor, RegistryError},
};

pub const AUDIO_PLAYER_KIND: &str = "audio.player";
pub const AUDIO_PLAYER_LABEL: &str = "audio.player";
pub const AUDIO_PLAYER_VERSION: &str = "0.1.0";

/// Register the audio control operators in a registry.
pub fn register_audio_operators(registry: &mut Registry) -> Result<(), RegistryError> {
    registry.register(
        OperatorDescriptor::new(
            AUDIO_PLAYER_KIND,
            AUDIO_PLAYER_VERSION,
            vec![
                PortSchema::input("gain", TypeSchema::signal(TypeSchema::F64)),
                PortSchema::input("play", TypeSchema::signal(TypeSchema::Bool)),
            ],
            ExecutionClass::Effect,
            Arc::new(|params: &ParamMap| {
                let asset = params.string("asset").ok_or_else(|| {
                    OperatorError::new("audio.player requires an `asset` parameter")
                })?;
                Ok(Box::new(AudioPlayerEffect {
                    asset: asset.to_owned(),
                }) as Box<dyn ControlOperator>)
            }),
        )
        .summary("drive a decoded audio player from graph gain/play signals")
        .with_action(
            ActionDescriptor::new("play", AUDIO_PLAYER_LABEL)
                .fixed("gain", 1.0)
                .fixed("play", true)
                .fixed("restart", true),
        )
        .with_action(
            ActionDescriptor::new("trigger", AUDIO_PLAYER_LABEL)
                .fixed("gain", 1.0)
                .fixed("play", true)
                .fixed("restart", true),
        )
        .with_action(
            ActionDescriptor::new("pause", AUDIO_PLAYER_LABEL)
                .fixed("gain", 1.0)
                .fixed("play", false)
                .fixed("restart", false),
        ),
    )
}

struct AudioPlayerEffect {
    asset: String,
}

impl ControlOperator for AudioPlayerEffect {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let gain = inputs
            .value::<f64>("gain")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(1.0);
        let play = inputs
            .value::<bool>("play")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(true);
        effects.emit(
            AUDIO_PLAYER_LABEL,
            vec![
                ("asset".to_owned(), Value::String(self.asset.clone())),
                ("gain".to_owned(), Value::F64(gain)),
                ("play".to_owned(), Value::Bool(play)),
                ("restart".to_owned(), Value::Bool(false)),
            ],
        );
        Ok(())
    }

    fn describe(&self) -> std::collections::BTreeMap<String, String> {
        let mut description = std::collections::BTreeMap::new();
        description.insert("asset".to_owned(), self.asset.clone());
        description
    }
}
