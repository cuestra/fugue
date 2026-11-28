//! Device-independent graph-audio host.
//!
//! The control graph only carries scalar gain/play intent. This engine owns the
//! asset store, decoded players and (optionally) one CPAL output. It deliberately
//! has no dependency on the control executor or effect record type so it can be
//! reused by the CLI and future deployment hosts.

use std::collections::BTreeMap;
use std::path::Path;
#[cfg(feature = "cpal-backend")]
use std::sync::Arc;

use crate::asset::{AssetError, AssetId, AssetStore};

use super::{AudioError, AudioPlayer, DecodeLimits, PlayerError, PlayerState};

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
}

/// One local audio host.
///
/// The first graph-audio slice supports one device output and therefore one
/// active player. The engine still keys players by operator id so the control
/// effects can be routed deterministically.
pub struct AudioEngine {
    store: AssetStore,
    players: BTreeMap<String, EnginePlayer>,
    #[cfg(feature = "cpal-backend")]
    output: Option<crate::audio::CpalOutput>,
}

impl AudioEngine {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, AudioError> {
        let store = AssetStore::open(root).map_err(asset_error)?;
        Ok(Self {
            store,
            players: BTreeMap::new(),
            #[cfg(feature = "cpal-backend")]
            output: None,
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
        {
            if self.output.is_some() {
                return Err(AudioError::Unsupported(
                    "the first graph-audio slice supports one output player".to_owned(),
                ));
            }
            let source = Arc::new(player.decoded().clone());
            let output = crate::audio::CpalOutput::open_default(source, sanitize_gain(gain))?;
            if play {
                output.play();
            }
            self.output = Some(output);
        }

        self.players.insert(
            operator.to_owned(),
            EnginePlayer {
                player,
                asset_name: asset_name.to_owned(),
                id,
                gain: sanitize_gain(gain),
                play,
            },
        );
        Ok(())
    }

    /// Apply a committed `audio.player` effect.
    pub fn apply(&mut self, operator: &str, gain: f32, play: bool) -> Result<(), AudioError> {
        let Some(player) = self.players.get_mut(operator) else {
            return Err(AudioError::InvalidConfig(format!(
                "audio player `{operator}` is not prepared"
            )));
        };
        player.gain = sanitize_gain(gain);
        player.play = play;
        player.player.set_gain(player.gain);
        #[cfg(feature = "cpal-backend")]
        if let Some(output) = &self.output {
            output.set_gain(player.gain);
            if play {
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

    pub fn asset_name(&self, operator: &str) -> Option<&str> {
        self.players
            .get(operator)
            .map(|player| player.asset_name.as_str())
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
        if let Some(output) = &self.output {
            let stats = output.stats();
            summary.callbacks = stats.callbacks;
            summary.underruns = stats.underrun_events;
            summary.stream_errors = stats.stream_errors;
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
        if let Some(output) = &self.output {
            output.set_gain(player.gain);
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<AudioSummary, AudioError> {
        #[cfg(feature = "cpal-backend")]
        if let Some(output) = &self.output {
            output.stop();
        }
        for player in self.players.values_mut() {
            player.player.stop(&mut self.store).map_err(player_error)?;
        }
        let summary = self.summary();
        self.players.clear();
        #[cfg(feature = "cpal-backend")]
        {
            self.output = None;
        }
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
