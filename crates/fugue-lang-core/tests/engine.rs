//! Device-independent graph-audio engine lifecycle.
//!
//! The default test build has no CPAL backend, so these tests exercise asset
//! verification, decode, prepare/arm and gain/play state without opening a
//! device.

#![cfg(not(feature = "cpal-backend"))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_lang_core::media::{AudioBuffer, AudioEngine, AudioFormat, PlayerState, encode_wav};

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
        fugue_lang_core::media::AssetId::digest(&std::fs::read(&wav_path).unwrap())
    );
}

#[cfg(not(feature = "cpal-backend"))]
fn write_ramp(path: &Path) {
    let format = AudioFormat::new(48_000, 1);
    let mut audio = AudioBuffer::silent(format, 8);
    let samples = audio.channel_mut(0).unwrap();
    for (index, sample) in samples.iter_mut().enumerate() {
        *sample = (index as f32 + 1.0) / 10.0;
    }
    std::fs::write(path, encode_wav(&audio).unwrap()).unwrap();
}

#[test]
fn one_shot_triggers_restart_from_start_and_players_are_independent() {
    let scratch = Scratch::new("one-shot");
    let thunder = scratch.path().join("thunder.wav");
    let voice = scratch.path().join("voice.wav");
    write_ramp(&thunder);
    write_wav(&voice);

    let mut engine = AudioEngine::open(scratch.path().join("store")).unwrap();
    engine
        .prepare_player("thunder", "thunder", &thunder, 1.0, false)
        .unwrap();
    engine
        .prepare_player("voice", "voice", &voice, 1.0, false)
        .unwrap();
    assert_eq!(engine.summary().players, 2);

    engine.apply_effect("thunder", 1.0, true, true).unwrap();
    let first = engine.render_frames("thunder", 4).unwrap();
    assert_eq!(engine.position_frames("thunder"), Some(4));
    assert!((first.channel(0).unwrap()[0] - 0.1).abs() < 0.002);

    engine.apply_effect("voice", 1.0, true, true).unwrap();
    let voice_block = engine.render_frames("voice", 2).unwrap();
    assert!((voice_block.channel(0).unwrap()[0] - 0.25).abs() < 0.002);
    assert_eq!(engine.position_frames("voice"), Some(2));
    assert_eq!(engine.position_frames("thunder"), Some(4));

    // Re-triggering thunder rewinds only thunder, not the other player.
    engine.apply_effect("thunder", 1.0, true, true).unwrap();
    assert_eq!(engine.position_frames("thunder"), Some(0));
    assert_eq!(engine.position_frames("voice"), Some(2));
    let restarted = engine.render_frames("thunder", 2).unwrap();
    assert_eq!(
        restarted.channel(0).unwrap(),
        &first.channel(0).unwrap()[..2]
    );

    // Stopping and resuming without restart keeps the position; an explicit
    // trigger starts from zero again.
    engine.apply_effect("thunder", 1.0, false, false).unwrap();
    let silent = engine.render_frames("thunder", 2).unwrap();
    assert!(
        silent
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0)
    );
    assert_eq!(engine.position_frames("thunder"), Some(2));
    engine.apply_effect("thunder", 1.0, true, false).unwrap();
    let resumed = engine.render_frames("thunder", 1).unwrap();
    assert!((resumed.channel(0).unwrap()[0] - 0.3).abs() < 0.002);
}
