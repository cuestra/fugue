//! `fugue` command-line frontend.
//!
//! The CLI is intentionally a thin wrapper around `fugue-compiler`: it parses,
//! resolves, lowers and validates source, then renders diagnostics or a stable
//! graph summary. It does not implement a live editor or deployment control.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use fugue_compiler::{CompileDiagnostic, CompileOutput, SourceMap, compile_file};
use fugue_ir::Severity;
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
        "fugue {}\n\nUsage:\n  fugue check FILE [--deny-warnings] [--registry demo]\n  fugue inspect FILE [--registry demo]\n  fugue build FILE [--json] [--registry demo]\n  fugue --version\n\nUse `-` for stdin; `--registry demo` selects the built-in demo registry.",
        env!("CARGO_PKG_VERSION")
    );
}
