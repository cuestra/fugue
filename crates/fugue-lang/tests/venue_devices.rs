//! Integration coverage for non-GDTF venue devices and the shared
//! haunted-room show preflighted against simulated and Raspberry Pi venues.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn example_path(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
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

fn library_root() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../lib")
        .to_str()
        .unwrap()
        .to_owned()
}

fn run(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_fugue"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-venue-devices-{}-{name}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> String {
        let file = self.path.join(name);
        std::fs::write(&file, source).unwrap();
        file.to_str().unwrap().to_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn preflight(venue: &str, production: &str) -> (i32, String, String) {
    let assets = assets_root();
    let library = library_root();
    run(&[
        "preflight",
        production,
        "--venue",
        venue,
        "--asset-root",
        &assets,
        "--package-root",
        &library,
    ])
}

#[test]
fn haunted_room_show_preflights_against_simulated_and_pi_venues() {
    let show = example_path("haunted-room.fugue");
    for venue in [
        "venue-haunted-room-simulated.fugue",
        "venue-haunted-room-pi.fugue",
    ] {
        let (code, stdout, stderr) = preflight(&example_path(venue), &show);
        assert_eq!(code, 0, "{venue}: stdout: {stdout}\nstderr: {stderr}");
        assert!(stdout.contains("preflight: ok"), "{venue}: {stdout}");
    }
}

#[test]
fn missing_sensor_fails_preflight_with_a_specific_error() {
    let scratch = Scratch::new("missing-sensor");
    let source = std::fs::read_to_string(example_path("venue-haunted-room-pi.fugue")).unwrap();
    let mutated = source.replacen(
        "            id: \"sensor\";",
        "            id: \"backup_sensor\";",
        1,
    );
    assert_ne!(source, mutated);
    let venue = scratch.write("missing-sensor.fugue", &mutated);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_UNBOUND"), "{stdout}");
    assert!(stdout.contains("production role `sensor`"), "{stdout}");
}

#[test]
fn duplicate_pin_fails_preflight_before_activation() {
    let scratch = Scratch::new("duplicate-pin");
    let source = std::fs::read_to_string(example_path("venue-haunted-room-pi.fugue")).unwrap();
    let extra = "        venue::Device { id: \"window_sensor\"; kind: \"sensor\"; endpoint: \"pi.gpio\"; pin: \"gpiochip0:17\"; capabilities: [\"presence.sensor\"]; },\n";
    let mutated = source.replacen("    devices: [\n", &format!("    devices: [\n{extra}"), 1);
    assert_ne!(source, mutated);
    let venue = scratch.write("duplicate-pin.fugue", &mutated);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_PIN_CONFLICT"), "{stdout}");
    assert!(stdout.contains("gpiochip0:17"), "{stdout}");
}

#[test]
fn duplicate_hardware_address_and_bad_capabilities_are_reported() {
    let scratch = Scratch::new("duplicate-address");
    let source = std::fs::read_to_string(example_path("venue-haunted-room-pi.fugue")).unwrap();
    let extra = "        venue::Device { id: \"second_speaker\"; kind: \"speaker\"; endpoint: \"pi.alsa\"; hardware_address: \"alsa:hw:1,0\"; capabilities: [\"audio.output\"]; },\n";
    let duplicated = source.replacen("    devices: [\n", &format!("    devices: [\n{extra}"), 1);
    let venue = scratch.write("duplicate-address.fugue", &duplicated);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_ADDRESS_CONFLICT"), "{stdout}");
    assert!(stdout.contains("alsa:hw:1,0"), "{stdout}");

    let missing_capability = source.replacen("\"presence.sensor\"", "\"presence.motion\"", 1);
    let venue = scratch.write("missing-capability.fugue", &missing_capability);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_CAPABILITY"), "{stdout}");
    assert!(stdout.contains("presence.sensor"), "{stdout}");

    let simulated =
        std::fs::read_to_string(example_path("venue-haunted-room-simulated.fugue")).unwrap();
    let dmx_conflict = simulated.replace(
        "            profile: rgb;\n            mode: \"RGB\";\n            universe: 2.0;\n            address: 1.0;",
        "            profile: rgb;\n            mode: \"RGB\";\n            universe: 1.0;\n            address: 1.0;",
    );
    assert_ne!(simulated, dmx_conflict);
    let venue = scratch.write("dmx-conflict.fugue", &dmx_conflict);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_ADDRESS_CONFLICT"), "{stdout}");
    assert!(stdout.contains("E_LIGHTING_OVERLAP"), "{stdout}");
}

#[test]
fn non_fixture_devices_do_not_need_gdtf_or_dmx_but_need_valid_configuration() {
    let scratch = Scratch::new("invalid-sensor");
    let source = std::fs::read_to_string(example_path("venue-haunted-room-pi.fugue")).unwrap();
    let mutated = source.replace("            pin: \"gpiochip0:17\";\n", "");
    assert_ne!(source, mutated);
    let venue = scratch.write("invalid-sensor.fugue", &mutated);
    let (code, stdout, stderr) = preflight(&venue, &example_path("haunted-room.fugue"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_DEVICE_CONFIG"), "{stdout}");
    assert!(stdout.contains("sensor `sensor` needs a pin"), "{stdout}");
    assert!(!stdout.contains("E_VENUE_PROFILE"), "{stdout}");
}

#[test]
fn explicit_deployment_binds_sensor_speaker_and_lights() {
    let scratch = Scratch::new("deployment");
    let source = r#"
import venue;

structure haunted_deployment: venue::Deployment = venue::Deployment {
    production: "haunted-room-show";
    production_version: "1";
    venue: "haunted-room-simulated";
    venue_version: "1";
    bindings: [
        venue::Binding { role: "sensor"; resource: "sensor"; capabilities: ["presence.sensor"]; },
        venue::Binding { role: "wash"; resource: "wash"; capabilities: ["lighting.dimmer"]; },
        venue::Binding { role: "lightning"; resource: "lightning"; capabilities: ["lighting.rgb"]; },
        venue::Binding { role: "speaker"; resource: "speaker"; capabilities: ["audio.output"]; },
    ];
    release: "stop";
};
"#;
    let deployment = scratch.write("deployment.fugue", source);
    let assets = assets_root();
    let library = library_root();
    let (code, stdout, stderr) = run(&[
        "preflight",
        &example_path("haunted-room.fugue"),
        "--venue",
        &example_path("venue-haunted-room-simulated.fugue"),
        "--deployment",
        &deployment,
        "--asset-root",
        &assets,
        "--package-root",
        &library,
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("preflight: ok"), "{stdout}");
}
