//! `fugue` command-line frontend.
//!
//! The CLI is intentionally a thin wrapper around `fugue-compiler`: it parses,
//! resolves, lowers and validates source, then renders diagnostics or a stable
//! graph summary. It does not implement a live editor or deployment control.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use fugue_compiler::{CompileDiagnostic, CompileOutput, SourceMap, compile_file};
use fugue_ir::{Duration, Endpoint, Graph, Severity, TypeSchema, Value, element_schema};
use fugue_runtime::{EffectRecord, ExecError, Executor, RuntimeDiagnostic};
use fugue_sdk::Registry;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "help" || args[0] == "--help" || args[0] == "-h" {
        print_help();
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("fugue {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("fugue: {message}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let command = &args[0];
    let mut deny_warnings = false;
    let mut json = false;
    let mut path = None;
    let mut registry_name = None;
    let mut inputs = Vec::new();
    let mut advance = None;
    let mut index = 1usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--deny-warnings" => deny_warnings = true,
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
            "--advance" => {
                index += 1;
                advance = Some(
                    args.get(index)
                        .ok_or_else(|| "`--advance` needs a duration such as `100ms`".to_owned())?
                        .clone(),
                );
            }
            "-" => path = Some("-".to_owned()),
            other if other.starts_with('-') => {
                return Err(format!("unknown option `{other}`"));
            }
            other => path = Some(other.to_owned()),
        }
        index += 1;
    }
    let path = path.ok_or_else(|| format!("{command} needs a source file"))?;
    let source = read_source(&path)?;
    let file = if path == "-" {
        "<stdin>".to_owned()
    } else {
        path.clone()
    };
    let registry = builtin_registry(registry_name.as_deref());
    let output = compile_file("fugue", file, &source, &registry);

    match command.as_str() {
        "check" => {
            render_diagnostics(&output);
            let errors = output.has_errors()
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
        "inspect" => {
            render_diagnostics(&output);
            if output.has_errors() {
                return Ok(ExitCode::from(1));
            }
            print_inspect(&output);
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            render_diagnostics(&output);
            if output.has_errors() {
                return Ok(ExitCode::from(1));
            }
            print_build(&output, json);
            Ok(ExitCode::SUCCESS)
        }
        "run" => {
            render_diagnostics(&output);
            if output.has_errors() {
                return Ok(ExitCode::from(1));
            }
            run_graph(&output, &registry, &inputs, advance.as_deref(), json)
        }
        other => Err(format!("unknown command `{other}`")),
    }
}

fn builtin_registry(name: Option<&str>) -> Registry {
    match name {
        None | Some("demo") => fugue_demo::fixture::registry(),
        Some(other) => panic!("validated registry `{other}` is not implemented"),
    }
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

fn print_inspect(output: &CompileOutput) {
    let Some(graph) = &output.graph else {
        return;
    };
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
    println!("inputs: {}", graph.inputs.len());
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
            "{{\"name\":{},\"revision\":{},\"nodes\":{},\"operators\":{},\"edges\":{}}}",
            json_string(&graph.name),
            revision.map_or_else(|| "null".to_owned(), |value| value.to_string()),
            graph.nodes.len(),
            graph.operators.len(),
            graph.edges.len()
        );
    } else {
        println!("built: {}", graph.name);
        println!("operators: {}", graph.operators.len());
        println!("edges: {}", graph.edges.len());
        match revision {
            Some(revision) => println!("revision: {revision}"),
            None => println!("revision: unavailable (graph does not plan)"),
        }
    }
}

fn run_graph(
    output: &CompileOutput,
    registry: &Registry,
    inputs: &[String],
    advance: Option<&str>,
    json: bool,
) -> Result<ExitCode, String> {
    let Some(graph) = output.graph.as_ref() else {
        return Ok(ExitCode::from(1));
    };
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

    for specification in inputs {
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
        if let Err(error) = emit_value(&mut exec, endpoint, value) {
            eprintln!("fugue run: cannot emit `{name}`: {error}");
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    }

    for schedule in &output.schedules {
        if let Err(error) =
            exec.schedule_input_value(&schedule.endpoint, schedule.value.clone(), schedule.at)
        {
            eprintln!(
                "fugue run: cannot schedule sequence `{}` at {}: {error}",
                schedule.sequence, schedule.at
            );
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    }

    let sequence_end = output.schedules.iter().map(|schedule| schedule.at).max();
    let advance = match advance {
        Some(advance) => {
            Some(parse_duration(advance).ok_or_else(|| format!("invalid --advance `{advance}`"))?)
        }
        None => sequence_end,
    };
    if let Some(delta) = advance {
        if let Err(error) = exec.advance_by(delta) {
            eprintln!("fugue run: cannot advance virtual time: {error}");
            render_runtime_diagnostics(&exec);
            return Ok(ExitCode::from(1));
        }
    }

    let failed = exec
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    if json && !failed {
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
        "fugue {}\n\nUsage:\n  fugue check FILE [--deny-warnings] [--registry demo]\n  fugue inspect FILE [--registry demo]\n  fugue build FILE [--json] [--registry demo]\n  fugue run FILE [--input NAME=VALUE]... [--advance DURATION] [--json]\n  fugue --version\n\nUse `-` for stdin; `--registry demo` selects the built-in demo registry.\n`--advance` accepts ns/us/ms/s; `run` prints all output values and effects.",
        env!("CARGO_PKG_VERSION")
    );
}
