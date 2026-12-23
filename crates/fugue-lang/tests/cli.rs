//! CLI smoke tests using the built-in demo registry.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

#[cfg(not(feature = "cpal-backend"))]
use fugue_lang_core::media::{AudioBuffer, AudioFormat, encode_wav};

fn example_path(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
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

#[test]
fn check_and_inspect_a_valid_source() {
    let source = "node A;\n@A signal x: Signal<F64> = 0.0;\n@A let y = demo.clamp(x);\n";
    let (code, stdout, stderr) = run(&["check", "-"], Some(source));
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.is_empty(), "{stdout}");

    let (code, stdout, stderr) = run(&["inspect", "-", "--registry", "demo"], Some(source));
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("graph: fugue"), "{stdout}");
    assert!(stdout.contains("demo.clamp"), "{stdout}");
    assert!(stdout.contains("clocks:"), "{stdout}");
    assert!(stdout.contains("revision:"), "{stdout}");
}

#[test]
fn unknown_registry_is_a_usage_error() {
    let (code, _stdout, stderr) = run(&["check", "-", "--registry", "nope"], None);
    assert_eq!(code, 2);
    assert!(stderr.contains("unknown registry"), "{stderr}");
}

#[test]
fn invalid_source_returns_a_span_and_exit_one() {
    let source = "signal x: Signal<F64> = 0.0;\nlet y = missing.op(x);\n";
    let (code, stdout, _stderr) = run(&["check", "-"], Some(source));
    assert_eq!(code, 1);
    assert!(stdout.contains("error[E_UNKNOWN_OPERATOR]"), "{stdout}");
    assert!(stdout.contains("--> <stdin>:"), "{stdout}");
}

#[test]
fn build_has_text_and_json_summaries() {
    let source = "node A;\n@A signal x: Signal<F64> = 0.0;\n@A let y = demo.clamp(x);\n";
    let (code, stdout, _stderr) = run(&["build", "-"], Some(source));
    assert_eq!(code, 0);
    assert!(stdout.contains("built: fugue"), "{stdout}");
    assert!(stdout.contains("revision:"), "{stdout}");

    let (code, stdout, _stderr) = run(&["build", "-", "--json"], Some(source));
    assert_eq!(code, 0);
    assert!(stdout.contains("\"name\":\"fugue\""), "{stdout}");
    assert!(stdout.contains("\"revision\":"), "{stdout}");
}

#[test]
fn lighting_fixture_example_checks_and_plans() {
    let path = example_path("lighting-fixture.fugue");
    let package_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let (code, stdout, stderr) = run(
        &[
            "inspect",
            &path,
            "--package-root",
            package_root.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("lighting.sacn_fixture"), "{stdout}");
    assert!(stdout.contains("lighting::Patch"), "{stdout}");
}

#[test]
fn lighting_patch_validation_rejects_overlap() {
    let source = r#"
import lighting;

asset spot: Gdtf = "fixtures/spot.gdtf";

structure rig: lighting::Patch = lighting::Patch {
    fixtures: [
        lighting::FixturePatch {
            id: "a";
            profile: spot;
            universe: 1.0;
            address: 101.0;
            mode: "Standard";
            limits: lighting::PanTiltLimits {
                min_pan: -3.14;
                max_pan: 3.14;
                min_tilt: -1.57;
                max_tilt: 1.57;
            };
        },
        lighting::FixturePatch {
            id: "b";
            profile: spot;
            universe: 1.0;
            address: 104.0;
            mode: "Standard";
            limits: lighting::PanTiltLimits {
                min_pan: -3.14;
                max_pan: 3.14;
                min_tilt: -1.57;
                max_tilt: 1.57;
            };
        },
    ];
};
"#;
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "check",
            "-",
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
        ],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_LIGHTING_OVERLAP"), "{stdout}");
}

#[test]
fn script_package_records_check() {
    let path = example_path("script-score.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let (code, stdout, stderr) = run(
        &["check", &path, "--package-root", library.to_str().unwrap()],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
}

#[test]
fn ui_panel_package_records_check() {
    let path = example_path("ui-panel.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let (code, stdout, stderr) = run(
        &["check", &path, "--package-root", library.to_str().unwrap()],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
}

#[test]
fn venue_package_records_check() {
    let path = example_path("venue-a.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "check",
            &path,
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
}

#[test]
fn audio_lighting_example_checks_and_plans() {
    let path = example_path("audio-lighting.fugue");
    let (code, stdout, stderr) = run(&["inspect", &path], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("demo.sacn"), "{stdout}");
    assert!(stdout.contains("revision:"), "{stdout}");
}

#[test]
fn audio_player_graph_emits_asset_gain_and_play_effect() {
    let source = r#"
asset track: Audio = "tone.wav";

node foh;

@foh signal level: Signal<F64> = 0.6;
@foh signal playing: Signal<Bool> = true;

@foh let music = audio.player(asset: track);
@foh music.gain <- level;
@foh music.play <- playing;
"#;
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--virtual",
            "--asset-root",
            assets.to_str().unwrap(),
        ],
        Some(source),
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("music [audio.player]"), "{stdout}");
    assert!(stdout.contains("asset=\"track\""), "{stdout}");
    assert!(stdout.contains("gain=0.6"), "{stdout}");
    assert!(stdout.contains("play=true"), "{stdout}");
}

#[test]
fn host_input_capabilities_are_enforced() {
    let source = "signal secret: Signal<F64> = 0.0 capability \"lighting.control\";\nlet out = demo.clamp(secret);\n";
    let (code, stdout, stderr) = run(
        &["run", "-", "--input", "secret=0.5", "--virtual"],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("requires capability `lighting.control`"),
        "{stderr}"
    );

    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--input",
            "secret=0.5",
            "--capability",
            "lighting.control",
            "--virtual",
        ],
        Some(source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("secret.out = 0.5"), "{stdout}");
}

#[test]
fn check_loads_source_package_modules() {
    let scratch = std::env::temp_dir().join(format!(
        "fugue-cli-package-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let package = scratch.join("lib.fugue");
    std::fs::write(
        &package,
        "module Gain { input value: Signal<F64>; output result: Signal<F64>; result <- demo.clamp(value); }\n",
    )
    .unwrap();
    let main = scratch.join("main.fugue");
    std::fs::write(
        &main,
        "import lib;\nsignal level: Signal<F64> = 0.0;\nlet g = lib::Gain { value: level; };\nlet out = demo.clamp(g.result);\n",
    )
    .unwrap();
    let spec = format!("lib={}", package.to_str().unwrap());
    let (code, stdout, stderr) = run(&["check", main.to_str().unwrap(), "--package", &spec], None);
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn stdlib_package_example_checks() {
    let path = example_path("stdlib.fugue");
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/std");
    let package = format!("std={}", stdlib.to_str().unwrap());
    let (code, stdout, stderr) = run(&["check", &path, "--package", &package], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn package_root_scans_manifested_standard_library() {
    let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let lib = lib.to_str().unwrap();
    let path = example_path("stdlib.fugue");
    let (code, stdout, stderr) = run(&["check", &path, "--package-root", lib], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn source_directory_manifest_discovers_standard_library() {
    let root = std::env::temp_dir().join(format!("fugue-cli-stdlib-{}", std::process::id()));
    let stdlib = root.join("lib/fugue/std");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&stdlib).unwrap();
    std::fs::write(
        stdlib.join("fugue.toml"),
        "[package]\nname = \"std\"\nversion = \"0.1.0\"\n\n[exports]\nmodules = [\"signal\"]\n",
    )
    .unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/std/signal.fugue"),
        stdlib.join("signal.fugue"),
    )
    .unwrap();
    let source = root.join("main.fugue");
    std::fs::write(
        &source,
        "import std;\nuse std::{Constant, Identity};\n\nnode foh;\n\n@foh let constant = Constant { value: 0.5; };\n@foh let identity = Identity { value: constant.result; };\n@foh let output = demo.clamp(identity.result);\n",
    )
    .unwrap();
    let (code, stdout, stderr) = run(&["check", source.to_str().unwrap()], None);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn package_lock_records_versions_sources_and_dependencies() {
    let root = std::env::temp_dir().join(format!("fugue-cli-lock-{}", std::process::id()));
    let stdlib = root.join("lib/std");
    let app = root.join("lib/app");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&stdlib).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        stdlib.join("fugue.toml"),
        "[package]\nname = \"std\"\nversion = \"0.1.0\"\n\n[exports]\nmodules = [\"signal\"]\n",
    )
    .unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/std/signal.fugue"),
        stdlib.join("signal.fugue"),
    )
    .unwrap();
    std::fs::write(
        app.join("fugue.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[exports]\nmodules = [\"app\"]\n\n[dependencies]\nstd = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("app.fugue"),
        "module App {\n    input value: Signal<F64>;\n    output result: Signal<F64>;\n    result <- value;\n}\n",
    )
    .unwrap();
    let source = root.join("main.fugue");
    std::fs::write(
        &source,
        "import app;\nsignal level: Signal<F64> = 0.0;\nlet a = app::App { value: level; };\nlet out = demo.clamp(a.result);\n",
    )
    .unwrap();
    let lib = root.join("lib");
    let lib = lib.to_str().unwrap();

    let (code, stdout, stderr) = run(
        &["lock", source.to_str().unwrap(), "--package-root", lib],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("locked:"), "{stdout}");
    let lock = std::fs::read_to_string(root.join("fugue.lock")).unwrap();
    assert!(lock.contains("name = \"app\""), "{lock}");
    assert!(lock.contains("name = \"std\""), "{lock}");
    assert!(lock.contains("dependencies = [\"std\"]"), "{lock}");
    assert!(lock.contains("source = \"lib/app\""), "{lock}");
    assert!(lock.contains("source = \"lib/std\""), "{lock}");

    let (code, stdout, stderr) = run(
        &[
            "check",
            source.to_str().unwrap(),
            "--package-root",
            lib,
            "--locked",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    std::fs::write(
        stdlib.join("fugue.toml"),
        "[package]\nname = \"std\"\nversion = \"0.1.1\"\n\n[exports]\nmodules = [\"signal\"]\n",
    )
    .unwrap();
    let (code, _stdout, stderr) = run(
        &[
            "check",
            source.to_str().unwrap(),
            "--package-root",
            lib,
            "--locked",
        ],
        None,
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(stderr.contains("out of date"), "{stderr}");

    let (code, stdout, stderr) = run(
        &["lock", source.to_str().unwrap(), "--package-root", lib],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = run(
        &[
            "check",
            source.to_str().unwrap(),
            "--package-root",
            lib,
            "--locked",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn package_dependency_version_mismatch_is_diagnosed() {
    let root = std::env::temp_dir().join(format!("fugue-cli-dep-{}", std::process::id()));
    let stdlib = root.join("lib/std");
    let app = root.join("lib/app");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&stdlib).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        stdlib.join("fugue.toml"),
        "[package]\nname = \"std\"\nversion = \"0.1.0\"\n\n[exports]\nmodules = [\"signal\"]\n",
    )
    .unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/std/signal.fugue"),
        stdlib.join("signal.fugue"),
    )
    .unwrap();
    std::fs::write(
        app.join("fugue.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[exports]\nmodules = [\"app\"]\n\n[dependencies]\nstd = \"0.2.0\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("app.fugue"),
        "module App {\n    input value: Signal<F64>;\n    output result: Signal<F64>;\n    result <- value;\n}\n",
    )
    .unwrap();
    let source = root.join("main.fugue");
    std::fs::write(
        &source,
        "import app;\nsignal level: Signal<F64> = 0.0;\nlet a = app::App { value: level; };\nlet out = demo.clamp(a.result);\n",
    )
    .unwrap();
    let lib = root.join("lib");
    let lib = lib.to_str().unwrap();
    let (code, _stdout, stderr) = run(
        &["check", source.to_str().unwrap(), "--package-root", lib],
        None,
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(stderr.contains("requires `std ^0.2.0`"), "{stderr}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn spatial_package_transforms_and_aim_work() {
    let path = example_path("spatial-transform.fugue");
    let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let lib = lib.to_str().unwrap();
    let (code, stdout, stderr) = run(
        &["run", &path, "--package-root", lib, "--locked", "--virtual"],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("world__world_x_value.out = -3"), "{stdout}");
    assert!(stdout.contains("world__world_y_value.out = 5"), "{stdout}");
    assert!(
        stdout.contains("aim__angle.out = 0.49394136891958124"),
        "{stdout}"
    );
}

#[test]
fn spatial_scene_renders_a_read_only_svg() {
    let path = example_path("spatial-scene.fugue");
    let output = std::env::temp_dir().join(format!("fugue-viz-{}.svg", std::process::id()));
    let _ = std::fs::remove_file(&output);
    let (code, stdout, stderr) = run(&["viz", &path, "--output", output.to_str().unwrap()], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let svg = std::fs::read_to_string(&output).unwrap();
    let _ = std::fs::remove_file(&output);
    assert!(svg.contains("<svg"), "{svg}");
    assert!(svg.contains("scene: venue"), "{svg}");
    assert!(svg.contains("spot"), "{svg}");
    assert!(svg.contains("lighting.moving_head@1"), "{svg}");
}

#[test]
fn spatial_aim_simulation_is_deterministic() {
    let path = example_path("spatial-aim.fugue");
    let (code, first, stderr) = run(&["sim", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {first}\nstderr: {stderr}");
    let (code, second, stderr) = run(&["sim", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {second}\nstderr: {stderr}");
    assert_eq!(first, second);
    assert!(
        first.contains("aim__angle.out = 1.5707963267948966"),
        "{first}"
    );
    assert!(first.contains("head.measured_pan = 0.5"), "{first}");
    assert!(first.contains("head.measured_tilt = 0"), "{first}");
}

#[test]
fn scene_validation_rejects_missing_parents_and_ports() {
    let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let lib = lib.to_str().unwrap();
    let source = r#"
import spatial;

structure venue: spatial::Scene = spatial::Scene {
    objects: [
        spatial::Object {
            id: "a";
            schema: "spatial.group@1";
            parent: "missing";
            geometry: "";
            position: spatial::Vec3 { x: 0.0; y: 0.0; z: 0.0; };
            properties: [
                spatial::Property { name: "level"; port: "missing.out"; },
            ];
        },
    ];
};
"#;
    let (code, stdout, stderr) = run(&["check", "-", "--package-root", lib], Some(source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_SCENE_PARENT"), "{stdout}");
    assert!(stdout.contains("E_SCENE_PORT"), "{stdout}");
}

#[test]
fn spatial_scene_example_compiles_with_spatial_records() {
    let path = example_path("spatial-scene.fugue");
    let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let lib = lib.to_str().unwrap();
    let (code, stdout, stderr) = run(&["inspect", &path, "--package-root", lib, "--locked"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("structures: 1"), "{stdout}");
    assert!(stdout.contains("venue  spatial::Scene"), "{stdout}");
}

#[test]
fn structure_descriptor_example_is_inspectable() {
    let path = example_path("scene-structure.fugue");
    let (code, stdout, stderr) = run(&["inspect", &path], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("structures: 1"), "{stdout}");
    assert!(stdout.contains("stage  Scene"), "{stdout}");
}

#[test]
fn scalar_math_example_lowers_and_evaluates() {
    let path = example_path("scalar-math.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("result.out = 7"), "{stdout}");
    assert!(
        stdout.contains("angle.out = 1.5707963267948966"),
        "{stdout}"
    );
}

#[test]
fn registry_command_lists_operators_actions_and_json_metadata() {
    let (code, stdout, stderr) = run(&["registry"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("registry: demo"), "{stdout}");
    assert!(stdout.contains("demo.command@0.1.0"), "{stdout}");
    assert!(stdout.contains("action set(level: F64)"), "{stdout}");
    assert!(stdout.contains("demo.sacn@0.1.0"), "{stdout}");

    let (code, stdout, stderr) = run(&["registry", "--json"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    let operators = value["operators"].as_array().unwrap();
    let command = operators
        .iter()
        .find(|operator| operator["kind"] == "demo.command")
        .unwrap();
    let action = command["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["name"] == "set")
        .unwrap();
    assert_eq!(action["parameters"][0]["schema"], "F64");
    assert_eq!(action["label"], "demo.command");
    assert_eq!(command["execution"], "effect");
}

#[test]
fn packages_command_reports_packages_and_lock_state() {
    let path = example_path("sequence-look.fugue");
    let (code, stdout, stderr) = run(&["packages", &path], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("packages: 12"), "{stdout}");
    assert!(stdout.contains("fugue.lock (current)"), "{stdout}");
    assert!(stdout.contains("check 0.1.0"), "{stdout}");
    assert!(stdout.contains("cue 0.1.0"), "{stdout}");
    assert!(stdout.contains("lighting 0.1.0"), "{stdout}");
    assert!(stdout.contains("presence 0.1.0"), "{stdout}");
    assert!(stdout.contains("timeline 0.1.0"), "{stdout}");
    assert!(stdout.contains("rehearsal 0.1.0"), "{stdout}");
    assert!(stdout.contains("script 0.1.0"), "{stdout}");
    assert!(stdout.contains("ui 0.1.0"), "{stdout}");
    assert!(stdout.contains("venue 0.1.0"), "{stdout}");
    assert!(stdout.contains("std 0.1.0"), "{stdout}");
    assert!(stdout.contains("time 0.1.0"), "{stdout}");

    let (code, stdout, stderr) = run(&["packages", &path, "--json"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["lock"]["state"], "current");
    assert_eq!(value["packages"].as_array().unwrap().len(), 12);

    let (code, stdout, stderr) = run(&["packages", &path, "--locked"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
}

#[test]
fn event_handler_example_runs_in_virtual_time() {
    let path = example_path("events.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--input", "level=0.5", "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("commits: 3"), "{stdout}");
    assert!(stdout.contains("changed.out = 0.5"), "{stdout}");
    assert!(stdout.contains("out.out = 0.5"), "{stdout}");
    assert!(stdout.contains("result.out = 0.5"), "{stdout}");
}

#[test]
fn handler_locals_and_pure_calls_execute() {
    let source = r#"
fn double(value: F64) -> F64 { value * 2.0 }
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = demo.changes(level);
signal out: Signal<F64> = 0.0;
let result = demo.clamp(out);
on changed(value) {
    let doubled = double(value);
    out.emit(doubled + 1.0);
}
"#;
    let (code, stdout, stderr) = run(
        &["run", "-", "--input", "level=0.5", "--virtual"],
        Some(source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 2"), "{stdout}");
    assert!(stdout.contains("result.out = 1"), "{stdout}");
}

#[test]
fn interactive_cue_player_navigates_fires_and_cancels_auto_follow() {
    let source = r#"
import cue;
import ui;
signal mark: Signal<F64> = 0.0;
event go: Event<Unit> = host::event(priority: 10);
event next: Event<Unit> = host::event();
event back: Event<Unit> = host::event();
event jump: Event<String> = host::event();
event cancel: Event<Unit> = host::event();
let player = cue::Player {
    go: go; next: next; back: back; jump: jump; cancel: cancel;
    auto_follow: false;
    cues: [
        cue::Cue { id: "one"; at: 0s; action: => { mark.emit(1.0); }; },
        cue::Cue { id: "two"; at: 1s; action: => { mark.emit(2.0); }; },
    ];
};
"#;
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--virtual",
            "--package-root",
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../lib")
                .to_str()
                .unwrap(),
            "--input",
            "jump.out=two",
            "--input",
            "back.out=()",
            "--input",
            "next.out=()",
            "--input",
            "go.out=()",
            "--input",
            "go.out=()",
            "--input",
            "back.out=()",
        ],
        Some(source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("mark.out = 2"), "{stdout}");
    assert!(
        stdout.contains("player__current_id.out = \"two\""),
        "{stdout}"
    );
    assert!(stdout.contains("player__selected.out = 1"), "{stdout}");

    let auto = r#"
import cue;
signal mark: Signal<F64> = 0.0;
event go: Event<Unit> = host::event(priority: 10);
event next: Event<Unit> = host::event();
event back: Event<Unit> = host::event();
event jump: Event<String> = host::event();
event cancel: Event<Unit> = time::after(500ms);
let player = cue::Player {
    go: go; next: next; back: back; jump: jump; cancel: cancel;
    auto_follow: true;
    cues: [
        cue::Cue { id: "one"; at: 0s; action: => { mark.emit(1.0); }; },
        cue::Cue { id: "two"; at: 1s; action: => { mark.emit(2.0); }; },
    ];
};
event noop: Event<Unit> = host::event();
on noop { }
"#;
    let auto_source = auto.replace("event noop: Event<Unit> = host::event();\non noop { }", "");
    let auto_source = format!("import time;\n{auto_source}");
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--virtual",
            "--advance",
            "2s",
            "--package-root",
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../lib")
                .to_str()
                .unwrap(),
            "--input",
            "go.out=()",
        ],
        Some(&auto_source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("mark.out = 1"), "{stdout}");
    assert!(!stdout.contains("mark.out = 2"), "{stdout}");
}

#[test]
fn simultaneous_event_priority_and_handler_source_order_are_deterministic() {
    let high_go = r#"
signal out: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(delay: 0s, priority: 10);
event cancel: Event<Unit> = time::after(delay: 0s, priority: 0);
on go { out.emit(1.0); }
on cancel { out.emit(2.0); }
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(high_go));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 2"), "{stdout}");

    let high_cancel = r#"
signal out: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(delay: 0s, priority: 0);
event cancel: Event<Unit> = time::after(delay: 0s, priority: 10);
on go { out.emit(1.0); }
on cancel { out.emit(2.0); }
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(high_cancel));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 1"), "{stdout}");

    let source_order = r#"
signal out: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(0s);
on go { out.emit(1.0); }
on go { out.emit(2.0); }
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(source_order));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 2"), "{stdout}");
}

#[test]
fn handler_guards_select_actions_and_skip_unselected_branches() {
    let source = r#"
fn bad() -> F64 {
    let x: Option<F64> = None;
    option.value(x)
}
signal out: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(1s);
let result = demo.clamp(out);
on go {
    if false {
        out.emit(bad());
    } else {
        out.emit(1.0);
    }
}
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 1"), "{stdout}");

    let source = r#"
record Cue { id: String; action: Action; }
module Player(cues: List<Cue>) {
    input go: Event<Unit>;
    state current: String = "b";
    expand (index, cue) in cues {
        on go {
            if current == cue.id {
                do cue.action;
            }
        }
    }
}
signal mark: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(1s);
let p = Player {
    go: go;
    cues: [
        Cue { id: "a"; action: => { mark.emit(1.0); }; },
        Cue { id: "b"; action: => { mark.emit(2.0); }; },
    ];
};
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("mark.out = 2"), "{stdout}");
    assert!(!stdout.contains("mark.out = 1"), "{stdout}");
}

#[test]
fn timer_event_example_ticks_in_virtual_time() {
    let path = example_path("timer-event.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--advance", "1.1s", "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("commits: 5"), "{stdout}");
    assert!(stdout.contains("beat.out = ()"), "{stdout}");
    assert!(stdout.contains("out.out = 1"), "{stdout}");
    assert!(stdout.contains("result.out = 1"), "{stdout}");
}

#[test]
fn fmt_rewrites_and_checks_a_file() {
    let path = std::env::temp_dir().join(format!("fugue-cli-fmt-{}.fugue", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let messy = "node foh;\nsignal x:Signal<F64> = 0.0;\n";
    let expected = "node foh;\nsignal x: Signal<F64> = 0.0;\n";
    std::fs::write(&path, messy).unwrap();
    let path_text = path.to_str().unwrap();

    let (code, stdout, stderr) = run(&["fmt", path_text], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);

    let (code, stdout, stderr) = run(&["fmt", path_text, "--check"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    std::fs::write(&path, messy).unwrap();
    let (code, stdout, stderr) = run(&["fmt", path_text, "--check"], None);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("is not formatted"), "{stdout}");

    let (code, stdout, stderr) = run(&["fmt", "-"], Some(messy));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(stdout, expected);

    let (code, stdout, stderr) = run(&["fmt", "-"], Some("let x = ;\n"));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("error[E_PARSE]"), "{stdout}");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn event_handler_can_issue_a_typed_effect_action() {
    let path = example_path("effect-action.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--input", "level=0.5", "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("commits: 3"), "{stdout}");
    assert!(stdout.contains("fixture [demo.command]"), "{stdout}");
    assert!(stdout.contains("channel=1"), "{stdout}");
    assert!(stdout.contains("level=255"), "{stdout}");
}

#[test]
fn sequence_effect_actions_run_in_virtual_time() {
    let path = example_path("sequence-action.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("schedules: 2"), "{stdout}");
    assert!(
        stdout.contains("epoch0@1000000000ns.0 channel=1 level=0.25"),
        "{stdout}"
    );
    assert!(
        stdout.contains("epoch0@2000000000ns.0 channel=1 level=0.75"),
        "{stdout}"
    );
}

#[test]
fn sequence_stop_cancels_pending_actions() {
    let path = example_path("sequence-cancel.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("last tag: epoch0@1000000000ns.1"),
        "{stdout}"
    );
    assert!(stdout.contains("level=0.1"), "{stdout}");
    assert!(!stdout.contains("level=0.2"), "{stdout}");
    assert!(!stdout.contains("level=0.3"), "{stdout}");
}

#[test]
fn sequence_start_time_is_relative_to_the_start_event() {
    let source = r#"
import time;

let fixture = demo.command();
event start: Event<Unit> = time::after(2s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step { at: 0s; action: => { fixture.set(level: 0.10); }; },
        time::Step { at: 2s; action: => { fixture.set(level: 0.20); }; },
    ];
};
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("epoch0@2000000000ns.4 channel=1 level=0.1"),
        "{stdout}"
    );
    assert!(!stdout.contains("level=0.2"), "{stdout}");
    assert!(
        stdout.contains("last tag: epoch0@3000000000ns.1"),
        "{stdout}"
    );
}

#[test]
fn sequence_restart_cancels_the_previous_invocation() {
    let source = r#"
import time;

let fixture = demo.command();
event start: Event<Unit> = time::every(1s);
event stop: Event<Unit> = time::after(100s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step { at: 0s; action: => { fixture.set(level: 0.10); }; },
        time::Step { at: 2500ms; action: => { fixture.set(level: 0.20); }; },
    ];
};
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual", "--advance", "4s"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("level=0.1"), "{stdout}");
    assert!(!stdout.contains("level=0.2"), "{stdout}");
    assert!(
        stdout.contains("last tag: epoch0@4000000000ns.4"),
        "{stdout}"
    );
}

#[test]
fn module_state_computes_from_committed_state_and_records() {
    let source = r#"
module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
    on tick { count.emit(count + 1.0); }
}
event beat: Event<Unit> = time::every(1s);
let counter = Counter { tick: beat; };
let out = demo.clamp(counter.result);
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--advance", "3s", "--virtual"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("counter__count.out = 3"), "{stdout}");

    let source = r#"
record Status { active: Bool; label: F64; }
module Keeper {
    input go: Event<F64>;
    signal out: Signal<F64> = 0.0;
    state status: Status = Status { active: false; label: 0.0; };
    output result: Signal<F64>;
    result <- out;
    on go(name) {
        status.emit(Status { active: true; label: status.label + name; });
        out.emit(status.label + name);
    }
}
signal level: Signal<F64> = 0.0;
event go: Event<F64> = demo.changes(level);
let k = Keeper { go: go; };
"#;
    let (code, stdout, stderr) = run(
        &["run", "-", "--input", "level=0.5", "--virtual"],
        Some(source),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("k__out.out = 0.5"), "{stdout}");

    let path = example_path("stateful-counter.fugue");
    let (code, _stdout, stderr) = run(
        &["run", &path, "--input", "counter__count.out=5", "--virtual"],
        None,
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(stderr.contains("unknown input"), "{stderr}");
}

#[test]
fn lifted_pure_functions_execute_and_fault_tags() {
    let source = r#"
fn double(value: F64) -> F64 { value * 2.0 }
signal x: Signal<F64> = 1.0;
let y = double(x);
let out = demo.clamp(y);
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--input", "x=3.0", "--virtual"], Some(source));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("y.out = 6"), "{stdout}");

    let bad = r#"
fn bad(value: F64) -> F64 {
    let x: Option<F64> = None;
    option.value(x)
}
signal x: Signal<F64> = 1.0;
let y = bad(x);
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual"], Some(bad));
    assert_ne!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("E_PURE_OPTION"), "{combined}");
    assert!(combined.contains("faulted"), "{combined}");
}

#[test]
fn stateful_counter_example_plans_and_reports_a_revision() {
    let path = example_path("stateful-counter.fugue");
    let (code, stdout, stderr) = run(&["inspect", &path], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("revision: "), "{stdout}");
    assert!(!stdout.contains("unavailable"), "{stdout}");

    let (code, stdout, stderr) = run(&["build", &path, "--json"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("\"revision\":"), "{stdout}");
    assert!(!stdout.contains("\"revision\":null"), "{stdout}");
}

#[test]
fn one_shot_timer_updates_stateful_module_and_output() {
    let path = example_path("stateful-counter.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("commits: 3"), "{stdout}");
    assert!(stdout.contains("schedules: 1"), "{stdout}");
    assert!(stdout.contains("counter__count.out = 1"), "{stdout}");
    assert!(stdout.contains("out.out = 1"), "{stdout}");
}

#[test]
fn run_reports_initial_outputs_and_effects() {
    let basic = example_path("basic-level.fugue");
    let (code, stdout, stderr) = run(&["run", &basic], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("commits: 1"), "{stdout}");
    assert!(stdout.contains("level.out = 0"), "{stdout}");
    assert!(stdout.contains("clamped.out = 0"), "{stdout}");

    let audio = example_path("audio-lighting.fugue");
    let (code, stdout, stderr) = run(&["run", &audio], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("fixture [sacn]"), "{stdout}");
    assert!(stdout.contains("level=0"), "{stdout}");
}

#[test]
fn run_accepts_inputs_and_advances_virtual_time() {
    let path = example_path("basic-level.fugue");
    let (code, stdout, stderr) = run(
        &[
            "run",
            &path,
            "--input",
            "level=2",
            "--advance",
            "100ms",
            "--virtual",
        ],
        None,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("commits: 2"), "{stdout}");
    assert!(stdout.contains("level.out = 2"), "{stdout}");
    assert!(stdout.contains("clamped.out = 1"), "{stdout}");
}

#[test]
fn run_json_includes_outputs_and_effects() {
    let path = example_path("audio-lighting.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--json"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("\"graph\":\"fugue\""), "{stdout}");
    assert!(stdout.contains("\"endpoint\":\"level.out\""), "{stdout}");
    assert!(stdout.contains("\"label\":\"sacn\""), "{stdout}");
    assert!(stdout.contains("\"diagnostics\":[]"), "{stdout}");
}

#[test]
fn audio_player_example_sequence_controls_gain_and_play() {
    let path = example_path("audio-player.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("audio: players=1"), "{stdout}");
    assert!(stdout.contains("source_frames=96000"), "{stdout}");
    assert!(stdout.contains("commits: 11"), "{stdout}");
    assert!(stdout.contains("gain=0.2"), "{stdout}");
    assert!(stdout.contains("play=false"), "{stdout}");
}

#[test]
fn run_is_real_time_by_default() {
    let path = example_path("basic-level.fugue");
    let started = Instant::now();
    let (code, _stdout, stderr) = run(&["run", &path, "--advance", "30ms"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(20),
        "real-time run returned too early: {:?}",
        started.elapsed()
    );
}

#[test]
fn run_sequence_auto_advances_past_ten_seconds() {
    let path = example_path("sequence-look.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual"], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("schedules: 2"), "{stdout}");
    assert!(stdout.contains("commits: 13"), "{stdout}");
    assert!(
        stdout.contains("last tag: epoch0@12000000000ns.1"),
        "{stdout}"
    );
    assert!(stdout.contains("level.out = 0.15"), "{stdout}");
    assert!(
        stdout.contains("epoch0@11000000000ns.0 universe=1 channel=1 level=38"),
        "{stdout}"
    );
}

#[test]
fn run_sends_sacn_effects_to_a_loopback_sink() {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let path = example_path("audio-lighting.fugue");
    let (code, stdout, stderr) = run(&["run", &path, "--virtual", "--sacn", &target], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("fixture [sacn]"), "{stdout}");

    let mut bytes = [0u8; 1024];
    let len = receiver.recv(&mut bytes).unwrap();
    let packet = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
    assert_eq!(packet.universe, 1);
    assert_eq!(packet.level(), 0);
    assert_eq!(packet.priority, 100);
}

#[test]
fn realtime_fixture_updates_are_paced() {
    let source = r#"
import lighting;
import time;

asset spot: Gdtf = "fixtures/spot.gdtf";

signal pan: Signal<F64> = 0.0;
let physical = lighting::Fixture {
    profile: spot;
    universe: 1.0;
    address: 101.0;
    mode: "Standard";
    pan: pan;
    tilt: 0.0;
    intensity: 1.0;
};
event go: Event<Unit> = time::after(200ms);
on go {
    pan.emit(1.0);
}
"#;
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let started = Instant::now();
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--advance",
            "350ms",
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--sacn",
            &target,
        ],
        Some(source),
    );
    let elapsed = started.elapsed();
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        elapsed >= std::time::Duration::from_millis(150),
        "real-time run returned after {elapsed:?}"
    );

    let mut bytes = [0u8; 1024];
    let len = receiver.recv(&mut bytes).unwrap();
    let first = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
    let len = receiver.recv(&mut bytes).unwrap();
    let second = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
    assert!(second.channel(101).unwrap() > first.channel(101).unwrap());
}

#[test]
fn run_sends_fixture_channels_to_a_loopback_sink() {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let path = example_path("lighting-fixture.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "run",
            &path,
            "--virtual",
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--sacn",
            &target,
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("fixture__output [lighting.fixture]"),
        "{stdout}"
    );

    let mut bytes = [0u8; 1024];
    let len = receiver.recv(&mut bytes).unwrap();
    let packet = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
    assert_eq!(packet.universe, 1);
    assert_eq!(packet.channel(101).unwrap(), 21);
    assert_eq!(packet.channel(102).unwrap(), 85);
    assert_eq!(packet.channel(105).unwrap(), 191);
}

#[test]
fn sim_can_drive_both_virtual_and_sacn_fixtures() {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let path = example_path("lighting-hybrid.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "sim",
            &path,
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--sacn",
            &target,
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("virtual.measured_pan"), "{stdout}");

    let mut bytes = [0u8; 1024];
    let len = receiver.recv(&mut bytes).unwrap();
    let packet = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
    assert_eq!(packet.universe, 1);
    assert_eq!(packet.channel(105).unwrap(), 191);
}

#[test]
fn cue_and_timeline_packages_schedule_actions() {
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    for (example, expected) in [
        ("cue-list.fugue", "marker_x.out = 2"),
        ("timeline.fugue", "marker_x.out = 0.75"),
    ] {
        let path = example_path(example);
        let (code, stdout, stderr) = run(
            &[
                "run",
                &path,
                "--advance",
                "2s",
                "--virtual",
                "--package-root",
                library.to_str().unwrap(),
            ],
            None,
        );
        assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
        assert!(stdout.contains(expected), "{stdout}");
    }
}

#[test]
fn cue_player_same_instant_go_and_cancel_follow_declared_priority() {
    let source = |go_priority: i32, cancel_priority: i32| {
        format!(
            r#"
import cue;
import time;
signal mark: Signal<F64> = 0.0;
event go: Event<Unit> = time::after(delay: 0s, priority: {go_priority});
event cancel: Event<Unit> = time::after(delay: 0s, priority: {cancel_priority});
event next: Event<Unit> = host::event();
event back: Event<Unit> = host::event();
event jump: Event<String> = host::event();
let player = cue::Player {{
    go: go; next: next; back: back; jump: jump; cancel: cancel;
    auto_follow: true;
    cues: [
        cue::Cue {{ id: "one"; at: 0s; action: => {{ mark.emit(1.0); }}; }},
        cue::Cue {{ id: "two"; at: 1s; action: => {{ mark.emit(2.0); }}; }},
    ];
}};
"#
        )
    };
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let library = library.to_str().unwrap();
    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--virtual",
            "--advance",
            "2s",
            "--package-root",
            library,
        ],
        Some(&source(10, 0)),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("mark.out = 1"), "{stdout}");

    let (code, stdout, stderr) = run(
        &[
            "run",
            "-",
            "--virtual",
            "--advance",
            "2s",
            "--package-root",
            library,
        ],
        Some(&source(0, 10)),
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("mark.out = 2"), "{stdout}");
}

#[test]
fn cue_console_ui_serves_authorized_transport_commands() {
    let path = example_path("cue-console.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fugue"))
        .args([
            "run",
            &path,
            "--serve-ui",
            "--capability",
            "cue.go",
            "--capability",
            "cue.nav",
            "--capability",
            "cue.cancel",
            "--advance",
            "2s",
            "--ui-bind",
            "127.0.0.1:0",
            "--package-root",
            library.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let url = line.trim().strip_prefix("ui: ").expect("server URL line");
    let addr = url
        .trim_start_matches("http://")
        .split("/?")
        .next()
        .unwrap()
        .to_owned();
    let token = url.split("token=").nth(1).unwrap();
    let page = http_exchange(
        &addr,
        &format!("GET /?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    );
    assert!(page.contains("data-fugue-panel=\"cue-console\""), "{page}");

    let send = |widget: &str, command: &str, capability: &str, payload: &str| {
        let body = format!(
            r#"{{"widget_id":"{widget}","command_id":"{command}","capability":"{capability}","payload":{payload}}}"#
        );
        let response = http_exchange(
            &addr,
            &format!(
                "POST /api/command?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        let response: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["status"], "accepted");
    };
    let snapshot = || {
        let response = http_exchange(
            &addr,
            &format!(
                "GET /api/snapshot?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            ),
        );
        let snapshot: Value = serde_json::from_str(&response).unwrap();
        snapshot
    };

    send("go", "c1", "cue.go", "null");
    std::thread::sleep(Duration::from_millis(80));
    let snap = snapshot();
    assert_eq!(snap["values"]["marker_x.out"], 1.0);
    assert_eq!(snap["values"]["player__current_id.out"], "one");

    send("jump", "c2", "cue.nav", "\"two\"");
    std::thread::sleep(Duration::from_millis(60));
    send("go", "c3", "cue.go", "null");
    std::thread::sleep(Duration::from_millis(80));
    let snap = snapshot();
    assert_eq!(snap["values"]["marker_x.out"], 2.0);
    assert_eq!(snap["values"]["player__current_id.out"], "two");
    assert_eq!(snap["values"]["player__selected.out"], 2.0);

    // Repeated navigation in a live session must not pile up microsteps at 0ns.
    for index in 0..14 {
        let widget = if index % 2 == 0 { "back" } else { "next" };
        send(widget, &format!("nav-{index}"), "cue.nav", "null");
        std::thread::sleep(Duration::from_millis(25));
    }
    let snap = snapshot();
    assert_eq!(snap["values"]["player__selected.out"], 1.0);
    assert_eq!(snap["values"]["player__current_id.out"], "two");

    let status = child.wait().unwrap();
    assert!(status.success(), "UI server child failed");
}

#[test]
fn cue_console_ui_runs_without_advance_until_terminated() {
    let path = example_path("cue-console.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fugue"))
        .args([
            "run",
            &path,
            "--serve-ui",
            "--capability",
            "cue.go",
            "--capability",
            "cue.nav",
            "--capability",
            "cue.cancel",
            "--ui-bind",
            "127.0.0.1:0",
            "--package-root",
            library.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let url = line.trim().strip_prefix("ui: ").expect("server URL line");
    let addr = url
        .trim_start_matches("http://")
        .split("/?")
        .next()
        .unwrap()
        .to_owned();
    let token = url.split("token=").nth(1).unwrap();
    let body = r#"{"widget_id":"go","command_id":"open-go","capability":"cue.go","payload":null}"#;
    let response = http_exchange(
        &addr,
        &format!(
            "POST /api/command?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["status"], "accepted");
    std::thread::sleep(Duration::from_millis(80));
    assert!(
        child.try_wait().unwrap().is_none(),
        "server exited without --advance"
    );
    let snapshot = http_exchange(
        &addr,
        &format!(
            "GET /api/snapshot?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        ),
    );
    let snapshot: Value = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(snapshot["values"]["marker_x.out"], 1.0);
    child.kill().unwrap();
    let _ = child.wait();
}

#[test]
fn native_semver_example_parses_valid_and_invalid_versions() {
    let path = example_path("native-semver.fugue");
    let (code, stdout, stderr) = run(
        &["run", &path, "--input", "go.out=1.2.3", "--virtual"],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = 1"), "{stdout}");

    let (code, stdout, stderr) = run(
        &["run", &path, "--input", "go.out=not-a-version", "--virtual"],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("out.out = -1"), "{stdout}");
}

#[test]
fn fugue_test_runs_pure_tests_and_reports_failures() {
    let path = example_path("pure-tests.fugue");
    let (code, stdout, stderr) = run(&["test", &path], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");

    let failing = r#"
fn double(value: I64) -> I64 { value * 2 }
test "fails visibly" { double(3) == 7 }
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(failing));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("fails visibly"), "{stderr}");
    assert!(stderr.contains("FAILED"), "{stderr}");
    assert!(
        stdout.contains("0 passed, 1 failed") || stdout.contains("0 passed"),
        "{stdout}"
    );
}

#[test]
fn fugue_test_runs_timed_behavioural_tests() {
    let path = example_path("timed-tests.fugue");
    let (code, stdout, stderr) = run(&["test", &path], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("3 passed, 0 failed"), "{stdout}");
    assert!(
        stdout.contains("second effect fires at exactly five seconds ... ok"),
        "{stdout}"
    );
    assert!(
        stdout.contains("leaving at two seconds cancels the pending effect ... ok"),
        "{stdout}"
    );
    assert!(
        stdout.contains("committed value is visible at an instant ... ok"),
        "{stdout}"
    );

    let (code, stdout, stderr) = run(&["test", &path, "--json"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["passed"], 3);
    assert_eq!(value["failed"], 0);
    let tests = value["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 3);
    assert!(tests.iter().all(|test| test["status"] == "passed"));
    let virtual_tests = tests
        .iter()
        .filter(|test| test["kind"] == "virtual")
        .collect::<Vec<_>>();
    assert_eq!(virtual_tests.len(), 3);
    assert!(
        virtual_tests
            .iter()
            .all(|test| test["line"].as_u64().unwrap() > 0
                && test["span"]["start"].as_u64().is_some()
                && test["span"]["end"].as_u64().is_some())
    );
}

#[test]
fn timed_test_broken_timing_has_actionable_text_and_json_failure() {
    let broken = r#"
import time;
use time::{Sequence, Step};

let fixture = demo.command();
event start: Event<Unit> = host::event();
event leave: Event<Unit> = host::event();

let show = Sequence {
    start: start;
    stop: leave;
    steps: [
        Step { at: 1s; action: => { fixture.set(level: 0.1); }; },
        Step { at: 4s; action: => { fixture.set(level: 1.0); }; },
    ];
};

test "second effect fires at five seconds" using virtual {
    emit start;
    advance 1s;
    assert effects count == 1;
    assert effects order == ["demo.command"];
    assert no effects during 3999ms;
    advance 1ms;
    assert effects count == 2;
    assert effects order == ["demo.command", "demo.command"];
}
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(broken));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("second effect fires at five seconds"),
        "{stderr}"
    );
    assert!(stderr.contains("FAILED at -:"), "{stderr}");
    assert!(
        stderr.contains("expected no effects during 3999ms"),
        "{stderr}"
    );
    assert!(stderr.contains("epoch0@4000000000ns.0"), "{stderr}");
    assert!(stderr.contains("trace excerpt:"), "{stderr}");
    assert!(stdout.contains("0 passed, 1 failed"), "{stdout}");

    let (code, stdout, stderr) = run(&["test", "-", "--json"], Some(broken));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["passed"], 0);
    assert_eq!(value["failed"], 1);
    let test = &value["tests"][0];
    assert_eq!(test["name"], "second effect fires at five seconds");
    assert_eq!(test["kind"], "virtual");
    assert_eq!(test["status"], "failed");
    assert_eq!(test["file"], "-");
    assert!(test["line"].as_u64().unwrap() > 0);
    assert!(test["span"]["start"].as_u64().is_some());
    assert!(test["span"]["end"].as_u64().is_some());
    let message = test["message"].as_str().unwrap();
    assert!(
        message.contains("expected no effects during 3999ms"),
        "{message}"
    );
    let excerpt = test["trace_excerpt"].as_array().unwrap();
    assert!(!excerpt.is_empty());
    assert!(
        excerpt
            .iter()
            .any(|line| line.as_str().unwrap().contains("epoch0@4000000000ns.0")),
        "{excerpt:?}"
    );
}

#[test]
fn timed_value_assertion_failure_reports_expected_and_actual() {
    let source = r#"
signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);

test "value mismatch" using virtual {
    emit level = 0.5;
    assert clamped == 0.75;
}
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("value mismatch"), "{stderr}");
    assert!(stderr.contains("assertion failed at 0s"), "{stderr}");
    assert!(stderr.contains("clamped == 0.75"), "{stderr}");
    assert!(stderr.contains("left 0.5 == right 0.75"), "{stderr}");
    assert!(stderr.contains("trace excerpt:"), "{stderr}");
}

#[test]
fn fugue_test_runs_temporal_assertions() {
    let path = example_path("temporal-tests.fugue");
    let (code, stdout, stderr) = run(&["test", &path], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");
    assert!(
        stdout.contains("eventually sees a committed change within the interval ... ok"),
        "{stdout}"
    );
    assert!(
        stdout.contains("always holds for the inclusive interval before a change ... ok"),
        "{stdout}"
    );

    let (code, stdout, stderr) = run(&["test", &path, "--json"], None);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["passed"], 2);
    assert_eq!(value["failed"], 0);
}

#[test]
fn timed_temporal_assertion_failures_report_observation_and_missing_values() {
    let always_source = r#"
import time;
signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);
event boost: Event<Unit> = time::after(1s);
on boost { level.emit(1.0); }

test "endpoint violation" using virtual {
    assert always for 1s clamped <= 0.5;
}
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(always_source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("endpoint violation"), "{stderr}");
    assert!(
        stderr.contains("`always for 1s` violated at 1s"),
        "{stderr}"
    );
    assert!(
        stderr.contains("for `clamped <= 0.5`: left 1 <= right 0.5"),
        "{stderr}"
    );
    assert!(stderr.contains("trace excerpt:"), "{stderr}");

    let (code, stdout, stderr) = run(&["test", "-", "--json"], Some(always_source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    let test = &value["tests"][0];
    assert_eq!(test["kind"], "virtual");
    assert_eq!(test["status"], "failed");
    let message = test["message"].as_str().unwrap();
    assert!(
        message.contains("`always for 1s` violated at 1s"),
        "{message}"
    );
    assert!(
        test["trace_excerpt"]
            .as_array()
            .is_some_and(|excerpt| !excerpt.is_empty()),
        "{test}"
    );

    let eventually_source = r#"
signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);

test "never true" using virtual {
    assert eventually within 2s clamped == 0.75;
}
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(eventually_source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("never true"), "{stderr}");
    assert!(
        stderr.contains("`eventually within 2s` did not hold for `clamped == 0.75`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("in 0s..=2s; last observation at 2s (left 0 == right 0.75)"),
        "{stderr}"
    );

    let missing_source = r#"
event ping: Event<Bool> = host::event();

test "missing observations" using virtual {
    assert eventually within 1s true || ping;
    assert always for 1s true || ping;
}
"#;
    let (code, stdout, stderr) = run(&["test", "-"], Some(missing_source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("missing observations"), "{stderr}");
    assert!(
        stderr.contains("missing committed value for port `ping.out`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("`eventually within 1s` did not hold"),
        "{stderr}"
    );
}

#[test]
fn preflight_validates_venue_and_deployment_documents() {
    let production = example_path("lighting-bound.fugue");
    let venue = example_path("venue-a.fugue");
    let deployment = example_path("deployment-a.fugue");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let (code, stdout, stderr) = run(
        &[
            "preflight",
            &production,
            "--venue",
            &venue,
            "--deployment",
            &deployment,
            "--asset-root",
            assets.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("\"ok\":true"), "{stdout}");

    let scratch = std::env::temp_dir().join(format!("fugue-cli-venue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let conflict = scratch.join("venue-conflict.fugue");
    let source = std::fs::read_to_string(&venue).unwrap();
    let second_device = r#"
        venue::Device {
            id: "second_spot";
            kind: "fixture";
            endpoint: "stage.dmx-2";
            profile: spot;
            mode: "Standard";
            universe: 1.0;
            address: 104.0;
            limits: venue::Limits {
                min_pan: 0.0;
                max_pan: 9.42;
                min_tilt: 0.0;
                max_tilt: 4.71;
            };
            capabilities: ["dmx.sacn", "lighting.pan-tilt"];
        },
    ];
    routes: ["#;
    let source = source.replace("    ];\n    routes: [", second_device);
    std::fs::write(&conflict, source).unwrap();
    let (code, stdout, stderr) = run(
        &[
            "preflight",
            &production,
            "--venue",
            conflict.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
        ],
        None,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_LIGHTING_OVERLAP"), "{stdout}");
}

#[test]
fn ui_preview_renders_an_accessible_panel_html() {
    let path = example_path("ui-panel.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let (code, stdout, stderr) = run(
        &[
            "ui",
            "preview",
            &path,
            "--package-root",
            library.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("data-fugue-panel=\"foh-controls\""),
        "{stdout}"
    );
    assert!(stdout.contains("data-fugue-widget=\"go\""), "{stdout}");
    assert!(
        stdout.contains("data-fugue-capability=\"cue.go\""),
        "{stdout}"
    );
}

#[test]
fn sim_bound_fixture_uses_the_virtual_venue_without_physical_io() {
    let production = example_path("lighting-bound.fugue");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    for venue in ["venue-a.fugue", "venue-b.fugue"] {
        let venue = example_path(venue);
        let (code, stdout, stderr) = run(
            &[
                "sim",
                &production,
                "--venue",
                &venue,
                "--asset-root",
                assets.to_str().unwrap(),
                "--package-root",
                library.to_str().unwrap(),
            ],
            None,
        );
        assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
        assert!(stdout.contains("lighting.bound_fixture"), "{stdout}");
        assert!(stdout.contains("binding=\"front_spot\""), "{stdout}");
    }
}

#[test]
fn preflight_reports_observed_inventory_mismatches() {
    let production = example_path("lighting-bound.fugue");
    let venue = example_path("venue-a.fugue");
    let observed = example_path("observed-a.fugue");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let source = std::fs::read_to_string(&observed)
        .unwrap()
        .replace("stage.dmx-1", "stage.dmx-9")
        .replace(
            "    devices: [\n",
            "    devices: [\n        venue::ObservedDevice { id: \"unexpected\"; kind: \"fixture\"; endpoint: \"stage.dmx-99\"; capabilities: []; },\n",
        );
    let scratch = std::env::temp_dir().join(format!("fugue-cli-observed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let file = scratch.join("observed.fugue");
    std::fs::write(&file, source).unwrap();
    let (code, stdout, stderr) = run(
        &[
            "preflight",
            &production,
            "--venue",
            &venue,
            "--observed",
            file.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
        ],
        None,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_OBSERVED_MISMATCH"), "{stdout}");
    assert!(stdout.contains("E_VENUE_OBSERVED_UNEXPECTED"), "{stdout}");
}

#[test]
fn preflight_reports_capability_and_route_errors() {
    let production = example_path("lighting-bound.fugue");
    let venue = example_path("venue-a.fugue");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let source = std::fs::read_to_string(&venue)
        .unwrap()
        .replace("\"dmx.sacn\", \"lighting.pan-tilt\"", "\"dmx.sacn\"")
        .replace("to: \"stage\"", "to: \"missing\"");
    let scratch = std::env::temp_dir().join(format!("fugue-cli-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let route = scratch.join("bad-route.fugue");
    std::fs::write(&route, source).unwrap();
    let (code, stdout, stderr) = run(
        &[
            "preflight",
            &production,
            "--venue",
            route.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
        ],
        None,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_VENUE_CAPABILITY"), "{stdout}");
    assert!(stdout.contains("E_VENUE_ROUTE"), "{stdout}");
}

#[test]
fn bound_fixture_resolves_against_two_venue_documents() {
    let production = example_path("lighting-bound.fugue");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    for (venue, base_channel) in [("venue-a.fugue", 101u16), ("venue-b.fugue", 111u16)] {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let target = receiver.local_addr().unwrap().to_string();
        let venue = example_path(venue);
        let (code, stdout, stderr) = run(
            &[
                "run",
                &production,
                "--venue",
                &venue,
                "--asset-root",
                assets.to_str().unwrap(),
                "--package-root",
                library.to_str().unwrap(),
                "--virtual",
                "--sacn",
                &target,
            ],
            None,
        );
        assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
        assert!(stdout.contains("binding=\"front_spot\""), "{stdout}");
        let mut bytes = [0u8; 1024];
        let len = receiver.recv(&mut bytes).unwrap();
        let packet = fugue_lang_core::io::decode_sacn_packet(&bytes[..len]).unwrap();
        assert_eq!(packet.universe, 1);
        assert!(packet.channel(base_channel).unwrap() > 0);
    }
}

#[test]
fn run_sends_osc_effect_messages_to_a_loopback_sink() {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let target = receiver.local_addr().unwrap().to_string();
    let path = example_path("audio-lighting.fugue");
    let (code, _stdout, stderr) = run(&["run", &path, "--virtual", "--osc", &target], None);
    assert_eq!(code, 0, "stderr: {stderr}");

    let mut bytes = [0u8; 4096];
    let len = receiver.recv(&mut bytes).unwrap();
    let packet = fugue_lang_core::io::decode_packet(&bytes[..len]).unwrap();
    let fugue_lang_core::io::OscPacket::Message(message) = packet else {
        panic!("expected an OSC message");
    };
    assert_eq!(message.address, "/fugue/fixture/sacn");
    assert!(message.args.len() >= 8, "{message:?}");
    assert_eq!(message.as_str(0), Some("universe"));
}

#[cfg(not(feature = "cpal-backend"))]
fn write_test_wav(path: &std::path::Path) {
    let format = AudioFormat::new(48_000, 1);
    let mut audio = AudioBuffer::silent(format, 480);
    audio.channel_mut(0).unwrap().fill(0.25);
    std::fs::write(path, encode_wav(&audio).unwrap()).unwrap();
}

#[cfg(not(feature = "cpal-backend"))]
#[test]
fn run_graph_audio_loads_an_asset_and_manages_its_lifecycle_without_a_device() {
    let scratch = std::env::temp_dir().join(format!(
        "fugue-cli-audio-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    write_test_wav(&scratch.join("tone.wav"));
    let source = r#"
asset track: Audio = "tone.wav";

node foh;

@foh signal level: Signal<F64> = 0.6;
@foh signal playing: Signal<Bool> = true;
@foh let music = audio.player(asset: track);
@foh music.gain <- level;
@foh music.play <- playing;
"#;
    let root = scratch.to_str().unwrap();
    let (code, stdout, stderr) = run(
        &["run", "-", "--virtual", "--asset-root", root],
        Some(source),
    );
    let _ = std::fs::remove_dir_all(&scratch);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("audio: players=1"), "{stdout}");
    assert!(stdout.contains("source_frames=480"), "{stdout}");
    assert!(stdout.contains("music [audio.player]"), "{stdout}");
    assert!(stdout.contains("gain=0.6"), "{stdout}");
    assert!(stdout.contains("play=true"), "{stdout}");
}

#[test]
fn run_audio_requires_the_cpal_feature() {
    let path = example_path("basic-level.fugue");
    let (code, _stdout, stderr) = run(&["run", &path, "--audio", "/tmp/does-not-matter.wav"], None);
    assert_eq!(code, 2);
    assert!(stderr.contains("cpal-backend"), "{stderr}");
}

#[test]
fn run_rejects_unknown_inputs_and_bad_values() {
    let path = example_path("basic-level.fugue");
    let (code, _stdout, stderr) = run(&["run", &path, "--input", "missing=1"], None);
    assert_eq!(code, 2);
    assert!(stderr.contains("unknown input"), "{stderr}");

    let (code, _stdout, stderr) = run(&["run", &path, "--input", "level=nope"], None);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("expected a floating-point number"),
        "{stderr}"
    );
}

#[test]
fn deny_warnings_changes_the_exit_code_but_not_errors() {
    let source = "node A;\n@A signal x: Signal<F64> = 0.0;\n@A let y = demo.clamp(x);\ndeploy { edge y.x <- x { fallback: b; } }\n";
    let (code, stdout, _stderr) = run(&["check", "-"], Some(source));
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("warning[E_UNSUPPORTED_EDGE_PROPERTY]"),
        "{stdout}"
    );

    let (code, _stdout, _stderr) = run(&["check", "-", "--deny-warnings"], Some(source));
    assert_eq!(code, 1);
}

#[test]
fn missing_file_is_a_usage_error() {
    let (code, _stdout, stderr) = run(&["check"], None);
    assert_eq!(code, 2);
    assert!(stderr.contains("needs a source file"), "{stderr}");
}

#[test]
fn inspect_json_projects_venue_structure() {
    let path = example_path("venue-a.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/assets");
    let (code, stdout, stderr) = run(
        &[
            "inspect",
            &path,
            "--package-root",
            library.to_str().unwrap(),
            "--asset-root",
            assets.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["graph"], "fugue");
    let structures = value["structures"].as_array().unwrap();
    assert!(structures.iter().any(|structure| {
        structure["id"] == "house_a" && structure["schema"] == "venue::Venue"
    }));
    assert_eq!(
        structures
            .iter()
            .find(|structure| structure["id"] == "house_a")
            .unwrap()["value"]["devices"][0]["profile"]["locator"],
        "fixtures/spot.gdtf"
    );
}

fn http_exchange(addr: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or(response)
}

#[test]
fn run_serve_ui_serves_snapshots_and_authorized_commands() {
    let path = example_path("ui-control.fugue");
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fugue"))
        .args([
            "run",
            &path,
            "--serve-ui",
            "--capability",
            "lighting.control",
            "--advance",
            "1s",
            "--ui-bind",
            "127.0.0.1:0",
            "--package-root",
            library.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let url = line.trim().strip_prefix("ui: ").expect("server URL line");
    let addr = url
        .trim_start_matches("http://")
        .split("/?")
        .next()
        .unwrap()
        .to_owned();
    let token = url.split("token=").nth(1).unwrap();
    let page = http_exchange(
        &addr,
        &format!("GET /?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    );
    assert!(page.contains("data-fugue-panel=\"foh-controls\""), "{page}");

    let snapshot = http_exchange(
        &addr,
        &format!(
            "GET /api/snapshot?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        ),
    );
    let snapshot: Value = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(snapshot["values"]["level.out"], 0.5);

    let body =
        r#"{"widget_id":"level","command_id":"c1","capability":"lighting.control","payload":0.8}"#;
    let command = http_exchange(
        &addr,
        &format!(
            "POST /api/command?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    let command: Value = serde_json::from_str(&command).unwrap();
    assert_eq!(command["status"], "accepted");
    std::thread::sleep(Duration::from_millis(80));
    let snapshot = http_exchange(
        &addr,
        &format!(
            "GET /api/snapshot?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        ),
    );
    let snapshot: Value = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(snapshot["values"]["level.out"], 0.8);
    let status = child.wait().unwrap();
    assert!(status.success(), "UI server child failed");
}

#[test]
fn preflight_uses_custom_venue_package() {
    let dir = std::env::temp_dir().join(format!("fugue-house-policy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/venue");
    for file in [
        "fugue.toml",
        "binding.fugue",
        "inventory.fugue",
        "resolution.fugue",
        "observations.fugue",
    ] {
        std::fs::copy(root.join(file), dir.join(file)).unwrap();
    }
    let original = std::fs::read_to_string(root.join("validation.fugue")).unwrap();
    let example = std::fs::read_to_string(example_path("venue-policy.fugue")).unwrap();
    let validation = dir.join("validation.fugue");
    std::fs::write(&validation, &original).unwrap();
    let production = example_path("lighting-bound.fugue");
    let venue = example_path("venue-a.fugue");
    let assets = example_path("assets");
    let spec = format!("venue={}", dir.display());
    let lock = dir.join("fugue.lock");
    let lock = lock.to_str().unwrap();
    let (code, _, err) = run(
        &["lock", &production, "--package", &spec, "--lockfile", lock],
        None,
    );
    assert_eq!(code, 0, "{err}");
    let args = [
        "preflight",
        &production,
        "--venue",
        &venue,
        "--asset-root",
        &assets,
        "--package",
        &spec,
        "--lockfile",
        lock,
        "--json",
    ];
    let (code, out, err) = run(&args, None);
    assert_eq!(code, 0, "{out} {err}");
    let changed = original.replace(
        "nodes + devices + routes",
        "nodes + devices + routes + list.flat_map(venue.devices, house_check)",
    );
    std::fs::write(&validation, format!("{changed}\n{example}")).unwrap();
    let (code, out, err) = run(&args, None);
    assert_eq!(code, 1, "{out} {err}");
    assert!(
        out.contains("house requires a dimmer on `front_spot`"),
        "{out} {err}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_json_reports_compiler_locations_and_ok_state() {
    let source = "signal level: Signal<F64> = 0.0;\nlet broken = missing.op(level);\n";
    let (code, stdout, stderr) = run(&["check", "-", "--json"], Some(source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], false);
    let diagnostic = &value["diagnostics"][0];
    assert_eq!(diagnostic["severity"], "error");
    assert_eq!(diagnostic["code"], "E_UNKNOWN_OPERATOR");
    assert_eq!(diagnostic["location"]["file"], "<stdin>");
    assert_eq!(diagnostic["location"]["line"], 2);
    assert!(diagnostic["location"]["column"].as_u64().unwrap() >= 14);
    assert!(
        diagnostic["location"]["end_column"].as_u64().unwrap()
            > diagnostic["location"]["column"].as_u64().unwrap()
    );

    let valid = "signal level: Signal<F64> = 0.0;\nlet clamped = demo.clamp(level);\n";
    let (code, stdout, stderr) = run(&["check", "-", "--json"], Some(valid));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert!(value["diagnostics"].as_array().is_some());
}

#[test]
fn runtime_failures_report_source_locations_in_text_and_json() {
    let source = r#"import time;
let cmd = demo.command();
event go: Event<Unit> = time::after(1s);
on go {
    let bad = 1 / 0;
    cmd.set(level: 0.0);
}
"#;
    let (code, stdout, stderr) = run(&["run", "-", "--virtual", "--advance", "2s"], Some(source));
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_HANDLER_FAULT"), "{stdout}");
    assert!(stdout.contains("--> <stdin>:4:1"), "{stdout}");
    assert!(stdout.contains("on go {"), "{stdout}");

    let (code, stdout, stderr) = run(
        &["run", "-", "--virtual", "--advance", "2s", "--json"],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    let diagnostic = value["diagnostics"]
        .as_array()
        .and_then(|items| items.first())
        .expect("runtime diagnostic");
    assert_eq!(diagnostic["code"], "E_HANDLER_FAULT");
    assert_eq!(diagnostic["location"]["file"], "<stdin>");
    assert_eq!(diagnostic["location"]["line"], 4);
    assert_eq!(diagnostic["location"]["column"], 1);
    assert!(diagnostic["location"]["end_line"].as_u64().unwrap() >= 7);
}

#[test]
fn validator_diagnostics_report_structure_and_manifest_locations() {
    let library = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/validators/scene.fugue");
    let (code, stdout, stderr) = run(
        &[
            "check",
            fixture.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("  --> "), "{stdout}");
    assert!(stdout.contains("scene.fugue:"), "{stdout}");

    let (code, stdout, stderr) = run(
        &[
            "check",
            fixture.to_str().unwrap(),
            "--package-root",
            library.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], false);
    let diagnostics = value["diagnostics"].as_array().unwrap();
    let scene = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E_SCENE_SCHEMA")
        .expect("scene diagnostic");
    let location = &scene["location"];
    assert!(
        location["file"].as_str().unwrap().ends_with("scene.fugue"),
        "{scene}"
    );
    assert!(location["line"].as_u64().unwrap() > 0);
    assert!(location["end_column"].as_u64().unwrap() > 0);

    let badvalidator =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/validators/badvalidator");
    let (code, stdout, stderr) = run(
        &[
            "check",
            "-",
            "--package-root",
            library.to_str().unwrap(),
            "--package",
            &format!("badvalidator={}", badvalidator.display()),
            "--json",
        ],
        Some("node foh;\n@foh signal level: Signal<F64> = 0.0;\n"),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    let diagnostic = value["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "E_VALIDATOR_MISSING")
        .expect("validator diagnostic");
    let location = &diagnostic["location"];
    assert!(
        location["file"]
            .as_str()
            .unwrap()
            .ends_with("badvalidator/fugue.toml"),
        "{diagnostic}"
    );
    assert_eq!(location["line"], 10, "{diagnostic}");
    assert_eq!(location["column"], 1, "{diagnostic}");
    assert_eq!(location["end_line"], 10, "{diagnostic}");
}

#[test]
fn check_json_reports_manifest_locations() {
    let root = std::env::temp_dir().join(format!("fugue-cli-badmanifest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("fugue.toml"), "[package\nname = \"bad\"\n").unwrap();
    let (code, stdout, stderr) = run(
        &[
            "check",
            "-",
            "--package",
            &format!("bad={}", root.display()),
            "--json",
        ],
        Some("signal level: Signal<F64> = 0.0;\n"),
    );
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(code, 2, "stdout: {stdout}\nstderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], false);
    let diagnostic = &value["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E_PACKAGE");
    assert!(
        diagnostic["file"].as_str().unwrap().ends_with("fugue.toml"),
        "{diagnostic}"
    );
    assert!(diagnostic["location"]["line"].as_u64().unwrap() > 0);
}
