//! Prepared, armed and scheduled audio playback.
//!
//! The player makes the asset/readiness lifecycle explicit. It is deliberately
//! device-independent: `DecodedAudio` is prepared once, pinned at arm, and a
//! scheduled start reports the show instant at which it actually began. A
//! device adapter can consume the prepared audio later; no callback fetches or
//! decodes an asset.

use crate::clock::{ClockError, ClockService, LeadBudget};

use crate::media::asset::{AssetError, AssetId, AssetStore};

use super::{AudioError, DecodeLimits, DecodedAudio, decode_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    Verified,
    Decoded,
    Prepared,
    Armed,
    Running,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledStart {
    pub requested_show_ns: i64,
    pub local_deadline_ns: i64,
    pub lead_ns: i64,
    pub uncertainty_ns: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartReport {
    pub requested_show_ns: i64,
    pub actual_show_ns: i64,
    pub local_ns: i64,
    pub late_ns: i64,
    pub uncertainty_ns: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerError {
    Asset(String),
    Audio(String),
    Clock(String),
    InvalidState {
        expected: PlayerState,
        found: PlayerState,
    },
}

impl std::fmt::Display for PlayerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlayerError::Asset(message) => write!(f, "audio asset: {message}"),
            PlayerError::Audio(message) => write!(f, "audio player: {message}"),
            PlayerError::Clock(message) => write!(f, "audio clock: {message}"),
            PlayerError::InvalidState { expected, found } => {
                write!(f, "player is {found:?}; expected {expected:?}")
            }
        }
    }
}

impl std::error::Error for PlayerError {}

impl From<AssetError> for PlayerError {
    fn from(error: AssetError) -> Self {
        Self::Asset(error.to_string())
    }
}

impl From<AudioError> for PlayerError {
    fn from(error: AudioError) -> Self {
        Self::Audio(error.to_string())
    }
}

impl From<ClockError> for PlayerError {
    fn from(error: ClockError) -> Self {
        Self::Clock(error.to_string())
    }
}

pub struct AudioPlayer {
    id: AssetId,
    decoded: DecodedAudio,
    state: PlayerState,
    gain: f32,
    pinned: bool,
    scheduled: Option<ScheduledStart>,
}

impl AudioPlayer {
    /// Verify and decode an asset through the store. The player starts at
    /// `Decoded`; preparation is an explicit next step.
    pub fn load(
        store: &mut AssetStore,
        id: &AssetId,
        limits: &DecodeLimits,
    ) -> Result<Self, PlayerError> {
        let asset = store.get(id)?;
        let decoded = decode_file(&asset.path, limits)?;
        Ok(Self {
            id: *id,
            decoded,
            state: PlayerState::Decoded,
            gain: 1.0,
            pinned: false,
            scheduled: None,
        })
    }

    pub fn id(&self) -> &AssetId {
        &self.id
    }

    pub fn state(&self) -> PlayerState {
        self.state
    }

    pub fn decoded(&self) -> &DecodedAudio {
        &self.decoded
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = if gain.is_finite() {
            gain.clamp(0.0, super::MAX_GAIN)
        } else {
            0.0
        };
    }

    pub fn prepare(&mut self) -> Result<(), PlayerError> {
        self.expect_state(PlayerState::Decoded)?;
        self.state = PlayerState::Prepared;
        Ok(())
    }

    /// Pin the asset. Required assets must be present and pinned before arm.
    pub fn arm(&mut self, store: &mut AssetStore) -> Result<(), PlayerError> {
        self.expect_state(PlayerState::Prepared)?;
        store.pin(&self.id)?;
        self.pinned = true;
        self.state = PlayerState::Armed;
        Ok(())
    }

    pub fn schedule(
        &mut self,
        clock: &ClockService,
        at_show_ns: i64,
        budget: LeadBudget,
    ) -> Result<ScheduledStart, PlayerError> {
        self.expect_state(PlayerState::Armed)?;
        let admission = clock.admit(at_show_ns, budget)?;
        let scheduled = ScheduledStart {
            requested_show_ns: admission.at_show_ns,
            local_deadline_ns: admission.local_deadline_ns,
            lead_ns: admission.lead_ns,
            uncertainty_ns: admission.uncertainty_ns,
        };
        self.scheduled = Some(scheduled);
        Ok(scheduled)
    }

    /// Report the start if the scheduled show instant has arrived.
    pub fn start_due(&mut self, now_show_ns: i64, now_local_ns: i64) -> Option<StartReport> {
        if self.state != PlayerState::Armed {
            return None;
        }
        let scheduled = self.scheduled?;
        if now_show_ns < scheduled.requested_show_ns {
            return None;
        }
        self.scheduled = None;
        self.state = PlayerState::Running;
        Some(StartReport {
            requested_show_ns: scheduled.requested_show_ns,
            actual_show_ns: now_show_ns,
            local_ns: now_local_ns,
            late_ns: now_show_ns.saturating_sub(scheduled.requested_show_ns),
            uncertainty_ns: scheduled.uncertainty_ns,
        })
    }

    /// Stop playback and release the pin. The caller owns the output policy.
    pub fn stop(&mut self, store: &mut AssetStore) -> Result<(), PlayerError> {
        if self.pinned {
            store.unpin(&self.id)?;
            self.pinned = false;
        }
        self.scheduled = None;
        self.state = PlayerState::Stopped;
        Ok(())
    }

    /// A convenience for tests/diagnostics: the scheduled local deadline.
    pub fn local_deadline_ns(&self) -> Option<i64> {
        self.scheduled.map(|scheduled| scheduled.local_deadline_ns)
    }

    fn expect_state(&self, expected: PlayerState) -> Result<(), PlayerError> {
        if self.state == expected {
            Ok(())
        } else {
            Err(PlayerError::InvalidState {
                expected,
                found: self.state,
            })
        }
    }
}

impl std::fmt::Debug for AudioPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioPlayer")
            .field("id", &self.id)
            .field("state", &self.state)
            .field("gain", &self.gain)
            .field("pinned", &self.pinned)
            .field("scheduled", &self.scheduled)
            .finish_non_exhaustive()
    }
}

impl std::ops::Deref for AudioPlayer {
    type Target = DecodedAudio;

    fn deref(&self) -> &Self::Target {
        &self.decoded
    }
}
