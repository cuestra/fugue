//! Decoding, DSP and the offline renderer.
//!
//! The control executor never owns samples. A decoded asset becomes a planar
//! [`AudioBuffer`]; [`DecodedSource`], [`Gain`], [`Mixer`] and [`RmsMeter`] are
//! ordinary values that an offline renderer or a future device callback can
//! drive. The offline path is the authoritative, deterministic one; it writes a
//! WAV only when asked.

mod buffer;
mod control;
mod decode;
mod device;
mod dsp;
mod engine;
mod offline;
mod player;
mod wav;

#[cfg(feature = "cpal-backend")]
mod cpal_backend;

use std::fmt;

pub use buffer::{AudioBuffer, AudioFormat, DecodedAudio};
pub use control::{
    AUDIO_PLAYER_KIND, AUDIO_PLAYER_LABEL, AUDIO_PLAYER_VERSION, register_audio_operators,
};
#[cfg(feature = "cpal-backend")]
pub use cpal_backend::{CpalOutput, CpalStats};
pub use decode::{DecodeLimits, decode_asset, decode_bytes, decode_file};
pub use device::{DeviceRenderer, RenderReport};
pub use dsp::{DecodedSource, Gain, MAX_GAIN, MixPolicy, Mixer, RmsMeter, RmsReading};
pub use engine::{AudioEngine, AudioSummary};
pub use offline::{BlockStats, OfflineRender, OfflineRenderConfig, render_offline};
pub use player::{AudioPlayer, PlayerError, PlayerState, ScheduledStart, StartReport};
pub use wav::{encode_wav, write_wav};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    Io(String),
    Unsupported(String),
    Malformed(String),
    Decode(String),
    LimitExceeded {
        resource: &'static str,
        limit: u64,
        actual: u64,
    },
    FormatMismatch(String),
    InvalidConfig(String),
    Asset(String),
    Encode(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioError::Io(message) => write!(f, "audio io: {message}"),
            AudioError::Unsupported(message) => write!(f, "unsupported audio: {message}"),
            AudioError::Malformed(message) => write!(f, "malformed audio: {message}"),
            AudioError::Decode(message) => write!(f, "audio decode: {message}"),
            AudioError::LimitExceeded {
                resource,
                limit,
                actual,
            } => write!(f, "audio {resource} limit exceeded: {actual} > {limit}"),
            AudioError::FormatMismatch(message) => write!(f, "audio format mismatch: {message}"),
            AudioError::InvalidConfig(message) => write!(f, "invalid audio config: {message}"),
            AudioError::Asset(message) => write!(f, "audio asset: {message}"),
            AudioError::Encode(message) => write!(f, "audio encode: {message}"),
        }
    }
}

impl std::error::Error for AudioError {}

impl From<std::io::Error> for AudioError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<crate::media::asset::AssetError> for AudioError {
    fn from(error: crate::media::asset::AssetError) -> Self {
        Self::Asset(error.to_string())
    }
}
