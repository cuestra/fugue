//! Frozen diagnostics for the validators migrated in milestone 17.
//!
//! The source fixtures and expected diagnostic lines are the parity oracle for
//! moving scene, UI and lighting policy into source packages.

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/validators")
        .join(name)
}

fn repo(path: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
        .to_string_lossy()
        .into_owned()
}

fn run(args: &[&str]) -> (i32, String, String) {
    run_with_stdin(args, None)
}

fn run_with_stdin(args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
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
    let mut child = command.spawn().expect("spawn fugue");
    if let Some(input) = stdin {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(input.as_bytes())
            .expect("write stdin");
    }
    let output = child.wait_with_output().expect("run fugue");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn diagnostic_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.starts_with("error["))
        .collect()
}

fn temp_source(name: &str, content: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "fugue-validator-{import}-{name}.fugue",
        import = std::process::id()
    ));
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn scene_validator_fixture_is_frozen() {
    let path = fixture("scene.fugue");
    let library = repo("lib");
    let (code, stdout, stderr) =
        run(&["check", path.to_str().unwrap(), "--package-root", &library]);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stdout),
        vec![
            "error[E_SCENE_SCHEMA]: scene `venue` object `a` has an empty schema",
            "error[E_SCENE_PORT]: scene `venue` object `a` property `level` names missing port `missing.out`",
            "error[E_SCENE_PROPERTY]: scene `venue` object `a` declares property `level` twice",
            "error[E_SCENE_PORT]: scene `venue` object `a` property `level` port `bad` is not an endpoint",
            "error[E_SCENE_PARENT]: scene `venue` object `a` names missing parent `missing`",
        ]
    );
}

#[test]
fn ui_validator_fixture_is_frozen() {
    let path = fixture("ui.fugue");
    let library = repo("lib");
    let (code, stdout, stderr) = run(&[
        "ui",
        "preview",
        path.to_str().unwrap(),
        "--package-root",
        &library,
    ]);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stderr),
        vec![
            "error[E_UI_PANEL]: panel id is empty",
            "error[E_UI_DUPLICATE_ID]: UI id `r` is declared twice",
            "error[E_UI_WIDGET_RANGE]: slider `level` has an invalid range",
            "error[E_UI_WIDGET_COMMAND]: interactive widget `level` needs a command and capability",
            "error[E_UI_WIDGET_KIND]: widget `mystery` has unknown kind `knob`",
        ]
    );
}

#[test]
fn package_declared_validator_runs() {
    let library = repo("lib");
    let house = fixture("house");
    let source = "node foh;\n@foh signal level: Signal<F64> = 0.0;\n";
    let (code, stdout, stderr) = run_with_stdin(
        &[
            "check",
            "-",
            "--package-root",
            &library,
            "--package",
            &format!("house={}", house.display()),
        ],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stdout),
        vec!["error[E_HOUSE_RULE]: house validator saw graph `fugue`"]
    );
}

#[test]
fn invalid_validator_declaration_fails_closed() {
    let library = repo("lib");
    let package = fixture("badvalidator");
    let source = "node foh;\n@foh signal level: Signal<F64> = 0.0;\n";
    let (code, stdout, stderr) = run_with_stdin(
        &[
            "check",
            "-",
            "--package-root",
            &library,
            "--package",
            &format!("badvalidator={}", package.display()),
        ],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("E_VALIDATOR_MISSING"),
        "stdout: {stdout}\nstderr: {stderr}"
    );
}

#[test]
fn house_rule_example_extends_panel_validation() {
    let library = repo("lib");
    let house = repo("examples/house-rules");
    let content = std::fs::read_to_string(repo("examples/house-rule.fugue")).unwrap();
    let example = temp_source("house-rule", &content);
    let (code, stdout, stderr) = run(&[
        "check",
        example.to_str().unwrap(),
        "--package-root",
        &library,
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = run(&[
        "check",
        example.to_str().unwrap(),
        "--package-root",
        &library,
        "--package",
        &format!("house={house}"),
    ]);
    let _ = std::fs::remove_file(&example);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stdout),
        vec!["error[E_HOUSE_PANEL_TITLE]: house panels need a non-empty title"]
    );
}

#[test]
fn package_selection_replaces_builtin_validator() {
    let library = repo("lib");
    let content = std::fs::read_to_string(fixture("ui.fugue")).unwrap();
    let source = temp_source("ui-replaced", &content);
    let original = PathBuf::from(repo("lib/fugue/ui"));
    let replacement =
        std::env::temp_dir().join(format!("fugue-ui-replacement-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&replacement);
    std::fs::create_dir_all(&replacement).unwrap();
    for entry in std::fs::read_dir(&original).unwrap() {
        let entry = entry.unwrap();
        let target = replacement.join(entry.file_name());
        if entry.path().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            for nested in std::fs::read_dir(entry.path()).unwrap() {
                let nested = nested.unwrap();
                std::fs::copy(nested.path(), target.join(nested.file_name())).unwrap();
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
    let validation = replacement.join("validation.fugue");
    let text = std::fs::read_to_string(&validation).unwrap();
    std::fs::write(&validation, text.replace("E_UI_PANEL", "E_UI_REPLACED")).unwrap();
    let (code, stdout, stderr) = run(&[
        "ui",
        "preview",
        source.to_str().unwrap(),
        "--package-root",
        &library,
        "--package",
        &format!("ui={}", replacement.display()),
    ]);
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_dir_all(&replacement);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stderr),
        vec![
            "error[E_UI_REPLACED]: panel id is empty",
            "error[E_UI_DUPLICATE_ID]: UI id `r` is declared twice",
            "error[E_UI_WIDGET_RANGE]: slider `level` has an invalid range",
            "error[E_UI_WIDGET_COMMAND]: interactive widget `level` needs a command and capability",
            "error[E_UI_WIDGET_KIND]: widget `mystery` has unknown kind `knob`",
        ]
    );
}

#[test]
fn package_validator_cannot_suppress_core_errors() {
    let library = repo("lib");
    let house = repo("examples/house-rules");
    let source = "signal x: Signal<F64> = 0.0;\nlet y = missing.op(x);\n";
    let (code, stdout, stderr) = run_with_stdin(
        &[
            "check",
            "-",
            "--package-root",
            &library,
            "--package",
            &format!("house={house}"),
        ],
        Some(source),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("E_UNKNOWN_OPERATOR"), "stdout: {stdout}");
}

#[test]
fn lighting_validator_fixture_is_frozen() {
    let path = fixture("lighting.fugue");
    let library = repo("lib");
    let assets = repo("examples/assets");
    let (code, stdout, stderr) = run(&[
        "check",
        path.to_str().unwrap(),
        "--package-root",
        &library,
        "--asset-root",
        &assets,
    ]);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        diagnostic_lines(&stdout),
        vec![
            "error[E_LIGHTING_DUPLICATE_ID]: patch `rig` declares fixture `a` twice",
            "error[E_LIGHTING_OVERLAP]: fixture `a` overlaps fixture `a` in universe 1 at address 104",
            "error[E_LIGHTING_LIMITS]: fixture `a` has invalid pan/tilt limits (10..1, 0..4.71)",
        ]
    );
}

#[test]
#[ignore = "manual release timing; wall-clock thresholds stay out of CI"]
fn validator_timings() {
    let library = repo("lib");
    let assets = repo("examples/assets");
    let cases = [
        (
            "scene",
            fixture("scene.fugue"),
            vec!["check", "", "--package-root", ""],
        ),
        (
            "ui",
            fixture("ui.fugue"),
            vec!["ui", "preview", "", "--package-root", ""],
        ),
        (
            "lighting",
            fixture("lighting.fugue"),
            vec!["check", "", "--package-root", "", "--asset-root", ""],
        ),
    ];
    for (name, path, template) in cases {
        let path_text = path.to_string_lossy().into_owned();
        let mut args = Vec::new();
        for item in template {
            if item.is_empty() {
                args.push(path_text.clone());
            } else {
                args.push(item.to_owned());
            }
        }
        args.push(library.clone());
        if name == "lighting" {
            args.push(assets.clone());
        }
        let args_ref = args.iter().map(String::as_str).collect::<Vec<_>>();
        let start = std::time::Instant::now();
        for _ in 0..5 {
            let _ = run(&args_ref);
        }
        let elapsed = start.elapsed();
        println!("{name} validator: {:?} per run", elapsed / 5);
    }
}
