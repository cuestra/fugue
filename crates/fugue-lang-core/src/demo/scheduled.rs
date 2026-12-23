//! A media lifecycle handler for the milestone-5 scheduled-playback demo.

use std::sync::Arc;

use crate::clock::{ClockService, LeadBudget, MonotonicClock, SystemShowClock};
use crate::dist::{ClockReport, LifecycleHandler, StartReport, StartSchedule};
use crate::ir::Epoch;
use crate::media::{
    AssetId, AssetStore, AudioPlayer, DecodeLimits, PlayerError, StartReport as MediaStartReport,
};

pub struct ScheduledAudioLifecycle {
    player: AudioPlayer,
    store: AssetStore,
    clock: ClockService,
    budget: LeadBudget,
}

impl ScheduledAudioLifecycle {
    pub fn open(
        store_path: impl AsRef<std::path::Path>,
        id: &AssetId,
        clock: ClockService,
        budget: LeadBudget,
    ) -> Result<Self, String> {
        let mut store = AssetStore::open(store_path).map_err(|error| error.to_string())?;
        let player = AudioPlayer::load(&mut store, id, &DecodeLimits::default())
            .map_err(|error| error.to_string())?;
        Ok(Self {
            player,
            store,
            clock,
            budget,
        })
    }

    pub fn with_system_clock(
        store_path: impl AsRef<std::path::Path>,
        id: &AssetId,
        budget: LeadBudget,
    ) -> Result<Self, String> {
        let clock = ClockService::new(
            Arc::new(SystemShowClock::new()),
            Arc::new(MonotonicClock::new()),
        );
        Self::open(store_path, id, clock, budget)
    }

    pub fn clock_now_show_ns(&self) -> i64 {
        self.clock.now_show_ns()
    }

    pub fn player_state(&self) -> crate::media::PlayerState {
        self.player.state()
    }

    pub fn decoded(&self) -> &crate::media::DecodedAudio {
        self.player.decoded()
    }
}

impl LifecycleHandler for ScheduledAudioLifecycle {
    fn prepare(&mut self, _epoch: Epoch, _revision: u64) -> Result<ClockReport, String> {
        self.player.prepare().map_err(player_error)?;
        let snapshot = self.clock.sample();
        Ok(ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        })
    }

    fn arm(&mut self, _epoch: Epoch) -> Result<ClockReport, String> {
        self.player.arm(&mut self.store).map_err(player_error)?;
        let snapshot = self.clock.sample();
        if snapshot.health == crate::clock::ClockHealth::Invalid {
            return Err("clock mapping is invalid".to_owned());
        }
        Ok(ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        })
    }

    fn schedule_start(&mut self, _epoch: Epoch, at_show_ns: i64) -> Result<StartSchedule, String> {
        let schedule = self
            .player
            .schedule(&self.clock, at_show_ns, self.budget)
            .map_err(player_error)?;
        Ok(StartSchedule {
            requested_show_ns: schedule.requested_show_ns,
            local_deadline_ns: schedule.local_deadline_ns,
            local_now_ns: self.clock.now_local_ns(),
            lead_ns: schedule.lead_ns,
            uncertainty_ns: schedule.uncertainty_ns,
        })
    }

    fn start_due(&mut self) -> Option<StartReport> {
        let report: MediaStartReport = self
            .player
            .start_due(self.clock.now_show_ns(), self.clock.now_local_ns())?;
        Some(StartReport {
            requested_show_ns: report.requested_show_ns,
            actual_show_ns: report.actual_show_ns,
            local_ns: report.local_ns,
            late_ns: report.late_ns,
            uncertainty_ns: report.uncertainty_ns,
        })
    }

    fn stop(&mut self, _reason: &str) -> Result<(), String> {
        self.player.stop(&mut self.store).map_err(player_error)
    }

    fn clock_report(&self) -> ClockReport {
        let snapshot = self.clock.snapshot();
        ClockReport {
            health: snapshot.health,
            offset_ns: snapshot.offset_ns,
            uncertainty_ns: snapshot.uncertainty_ns,
        }
    }
}

fn player_error(error: PlayerError) -> String {
    error.to_string()
}
