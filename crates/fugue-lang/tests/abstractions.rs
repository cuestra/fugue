//! Integration coverage for the FUG-17 abstractions: presence, role-bound
//! simple lights and one-shot sound playback.

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use fugue_lang_core::media::{AudioBuffer, AudioFormat, encode_wav};
use serde_json::Value as JsonValue;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn example_path(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
        .to_str()
        .unwrap()
        .to_owned()
}

fn library_root() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../lib")
        .to_str()
        .unwrap()
        .to_owned()
}

fn assets_root() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/assets")
        .to_str()
        .unwrap()
        .to_owned()
}

fn run(args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fugue"));
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(input) = stdin {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn output_value(json: &JsonValue, endpoint: &str) -> JsonValue {
    json["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["endpoint"] == endpoint)
        .unwrap_or_else(|| panic!("missing output {endpoint} in {json}"))["value"]
        .clone()
}

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-abstractions-{}-{name}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_test_wav(path: &Path) {
    let format = AudioFormat::new(48_000, 1);
    let mut audio = AudioBuffer::silent(format, 480);
    audio.channel_mut(0).unwrap().fill(0.25);
    std::fs::write(path, encode_wav(&audio).unwrap()).unwrap();
}

#[test]
fn presence_example_does_not_retrigger_enter_and_reenters_after_leave() {
    let library = library_root();
    let (code, stdout, stderr) = run(
        &[
            "run",
            &example_path("presence.fugue"),
            "--package-root",
            &library,
            "--virtual",
            "--json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let json: JsonValue = serde_json::from_str(&stdout).unwrap();
    assert_eq!(output_value(&json, "counts__enters.out"), 2);
    assert_eq!(output_value(&json, "counts__leaves.out"), 1);
    assert_eq!(output_value(&json, "room__detector.present"), true);
}

#[test]
fn simple_lights_example_preflights_and_encodes_role_bound_frames() {
    let library = library_root();
    let assets = assets_root();
    let (code, stdout, stderr) = run(
        &[
            "preflight",
            &example_path("simple-lights.fugue"),
            "--venue",
            &example_path("venue-room.fugue"),
            "--asset-root",
            &assets,
            "--package-root",
            &library,
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("preflight: ok"), "{stdout}");

    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let (code, stdout, stderr) = run(
        &[
            "run",
            &example_path("simple-lights.fugue"),
            "--venue",
            &example_path("venue-room.fugue"),
            "--asset-root",
            &assets,
            "--package-root",
            &library,
            "--virtual",
            "--sacn",
            &target,
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("wash__output [lighting.dimmable]"),
        "{stdout}"
    );
    assert!(stdout.contains("glow__output [lighting.rgb]"), "{stdout}");

    let mut packets = Vec::new();
    let mut buffer = [0u8; 1024];
    for _ in 0..2 {
        let len = receiver.recv(&mut buffer).unwrap();
        packets.push(fugue_lang_core::io::decode_sacn_packet(&buffer[..len]).unwrap());
    }
    let dimmer = packets
        .iter()
        .find(|packet| packet.universe == 1)
        .expect("dimmer universe");
    assert_eq!(dimmer.channel(105).unwrap(), 64);
    assert_eq!(dimmer.channel(101).unwrap(), 0);
    let rgb = packets
        .iter()
        .find(|packet| packet.universe == 2)
        .expect("RGB universe");
    assert_eq!(rgb.channel(1).unwrap(), 204);
    assert_eq!(rgb.channel(2).unwrap(), 51);
    assert_eq!(rgb.channel(3).unwrap(), 102);
}

#[test]
fn one_shot_sound_restarts_on_reentry_and_multiple_players_trigger() {
    let scratch = Scratch::new("sound");
    std::fs::create_dir_all(scratch.path.join("assets")).unwrap();
    write_test_wav(&scratch.path.join("assets/tone.wav"));
    let library = library_root();
    let asset_root = scratch.path.to_str().unwrap().to_owned();
    let source = r#"
import presence;
import time;

asset thunder: Audio = "assets/tone.wav";
asset voice: Audio = "assets/tone.wav";

node foh;
@foh signal sensor: Signal<F64> = 0.0;
@foh signal sound_gain: Signal<F64> = 1.0;
@foh signal sound_enabled: Signal<Bool> = false;

let room = presence::Presence {
    sensor: sensor;
    threshold: 0.5;
    hold: 500ms;
    initially_present: false;
};

let thunder_sound = audio.player(asset: thunder);
let voice_sound = audio.player(asset: voice);
@foh thunder_sound.gain <- sound_gain;
@foh thunder_sound.play <- sound_enabled;
@foh voice_sound.gain <- sound_gain;
@foh voice_sound.play <- sound_enabled;

on room.enter {
    thunder_sound.play();
    voice_sound.play();
}
on room.leave {
    thunder_sound.pause();
    voice_sound.pause();
}

event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(4s);
let script = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step { at: 0s; action: => { sensor.emit(1.0); }; },
        time::Step { at: 1s; action: => { sensor.emit(0.0); }; },
        time::Step { at: 2s; action: => { sensor.emit(1.0); }; },
    ];
};
"#;
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--package-root",
            &library,
            "--asset-root",
            &asset_root,
            "--virtual",
            "--json",
        ],
        Some(source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let json: JsonValue = serde_json::from_str(&stdout).unwrap();
    let effects = json["effects"].as_array().unwrap();
    let triggers = |operator: &str| {
        effects
            .iter()
            .filter(|effect| {
                effect["label"] == "audio.player"
                    && effect["operator"] == operator
                    && effect["payload"]["play"] == true
                    && effect["payload"]["restart"] == true
            })
            .count()
    };
    assert_eq!(triggers("thunder_sound"), 2, "{json}");
    assert_eq!(triggers("voice_sound"), 2, "{json}");

    let (code, stdout, stderr) = run(
        &[
            "run",
            &example_path("one-shot-sound.fugue"),
            "--package-root",
            &library,
            "--asset-root",
            &asset_root,
            "--virtual",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("audio: players=1"), "{stdout}");
    assert!(stdout.contains("restart=true"), "{stdout}");
}
