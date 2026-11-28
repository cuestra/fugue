//! Device-independent graph-audio engine lifecycle.
//!
//! The default test build has no CPAL backend, so these tests exercise asset
//! verification, decode, prepare/arm and gain/play state without opening a
//! device.

#![cfg(not(feature = "cpal-backend"))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_media::{AudioBuffer, AudioEngine, AudioFormat, PlayerState, encode_wav};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-engine-{}-{name}-{counter}",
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

fn write_wav(path: &Path) {
    let format = AudioFormat::new(48_000, 1);
    let mut audio = AudioBuffer::silent(format, 480);
    audio.channel_mut(0).unwrap().fill(0.25);
    std::fs::write(path, encode_wav(&audio).unwrap()).unwrap();
}

#[test]
fn a_player_is_verified_prepared_armed_and_controlled_without_a_device() {
    let scratch = Scratch::new("lifecycle");
    let wav_path = scratch.path().join("tone.wav");
    write_wav(&wav_path);

    let mut engine = AudioEngine::open(scratch.path().join("store")).unwrap();
    engine
        .prepare_player("music", "track", &wav_path, 0.5, true)
        .unwrap();
    assert_eq!(engine.player_state("music"), Some(PlayerState::Armed));
    assert_eq!(engine.asset_name("music"), Some("track"));
    assert_eq!(engine.gain("music"), Some(0.5));
    assert_eq!(engine.play("music"), Some(true));
    assert_eq!(engine.summary().players, 1);
    assert_eq!(engine.summary().source_frames, 480);

    engine.apply("music", 0.25, false).unwrap();
    assert_eq!(engine.gain("music"), Some(0.25));
    assert_eq!(engine.play("music"), Some(false));

    let summary = engine.stop().unwrap();
    assert_eq!(summary.players, 1);
    assert_eq!(summary.source_frames, 480);
    assert_eq!(engine.summary().players, 0);
}

#[test]
fn a_missing_player_is_a_clear_error() {
    let scratch = Scratch::new("missing");
    let mut engine = AudioEngine::open(scratch.path().join("store")).unwrap();
    assert!(engine.apply("music", 1.0, true).is_err());
    assert!(engine.stop().is_ok());
}

#[test]
fn a_decoded_player_keeps_its_asset_identity() {
    let scratch = Scratch::new("identity");
    let wav_path = scratch.path().join("tone.wav");
    write_wav(&wav_path);
    let mut engine = AudioEngine::open(scratch.path().join("store")).unwrap();
    engine
        .prepare_player("music", "track", &wav_path, 1.0, true)
        .unwrap();
    let id = engine.player_asset("music").expect("prepared player");
    assert_eq!(
        id,
        fugue_media::AssetId::digest(&std::fs::read(&wav_path).unwrap())
    );
}
