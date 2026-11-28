//! CLI smoke tests using the built-in demo registry.

use std::path::PathBuf;
use std::process::{Command, Stdio};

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
fn audio_lighting_example_checks_and_plans() {
    let path = example_path("audio-lighting.fugue");
    let (code, stdout, stderr) = run(&["inspect", &path], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("demo.sacn"), "{stdout}");
    assert!(stdout.contains("revision:"), "{stdout}");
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
        &["run", &path, "--input", "level=2", "--advance", "100ms"],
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
fn run_sequence_auto_advances_past_ten_seconds() {
    let path = example_path("sequence-look.fugue");
    let (code, stdout, stderr) = run(&["run", &path], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("schedules: 4"), "{stdout}");
    assert!(stdout.contains("commits: 5"), "{stdout}");
    assert!(
        stdout.contains("last tag: epoch0@11000000000ns.0"),
        "{stdout}"
    );
    assert!(stdout.contains("level.out = 0.15"), "{stdout}");
    assert!(
        stdout.contains("epoch0@11000000000ns.0 universe=1 channel=1 level=38"),
        "{stdout}"
    );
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
