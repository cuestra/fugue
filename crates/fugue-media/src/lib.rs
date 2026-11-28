//! Media for Fugue: the content-addressed asset store, audio signal path and
//! device/network adapters (DESIGN.md §11–§12).
//!
//! Audio is deliberately outside the control executor. A processor sees a
//! borrowed block of planar `f32` samples and cannot allocate; the asset store
//! provides verified bytes for a loader or an offline renderer.

pub mod asset;
pub mod audio;

pub use asset::{AssetError, AssetId, AssetKind, AssetManifest, AssetStore, VerifiedAsset};
pub use audio::{
    AUDIO_PLAYER_KIND, AUDIO_PLAYER_LABEL, AUDIO_PLAYER_VERSION, AudioBuffer, AudioEngine,
    AudioError, AudioFormat, AudioPlayer, AudioSummary, BlockStats, DecodeLimits, DecodedAudio,
    DecodedSource, DeviceRenderer, Gain, MAX_GAIN, MixPolicy, Mixer, OfflineRender,
    OfflineRenderConfig, PlayerError, PlayerState, RenderReport, RmsMeter, RmsReading,
    ScheduledStart, StartReport, decode_asset, decode_bytes, decode_file, encode_wav,
    register_audio_operators, render_offline, write_wav,
};
#[cfg(feature = "cpal-backend")]
pub use audio::{CpalOutput, CpalStats};
