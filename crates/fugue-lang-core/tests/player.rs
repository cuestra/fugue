//! Prepared/armed player lifecycle and scheduled start behavior.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_lang_core::clock::{ClockService, LeadBudget, SyntheticClock};
use fugue_lang_core::media::{
    AssetStore, AudioBuffer, AudioFormat, AudioPlayer, DecodeLimits, PlayerError, PlayerState,
    encode_wav,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-player-{}-{name}-{counter}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wav() -> Vec<u8> {
    let format = AudioFormat::new(48_000, 1);
    let mut audio = AudioBuffer::silent(format, 480);
    audio.channel_mut(0).unwrap().fill(0.25);
    encode_wav(&audio).unwrap()
}

fn clock() -> (SyntheticClock, SyntheticClock, ClockService) {
    let show = SyntheticClock::new(1_000_000_000);
    let local = SyntheticClock::new(10_000_000);
    let service = ClockService::new(Arc::new(show.clone()), Arc::new(local.clone()));
    (show, local, service)
}

#[test]
fn a_player_moves_from_decoded_to_armed_and_starts_at_the_scheduled_instant() {
    let scratch = Scratch::new("lifecycle");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let id = store.put(&wav()).unwrap();
    let mut player = AudioPlayer::load(&mut store, &id, &DecodeLimits::default()).unwrap();
    assert_eq!(player.state(), PlayerState::Decoded);
    assert!(!store.is_pinned(&id));

    player.prepare().unwrap();
    assert_eq!(player.state(), PlayerState::Prepared);
    player.arm(&mut store).unwrap();
    assert_eq!(player.state(), PlayerState::Armed);
    assert!(store.is_pinned(&id));

    let (show, local, clock) = clock();
    let budget = LeadBudget {
        delivery_ns: 1_000_000,
        preparation_ns: 1_000_000,
        clock_uncertainty_ns: 0,
        scheduling_ns: 1_000_000,
    };
    let scheduled = player.schedule(&clock, 1_100_000_000, budget).unwrap();
    assert_eq!(scheduled.local_deadline_ns, 110_000_000);
    assert_eq!(player.local_deadline_ns(), Some(110_000_000));

    assert!(player.start_due(1_050_000_000, 60_000_000).is_none());
    assert_eq!(player.state(), PlayerState::Armed);

    show.advance_by(100_000_000);
    local.advance_by(100_000_000);
    let report = player.start_due(1_100_000_000, 110_000_000).expect("due");
    assert_eq!(report.requested_show_ns, 1_100_000_000);
    assert_eq!(report.actual_show_ns, 1_100_000_000);
    assert_eq!(report.late_ns, 0);
    assert_eq!(player.state(), PlayerState::Running);

    player.stop(&mut store).unwrap();
    assert_eq!(player.state(), PlayerState::Stopped);
    assert!(!store.is_pinned(&id));
}

#[test]
fn a_late_start_and_a_clock_step_are_refused() {
    let scratch = Scratch::new("late");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let id = store.put(&wav()).unwrap();
    let mut player = AudioPlayer::load(&mut store, &id, &DecodeLimits::default()).unwrap();
    player.prepare().unwrap();
    player.arm(&mut store).unwrap();

    let (show, _local, mut clock) = clock();
    let budget = LeadBudget {
        delivery_ns: 5_000_000,
        preparation_ns: 5_000_000,
        clock_uncertainty_ns: 0,
        scheduling_ns: 5_000_000,
    };
    assert!(matches!(
        player.schedule(&clock, 1_001_000_000, budget),
        Err(PlayerError::Clock(_))
    ));

    show.step_by(10_000_000);
    clock.sample();
    assert!(matches!(
        player.schedule(&clock, 1_200_000_000, budget),
        Err(PlayerError::Clock(_))
    ));
    assert_eq!(player.state(), PlayerState::Armed);
}

#[test]
fn missing_or_corrupt_assets_fail_before_arm() {
    let scratch = Scratch::new("missing");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let missing = fugue_lang_core::media::AssetId::digest(b"missing");
    assert!(matches!(
        AudioPlayer::load(&mut store, &missing, &DecodeLimits::default()),
        Err(PlayerError::Asset(_))
    ));

    let id = store.put(&wav()).unwrap();
    std::fs::write(store.object_path(&id), b"corrupt").unwrap();
    assert!(matches!(
        AudioPlayer::load(&mut store, &id, &DecodeLimits::default()),
        Err(PlayerError::Asset(_))
    ));
}

#[test]
fn state_transitions_are_checked() {
    let scratch = Scratch::new("state");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let id = store.put(&wav()).unwrap();
    let mut player = AudioPlayer::load(&mut store, &id, &DecodeLimits::default()).unwrap();
    assert!(matches!(
        player.arm(&mut store),
        Err(PlayerError::InvalidState { .. })
    ));
    player.prepare().unwrap();
    assert!(matches!(
        player.prepare(),
        Err(PlayerError::InvalidState { .. })
    ));
}
