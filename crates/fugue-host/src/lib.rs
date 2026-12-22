// Reusable Fugue command host and built-in module composition.

pub mod lsp;
pub mod packages;
pub mod semver_native;
pub mod ui_server;
pub mod validators;

// `fugue` command-line frontend.
//
// The CLI is intentionally a thin wrapper around `fugue-compiler`: it parses,
// resolves, lowers and validates source, then renders diagnostics or a stable
// graph summary. It does not implement a live editor or deployment control.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use crate::packages::{PackageOptions, PackageReport};
use fugue_compiler::{
    CompileDiagnostic, CompileOutput, ScheduledAction, SourceMap, compile_file_with_packages,
    format_source,
};
use fugue_io::{OscArg, OscMessage, OscSender, SacnLevel, SacnSender};
use fugue_ir::{Duration, Endpoint, Graph, Severity, TypeSchema, Value, element_schema};
use fugue_media::{AUDIO_PLAYER_LABEL, AudioEngine, AudioSummary};
use fugue_runtime::{EffectRecord, ExecError, Executor, RuntimeDiagnostic};
use fugue_sdk::Registry;
use serde_json::{Value as JsonValue, json};

#[derive(Default)]
struct RunOptions {
    inputs: Vec<String>,
    capabilities: Vec<String>,
    advance: Option<String>,
    virtual_time: bool,
    sacn: Option<String>,
    osc: Option<String>,
    audio: Option<String>,
    audio_gain: f32,
    asset_root: Option<String>,
    deployment: Option<fugue_venue::ResolvedDeployment>,
    serve_ui: bool,
    ui_bind: Option<String>,
    json: bool,
}

fn host_command(args: &[String]) -> Result<ExitCode, String> {
    if args.first().map(String::as_str) != Some("new") {
        return Err(
            "`host` supports `host new DIR [--host-path PATH] [--module CRATE=MODULE]`".to_owned(),
        );
    }
    let Some(directory) = args.get(1) else {
        return Err("`host new` needs a directory".to_owned());
    };
    let mut host_path = "crates/fugue-host".to_owned();
    let mut modules = Vec::new();
    let mut index = 2;
    while index < args.len() {
        match args[index].as_str() {
            "--host-path" => {
                index += 1;
                host_path = args
                    .get(index)
                    .ok_or_else(|| "`--host-path` needs a path".to_owned())?
                    .clone();
            }
            "--module" => {
                index += 1;
                modules.push(
                    args.get(index)
                        .ok_or_else(|| "`--module` needs CRATE=MODULE".to_owned())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown `host new` option `{other}`")),
        }
        index += 1;
    }
    let manifest_dir = Path::new(directory);
    std::fs::create_dir_all(manifest_dir.join("src"))
        .map_err(|e| format!("cannot create `{directory}`: {e}"))?;
    let project = Path::new(directory)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("fugue-host-app");
    let mut cargo = format!(
        "[package]\nname = \"{project}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nfugue-host = {{ path = \"{host_path}\" }}\n"
    );
    let mut with_calls = String::new();
    for spec in &modules {
        let (krate, module) = spec
            .split_once('=')
            .ok_or_else(|| format!("module `{spec}` must be CRATE=MODULE"))?;
        cargo.push_str(&format!("{krate} = {{ path = \"../{krate}\" }}\n"));
        with_calls.push_str(&format!("        .with_module({module})\n"));
    }
    std::fs::write(manifest_dir.join("Cargo.toml"), cargo).map_err(|e| e.to_string())?;
    let main = format!(
        "fn main() -> std::process::ExitCode {{\n    fugue_host::Host::new()\n{with_calls}        .run(std::env::args().skip(1))\n}}\n"
    );
    std::fs::write(manifest_dir.join("src/main.rs"), main).map_err(|e| e.to_string())?;
    println!("created {}", manifest_dir.display());
    Ok(ExitCode::SUCCESS)
}

fn run_source_tests(args: &[String], registry: &Registry) -> Result<ExitCode, String> {
    use fugue_compiler::SourceMap;
    use fugue_compiler::ast::Item;
    use fugue_compiler::parse;
    use fugue_compiler::pure::{EvalLimits, FunctionEnv, PureType};
    let mut filter = None;
    let mut json = false;
    let mut files = Vec::new();
    let mut options = packages::PackageOptions::default();
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--filter" => {
                index += 1;
                filter = Some(
                    args.get(index)
                        .ok_or_else(|| "`--filter` needs a name".to_owned())?
                        .clone(),
                );
            }
            "--json" => json = true,
            "--package-root" => {
                index += 1;
                options.roots.push(
                    args.get(index)
                        .ok_or_else(|| "`--package-root` needs a directory".to_owned())?
                        .clone(),
                );
            }
            "--package" => {
                index += 1;
                let spec = args
                    .get(index)
                    .ok_or_else(|| "`--package` needs NAME=FILE|DIR".to_owned())?;
                let (name, path) = spec
                    .split_once('=')
                    .ok_or_else(|| format!("package `{spec}` must be NAME=FILE|DIR"))?;
                options.specs.push(format!("{name}={path}"));
            }
            "--lockfile" => {
                index += 1;
                options.lockfile = Some(
                    args.get(index)
                        .ok_or_else(|| "`--lockfile` needs a path".to_owned())?
                        .clone(),
                );
            }
            "--locked" => options.locked = true,
            value if value.starts_with('-') && value != "-" => {
                return Err(format!("unknown `fugue test` option `{value}`"));
            }
            value => files.push(value.to_owned()),
        }
        index += 1;
    }
    if files.is_empty() {
        return Err("`fugue test` needs at least one source file".to_owned());
    }
    let mut passed = 0usize;
    let mut failed = 0usize;
    for file in files {
        let source = read_source(&file)?;
        let parsed = match parse(&source) {
            Ok(program) => program,
            Err(error) => {
                eprintln!(
                    "error[{}]: {} at {}",
                    error.code, error.message, error.span.start
                );
                failed += 1;
                continue;
            }
        };
        let mut packages = if file == "-" {
            packages::load_with_modules("-", &options, &modules(registry))?
        } else {
            packages::load_with_modules(&file, &options, &modules(registry))?
        };
        packages
            .register_source_package("__program", &source)
            .map_err(|e| e.message)?;
        let mut env = FunctionEnv::new(&packages);
        for function in registry.pure_functions() {
            env.add_native(function.clone());
        }
        let source_map = SourceMap::new(file.clone(), &source);
        for item in &parsed.items {
            let Item::Test(test) = item else {
                continue;
            };
            if filter.as_ref().is_some_and(|f| !test.name.contains(f)) {
                continue;
            }
            let empty: std::collections::BTreeMap<String, PureType> =
                std::collections::BTreeMap::new();
            let no_values: std::collections::BTreeMap<String, fugue_pure::PureValue> =
                std::collections::BTreeMap::new();
            let checked = match env.check_expression(
                "__program",
                &test.name,
                empty.clone(),
                &test.body,
                Some(&PureType::Bool),
            ) {
                Ok(checked) => checked,
                Err(error) => {
                    let location = error
                        .span
                        .map(|span| source_map.location(span.start))
                        .unwrap_or_else(|| SourceMap::new(&file, &source).location(0));
                    eprintln!(
                        "test `{}` error[{}]: {} at {}:{}:{}",
                        test.name, error.code, error.message, file, location.line, location.column
                    );
                    failed += 1;
                    continue;
                }
            };
            let outcome = env.eval_expression(&checked, &no_values, &EvalLimits::default());
            match outcome {
                Ok(fugue_ir::pure::PureValue::Bool(true)) => {
                    passed += 1;
                    if !json {
                        println!("test {} ... ok", test.name);
                    }
                }
                Ok(fugue_ir::pure::PureValue::Bool(false)) => {
                    let location = source_map.location(test.span.start);
                    eprintln!(
                        "test `{}` FAILED at {}:{}:{}",
                        test.name, file, location.line, location.column
                    );
                    failed += 1;
                }
                Ok(_) => {
                    eprintln!("test `{}` FAILED: expected Bool", test.name);
                    failed += 1;
                }
                Err(error) => {
                    let location = error
                        .span
                        .map(|span| source_map.location(span.start))
                        .unwrap_or_else(|| source_map.location(test.span.start));
                    eprintln!(
                        "test `{}` error[{}]: {} at {}:{}:{}",
                        test.name, error.code, error.message, file, location.line, location.column
                    );
                    failed += 1;
                }
            }
        }
    }
    if json {
        println!("{{\"passed\":{passed},\"failed\":{failed}}}");
    } else {
        println!("{} passed, {} failed", passed, failed);
    }
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

pub fn run_with_registry(args: &[String], registry: Registry) -> Result<ExitCode, String> {
    let command = &args[0];
    if command == "ui" && args.get(1).map(String::as_str) != Some("preview") {
        return Err("`ui` currently supports `fugue ui preview FILE [--output PATH]`".to_owned());
    }
    if command == "lsp" {
        return lsp::run(&args[1..]);
    }
    if command == "test" {
        return run_source_tests(&args[1..], &registry);
    }
    if command == "host" {
        return host_command(&args[1..]);
    }
    let mut deny_warnings = false;
    let mut check = false;
    let mut json = false;
    let mut path = None;
    let mut registry_name = None;
    let mut inputs = Vec::new();
    let mut capabilities = Vec::new();
    let mut advance = None;
    let mut virtual_time = false;
    let mut sacn = None;
    let mut osc = None;
    let mut audio = None;
    let mut audio_gain = 1.0f32;
    let mut asset_root = None;
    let mut venue_path = None;
    let mut deployment_path = None;
    let mut observed_path = None;
    let mut serve_ui = false;
    let mut ui_bind = None;
    let mut view_output = None;
    let mut package_specs = Vec::new();
    let mut package_roots = Vec::new();
    let mut lockfile = None;
    let mut locked = false;
    let mut index = 1usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--deny-warnings" => deny_warnings = true,
            "--check" => check = true,
            "--json" => json = true,
            "--registry" => {
                index += 1;
                let name = args
                    .get(index)
                    .ok_or_else(|| "`--registry` needs a name such as `demo`".to_owned())?;
                if name != "demo" {
                    return Err(format!(
                        "unknown registry `{name}`; the built-in registry is `demo`"
                    ));
                }
                registry_name = Some(name.clone());
            }
            "--input" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "`--input` needs NAME=VALUE".to_owned())?;
                if !value.contains('=') {
                    return Err(format!("input `{value}` must be NAME=VALUE"));
                }
                inputs.push(value.clone());
            }
            "--capability" => {
                index += 1;
                capabilities.push(
                    args.get(index)
                        .ok_or_else(|| "`--capability` needs a name".to_owned())?
                        .clone(),
                );
            }
            "--advance" => {
                index += 1;
                advance = Some(
                    args.get(index)
                        .ok_or_else(|| "`--advance` needs a duration such as `100ms`".to_owned())?
                        .clone(),
                );
            }
            "--virtual" => virtual_time = true,
            "--realtime" => virtual_time = false,
            "--sacn" => {
                index += 1;
                sacn = Some(
                    args.get(index)
                        .ok_or_else(|| "`--sacn` needs HOST:PORT".to_owned())?
                        .clone(),
                );
            }
            "--osc" => {
                index += 1;
                osc = Some(
                    args.get(index)
                        .ok_or_else(|| "`--osc` needs HOST:PORT".to_owned())?
                        .clone(),
                );
            }
            "--audio" => {
                index += 1;
                audio = Some(
                    args.get(index)
                        .ok_or_else(|| "`--audio` needs a file path".to_owned())?
                        .clone(),
                );
            }
            "--audio-gain" => {
                index += 1;
                let raw = args
                    .get(index)
                    .ok_or_else(|| "`--audio-gain` needs a number".to_owned())?;
                audio_gain = raw
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --audio-gain `{raw}`"))?;
                if !audio_gain.is_finite() || audio_gain < 0.0 {
                    return Err(format!("invalid --audio-gain `{raw}`"));
                }
            }
            "--venue" => {
                index += 1;
                venue_path = Some(
                    args.get(index)
                        .ok_or_else(|| "`--venue` needs a source file".to_owned())?
                        .clone(),
                );
            }
            "--serve-ui" => serve_ui = true,
            "--ui-bind" => {
                index += 1;
                ui_bind = Some(
                    args.get(index)
                        .ok_or_else(|| "`--ui-bind` needs HOST:PORT".to_owned())?
                        .clone(),
                );
            }
            "--deployment" => {
                index += 1;
                deployment_path = Some(
                    args.get(index)
                        .ok_or_else(|| "`--deployment` needs a source file".to_owned())?
                        .clone(),
                );
            }
            "--observed" => {
                index += 1;
                observed_path = Some(
                    args.get(index)
                        .ok_or_else(|| "`--observed` needs a source file".to_owned())?
                        .clone(),
                );
            }
            "--asset-root" => {
                index += 1;
                asset_root = Some(
                    args.get(index)
                        .ok_or_else(|| "`--asset-root` needs a directory".to_owned())?
                        .clone(),
                );
            }
            "--package" => {
                index += 1;
                let spec = args
                    .get(index)
                    .ok_or_else(|| "`--package` needs NAME=FILE".to_owned())?;
                if !spec.contains('=') {
                    return Err(format!("package `{spec}` must be NAME=FILE"));
                }
                package_specs.push(spec.clone());
            }
            "--package-root" => {
                index += 1;
                package_roots.push(
                    args.get(index)
                        .ok_or_else(|| "`--package-root` needs a directory".to_owned())?
                        .clone(),
                );
            }
            "--output" => {
                index += 1;
                view_output = Some(
                    args.get(index)
                        .ok_or_else(|| "`--output` needs a path".to_owned())?
                        .clone(),
                );
            }
            "--lockfile" => {
                index += 1;
                lockfile = Some(
                    args.get(index)
                        .ok_or_else(|| "`--lockfile` needs a path".to_owned())?
                        .clone(),
                );
            }
            "--locked" => locked = true,
            "-" => path = Some("-".to_owned()),
            other if other.starts_with('-') => {
                return Err(format!("unknown option `{other}`"));
            }
            other => path = Some(other.to_owned()),
        }
        index += 1;
    }
    if command == "registry" {
        if path.is_some() {
            return Err("`registry` takes no source file".to_owned());
        }
        let registry = registry.clone();
        print_registry(&registry, registry_name.as_deref().unwrap_or("demo"), json);
        return Ok(ExitCode::SUCCESS);
    }
    let path = path.ok_or_else(|| format!("{command} needs a source file"))?;
    if check && command != "fmt" {
        return Err("`--check` is only valid with `fmt`".to_owned());
    }
    let package_options = PackageOptions {
        specs: package_specs,
        roots: package_roots,
        lockfile,
        locked,
    };
    if command == "packages" {
        let report = packages::report_with_modules(&path, &package_options, &modules(&registry))?;
        if package_options.locked && report.lock_state != packages::LockState::Current {
            let detail = match report.lock_state {
                packages::LockState::Missing => "no fugue.lock was found".to_owned(),
                packages::LockState::Stale(detail) => detail,
                packages::LockState::Current => unreachable!(),
            };
            return Err(format!(
                "`--locked` requires a current fugue.lock: {detail}"
            ));
        }
        print_packages(&report, json);
        return Ok(ExitCode::SUCCESS);
    }
    if command == "lock" {
        if path == "-" {
            return Err("`fugue lock` needs a source file, not stdin".to_owned());
        }
        let lock = packages::write_lock_with_modules(&path, &package_options, &modules(&registry))?;
        println!("locked: {}", lock.display());
        return Ok(ExitCode::SUCCESS);
    }
    let source = read_source(&path)?;
    if command == "fmt" {
        return format_command(&path, &source, check);
    }
    let file = if path == "-" {
        "<stdin>".to_owned()
    } else {
        path.clone()
    };
    let registry = registry.clone();
    let packages = packages::load_with_modules(&file, &package_options, &modules(&registry))?;
    let output = compile_file_with_packages("fugue", file, &source, &registry, &packages);
    let lighting_asset_root = asset_root_for(&path, asset_root.as_deref());
    let scene_diagnostics = output
        .graph
        .as_ref()
        .map(fugue_scene::validate_graph)
        .unwrap_or_default();
    let mut lighting_diagnostics = output
        .graph
        .as_ref()
        .map(|graph| fugue_lighting::patch::validate_graph(graph, &lighting_asset_root))
        .unwrap_or_default();
    lighting_diagnostics.extend(fugue_lighting::patch::validate_assets(
        &output
            .assets
            .iter()
            .map(fugue_compiler::CompiledAsset::asset_ref)
            .collect::<Vec<_>>(),
        &lighting_asset_root,
    ));
    let validator_diagnostics = output
        .graph
        .as_ref()
        .map(|graph| validators::validate(&packages, graph, &output.assets, &lighting_asset_root))
        .unwrap_or_default();

    match command.as_str() {
        "check" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            let errors = output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
                || (deny_warnings
                    && output
                        .diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.severity == Severity::Warning));
            Ok(if errors {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            })
        }
        "preflight" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            let Some(graph) = output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let Some(venue_path) = venue_path.as_deref() else {
                return Err("`preflight` requires `--venue FILE`".to_owned());
            };
            let venue_output = compile_reference(venue_path, &registry, &package_options)?;
            if venue_output.has_errors() {
                render_diagnostics(&venue_output);
                return Ok(ExitCode::from(1));
            }
            let Some(venue_graph) = venue_output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let mut diagnostics = Vec::new();
            let venue = match fugue_venue::extract_venue(venue_graph) {
                Ok(venue) => Some(venue),
                Err(error) => {
                    diagnostics.push(error);
                    None
                }
            };
            let deployment = if let Some(path) = deployment_path.as_deref() {
                let output = compile_reference(path, &registry, &package_options)?;
                if output.has_errors() {
                    render_diagnostics(&output);
                    return Ok(ExitCode::from(1));
                }
                let Some(graph) = output.graph.as_ref() else {
                    return Ok(ExitCode::from(1));
                };
                match fugue_venue::extract_deployment(graph) {
                    Ok(deployment) => Some(deployment),
                    Err(error) => {
                        diagnostics.push(error);
                        None
                    }
                }
            } else {
                None
            };
            if let Some(venue) = venue {
                let mut policy = fugue_venue::VenuePolicy::from_registry(&packages);
                if let Some(path) = observed_path.as_deref() {
                    let output = compile_reference(path, &registry, &package_options)?;
                    if output.has_errors() {
                        render_diagnostics(&output);
                        return Ok(ExitCode::from(1));
                    }
                    let Some(observed_graph) = output.graph.as_ref() else {
                        return Ok(ExitCode::from(1));
                    };
                    match fugue_venue::extract_observed(observed_graph) {
                        Ok(observed) => {
                            if let Ok(policy) = &mut policy {
                                diagnostics.extend(
                                    policy
                                        .compare_observed(&venue, &observed)
                                        .unwrap_or_else(|e| vec![e]),
                                );
                            }
                        }
                        Err(error) => diagnostics.push(error),
                    }
                }
                if let Err(errors) = policy.map_err(|e| vec![e]).and_then(|mut policy| {
                    policy.preflight_and_resolve(
                        graph,
                        &venue,
                        deployment.as_ref(),
                        &lighting_asset_root,
                    )
                }) {
                    diagnostics.extend(errors);
                }
            }
            if json {
                let items = diagnostics
                    .iter()
                    .map(|diagnostic| {
                        json!({
                            "code": diagnostic.code,
                            "message": diagnostic.message
                        })
                    })
                    .collect::<Vec<_>>();
                println!(
                    "{}",
                    json!({"ok": diagnostics.is_empty(), "diagnostics": items})
                );
            } else if diagnostics.is_empty() {
                println!("preflight: ok");
            } else {
                for diagnostic in &diagnostics {
                    println!("{diagnostic}");
                }
            }
            Ok(if diagnostics.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        "inspect" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            print_inspect(&output, json);
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            print_build(&output, json);
            Ok(ExitCode::SUCCESS)
        }
        "viz" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            let Some(graph) = output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let Some(snapshot) = fugue_scene::snapshot(graph) else {
                eprintln!("fugue viz: graph has no spatial::Scene structure");
                return Ok(ExitCode::from(1));
            };
            if let Some(path) = &view_output {
                let html = path.ends_with(".html") || path.ends_with(".htm");
                let content = if html {
                    fugue_viz::render_html(&snapshot)
                } else {
                    fugue_viz::render_svg(&snapshot)
                };
                std::fs::write(path, content)
                    .map_err(|error| format!("cannot write `{path}`: {error}"))?;
                println!("view: {path}");
            } else {
                let (sender, receiver) = std::sync::mpsc::channel();
                let graph = graph.clone();
                let registry = registry.clone();
                let schedules = output.schedules.clone();
                let snapshot_for_feed = snapshot.clone();
                let advance = advance
                    .as_deref()
                    .and_then(parse_duration)
                    .unwrap_or_default();
                let realtime = !virtual_time;
                std::thread::spawn(move || {
                    if let Err(error) = run_live_feed(
                        graph,
                        registry,
                        schedules,
                        snapshot_for_feed,
                        sender,
                        advance,
                        realtime,
                    ) {
                        eprintln!("fugue viz: live feed stopped: {error}");
                    }
                });
                let scene_asset_root = Some(lighting_asset_root.to_string_lossy().into_owned());
                fugue_viz::run_live(snapshot, receiver, scene_asset_root);
            }
            Ok(ExitCode::SUCCESS)
        }
        "ui" => {
            render_diagnostics(&output);
            if !validator_diagnostics.is_empty() {
                for diagnostic in &validator_diagnostics {
                    eprintln!("{diagnostic}");
                }
                return Ok(ExitCode::from(1));
            }
            if output.has_errors() {
                return Ok(ExitCode::from(1));
            }
            let Some(graph) = output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let panel = match fugue_ui::extract_panel(graph) {
                Ok(panel) => panel,
                Err(diagnostic) => {
                    eprintln!("{diagnostic}");
                    return Ok(ExitCode::from(1));
                }
            };
            let diagnostics = fugue_ui::validate_panel(&panel);
            if !diagnostics.is_empty() {
                for diagnostic in diagnostics {
                    eprintln!("{diagnostic}");
                }
                return Ok(ExitCode::from(1));
            }
            let html = fugue_ui_web::render_html(&panel);
            if let Some(path) = &view_output {
                std::fs::write(path, html)
                    .map_err(|error| format!("cannot write `{path}`: {error}"))?;
                println!("ui: {path}");
            } else {
                println!("{html}");
            }
            Ok(ExitCode::SUCCESS)
        }
        "sim" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            let Some(graph) = output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let deployment = match resolve_deployment(
                &packages,
                graph,
                &registry,
                &package_options,
                venue_path.as_deref(),
                deployment_path.as_deref(),
                &lighting_asset_root,
            ) {
                Ok(deployment) => deployment,
                Err(error) => {
                    eprintln!("fugue sim: {error}");
                    return Ok(ExitCode::from(1));
                }
            };
            run_graph(
                &output,
                &registry,
                &RunOptions {
                    inputs,
                    capabilities,
                    advance,
                    virtual_time: true,
                    sacn,
                    osc: None,
                    audio: None,
                    audio_gain,
                    asset_root,
                    deployment,
                    serve_ui: false,
                    ui_bind: None,
                    json,
                },
            )
        }
        "run" => {
            render_diagnostics(&output);
            render_scene_diagnostics(&scene_diagnostics);
            render_lighting_diagnostics(&lighting_diagnostics);
            render_validator_diagnostics(&validator_diagnostics);
            if output.has_errors()
                || !scene_diagnostics.is_empty()
                || !lighting_diagnostics.is_empty()
                || !validator_diagnostics.is_empty()
            {
                return Ok(ExitCode::from(1));
            }
            let Some(graph) = output.graph.as_ref() else {
                return Ok(ExitCode::from(1));
            };
            let deployment = match resolve_deployment(
                &packages,
                graph,
                &registry,
                &package_options,
                venue_path.as_deref(),
                deployment_path.as_deref(),
                &lighting_asset_root,
            ) {
                Ok(deployment) => deployment,
                Err(error) => {
                    eprintln!("fugue run: {error}");
                    return Ok(ExitCode::from(1));
                }
            };
            run_graph(
                &output,
                &registry,
                &RunOptions {
                    inputs,
                    capabilities,
                    advance,
                    virtual_time,
                    sacn,
                    osc,
                    audio,
                    audio_gain,
                    asset_root,
                    deployment,
                    serve_ui,
                    ui_bind,
                    json,
                },
            )
        }
        other => Err(format!("unknown command `{other}`")),
    }
}

fn builtin_registry(name: Option<&str>) -> Registry {
    match name {
        None | Some("demo") => {
            let mut registry = fugue_demo::fixture::registry();
            fugue_spatial::register_math_operators(&mut registry)
                .expect("spatial math operators register once");
            fugue_sim::register_sim_operators(&mut registry)
                .expect("simulation operators register once");
            fugue_lighting::register_lighting_operators(&mut registry)
                .expect("lighting operators register once");
            crate::semver_native::register(&mut registry)
                .expect("semver native module registers once");
            registry
        }
        Some(other) => panic!("validated registry `{other}` is not implemented"),
    }
}

fn compile_reference(
    path: &str,
    registry: &Registry,
    package_options: &PackageOptions,
) -> Result<CompileOutput, String> {
    if path == "-" {
        return Err("`--venue`/`--deployment` needs a file path, not stdin".to_owned());
    }
    let source = read_source(path)?;
    let packages = packages::load_with_modules(path, package_options, &modules(registry))?;
    Ok(compile_file_with_packages(
        "fugue",
        path.to_owned(),
        &source,
        registry,
        &packages,
    ))
}

fn reference_errors(output: &CompileOutput) -> String {
    output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| format!("error[{}]: {}", diagnostic.code, diagnostic.message))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_deployment(
    packages: &fugue_compiler::PackageRegistry,
    production: &Graph,
    registry: &Registry,
    package_options: &PackageOptions,
    venue_path: Option<&str>,
    deployment_path: Option<&str>,
    asset_root: &Path,
) -> Result<Option<fugue_venue::ResolvedDeployment>, String> {
    let Some(venue_path) = venue_path else {
        if deployment_path.is_some() {
            return Err("`--deployment` requires `--venue`".to_owned());
        }
        return Ok(None);
    };
    let venue_output = compile_reference(venue_path, registry, package_options)?;
    if venue_output.has_errors() {
        return Err(reference_errors(&venue_output));
    }
    let venue_graph = venue_output
        .graph
        .as_ref()
        .ok_or_else(|| format!("`{venue_path}` did not produce a graph"))?;
    let venue = fugue_venue::extract_venue(venue_graph).map_err(|error| error.to_string())?;
    let deployment = if let Some(path) = deployment_path {
        let output = compile_reference(path, registry, package_options)?;
        if output.has_errors() {
            return Err(reference_errors(&output));
        }
        let graph = output
            .graph
            .as_ref()
            .ok_or_else(|| format!("`{path}` did not produce a graph"))?;
        Some(fugue_venue::extract_deployment(graph).map_err(|error| error.to_string())?)
    } else {
        None
    };
    fugue_venue::VenuePolicy::from_registry(packages)
        .map_err(|e| e.to_string())?
        .preflight_and_resolve(production, &venue, deployment.as_ref(), asset_root)
        .map(Some)
        .map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
}

fn format_command(path: &str, source: &str, check: bool) -> Result<ExitCode, String> {
    let formatted = match format_source(source) {
        Ok(formatted) => formatted,
        Err(error) => {
            let file = if path == "-" { "<stdin>" } else { path };
            let source_map = SourceMap::new(file, source);
            render_diagnostic(
                &source_map,
                &CompileDiagnostic {
                    severity: Severity::Error,
                    code: error.code,
                    message: error.message,
                    span: Some(error.span),
                },
            );
            return Ok(ExitCode::from(1));
        }
    };
    if path == "-" {
        if check {
            if formatted == source {
                return Ok(ExitCode::SUCCESS);
            }
            println!("<stdin> is not formatted");
            return Ok(ExitCode::from(1));
        }
        print!("{formatted}");
        return Ok(ExitCode::SUCCESS);
    }
    if check {
        if formatted == source {
            return Ok(ExitCode::SUCCESS);
        }
        println!("{path} is not formatted");
        return Ok(ExitCode::from(1));
    }
    if formatted != source {
        std::fs::write(path, formatted)
            .map_err(|error| format!("cannot write `{path}`: {error}"))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn read_source(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut source = String::new();
        std::io::stdin()
            .read_to_string(&mut source)
            .map_err(|error| format!("cannot read stdin: {error}"))?;
        return Ok(source);
    }
    std::fs::read_to_string(Path::new(path))
        .map_err(|error| format!("cannot read `{path}`: {error}"))
}

fn render_diagnostics(output: &CompileOutput) {
    for diagnostic in &output.diagnostics {
        render_diagnostic(&output.source_map, diagnostic);
    }
}

fn render_scene_diagnostics(diagnostics: &[fugue_scene::SceneDiagnostic]) {
    for diagnostic in diagnostics {
        println!("{}", diagnostic);
    }
}

fn render_lighting_diagnostics(diagnostics: &[fugue_lighting::patch::LightingDiagnostic]) {
    for diagnostic in diagnostics {
        println!("{}", diagnostic);
    }
}

fn render_validator_diagnostics(diagnostics: &[validators::ValidationDiagnostic]) {
    for diagnostic in diagnostics {
        println!("{diagnostic}");
    }
}

fn asset_root_for(path: &str, configured: Option<&str>) -> PathBuf {
    let root = configured
        .map(PathBuf::from)
        .or_else(|| {
            (path != "-" && path != "<stdin>").then(|| {
                Path::new(path)
                    .parent()
                    .map(|parent| parent.join("assets"))
                    .unwrap_or_else(|| Path::new("assets").to_path_buf())
            })
        })
        .unwrap_or_else(|| Path::new("assets").to_path_buf());
    std::fs::canonicalize(&root).unwrap_or(root)
}

fn render_diagnostic(source_map: &SourceMap, diagnostic: &CompileDiagnostic) {
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    println!("{severity}[{}]: {}", diagnostic.code, diagnostic.message);
    if let Some(span) = diagnostic.span {
        let location = source_map.location(span.start);
        println!(
            "  --> {}:{}:{}",
            source_map.file, location.line, location.column
        );
        if let Some(line) = source_map.line_text(location.line) {
            println!("   |");
            println!("{:>3} | {line}", location.line);
            let width = span.end.saturating_sub(span.start).clamp(1, 80);
            let start = location.column.saturating_sub(1) as usize;
            println!("   | {}{}", " ".repeat(start), "^".repeat(width));
        }
    }
}

fn revision(output: &CompileOutput) -> Option<u64> {
    output
        .graph
        .as_ref()
        .and_then(|graph| fugue_dist::plan(graph).ok())
        .map(|plan| plan.revision())
}

fn print_registry(registry: &Registry, name: &str, json_output: bool) {
    let asset_kinds = registry
        .asset_kinds()
        .map(|asset| {
            json!({
                "name": asset.name,
                "version": asset.version,
                "summary": asset.summary
            })
        })
        .collect::<Vec<_>>();
    let mut operators = Vec::new();
    for (kind, version) in registry.entries() {
        let Ok(descriptor) = registry.resolve(&kind, Some(&version)) else {
            continue;
        };
        let ports = descriptor
            .ports
            .iter()
            .map(|port| {
                json!({
                    "name": port.name,
                    "direction": format!("{:?}", port.direction).to_lowercase(),
                    "schema": port.schema.to_string()
                })
            })
            .collect::<Vec<_>>();
        let actions = descriptor
            .actions
            .iter()
            .map(|action| {
                json!({
                    "name": action.name,
                    "label": action.label,
                    "parameters": action.parameters.iter().map(|parameter| {
                        json!({"name": parameter.name, "schema": parameter.schema.to_string()})
                    }).collect::<Vec<_>>(),
                    "fixed": action.fixed.iter().map(|(name, value)| {
                        json!({"name": name, "value": value.to_string()})
                    }).collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        let asset_parameters = descriptor
            .asset_parameters
            .iter()
            .map(|parameter| json!({"name": parameter.name, "kind": parameter.kind}))
            .collect::<Vec<_>>();
        operators.push(json!({
            "kind": descriptor.kind,
            "version": descriptor.version,
            "execution": execution_label(&descriptor.execution),
            "ports": ports,
            "actions": actions,
            "asset_parameters": asset_parameters,
            "capabilities": descriptor.capabilities,
            "summary": descriptor.summary
        }));
    }
    if json_output {
        println!(
            "{}",
            json!({"registry": name, "asset_kinds": asset_kinds, "operators": operators})
        );
        return;
    }
    println!("registry: {name}");
    println!("asset kinds: {}", asset_kinds.len());
    for asset in &asset_kinds {
        println!(
            "  {}@{}  {}",
            asset["name"].as_str().unwrap_or(""),
            asset["version"].as_str().unwrap_or(""),
            asset["summary"].as_str().unwrap_or("")
        );
    }
    println!("operators: {}", operators.len());
    for operator in &operators {
        let kind = operator["kind"].as_str().unwrap_or("");
        let version = operator["version"].as_str().unwrap_or("");
        let execution = operator["execution"].as_str().unwrap_or("");
        println!("  {kind}@{version}  {execution}");
        for port in operator["ports"].as_array().into_iter().flatten() {
            println!(
                "    {} {}: {}",
                port["direction"].as_str().unwrap_or(""),
                port["name"].as_str().unwrap_or(""),
                port["schema"].as_str().unwrap_or("")
            );
        }
        for parameter in operator["asset_parameters"]
            .as_array()
            .into_iter()
            .flatten()
        {
            println!(
                "    asset {}: Asset<{}>",
                parameter["name"].as_str().unwrap_or(""),
                parameter["kind"].as_str().unwrap_or("")
            );
        }
        for action in operator["actions"].as_array().into_iter().flatten() {
            let parameters = action["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|parameter| {
                    format!(
                        "{}: {}",
                        parameter["name"].as_str().unwrap_or(""),
                        parameter["schema"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let fixed = action["fixed"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|value| {
                    format!(
                        "{}={}",
                        value["name"].as_str().unwrap_or(""),
                        value["value"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            print!(
                "    action {}({parameters}) label={}",
                action["name"].as_str().unwrap_or(""),
                action["label"].as_str().unwrap_or("")
            );
            if !fixed.is_empty() {
                print!(" fixed={fixed}");
            }
            println!();
        }
        let capabilities = operator["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(JsonValue::as_str)
            .collect::<Vec<_>>();
        if !capabilities.is_empty() {
            println!("    capabilities: {}", capabilities.join(", "));
        }
        let summary = operator["summary"].as_str().unwrap_or("");
        if !summary.is_empty() {
            println!("    summary: {summary}");
        }
    }
}

fn execution_label(execution: &fugue_ir::ExecutionClass) -> String {
    match execution {
        fugue_ir::ExecutionClass::Pure => "pure".to_owned(),
        fugue_ir::ExecutionClass::Stateful { trigger } => {
            format!("stateful:{trigger:?}").to_lowercase()
        }
        fugue_ir::ExecutionClass::Effect => "effect".to_owned(),
    }
}

fn print_packages(report: &PackageReport, json_output: bool) {
    if json_output {
        let lock = json!({
            "path": report.lock_path,
            "state": report.lock_state.label(),
            "detail": report.lock_state.detail()
        });
        let packages = report
            .packages
            .iter()
            .map(|package| {
                json!({
                    "name": package.name,
                    "version": package.version,
                    "source": package.source,
                    "modules": package.modules,
                    "dependencies": package.dependencies
                })
            })
            .collect::<Vec<_>>();
        println!("{}", json!({"packages": packages, "lock": lock}));
        return;
    }
    println!("packages: {}", report.packages.len());
    match (&report.lock_path, &report.lock_state) {
        (Some(path), state) => println!("lock: {path} ({})", state.label()),
        (None, state) => println!("lock: {}", state.label()),
    }
    if let Some(detail) = report.lock_state.detail() {
        println!("  {detail}");
    }
    for package in &report.packages {
        println!("  {} {}  {}", package.name, package.version, package.source);
        if !package.modules.is_empty() {
            println!("    modules: {}", package.modules.join(", "));
        }
        if !package.dependencies.is_empty() {
            println!("    dependencies: {}", package.dependencies.join(", "));
        }
    }
}

fn run_live_feed(
    graph: Graph,
    registry: Registry,
    schedules: Vec<ScheduledAction>,
    snapshot: fugue_scene::SceneSnapshot,
    sender: std::sync::mpsc::Sender<fugue_scene::SceneSnapshot>,
    advance: Duration,
    realtime: bool,
) -> Result<(), String> {
    let mut exec = Executor::new(graph.clone(), &registry)
        .map_err(|error| format!("cannot prepare graph: {error}"))?;
    exec.start()
        .map_err(|error| format!("cannot start graph: {error}"))?;
    for schedule in &schedules {
        exec.schedule_action(schedule.action.clone(), schedule.at)
            .map_err(|error| format!("cannot schedule scene action: {error}"))?;
    }
    let current = exec.current_instant();
    let schedule_end = schedules
        .iter()
        .map(|schedule| schedule.at.as_nanos())
        .max()
        .unwrap_or(current);
    let end = if advance.as_nanos() > 0 {
        current.saturating_add(advance.as_nanos())
    } else {
        schedule_end
    };
    let step = 100_000_000i64;
    let mut next = current;
    loop {
        let frame = fugue_scene::capture(&graph, &exec).unwrap_or_else(|| snapshot.clone());
        let _ = sender.send(frame);
        if next >= end {
            break;
        }
        let target = next.saturating_add(step).min(end);
        exec.advance_to(target)
            .map_err(|error| format!("cannot advance scene: {error}"))?;
        next = target;
        if realtime {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Ok(())
}

fn structure_value_json(value: &fugue_ir::StructureValue) -> JsonValue {
    use fugue_ir::StructureValue;
    match value {
        StructureValue::Unit => JsonValue::Null,
        StructureValue::Bool(value) => json!(value),
        StructureValue::I64(value) => json!(value),
        StructureValue::F64(value) => json!(value),
        StructureValue::String(value) => json!(value),
        StructureValue::Duration(value) => json!(value.as_nanos()),
        StructureValue::Asset(asset) => json!({
            "kind": asset.kind,
            "locator": asset.locator
        }),
        StructureValue::Record(fields) => {
            let mut map = serde_json::Map::new();
            for (name, value) in fields {
                map.insert(name.clone(), structure_value_json(value));
            }
            JsonValue::Object(map)
        }
        StructureValue::List(values) => {
            JsonValue::Array(values.iter().map(structure_value_json).collect())
        }
    }
}

fn print_inspect(output: &CompileOutput, json_output: bool) {
    let Some(graph) = &output.graph else {
        return;
    };
    if json_output {
        let structures = graph
            .structures
            .iter()
            .map(|structure| {
                json!({
                    "id": structure.id,
                    "schema": structure.schema,
                    "value": structure_value_json(&structure.value)
                })
            })
            .collect::<Vec<_>>();
        let operators = graph
            .operators
            .iter()
            .map(|operator| {
                json!({
                    "id": operator.id.to_string(),
                    "kind": operator.kind,
                    "version": operator.version
                })
            })
            .collect::<Vec<_>>();
        println!(
            "{}",
            json!({
                "graph": graph.name,
                "revision": revision(output),
                "nodes": graph.nodes.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "operators": operators,
                "inputs": graph.inputs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "structures": structures
            })
        );
        return;
    }
    println!("graph: {}", graph.name);
    println!(
        "nodes: {}",
        graph
            .nodes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "clocks: {}",
        graph
            .clocks
            .iter()
            .map(|clock| clock.id.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("operators: {}", graph.operators.len());
    println!("modules: {}", output.modules.len());
    println!("assets: {}", output.assets.len());
    for operator in &graph.operators {
        let placement = operator
            .placement
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<unplaced>".to_owned());
        println!(
            "  {}  {}@{}  {}",
            operator.id, operator.kind, operator.version, placement
        );
    }
    println!("edges: {}", graph.edges.len());
    println!("handlers: {}", graph.handlers.len());
    println!("inputs: {}", graph.inputs.len());
    println!("structures: {}", graph.structures.len());
    for structure in &graph.structures {
        println!("  {}  {}", structure.id, structure.schema);
    }
    println!("schedules: {}", output.schedules.len());
    println!("exports: {}", graph.exports.len());
    match revision(output) {
        Some(revision) => println!("revision: {revision}"),
        None => println!("revision: unavailable (graph does not plan)"),
    }
}

fn print_build(output: &CompileOutput, json: bool) {
    let Some(graph) = &output.graph else {
        return;
    };
    let revision = revision(output);
    if json {
        println!(
            "{{\"name\":{},\"revision\":{},\"nodes\":{},\"operators\":{},\"edges\":{},\"structures\":{}}}",
            json_string(&graph.name),
            revision.map_or_else(|| "null".to_owned(), |value| value.to_string()),
            graph.nodes.len(),
            graph.operators.len(),
            graph.edges.len(),
            graph.structures.len()
        );
    } else {
        println!("built: {}", graph.name);
        println!("operators: {}", graph.operators.len());
        println!("modules: {}", output.modules.len());
        println!("assets: {}", output.assets.len());
        println!("edges: {}", graph.edges.len());
        println!("structures: {}", graph.structures.len());
        match revision {
            Some(revision) => println!("revision: {revision}"),
            None => println!("revision: unavailable (graph does not plan)"),
        }
    }
}

fn run_graph(
    output: &CompileOutput,
    registry: &Registry,
    options: &RunOptions,
) -> Result<ExitCode, String> {
    let Some(graph) = output.graph.as_ref() else {
        return Ok(ExitCode::from(1));
    };
    let graph_audio = prepare_graph_audio(output, options)?;
    if graph_audio.is_some() && options.audio.is_some() {
        return Err("`--audio` cannot be combined with graph audio.player nodes".to_owned());
    }
    let graph_audio_duration = graph_audio
        .as_ref()
        .map(|engine| engine.duration_ns())
        .unwrap_or(0);
    let audio = start_audio(
        options.audio.as_deref(),
        options.audio_gain,
        options.virtual_time,
    )?;
    let run_asset_root = asset_root_for(&output.source_map.file, options.asset_root.as_deref());
    let mut sinks = EffectSinks::new(
        options.sacn.as_deref(),
        options.osc.as_deref(),
        graph_audio,
        run_asset_root,
        options.deployment.clone(),
    )?;
    let mut sent_effects = 0usize;

    let mut exec = match Executor::new(graph.clone(), registry) {
        Ok(exec) => exec,
        Err(error) => {
            eprintln!("fugue run: cannot prepare graph: {error}");
            return Ok(ExitCode::from(1));
        }
    };

    // The text v1 frontend does not infer exports. Observe every output so a
    // local run has useful values to print without changing execution.
    for operator in &graph.operators {
        for port in operator.outputs() {
            let endpoint = Endpoint::new(operator.id.clone(), &port.name);
            if let Err(error) = exec.observe(&endpoint) {
                eprintln!("fugue run: cannot observe {endpoint}: {error}");
                return Ok(ExitCode::from(1));
            }
        }
    }

    if let Err(error) = exec.start() {
        eprintln!("fugue run: cannot start graph: {error}");
        render_runtime_diagnostics(&exec);
        return Ok(ExitCode::from(1));
    }
    let ui_runtime = if options.serve_ui {
        let Some(panel) = fugue_ui::extract_panel(graph).ok() else {
            eprintln!("fugue run: source has no ui::Panel structure for --serve-ui");
            return Ok(ExitCode::from(1));
        };
        let diagnostics = fugue_ui::validate_panel(&panel);
        if !diagnostics.is_empty() {
            for diagnostic in diagnostics {
                eprintln!("{diagnostic}");
            }
            return Ok(ExitCode::from(1));
        }
        let mut missing = std::collections::BTreeSet::new();
        for row in &panel.rows {
            for column in &row.columns {
                for widget in &column.widgets {
                    if !widget.capability.is_empty()
                        && !options.capabilities.contains(&widget.capability)
                    {
                        missing.insert(widget.capability.clone());
                    }
                }
            }
        }
        if !missing.is_empty() {
            let list = missing.into_iter().collect::<Vec<_>>().join(", ");
            eprintln!(
                "fugue run: warning: UI commands need ungranted capabilities: {list}; pass --capability NAME"
            );
        }
        let revision = revision(output).unwrap_or(0);
        match ui_server::start(
            panel,
            revision,
            options.capabilities.clone(),
            options.ui_bind.as_deref().unwrap_or("127.0.0.1:8787"),
        ) {
            Ok((runtime, addr, token)) => {
                println!("ui: http://{addr}/?token={token}");
                Some(runtime)
            }
            Err(error) => {
                eprintln!("fugue run: {error}");
                return Ok(ExitCode::from(1));
            }
        }
    } else {
        None
    };
    if let Some(runtime) = &ui_runtime {
        ui_server::refresh(&exec, runtime);
    }
    if let Err(error) = send_new_effects(&exec, &mut sinks, &mut sent_effects) {
        eprintln!("fugue run: effect sink: {error}");
        render_runtime_diagnostics(&exec);
        return Ok(ExitCode::from(1));
    }

    for specification in &options.inputs {
        let (name, raw) = specification
            .split_once('=')
            .expect("input syntax was checked before compilation");
        let endpoint = find_input(graph, name)?;
        let schema = graph
            .port(endpoint)
            .map(|port| port.schema.clone())
            .ok_or_else(|| format!("input `{name}` has no declared port schema"))?;
        let value =
            parse_input_value(&schema, raw).map_err(|error| format!("input `{name}`: {error}"))?;
        if let Err(error) = authorize_input(graph, endpoint, &options.capabilities) {
            eprintln!("fugue run: cannot emit `{name}`: {error}");
            return Ok(ExitCode::from(1));
        }
        if let Err(error) = emit_value(&mut exec, endpoint, value) {
            eprintln!("fugue run: cannot emit `{name}`: {error}");
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    }

    for schedule in &output.schedules {
        if let Err(error) = exec.schedule_action(schedule.action.clone(), schedule.at) {
            eprintln!(
                "fugue run: cannot schedule sequence `{}` at {}: {error}",
                schedule.sequence, schedule.at
            );
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    }

    let current = exec.current_instant();
    let sequence_end = output
        .schedules
        .iter()
        .map(|schedule| schedule.at.as_nanos())
        .max();
    let audio_end = audio
        .as_ref()
        .map(|audio| current.saturating_add(audio.duration_ns))
        .unwrap_or(current);
    let graph_audio_end = current.saturating_add(graph_audio_duration);
    let default_end = sequence_end
        .unwrap_or(current)
        .max(audio_end)
        .max(graph_audio_end);
    let end_ns = match options.advance.as_deref() {
        Some(advance) => {
            let delta =
                parse_duration(advance).ok_or_else(|| format!("invalid --advance `{advance}`"))?;
            Some(current.saturating_add(delta.as_nanos()))
        }
        // Interactive real-time UI sessions run until interrupted unless an
        // explicit --advance bound is supplied. Virtual runs stay bounded.
        None if ui_runtime.is_some() && !options.virtual_time => None,
        None => Some(default_end),
    };

    if options.virtual_time {
        let end_ns = end_ns.unwrap_or(current);
        if let Err(error) = exec.advance_to(end_ns) {
            eprintln!("fugue run: cannot advance virtual time: {error}");
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
        if let Some(runtime) = &ui_runtime {
            if let Err(error) = ui_server::drain(&mut exec, graph, runtime) {
                eprintln!("fugue run: {error}");
                return Ok(ExitCode::from(1));
            }
            ui_server::refresh(&exec, runtime);
        }
        if let Err(error) = send_new_effects(&exec, &mut sinks, &mut sent_effects) {
            eprintln!("fugue run: effect sink: {error}");
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    } else if let Err(error) = run_realtime(
        &mut exec,
        graph,
        end_ns,
        &output.schedules,
        &mut sinks,
        &mut sent_effects,
        ui_runtime.as_ref(),
    ) {
        eprintln!("fugue run: real-time execution: {error}");
        render_runtime_diagnostics(&exec);
        return Ok(ExitCode::from(1));
    }

    if let Some(audio) = &audio {
        audio.stop();
        if !options.json {
            audio.print_summary();
        }
    }
    match sinks.stop_audio() {
        Ok(Some(summary)) => {
            if !options.json {
                print_audio_summary(&summary);
            }
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("fugue run: audio shutdown: {error}");
            return Ok(ExitCode::from(1));
        }
    }

    let failed = exec
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    if options.json && !failed {
        print_run_json(graph, &exec, output.schedules.len());
    } else {
        print_run(graph, &exec, output.schedules.len());
        render_runtime_diagnostics(&exec);
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn prepare_graph_audio(
    output: &CompileOutput,
    options: &RunOptions,
) -> Result<Option<AudioEngine>, String> {
    let Some(graph) = output.graph.as_ref() else {
        return Ok(None);
    };
    let players: Vec<_> = graph
        .operators
        .iter()
        .filter(|operator| operator.kind == "audio.player")
        .collect();
    if players.is_empty() {
        return Ok(None);
    }

    let base = options
        .asset_root
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let file = &output.source_map.file;
            if file.starts_with('<') {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            } else {
                Path::new(file)
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
            }
        });
    let store_root = std::env::temp_dir().join("fugue-asset-store");
    let mut engine = AudioEngine::open(&store_root)
        .map_err(|error| format!("cannot open audio asset store: {error}"))?;
    for player in players {
        let asset_name = player
            .params
            .string("asset")
            .ok_or_else(|| format!("audio.player `{}` has no asset parameter", player.id))?;
        let asset = output
            .assets
            .iter()
            .find(|asset| asset.name == asset_name)
            .ok_or_else(|| {
                format!(
                    "audio.player `{}` references unknown asset `{asset_name}`",
                    player.id
                )
            })?;
        let path = if Path::new(&asset.path).is_absolute() {
            PathBuf::from(&asset.path)
        } else {
            base.join(&asset.path)
        };
        engine
            .prepare_player(player.id.as_str(), asset_name, path, 0.0, false)
            .map_err(|error| {
                format!(
                    "cannot prepare audio.player `{}` from `{}`: {error}",
                    player.id, asset.path
                )
            })?;
    }
    Ok(Some(engine))
}

fn print_audio_summary(summary: &AudioSummary) {
    println!(
        "audio: players={} source_frames={} callbacks={} underruns={} stream_errors={}",
        summary.players,
        summary.source_frames,
        summary.callbacks,
        summary.underruns,
        summary.stream_errors
    );
}

struct AudioOutput {
    #[cfg(feature = "cpal-backend")]
    output: fugue_media::CpalOutput,
    duration_ns: i64,
    path: String,
}

impl AudioOutput {
    fn stop(&self) {
        #[cfg(feature = "cpal-backend")]
        self.output.stop();
    }

    fn print_summary(&self) {
        #[cfg(feature = "cpal-backend")]
        {
            let stats = self.output.stats();
            println!(
                "audio: {} ({} frames, callbacks={}, underruns={}, stream_errors={})",
                self.path,
                stats.position_frames,
                stats.callbacks,
                stats.underrun_events,
                stats.stream_errors
            );
        }
        #[cfg(not(feature = "cpal-backend"))]
        {
            let _ = &self.path;
            let _ = self.duration_ns;
        }
    }
}

#[cfg(feature = "cpal-backend")]
fn start_audio(
    path: Option<&str>,
    gain: f32,
    virtual_time: bool,
) -> Result<Option<AudioOutput>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    if virtual_time {
        return Err("`--audio` requires real-time mode; remove `--virtual`".to_owned());
    }
    let decoded = std::sync::Arc::new(
        fugue_media::decode_file(path, &fugue_media::DecodeLimits::default())
            .map_err(|error| format!("cannot decode audio `{path}`: {error}"))?,
    );
    let duration_ns = decoded.duration_ns();
    let output = fugue_media::CpalOutput::open_default(decoded, gain)
        .map_err(|error| format!("cannot open CPAL output: {error}"))?;
    output.play();
    Ok(Some(AudioOutput {
        output,
        duration_ns,
        path: path.to_owned(),
    }))
}

#[cfg(not(feature = "cpal-backend"))]
fn start_audio(
    path: Option<&str>,
    _gain: f32,
    _virtual_time: bool,
) -> Result<Option<AudioOutput>, String> {
    if path.is_some() {
        Err("audio output requires a build with `--features cpal-backend`".to_owned())
    } else {
        Ok(None)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_realtime(
    exec: &mut Executor,
    graph: &Graph,
    end_ns: Option<i64>,
    schedules: &[ScheduledAction],
    sinks: &mut EffectSinks,
    sent_effects: &mut usize,
    ui: Option<&ui_server::UiRuntime>,
) -> Result<(), String> {
    let logical_start = exec.current_instant();
    // Apply any sequence action that is due at the current instant before the
    // wall-clock wait starts.
    exec.advance_to(logical_start)
        .map_err(|error| error.to_string())?;
    send_new_effects(exec, sinks, sent_effects)?;

    let wall_start = Instant::now();
    loop {
        if ui.is_some() {
            let elapsed = wall_start.elapsed().as_nanos().min(i64::MAX as u128) as i64;
            let mut target_now = logical_start.saturating_add(elapsed);
            if let Some(end) = end_ns {
                target_now = target_now.min(end);
            }
            if target_now > exec.current_instant() {
                exec.advance_to(target_now)
                    .map_err(|error| error.to_string())?;
                send_new_effects(exec, sinks, sent_effects)?;
            }
        }
        if let Some(ui) = ui {
            ui_server::drain(exec, graph, ui)?;
            ui_server::refresh(exec, ui);
        }
        let now = exec.current_instant();
        if end_ns.is_some_and(|end| now >= end) {
            break;
        }
        let next_sequence = schedules
            .iter()
            .map(|schedule| schedule.at.as_nanos())
            .filter(|at| *at > now)
            .min();
        let next_clock = exec.next_clock_deadline_ns();
        let next_event = next_sequence.into_iter().chain(next_clock).min();
        let target = match (next_event, end_ns) {
            (Some(event), Some(end)) => Some(event.min(end)),
            (Some(event), None) => Some(event),
            (None, Some(end)) => Some(end),
            (None, None) => None,
        };
        if let Some(target) = target {
            if target <= now {
                break;
            }
            let elapsed_ns = target.saturating_sub(logical_start).max(0) as u64;
            let deadline = wall_start + std::time::Duration::from_nanos(elapsed_ns);
            if ui.is_some() {
                if let Some(delay) = deadline.checked_duration_since(Instant::now())
                    && !delay.is_zero()
                {
                    std::thread::sleep(delay.min(std::time::Duration::from_millis(20)));
                }
            } else {
                if let Some(delay) = deadline.checked_duration_since(Instant::now()) {
                    std::thread::sleep(delay);
                }
                exec.advance_to(target).map_err(|error| error.to_string())?;
                send_new_effects(exec, sinks, sent_effects)?;
            }
        } else if ui.is_some() {
            // Unbounded interactive session with no pending event: wake often
            // enough to follow wall time and service UI commands.
            std::thread::sleep(std::time::Duration::from_millis(20));
        } else {
            break;
        }
    }
    Ok(())
}

fn send_new_effects(
    exec: &Executor,
    sinks: &mut EffectSinks,
    sent: &mut usize,
) -> Result<(), String> {
    let effects = exec.effects();
    for effect in effects.iter().skip(*sent) {
        sinks.send(effect)?;
    }
    *sent = effects.len();
    Ok(())
}

struct EffectSinks {
    sacn: Option<SacnSender>,
    osc: Option<OscSender>,
    audio: Option<AudioEngine>,
    asset_root: PathBuf,
    profiles: BTreeMap<PathBuf, fugue_lighting::GdtfProfile>,
    deployment: Option<fugue_venue::ResolvedDeployment>,
}

impl EffectSinks {
    fn new(
        sacn: Option<&str>,
        osc: Option<&str>,
        audio: Option<AudioEngine>,
        asset_root: PathBuf,
        deployment: Option<fugue_venue::ResolvedDeployment>,
    ) -> Result<Self, String> {
        let sacn = sacn
            .map(|target| {
                SacnSender::new(target, [0x46; 16], "fugue-cli")
                    .map_err(|error| format!("cannot open sACN sink `{target}`: {error}"))
            })
            .transpose()?;
        let osc = osc
            .map(|target| {
                OscSender::new(target)
                    .map_err(|error| format!("cannot open OSC sink `{target}`: {error}"))
            })
            .transpose()?;
        Ok(Self {
            sacn,
            osc,
            audio,
            asset_root,
            profiles: BTreeMap::new(),
            deployment,
        })
    }

    fn send(&mut self, effect: &EffectRecord) -> Result<(), String> {
        if effect.label == AUDIO_PLAYER_LABEL {
            if let Some(audio) = &mut self.audio {
                let gain = effect_f64(effect, "gain")? as f32;
                let play = effect_bool(effect, "play")?;
                audio
                    .apply(effect.operator.as_str(), gain, play)
                    .map_err(|error| format!("audio player `{}`: {error}", effect.operator))?;
            } else {
                return Err(format!(
                    "audio.player effect from `{}` has no prepared audio engine",
                    effect.operator
                ));
            }
        }
        if effect.label == fugue_lighting::FIXTURE_EFFECT_LABEL {
            let profile_path = effect_string(effect, "profile")?;
            let mode = effect_string(effect, "mode")?;
            let universe = effect_f64_int(effect, "universe", 1.0, 63_999.0)? as u16;
            let address = effect_f64_int(effect, "address", 1.0, 512.0)? as u16;
            let pan = effect_f64(effect, "pan")?;
            let tilt = effect_f64(effect, "tilt")?;
            let intensity = effect_f64(effect, "intensity")?;
            self.send_fixture(
                &profile_path,
                &mode,
                universe,
                address,
                pan,
                tilt,
                intensity,
                effect.operator.as_str(),
            )?;
        }
        if effect.label == fugue_lighting::BOUND_FIXTURE_EFFECT_LABEL {
            let binding = effect_string(effect, "binding")?;
            let Some(deployment) = &self.deployment else {
                return Err(format!(
                    "bound fixture `{binding}` from `{}` requires `--venue`",
                    effect.operator
                ));
            };
            let Some(target) = deployment.bindings.get(&binding) else {
                return Err(format!(
                    "bound fixture `{binding}` has no resolved venue binding"
                ));
            };
            let profile_path = target.device.profile.locator.clone();
            let mode = target.device.mode.clone();
            let universe = target.device.universe;
            let address = target.device.address;
            let pan = effect_f64(effect, "pan")?;
            let tilt = effect_f64(effect, "tilt")?;
            let intensity = effect_f64(effect, "intensity")?;
            self.send_fixture(
                &profile_path,
                &mode,
                universe,
                address,
                pan,
                tilt,
                intensity,
                effect.operator.as_str(),
            )?;
        }
        if let Some(sacn) = &self.sacn
            && effect.label == "sacn"
        {
            let universe = u16::try_from(effect_i64(effect, "universe")?)
                .map_err(|_| "sACN effect universe is out of range".to_owned())?;
            let channel = u16::try_from(effect_i64(effect, "channel")?)
                .map_err(|_| "sACN effect channel is out of range".to_owned())?;
            let level = u8::try_from(effect_i64(effect, "level")?)
                .map_err(|_| "sACN effect level is out of range".to_owned())?;
            let priority = u8::try_from(effect_i64(effect, "priority")?)
                .map_err(|_| "sACN effect priority is out of range".to_owned())?;
            sacn.send_level(&SacnLevel::new(universe, channel, level, priority))
                .map_err(|error| format!("sACN send failed: {error}"))?;
        }
        if let Some(osc) = &self.osc {
            let message = osc_message(effect);
            osc.send_message(&message)
                .map_err(|error| format!("OSC send failed: {error}"))?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn send_fixture(
        &mut self,
        profile_path: &str,
        mode: &str,
        universe: u16,
        address: u16,
        pan: f64,
        tilt: f64,
        intensity: f64,
        operator: &str,
    ) -> Result<(), String> {
        let profile = self.fixture_profile(profile_path)?;
        let channels = fugue_lighting::encode::encode_fixture(
            profile, mode, address, pan, tilt, intensity,
        )
        .map_err(|error| {
            format!(
                "fixture effect from `{operator}` cannot encode profile `{profile_path}`: {error}"
            )
        })?;
        if let Some(sacn) = &self.sacn {
            let wire = channels
                .iter()
                .map(|channel| (channel.channel, channel.value))
                .collect::<Vec<_>>();
            sacn.send_channels(universe, &wire, 100)
                .map_err(|error| format!("sACN fixture send failed: {error}"))?;
        }
        Ok(())
    }

    fn fixture_profile(&mut self, path: &str) -> Result<&fugue_lighting::GdtfProfile, String> {
        let path = Path::new(path);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.asset_root.join(path)
        };
        if !self.profiles.contains_key(&resolved) {
            let profile = fugue_lighting::fugue_gdtf::load_path(&resolved).map_err(|error| {
                format!(
                    "cannot load fixture profile `{}`: {error}",
                    resolved.display()
                )
            })?;
            self.profiles.insert(resolved.clone(), profile);
        }
        Ok(self.profiles.get(&resolved).expect("profile was inserted"))
    }

    fn stop_audio(&mut self) -> Result<Option<AudioSummary>, String> {
        self.audio
            .as_mut()
            .map(|audio| {
                audio
                    .stop()
                    .map_err(|error| format!("cannot stop audio engine: {error}"))
            })
            .transpose()
    }
}

fn effect_i64(effect: &EffectRecord, name: &str) -> Result<i64, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_i64())
        .ok_or_else(|| format!("effect `{}` lacks integer field `{name}`", effect.label))
}

fn effect_f64(effect: &EffectRecord, name: &str) -> Result<f64, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_f64())
        .ok_or_else(|| format!("effect `{}` lacks numeric field `{name}`", effect.label))
}

fn effect_string(effect: &EffectRecord, name: &str) -> Result<String, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_str().map(str::to_owned))
        .ok_or_else(|| format!("effect `{}` lacks string field `{name}`", effect.label))
}

fn effect_f64_int(
    effect: &EffectRecord,
    name: &str,
    minimum: f64,
    maximum: f64,
) -> Result<u64, String> {
    let value = effect_f64(effect, name)?;
    if !value.is_finite() || value.fract() != 0.0 || value < minimum || value > maximum {
        return Err(format!(
            "effect `{}` field `{name}` must be an integer in {}..={}",
            effect.label, minimum as u64, maximum as u64
        ));
    }
    Ok(value as u64)
}

fn effect_bool(effect: &EffectRecord, name: &str) -> Result<bool, String> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_bool())
        .ok_or_else(|| format!("effect `{}` lacks boolean field `{name}`", effect.label))
}

fn osc_message(effect: &EffectRecord) -> OscMessage {
    let address = format!(
        "/fugue/{}/{}",
        osc_component(effect.operator.as_str()),
        osc_component(&effect.label)
    );
    let mut message = OscMessage::new(address);
    for (name, value) in &effect.payload {
        message.push_arg(OscArg::String(name.clone()));
        message.push_arg(value_to_osc(value));
    }
    message
}

fn osc_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn value_to_osc(value: &Value) -> OscArg {
    match value {
        Value::Unit => OscArg::Nil,
        Value::Bool(value) => OscArg::Bool(*value),
        Value::I64(value) => i32::try_from(*value)
            .map(OscArg::Int)
            .unwrap_or_else(|_| OscArg::String(value.to_string())),
        Value::F64(value) => OscArg::Double(*value),
        Value::String(value) => OscArg::String(value.clone()),
        Value::Duration(value) => OscArg::Double(value.as_nanos() as f64 / 1_000_000_000.0),
    }
}

fn authorize_input(graph: &Graph, endpoint: &Endpoint, granted: &[String]) -> Result<(), String> {
    let Some(operator) = graph.operator(&endpoint.operator) else {
        return Err(format!("input `{endpoint}` has no source operator"));
    };
    for capability in &operator.capabilities {
        if !granted.iter().any(|item| item == capability) {
            return Err(format!(
                "input `{endpoint}` requires capability `{capability}`; pass `--capability {capability}`"
            ));
        }
    }
    Ok(())
}

fn find_input<'a>(graph: &'a Graph, name: &str) -> Result<&'a Endpoint, String> {
    let mut matches = graph
        .inputs
        .iter()
        .filter(|endpoint| endpoint.to_string() == name || endpoint.operator.as_str() == name);
    let Some(first) = matches.next() else {
        return Err(format!(
            "unknown input `{name}`; declared inputs are {}",
            graph
                .inputs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "input name `{name}` is ambiguous; use a full endpoint"
        ));
    }
    Ok(first)
}

fn parse_input_value(schema: &TypeSchema, raw: &str) -> Result<Value, String> {
    match element_schema(schema) {
        TypeSchema::Unit => {
            if raw == "()" || raw == "unit" {
                Ok(Value::Unit)
            } else {
                Err("expected `()` or `unit`".to_owned())
            }
        }
        TypeSchema::Bool => raw
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| "expected `true` or `false`".to_owned()),
        TypeSchema::I64 => raw
            .parse::<i64>()
            .map(Value::I64)
            .map_err(|_| "expected an integer".to_owned()),
        TypeSchema::F64 => raw
            .parse::<f64>()
            .map(Value::F64)
            .map_err(|_| "expected a floating-point number".to_owned()),
        TypeSchema::String => Ok(Value::String(raw.to_owned())),
        TypeSchema::Duration => parse_duration(raw)
            .map(Value::Duration)
            .ok_or_else(|| "expected a duration such as `100ms` or `1s`".to_owned()),
        other => Err(format!("input type `{other}` is not runnable")),
    }
}

fn parse_duration(raw: &str) -> Option<Duration> {
    let raw = raw.trim();
    let (number, factor) = if let Some(number) = raw.strip_suffix("ns") {
        (number, 1.0)
    } else if let Some(number) = raw.strip_suffix("us") {
        (number, 1_000.0)
    } else if let Some(number) = raw.strip_suffix("ms") {
        (number, 1_000_000.0)
    } else {
        (raw.strip_suffix('s')?, 1_000_000_000.0)
    };
    let value = number.trim().parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let nanos = value * factor;
    if nanos > i64::MAX as f64 {
        return None;
    }
    Some(Duration::from_nanos(nanos.round() as i64))
}

fn emit_value(exec: &mut Executor, endpoint: &Endpoint, value: Value) -> Result<(), ExecError> {
    match value {
        Value::Unit => exec.emit(endpoint, ()),
        Value::Bool(value) => exec.emit(endpoint, value),
        Value::I64(value) => exec.emit(endpoint, value),
        Value::F64(value) => exec.emit(endpoint, value),
        Value::String(value) => exec.emit(endpoint, value),
        Value::Duration(value) => exec.emit(endpoint, value),
    }
}

fn render_runtime_diagnostics(exec: &Executor) {
    for diagnostic in exec.diagnostics() {
        println!("{}", format_runtime_diagnostic(diagnostic));
    }
}

fn format_runtime_diagnostic(diagnostic: &RuntimeDiagnostic) -> String {
    diagnostic.to_string()
}

fn print_run(graph: &Graph, exec: &Executor, schedules: usize) {
    println!("graph: {}", graph.name);
    println!("commits: {}", exec.commits().len());
    println!("schedules: {schedules}");
    if let Some(tag) = exec.commits().last() {
        println!("last tag: {tag}");
    }
    println!("outputs:");
    for operator in &graph.operators {
        for port in operator.outputs() {
            let endpoint = Endpoint::new(operator.id.clone(), &port.name);
            let value = exec
                .latest(&endpoint)
                .map(ToString::to_string)
                .unwrap_or_else(|| "<absent>".to_owned());
            println!("  {endpoint} = {value}");
        }
    }
    if exec.effects().is_empty() {
        println!("effects: none");
    } else {
        println!("effects:");
        for effect in exec.effects() {
            println!("  {}", format_effect(effect));
        }
    }
}

fn format_effect(effect: &EffectRecord) -> String {
    let payload = effect
        .payload
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{} [{}] {} {}",
        effect.operator, effect.label, effect.tag, payload
    )
}

fn print_run_json(graph: &Graph, exec: &Executor, schedules: usize) {
    let outputs = graph
        .operators
        .iter()
        .flat_map(|operator| {
            operator.outputs().map(move |port| {
                let endpoint = Endpoint::new(operator.id.clone(), &port.name);
                format!(
                    "{{\"endpoint\":{},\"value\":{}}}",
                    json_string(&endpoint.to_string()),
                    json_value(exec.latest(&endpoint))
                )
            })
        })
        .collect::<Vec<_>>()
        .join(",");
    let effects = exec
        .effects()
        .iter()
        .map(json_effect)
        .collect::<Vec<_>>()
        .join(",");
    let diagnostics = exec
        .diagnostics()
        .iter()
        .map(json_diagnostic)
        .collect::<Vec<_>>()
        .join(",");
    let last_tag = exec
        .commits()
        .last()
        .map(|tag| json_string(&tag.to_string()))
        .unwrap_or_else(|| "null".to_owned());
    println!(
        "{{\"graph\":{},\"commits\":{},\"schedules\":{},\"last_tag\":{},\"outputs\":[{}],\"effects\":[{}],\"diagnostics\":[{}]}}",
        json_string(&graph.name),
        exec.commits().len(),
        schedules,
        last_tag,
        outputs,
        effects,
        diagnostics
    );
}

fn json_effect(effect: &EffectRecord) -> String {
    let payload = effect
        .payload
        .iter()
        .map(|(name, value)| format!("{}:{}", json_string(name), json_value(Some(value))))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"tag\":{},\"operator\":{},\"label\":{},\"payload\":{{{}}}}}",
        json_string(&effect.tag.to_string()),
        json_string(effect.operator.as_str()),
        json_string(&effect.label),
        payload
    )
}

fn json_diagnostic(diagnostic: &RuntimeDiagnostic) -> String {
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    format!(
        "{{\"severity\":{},\"code\":{},\"message\":{}}}",
        json_string(severity),
        json_string(diagnostic.code),
        json_string(&diagnostic.message)
    )
}

fn json_value(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Unit) => "null".to_owned(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::I64(value)) => value.to_string(),
        Some(Value::F64(value)) if value.is_finite() => value.to_string(),
        Some(Value::F64(_)) => "null".to_owned(),
        Some(Value::String(value)) => json_string(value),
        Some(Value::Duration(value)) => json_string(&value.to_string()),
    }
}

fn json_string(value: &str) -> String {
    let mut output = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            other => output.push(other),
        }
    }
    output.push('"');
    output
}

fn print_help() {
    println!(
        "fugue {}\n\nUsage:\n  fugue check FILE [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--deny-warnings] [--registry demo]\n  fugue fmt FILE [--check]\n  fugue lock FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH]\n  fugue packages FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]\n  fugue registry [--registry demo] [--json]\n  fugue inspect FILE [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--registry demo]\n  fugue build FILE [--json] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--registry demo]\n  fugue host new DIR [--host-path PATH] [--module CRATE=MODULE]\n  fugue test FILE... [--filter NAME] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]
  fugue run FILE [--input NAME=VALUE]... [--capability NAME]... [--advance DURATION] [--virtual] [--sacn HOST:PORT] [--osc HOST:PORT] [--audio FILE] [--audio-gain GAIN] [--venue FILE] [--deployment FILE] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]\n  fugue sim FILE [--input NAME=VALUE]... [--capability NAME]... [--advance DURATION] [--sacn HOST:PORT] [--venue FILE] [--deployment FILE] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked] [--json]\n  fugue viz FILE [--output PATH] [--asset-root DIR] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]\n  fugue lsp [--registry demo] [--package NAME=FILE|DIR] [--package-root DIR] [--lockfile PATH] [--locked]\n  fugue --version\n\nUse `-` for stdin; `--registry demo` selects the built-in demo registry.\nfmt writes a file in place, or formatted source to stdout for `-`; --check only tests.
test runs pure test declarations in source files (or stdin with -).\nrun is real-time by default; --virtual runs to the end without sleeping.\n--advance accepts ns/us/ms/s; --sacn/--osc transmit effect records.
--capability grants a host input capability declared by the source.\n--audio plays a file on the default CPAL device and requires a --features cpal-backend build.\nGraph audio players resolve relative asset paths from the source directory or --asset-root.\n--package loads a Fugue source package; --package-root scans package directories.
preflight validates production roles, venue inventory, patches, routes and deployment bindings without opening devices.
--venue/--deployment resolve logical bindings for run and sim.
--serve-ui serves a read-only-plus-authorized-command HTML panel from a ui::Panel structure.
sim runs a graph with virtual devices and virtual time.
viz opens a read-only Bevy scene or exports SVG/HTML with --output.
ui preview renders a read-only accessible HTML panel from a ui::Panel structure.
lsp serves diagnostics and formatting over Language Server Protocol stdio.",
        env!("CARGO_PKG_VERSION")
    );
}

use fugue_sdk::{NativeModule, register_module};

/// A project host composing native modules with the standard commands.
pub struct Host {
    modules: Vec<Box<dyn NativeModule>>,
}
impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}
impl Host {
    pub fn new() -> Self {
        Self {
            modules: Vec::new(),
        }
    }
    pub fn with_module<M: NativeModule + 'static>(mut self, module: M) -> Self {
        self.modules.push(Box::new(module));
        self
    }
    pub fn run(self, args: impl IntoIterator<Item = String>) -> ExitCode {
        let mut registry = builtin_registry(Some("demo"));
        for module in self.modules {
            if let Err(error) = register_module(&mut registry, module) {
                eprintln!("fugue: {error}");
                return ExitCode::from(2);
            }
        }
        run_entry(&args.into_iter().collect::<Vec<_>>(), registry)
    }
}

pub fn run_builtin() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_entry(&args, builtin_registry(Some("demo")))
}

pub fn run_entry(args: &[String], registry: Registry) -> ExitCode {
    if args.is_empty() || args[0] == "help" || args[0] == "--help" || args[0] == "-h" {
        print_help();
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("fugue {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run_with_registry(args, registry) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("fugue: {message}");
            ExitCode::from(2)
        }
    }
}

pub fn modules(registry: &Registry) -> Vec<fugue_sdk::NativeModuleDescriptor> {
    registry.modules().cloned().collect()
}
