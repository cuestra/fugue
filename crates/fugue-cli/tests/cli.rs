//! CLI smoke tests using the built-in demo registry.

use std::path::PathBuf;
use std::process::{Command, Stdio};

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
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/audio-lighting.fugue");
    let path = path.to_str().unwrap();
    let (code, stdout, stderr) = run(&["inspect", path], None);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("demo.sacn"), "{stdout}");
    assert!(stdout.contains("revision:"), "{stdout}");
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
