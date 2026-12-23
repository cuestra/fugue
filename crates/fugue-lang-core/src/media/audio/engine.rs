//! Device-independent graph-audio host.
//!
//! The control graph only carries scalar gain/play/restart intent. This engine
//! owns the asset store, decoded players and (optionally) one CPAL output per
//! prepared player. It deliberately has no dependency on the control executor
//! or effect record type so it can be reused by the CLI and future deployment
//! hosts.

use std::collections::BTreeMap;
use std::path::Path;
#[cfg(feature = "cpal-backend")]
use std::sync::Arc;

use crate::media::asset::{AssetError, AssetId, AssetStore};

use super::{AudioBuffer, AudioError, AudioPlayer, DecodeLimits, PlayerError, PlayerState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSummary {
    pub players: usize,
    pub source_frames: u64,
    pub callbacks: u64,
    pub underruns: u64,
    pub stream_errors: u64,
}

struct EnginePlayer {
    player: AudioPlayer,
    asset_name: String,
    id: AssetId,
    gain: f32,
    play: bool,
    position_frames: usize,
    #[cfg(feature = "cpal-backend")]
    output: Option<crate::media::audio::CpalOutput>,
}

/// One local audio host.
///
/// Players are keyed by operator id. Each prepared player owns an independent
/// source position and trigger state, so multiple one-shot sounds can overlap
/// and re-triggering one never rewinds another. The default build keeps the
/// deterministic logical position without opening a device; the feature-gated
/// CPAL backend opens one output stream per player.
pub struct AudioEngine {
    store: AssetStore,
    players: BTreeMap<String, EnginePlayer>,
}

impl AudioEngine {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, AudioError> {
        let store = AssetStore::open(root).map_err(asset_error)?;
        Ok(Self {
            store,
            players: BTreeMap::new(),
        })
    }

    /// Load, decode, prepare and arm one player from a file.
    ///
    /// This is called before the graph starts. The asset bytes are inserted
    /// into the content-addressed store, so the returned player is pinned and
    /// independent of later path changes.
    pub fn prepare_player(
        &mut self,
        operator: &str,
        asset_name: &str,
        path: impl AsRef<Path>,
        gain: f32,
        play: bool,
    ) -> Result<(), AudioError> {
        if self.players.contains_key(operator) {
            return Err(AudioError::InvalidConfig(format!(
                "audio player `{operator}` is already prepared"
            )));
        }
        let bytes = std::fs::read(path)?;
        let id = self.store.put(&bytes).map_err(asset_error)?;
        let mut player = AudioPlayer::load(&mut self.store, &id, &DecodeLimits::default())
            .map_err(player_error)?;
        player.set_gain(sanitize_gain(gain));
        player.prepare().map_err(player_error)?;
        player.arm(&mut self.store).map_err(player_error)?;

        #[cfg(feature = "cpal-backend")]
        let output = {
            let source = Arc::new(player.decoded().clone());
            let output =
                crate::media::audio::CpalOutput::open_default(source, sanitize_gain(gain))?;
            if play {
                output.play();
            }
            Some(output)
        };

        self.players.insert(
            operator.to_owned(),
            EnginePlayer {
                player,
                asset_name: asset_name.to_owned(),
                id,
                gain: sanitize_gain(gain),
                play,
                position_frames: 0,
                #[cfg(feature = "cpal-backend")]
                output,
            },
        );
        Ok(())
    }

    /// Apply a committed `audio.player` effect without restarting.
    pub fn apply(&mut self, operator: &str, gain: f32, play: bool) -> Result<(), AudioError> {
        self.apply_effect(operator, gain, play, false)
    }

    /// Apply a committed `audio.player` effect.
    ///
    /// When `restart` is true the source position returns to frame zero before
    /// playback, which is the one-shot trigger semantics: every trigger plays
    /// the sound from the start, including re-entry and repeated triggers.
    pub fn apply_effect(
        &mut self,
        operator: &str,
        gain: f32,
        play: bool,
        restart: bool,
    ) -> Result<(), AudioError> {
        let Some(player) = self.players.get_mut(operator) else {
            return Err(AudioError::InvalidConfig(format!(
                "audio player `{operator}` is not prepared"
            )));
        };
        player.gain = sanitize_gain(gain);
        player.play = play;
        player.player.set_gain(player.gain);
        if restart {
            player.position_frames = 0;
        }
        #[cfg(feature = "cpal-backend")]
        if let Some(output) = &player.output {
            output.set_gain(player.gain);
            if restart && play {
                output.restart();
            } else if play {
                output.play();
            } else {
                output.stop();
            }
        }
        Ok(())
    }

    pub fn player_state(&self, operator: &str) -> Option<PlayerState> {
        self.players
            .get(operator)
            .map(|player| player.player.state())
    }

    pub fn gain(&self, operator: &str) -> Option<f32> {
        self.players.get(operator).map(|player| player.gain)
    }

    pub fn play(&self, operator: &str) -> Option<bool> {
        self.players.get(operator).map(|player| player.play)
    }

    pub fn position_frames(&self, operator: &str) -> Option<usize> {
        self.players
            .get(operator)
            .map(|player| player.position_frames)
    }

    pub fn asset_name(&self, operator: &str) -> Option<&str> {
        self.players
            .get(operator)
            .map(|player| player.asset_name.as_str())
    }

    /// Deterministically render one block from a player's logical position.
    ///
    /// This is the no-device path used by tests and offline hosts. It never
    /// opens a device and never changes another player's position.
    pub fn render_frames(
        &mut self,
        operator: &str,
        frames: usize,
    ) -> Result<AudioBuffer, AudioError> {
        let Some(player) = self.players.get_mut(operator) else {
            return Err(AudioError::InvalidConfig(format!(
                "audio player `{operator}` is not prepared"
            )));
        };
        let source = player.player.decoded();
        let format = source.format();
        let mut block = AudioBuffer::silent(format, frames);
        if !player.play {
            return Ok(block);
        }
        let available = source.frames().saturating_sub(player.position_frames);
        let copy = frames.min(available);
        if copy == 0 {
            return Ok(block);
        }
        for channel in 0..block.channels() {
            let source_samples = source.channel(channel).unwrap_or(&[]);
            let target = block
                .channel_mut(channel)
                .expect("channel count is consistent");
            for (frame, sample) in target.iter_mut().take(copy).enumerate() {
                *sample = source_samples[player.position_frames + frame] * player.gain;
            }
        }
        player.position_frames += copy;
        Ok(block)
    }

    /// Longest prepared source duration, used to extend a local run when no
    /// explicit end time or sequence cue is supplied.
    pub fn duration_ns(&self) -> i64 {
        self.players
            .values()
            .map(|player| player.player.decoded().duration_ns())
            .max()
            .unwrap_or(0)
    }

    pub fn summary(&self) -> AudioSummary {
        #[allow(unused_mut)]
        let mut summary = AudioSummary {
            players: self.players.len(),
            source_frames: self
                .players
                .values()
                .map(|player| player.player.decoded().frames() as u64)
                .sum(),
            callbacks: 0,
            underruns: 0,
            stream_errors: 0,
        };
        #[cfg(feature = "cpal-backend")]
        for player in self.players.values() {
            if let Some(output) = &player.output {
                let stats = output.stats();
                summary.callbacks += stats.callbacks;
                summary.underruns += stats.underrun_events;
                summary.stream_errors += stats.stream_errors;
            }
        }
        summary
    }

    pub fn set_gain(&mut self, operator: &str, gain: f32) -> Result<(), AudioError> {
        let Some(player) = self.players.get_mut(operator) else {
            return Err(AudioError::InvalidConfig(format!(
                "audio player `{operator}` is not prepared"
            )));
        };
        player.gain = sanitize_gain(gain);
        player.player.set_gain(player.gain);
        #[cfg(feature = "cpal-backend")]
        if let Some(output) = &player.output {
            output.set_gain(player.gain);
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<AudioSummary, AudioError> {
        for player in self.players.values_mut() {
            #[cfg(feature = "cpal-backend")]
            if let Some(output) = &player.output {
                output.stop();
            }
            player.player.stop(&mut self.store).map_err(player_error)?;
        }
        let summary = self.summary();
        self.players.clear();
        Ok(summary)
    }

    /// The pinned asset id for diagnostics/tests.
    pub fn player_asset(&self, operator: &str) -> Option<AssetId> {
        self.players.get(operator).map(|player| player.id)
    }
}

fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, super::MAX_GAIN)
    } else {
        0.0
    }
}

fn asset_error(error: AssetError) -> AudioError {
    AudioError::Asset(error.to_string())
}

fn player_error(error: PlayerError) -> AudioError {
    AudioError::Asset(error.to_string())
}
