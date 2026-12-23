//! `fugue test`: pure Bool tests and timed virtual behavioural tests.

use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;

use fugue_lang_core::compiler::ast::{BinaryOp, Expr, Item, Literal, TestBody, TestDecl, TestStmt};
use fugue_lang_core::compiler::pure::{EvalLimits, FunctionEnv, PureType, PureValue};
use fugue_lang_core::compiler::{
    CompileOutput, SourceMap, Span, compile_file_with_packages, parse,
};
use fugue_lang_core::ir::{Duration, Endpoint, Graph, Tag, Value, element_schema};
use fugue_lang_core::runtime::{EffectRecord, TraceCause};
use fugue_lang_core::sdk::Registry;
use serde_json::json;

use crate::host::packages::{self, PackageOptions};
use crate::host::session::SimulationSession;
use crate::host::{modules, read_source};

struct TestReport {
    name: String,
    kind: &'static str,
    passed: bool,
    file: String,
    span_start: usize,
    span_end: usize,
    line: u32,
    column: u32,
    message: Option<String>,
    trace_excerpt: Vec<String>,
}

impl TestReport {
    fn json(&self) -> serde_json::Value {
        json!({
            "name": self.name,
            "kind": self.kind,
            "status": if self.passed { "passed" } else { "failed" },
            "file": self.file,
            "line": self.line,
            "column": self.column,
            "span": {
                "start": self.span_start,
                "end": self.span_end,
            },
            "message": self.message,
            "trace_excerpt": self.trace_excerpt,
        })
    }
}

struct VirtualFailure {
    span: Option<Span>,
    message: String,
    trace_excerpt: Vec<String>,
}

impl VirtualFailure {
    fn at(span: Span, message: impl Into<String>) -> Self {
        Self {
            span: Some(span),
            message: message.into(),
            trace_excerpt: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Observation {
    time: Duration,
    tag: Option<Tag>,
    values: BTreeMap<Endpoint, Value>,
}

impl Observation {
    fn label(&self) -> String {
        match &self.tag {
            Some(tag) => format!("{} ({tag})", self.time),
            None => format!("{}", self.time),
        }
    }
}

enum PredicateOutcome {
    Satisfied,
    False { detail: Option<String> },
    Missing { endpoints: Vec<Endpoint> },
}

pub(crate) fn run(args: &[String], registry: &Registry) -> Result<ExitCode, String> {
    let mut filter = None;
    let mut json_output = false;
    let mut files = Vec::new();
    let mut options = PackageOptions::default();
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
            "--json" => json_output = true,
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
    let mut reports = Vec::new();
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
                let location = SourceMap::new(&file, &source).location(error.span.start);
                reports.push(TestReport {
                    name: "<parse>".to_owned(),
                    kind: "source",
                    passed: false,
                    file: file.clone(),
                    span_start: error.span.start,
                    span_end: error.span.end,
                    line: location.line,
                    column: location.column,
                    message: Some(format!("error[{}]: {}", error.code, error.message)),
                    trace_excerpt: Vec::new(),
                });
                continue;
            }
        };
        let mut packages = packages::load_with_modules(&file, &options, &modules(registry))?;
        let selected: Vec<&TestDecl> = parsed
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Test(test) if filter.as_ref().is_none_or(|f| test.name.contains(f)) => {
                    Some(test)
                }
                _ => None,
            })
            .collect();
        let needs_virtual = selected
            .iter()
            .any(|test| matches!(test.body, TestBody::Virtual(_)));
        let compiled = if needs_virtual {
            Some(compile_file_with_packages(
                "fugue",
                file.clone(),
                &source,
                registry,
                &packages,
            ))
        } else {
            None
        };
        packages
            .register_source_package("__program", &source)
            .map_err(|e| e.message)?;
        let mut env = FunctionEnv::new(&packages);
        for function in registry.pure_functions() {
            env.add_native(function.clone());
        }
        let source_map = SourceMap::new(file.clone(), &source);

        for test in selected {
            let location = source_map.location(test.span.start);
            match &test.body {
                TestBody::Pure(body) => {
                    let empty: BTreeMap<String, PureType> = BTreeMap::new();
                    let no_values: BTreeMap<String, PureValue> = BTreeMap::new();
                    let checked = match env.check_expression(
                        "__program",
                        &test.name,
                        empty.clone(),
                        body,
                        Some(&PureType::Bool),
                    ) {
                        Ok(checked) => checked,
                        Err(error) => {
                            let span = error.span.unwrap_or(test.span);
                            let location = source_map.location(span.start);
                            let message = format!("error[{}]: {}", error.code, error.message);
                            eprintln!(
                                "test `{}` error[{}]: {} at {}:{}:{}",
                                test.name,
                                error.code,
                                error.message,
                                file,
                                location.line,
                                location.column
                            );
                            failed += 1;
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "pure",
                                passed: false,
                                file: file.clone(),
                                span_start: span.start,
                                span_end: span.end,
                                line: location.line,
                                column: location.column,
                                message: Some(message),
                                trace_excerpt: Vec::new(),
                            });
                            continue;
                        }
                    };
                    let outcome = env.eval_expression(&checked, &no_values, &EvalLimits::default());
                    match outcome {
                        Ok(PureValue::Bool(true)) => {
                            passed += 1;
                            if !json_output {
                                println!("test {} ... ok", test.name);
                            }
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "pure",
                                passed: true,
                                file: file.clone(),
                                span_start: test.span.start,
                                span_end: test.span.end,
                                line: location.line,
                                column: location.column,
                                message: None,
                                trace_excerpt: Vec::new(),
                            });
                        }
                        Ok(PureValue::Bool(false)) => {
                            eprintln!(
                                "test `{}` FAILED at {}:{}:{}",
                                test.name, file, location.line, location.column
                            );
                            failed += 1;
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "pure",
                                passed: false,
                                file: file.clone(),
                                span_start: test.span.start,
                                span_end: test.span.end,
                                line: location.line,
                                column: location.column,
                                message: Some("assertion returned false".to_owned()),
                                trace_excerpt: Vec::new(),
                            });
                        }
                        Ok(_) => {
                            eprintln!("test `{}` FAILED: expected Bool", test.name);
                            failed += 1;
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "pure",
                                passed: false,
                                file: file.clone(),
                                span_start: test.span.start,
                                span_end: test.span.end,
                                line: location.line,
                                column: location.column,
                                message: Some("expected Bool".to_owned()),
                                trace_excerpt: Vec::new(),
                            });
                        }
                        Err(error) => {
                            let span = error.span.unwrap_or(test.span);
                            let location = source_map.location(span.start);
                            let message = format!("error[{}]: {}", error.code, error.message);
                            eprintln!(
                                "test `{}` error[{}]: {} at {}:{}:{}",
                                test.name,
                                error.code,
                                error.message,
                                file,
                                location.line,
                                location.column
                            );
                            failed += 1;
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "pure",
                                passed: false,
                                file: file.clone(),
                                span_start: span.start,
                                span_end: span.end,
                                line: location.line,
                                column: location.column,
                                message: Some(message),
                                trace_excerpt: Vec::new(),
                            });
                        }
                    }
                }
                TestBody::Virtual(statements) => {
                    let output = compiled
                        .as_ref()
                        .expect("virtual tests compile the source before running");
                    if output.has_errors() {
                        let details = output
                            .diagnostics
                            .iter()
                            .filter(|diagnostic| {
                                diagnostic.severity == fugue_lang_core::ir::Severity::Error
                            })
                            .map(|diagnostic| {
                                let location = diagnostic
                                    .span
                                    .map(|span| output.source_map.location(span.start));
                                match location {
                                    Some(location) => format!(
                                        "error[{}]: {} at {}:{}:{}",
                                        diagnostic.code,
                                        diagnostic.message,
                                        file,
                                        location.line,
                                        location.column
                                    ),
                                    None => {
                                        format!(
                                            "error[{}]: {}",
                                            diagnostic.code, diagnostic.message
                                        )
                                    }
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("; ");
                        let message = format!("source did not compile: {details}");
                        failed += 1;
                        print_virtual_failure(
                            &test.name,
                            &file,
                            location.line,
                            location.column,
                            &message,
                            &[],
                        );
                        reports.push(TestReport {
                            name: test.name.clone(),
                            kind: "virtual",
                            passed: false,
                            file: file.clone(),
                            span_start: test.span.start,
                            span_end: test.span.end,
                            line: location.line,
                            column: location.column,
                            message: Some(message),
                            trace_excerpt: Vec::new(),
                        });
                        continue;
                    }
                    match run_virtual_test(test, statements, output, registry, &mut env, &source) {
                        Ok(()) => {
                            passed += 1;
                            if !json_output {
                                println!("test {} ... ok", test.name);
                            }
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "virtual",
                                passed: true,
                                file: file.clone(),
                                span_start: test.span.start,
                                span_end: test.span.end,
                                line: location.line,
                                column: location.column,
                                message: None,
                                trace_excerpt: Vec::new(),
                            });
                        }
                        Err(failure) => {
                            let span = failure.span.unwrap_or(test.span);
                            let location = source_map.location(span.start);
                            failed += 1;
                            print_virtual_failure(
                                &test.name,
                                &file,
                                location.line,
                                location.column,
                                &failure.message,
                                &failure.trace_excerpt,
                            );
                            reports.push(TestReport {
                                name: test.name.clone(),
                                kind: "virtual",
                                passed: false,
                                file: file.clone(),
                                span_start: span.start,
                                span_end: span.end,
                                line: location.line,
                                column: location.column,
                                message: Some(failure.message),
                                trace_excerpt: failure.trace_excerpt,
                            });
                        }
                    }
                }
            }
        }
    }

    if json_output {
        let tests = reports.iter().map(TestReport::json).collect::<Vec<_>>();
        println!(
            "{}",
            json!({
                "passed": passed,
                "failed": failed,
                "tests": tests,
            })
        );
    } else {
        println!("{} passed, {} failed", passed, failed);
    }
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn print_virtual_failure(
    name: &str,
    file: &str,
    line: u32,
    column: u32,
    message: &str,
    trace_excerpt: &[String],
) {
    eprintln!(
        "test `{}` FAILED at {}:{}:{}: {}",
        name, file, line, column, message
    );
    if !trace_excerpt.is_empty() {
        eprintln!("trace excerpt:");
        for line in trace_excerpt {
            eprintln!("  {line}");
        }
    }
}

fn run_virtual_test(
    test: &TestDecl,
    statements: &[TestStmt],
    output: &CompileOutput,
    registry: &Registry,
    env: &mut FunctionEnv,
    source: &str,
) -> Result<(), VirtualFailure> {
    let graph = output.graph.as_ref().ok_or_else(|| VirtualFailure {
        span: Some(test.span),
        message: "compiled output has no graph".to_owned(),
        trace_excerpt: Vec::new(),
    })?;
    let capabilities = graph
        .operators
        .iter()
        .flat_map(|operator| operator.capabilities.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut session =
        SimulationSession::from_output(output, registry, &capabilities).map_err(|error| {
            VirtualFailure {
                span: Some(test.span),
                message: format!("cannot prepare simulation: {error}"),
                trace_excerpt: Vec::new(),
            }
        })?;
    session.start().map_err(|error| VirtualFailure {
        span: Some(test.span),
        message: format!("cannot start simulation: {error}"),
        trace_excerpt: Vec::new(),
    })?;
    let mut effects = Vec::new();
    collect_effects(&mut session, &mut effects);

    for statement in statements {
        if let Err(mut failure) =
            execute_statement(env, &mut session, graph, &mut effects, statement, source)
        {
            if failure.trace_excerpt.is_empty() {
                failure.trace_excerpt = trace_excerpt(&session, &effects);
            }
            return Err(failure);
        }
    }
    if let Some(diagnostic) = session
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.severity == fugue_lang_core::ir::Severity::Error)
    {
        return Err(VirtualFailure {
            span: Some(test.span),
            message: format!("runtime diagnostic: {diagnostic}"),
            trace_excerpt: trace_excerpt(&session, &effects),
        });
    }
    Ok(())
}

fn execute_statement(
    env: &mut FunctionEnv,
    session: &mut SimulationSession,
    graph: &Graph,
    effects: &mut Vec<EffectRecord>,
    statement: &TestStmt,
    source: &str,
) -> Result<(), VirtualFailure> {
    match statement {
        TestStmt::Emit { name, value, span } => {
            let value = match value {
                Some(expression) => {
                    let endpoint = session.resolve_input(name).map_err(|error| {
                        VirtualFailure::at(*span, format!("emit `{name}`: {error}"))
                    })?;
                    let schema = graph
                        .port(&endpoint)
                        .map(|port| port.schema.clone())
                        .ok_or_else(|| {
                            VirtualFailure::at(*span, format!("input `{name}` has no port schema"))
                        })?;
                    let expected =
                        schema_to_pure_type(element_schema(&schema)).map_err(|message| {
                            VirtualFailure::at(*span, format!("emit `{name}`: {message}"))
                        })?;
                    let values = session.committed_values();
                    let mut context =
                        RewriteContext::new(graph, &values, session.now().to_string(), false);
                    let rewritten = context
                        .rewrite_expr(expression)
                        .map_err(|message| VirtualFailure::at(*span, message))?;
                    let pure = eval_checked(
                        env,
                        "emit",
                        &context.locals,
                        &context.values,
                        &rewritten,
                        Some(&expected),
                    )
                    .map_err(|message| {
                        VirtualFailure::at(*span, format!("emit `{name}`: {message}"))
                    })?;
                    pure_to_value(&pure).map_err(|message| {
                        VirtualFailure::at(*span, format!("emit `{name}`: {message}"))
                    })?
                }
                None => Value::Unit,
            };
            session
                .inject_input(name, value)
                .map_err(|error| VirtualFailure::at(*span, format!("emit `{name}`: {error}")))?;
            collect_effects(session, effects);
            Ok(())
        }
        TestStmt::Advance { duration, span } => {
            let duration =
                duration_literal(duration).map_err(|message| VirtualFailure::at(*span, message))?;
            session.advance_by(duration).map_err(|error| {
                VirtualFailure::at(*span, format!("cannot advance {duration}: {error}"))
            })?;
            collect_effects(session, effects);
            Ok(())
        }
        TestStmt::Assert { condition, span } => {
            let values = session.committed_values();
            let mut context = RewriteContext::new(graph, &values, session.now().to_string(), false);
            let rewritten = context
                .rewrite_expr(condition)
                .map_err(|message| VirtualFailure::at(*span, message))?;
            let checked = env
                .check_expression(
                    "__program",
                    "assert",
                    context.locals.clone(),
                    &rewritten,
                    Some(&PureType::Bool),
                )
                .map_err(|error| {
                    VirtualFailure::at(*span, format!("error[{}]: {}", error.code, error.message))
                })?;
            let value = env
                .eval_expression(&checked, &context.values, &EvalLimits::default())
                .map_err(|error| {
                    VirtualFailure::at(*span, format!("error[{}]: {}", error.code, error.message))
                })?;
            let passed = match value {
                PureValue::Bool(value) => value,
                other => {
                    return Err(VirtualFailure::at(
                        *span,
                        format!(
                            "assertion expression must be Bool, found {}",
                            other.value_type().name()
                        ),
                    ));
                }
            };
            if passed {
                return Ok(());
            }
            let detail = describe_assert_failure(env, &rewritten, &context.locals, &context.values)
                .map_err(|message| VirtualFailure::at(*span, message))?;
            let text = source_text(source, *span);
            let mut message = format!("assertion failed at {}: `{text}`", session.now());
            if let Some(detail) = detail {
                message.push_str(&format!(" ({detail})"));
            }
            Err(VirtualFailure::at(*span, message))
        }
        TestStmt::AssertEffectsCount {
            comparison,
            expected,
            span,
        } => {
            let empty_types = BTreeMap::new();
            let empty_values = BTreeMap::new();
            let expected_value = eval_checked(
                env,
                "effects count",
                &empty_types,
                &empty_values,
                expected,
                Some(&PureType::I64),
            )
            .map_err(|message| VirtualFailure::at(*span, message))?;
            let expected = match expected_value {
                PureValue::I64(value) => value,
                other => {
                    return Err(VirtualFailure::at(
                        *span,
                        format!(
                            "effects count expects I64, found {}",
                            other.value_type().name()
                        ),
                    ));
                }
            };
            let actual = i64::try_from(effects.len()).unwrap_or(i64::MAX);
            if compare_i64(*comparison, actual, expected) {
                return Ok(());
            }
            Err(VirtualFailure::at(
                *span,
                format!(
                    "effects count expected {} {}, actual {}",
                    op_text(*comparison),
                    expected,
                    actual
                ),
            ))
        }
        TestStmt::AssertEffectsOrder { labels, span } => {
            let actual = effects
                .iter()
                .map(|effect| effect.label.as_str())
                .collect::<Vec<_>>();
            if actual == labels.iter().map(String::as_str).collect::<Vec<_>>() {
                return Ok(());
            }
            Err(VirtualFailure::at(
                *span,
                format!("effects order expected {:?}, actual {:?}", labels, actual),
            ))
        }
        TestStmt::AssertNoEffectsDuring { duration, span } => {
            let duration =
                duration_literal(duration).map_err(|message| VirtualFailure::at(*span, message))?;
            let start = session.now();
            let before = effects.len();
            session.advance_by(duration).map_err(|error| {
                VirtualFailure::at(*span, format!("cannot advance during interval: {error}"))
            })?;
            collect_effects(session, effects);
            let during = &effects[before..];
            if during.is_empty() {
                return Ok(());
            }
            let end = session.now();
            let details = during
                .iter()
                .map(|effect| format!("{} at {}", format_effect(effect), effect.tag))
                .collect::<Vec<_>>()
                .join("; ");
            Err(VirtualFailure::at(
                *span,
                format!(
                    "expected no effects during {duration} ({} to {}), saw {}: {details}",
                    start,
                    end,
                    during.len()
                ),
            ))
        }
        TestStmt::AssertEventuallyWithin {
            duration,
            condition,
            span,
        } => {
            let duration =
                duration_literal(duration).map_err(|message| VirtualFailure::at(*span, message))?;
            let observations = observe_interval(session, duration, *span)?;
            collect_effects(session, effects);
            let start = observations.first().map(|o| o.time).unwrap_or(duration);
            let end = observations.last().map(|o| o.time).unwrap_or(duration);
            let predicate = source_text(source, condition.span());
            let mut last = String::new();
            for observation in &observations {
                match evaluate_predicate(env, graph, observation, condition, *span)? {
                    PredicateOutcome::Satisfied => return Ok(()),
                    PredicateOutcome::False { detail } => {
                        last = format!("at {}", observation.label());
                        if let Some(detail) = detail {
                            last.push_str(&format!(" ({detail})"));
                        } else {
                            last.push_str(" (predicate was false)");
                        }
                    }
                    PredicateOutcome::Missing { endpoints } => {
                        last = format!(
                            "at {} (missing committed value for {})",
                            observation.label(),
                            missing_endpoints(&endpoints)
                        );
                    }
                }
            }
            Err(VirtualFailure::at(
                *span,
                format!(
                    "`eventually within {duration}` did not hold for `{predicate}` in {start}..={end}; last observation {last}"
                ),
            ))
        }
        TestStmt::AssertAlwaysFor {
            duration,
            condition,
            span,
        } => {
            let duration =
                duration_literal(duration).map_err(|message| VirtualFailure::at(*span, message))?;
            let observations = observe_interval(session, duration, *span)?;
            collect_effects(session, effects);
            let predicate = source_text(source, condition.span());
            for observation in &observations {
                match evaluate_predicate(env, graph, observation, condition, *span)? {
                    PredicateOutcome::Satisfied => {}
                    PredicateOutcome::False { detail } => {
                        let reason = detail.unwrap_or_else(|| "predicate was false".to_owned());
                        return Err(VirtualFailure::at(
                            *span,
                            format!(
                                "`always for {duration}` violated at {} for `{predicate}`: {reason}",
                                observation.label()
                            ),
                        ));
                    }
                    PredicateOutcome::Missing { endpoints } => {
                        return Err(VirtualFailure::at(
                            *span,
                            format!(
                                "`always for {duration}` violated at {} for `{predicate}`: missing committed value for {}",
                                observation.label(),
                                missing_endpoints(&endpoints)
                            ),
                        ));
                    }
                }
            }
            Ok(())
        }
    }
}

fn observe_interval(
    session: &mut SimulationSession,
    duration: Duration,
    span: Span,
) -> Result<Vec<Observation>, VirtualFailure> {
    let start = session.now();
    let history_start = session.committed_history().len();
    let mut state = session.committed_values();
    let mut observations = vec![Observation {
        time: start,
        tag: None,
        values: state.clone(),
    }];
    session.advance_by(duration).map_err(|error| {
        VirtualFailure::at(
            span,
            format!("cannot advance during temporal assertion: {error}"),
        )
    })?;
    let end = session.now();
    let mut current_tag: Option<Tag> = None;
    for record in &session.committed_history()[history_start..] {
        if current_tag.as_ref() != Some(&record.tag) {
            if let Some(tag) = current_tag.take() {
                observations.push(Observation {
                    time: Duration::from_nanos(tag.logical_ns),
                    tag: Some(tag),
                    values: state.clone(),
                });
            }
            current_tag = Some(record.tag);
        }
        state.insert(record.endpoint.clone(), record.value.clone());
    }
    if let Some(tag) = current_tag.take() {
        observations.push(Observation {
            time: Duration::from_nanos(tag.logical_ns),
            tag: Some(tag),
            values: state.clone(),
        });
    }
    if observations
        .last()
        .is_none_or(|observation| observation.time != end)
    {
        observations.push(Observation {
            time: end,
            tag: None,
            values: state,
        });
    }
    Ok(observations)
}

fn evaluate_predicate(
    env: &mut FunctionEnv,
    graph: &Graph,
    observation: &Observation,
    condition: &Expr,
    span: Span,
) -> Result<PredicateOutcome, VirtualFailure> {
    let mut context = RewriteContext::new(graph, &observation.values, observation.label(), true);
    let rewritten = context
        .rewrite_expr(condition)
        .map_err(|message| VirtualFailure::at(span, message))?;
    let checked = env
        .check_expression(
            "__program",
            "assert",
            context.locals.clone(),
            &rewritten,
            Some(&PureType::Bool),
        )
        .map_err(|error| {
            VirtualFailure::at(span, format!("error[{}]: {}", error.code, error.message))
        })?;
    if !context.missing.is_empty() {
        context.missing.sort();
        context.missing.dedup();
        return Ok(PredicateOutcome::Missing {
            endpoints: context.missing,
        });
    }
    let value = env
        .eval_expression(&checked, &context.values, &EvalLimits::default())
        .map_err(|error| {
            VirtualFailure::at(span, format!("error[{}]: {}", error.code, error.message))
        })?;
    let passed = match value {
        PureValue::Bool(value) => value,
        other => {
            return Err(VirtualFailure::at(
                span,
                format!(
                    "assertion expression must be Bool, found {}",
                    other.value_type().name()
                ),
            ));
        }
    };
    if passed {
        return Ok(PredicateOutcome::Satisfied);
    }
    let detail = describe_assert_failure(env, &rewritten, &context.locals, &context.values)
        .map_err(|message| VirtualFailure::at(span, message))?;
    Ok(PredicateOutcome::False { detail })
}

fn missing_endpoints(endpoints: &[Endpoint]) -> String {
    endpoints
        .iter()
        .map(|endpoint| format!("port `{endpoint}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn collect_effects(session: &mut SimulationSession, effects: &mut Vec<EffectRecord>) {
    effects.extend(session.drain_effects());
}

struct RewriteContext<'a> {
    graph: &'a Graph,
    values_at: &'a BTreeMap<Endpoint, Value>,
    now: String,
    allow_missing: bool,
    missing: Vec<Endpoint>,
    locals: BTreeMap<String, PureType>,
    values: BTreeMap<String, PureValue>,
    next: usize,
}

impl<'a> RewriteContext<'a> {
    fn new(
        graph: &'a Graph,
        values_at: &'a BTreeMap<Endpoint, Value>,
        now: impl Into<String>,
        allow_missing: bool,
    ) -> Self {
        Self {
            graph,
            values_at,
            now: now.into(),
            allow_missing,
            missing: Vec::new(),
            locals: BTreeMap::new(),
            values: BTreeMap::new(),
            next: 0,
        }
    }

    fn rewrite_expr(&mut self, expr: &Expr) -> Result<Expr, String> {
        match expr {
            Expr::Path { segments, span, .. } => {
                let name = segments.join(".");
                let endpoint = resolve_output_endpoint(self.graph, &name)?;
                let schema = self
                    .graph
                    .port(&endpoint)
                    .map(|port| port.schema.clone())
                    .ok_or_else(|| format!("port `{endpoint}` has no schema"))?;
                let pure_type = schema_to_pure_type(element_schema(&schema))?;
                let committed = self.values_at.get(&endpoint).cloned();
                let pure_value = match committed {
                    Some(value) => value_to_pure(&value)
                        .ok_or_else(|| format!("port `{endpoint}` value is not a scalar"))?,
                    None if self.allow_missing => {
                        self.missing.push(endpoint.clone());
                        default_pure_value(&pure_type)
                    }
                    None => {
                        return Err(format!(
                            "port `{endpoint}` has no committed value at {}",
                            self.now
                        ));
                    }
                };
                let local = format!("__fugue_port_{}", self.next);
                self.next += 1;
                self.locals.insert(local.clone(), pure_type);
                self.values.insert(local.clone(), pure_value);
                Ok(Expr::Path {
                    segments: vec![local],
                    qualified: false,
                    span: *span,
                })
            }
            Expr::Literal { .. } => Ok(expr.clone()),
            Expr::Call { callee, args, span } => {
                let callee = match callee.as_ref() {
                    Expr::Path { .. } => callee.clone(),
                    other => Box::new(self.rewrite_expr(other)?),
                };
                let mut rewritten_args = Vec::with_capacity(args.len());
                for arg in args {
                    let mut arg = arg.clone();
                    arg.value = self.rewrite_expr(&arg.value)?;
                    rewritten_args.push(arg);
                }
                Ok(Expr::Call {
                    callee,
                    args: rewritten_args,
                    span: *span,
                })
            }
            Expr::Unary { op, value, span } => Ok(Expr::Unary {
                op: *op,
                value: Box::new(self.rewrite_expr(value)?),
                span: *span,
            }),
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => Ok(Expr::Binary {
                op: *op,
                left: Box::new(self.rewrite_expr(left)?),
                right: Box::new(self.rewrite_expr(right)?),
                span: *span,
            }),
            Expr::Tuple { values, span } => Ok(Expr::Tuple {
                values: values
                    .iter()
                    .map(|value| self.rewrite_expr(value))
                    .collect::<Result<Vec<_>, _>>()?,
                span: *span,
            }),
            Expr::List { values, span } => Ok(Expr::List {
                values: values
                    .iter()
                    .map(|value| self.rewrite_expr(value))
                    .collect::<Result<Vec<_>, _>>()?,
                span: *span,
            }),
            Expr::Construct { path, fields, span } => Ok(Expr::Construct {
                path: path.clone(),
                fields: fields
                    .iter()
                    .map(|field| {
                        Ok(fugue_lang_core::compiler::ast::ConstructField {
                            name: field.name.clone(),
                            value: self.rewrite_expr(&field.value)?,
                            span: field.span,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
                span: *span,
            }),
            Expr::Action { span, .. } => Err(format!(
                "action expressions are not supported in assertions at byte {}",
                span.start
            )),
            Expr::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => Ok(Expr::If {
                condition: Box::new(self.rewrite_expr(condition)?),
                then_branch: Box::new(self.rewrite_expr(then_branch)?),
                else_branch: Box::new(self.rewrite_expr(else_branch)?),
                span: *span,
            }),
            Expr::Match {
                scrutinee,
                arms,
                span,
            } => Ok(Expr::Match {
                scrutinee: Box::new(self.rewrite_expr(scrutinee)?),
                arms: arms
                    .iter()
                    .map(|arm| {
                        Ok(fugue_lang_core::compiler::ast::MatchArm {
                            pattern: arm.pattern.clone(),
                            body: self.rewrite_expr(&arm.body)?,
                            span: arm.span,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
                span: *span,
            }),
            Expr::Block {
                bindings,
                result,
                span,
            } => Ok(Expr::Block {
                bindings: bindings
                    .iter()
                    .map(|binding| {
                        Ok(fugue_lang_core::compiler::ast::LocalBinding {
                            name: binding.name.clone(),
                            ty: binding.ty.clone(),
                            value: self.rewrite_expr(&binding.value)?,
                            span: binding.span,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
                result: Box::new(self.rewrite_expr(result)?),
                span: *span,
            }),
        }
    }
}

fn resolve_output_endpoint(graph: &Graph, name: &str) -> Result<Endpoint, String> {
    let endpoints = graph
        .operators
        .iter()
        .flat_map(|operator| {
            operator
                .outputs()
                .map(move |port| Endpoint::new(operator.id.clone(), &port.name))
        })
        .collect::<Vec<_>>();
    let exact = endpoints
        .iter()
        .filter(|endpoint| endpoint.to_string() == name)
        .cloned()
        .collect::<Vec<_>>();
    if exact.len() == 1 {
        return Ok(exact[0].clone());
    }
    let operators = graph
        .operators
        .iter()
        .filter(|operator| operator.id.as_str() == name)
        .collect::<Vec<_>>();
    if operators.len() == 1 {
        let operator = operators[0];
        let outputs = operator
            .outputs()
            .map(|port| Endpoint::new(operator.id.clone(), &port.name))
            .collect::<Vec<_>>();
        if outputs.len() == 1 {
            return Ok(outputs[0].clone());
        }
        if let Some(output) = outputs.iter().find(|endpoint| endpoint.port == "out") {
            return Ok(output.clone());
        }
        return Err(format!(
            "operator `{name}` has several outputs ({}); use `<operator>.<port>`",
            outputs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Err(format!(
        "unknown output port `{name}`; available outputs are {}",
        endpoints
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

fn schema_to_pure_type(schema: &fugue_lang_core::ir::TypeSchema) -> Result<PureType, String> {
    match schema {
        fugue_lang_core::ir::TypeSchema::Unit => Ok(PureType::Unit),
        fugue_lang_core::ir::TypeSchema::Bool => Ok(PureType::Bool),
        fugue_lang_core::ir::TypeSchema::I64 => Ok(PureType::I64),
        fugue_lang_core::ir::TypeSchema::F64 => Ok(PureType::F64),
        fugue_lang_core::ir::TypeSchema::String => Ok(PureType::String),
        fugue_lang_core::ir::TypeSchema::Duration => Ok(PureType::Duration),
        other => Err(format!(
            "port type `{other}` is not supported in test expressions"
        )),
    }
}

fn default_pure_value(ty: &PureType) -> PureValue {
    match ty {
        PureType::Unit => PureValue::Unit,
        PureType::Bool => PureValue::Bool(false),
        PureType::I64 => PureValue::I64(0),
        PureType::F64 => PureValue::F64(0.0),
        PureType::String => PureValue::String(String::new()),
        PureType::Duration => PureValue::Duration(Duration::from_nanos(0)),
        _ => PureValue::Unit,
    }
}

fn value_to_pure(value: &Value) -> Option<PureValue> {
    match value {
        Value::Unit => Some(PureValue::Unit),
        Value::Bool(value) => Some(PureValue::Bool(*value)),
        Value::I64(value) => Some(PureValue::I64(*value)),
        Value::F64(value) => Some(PureValue::F64(*value)),
        Value::String(value) => Some(PureValue::String(value.clone())),
        Value::Duration(value) => Some(PureValue::Duration(*value)),
    }
}

fn pure_to_value(value: &PureValue) -> Result<Value, String> {
    match value {
        PureValue::Unit => Ok(Value::Unit),
        PureValue::Bool(value) => Ok(Value::Bool(*value)),
        PureValue::I64(value) => Ok(Value::I64(*value)),
        PureValue::F64(value) => Ok(Value::F64(*value)),
        PureValue::String(value) => Ok(Value::String(value.clone())),
        PureValue::Duration(value) => Ok(Value::Duration(*value)),
        other => Err(format!(
            "value type {} is not supported in timed tests",
            other.value_type().name()
        )),
    }
}

fn eval_checked(
    env: &mut FunctionEnv,
    label: &str,
    locals: &BTreeMap<String, PureType>,
    values: &BTreeMap<String, PureValue>,
    expr: &Expr,
    expected: Option<&PureType>,
) -> Result<PureValue, String> {
    let checked = env
        .check_expression("__program", label, locals.clone(), expr, expected)
        .map_err(|error| format!("error[{}]: {}", error.code, error.message))?;
    env.eval_expression(&checked, values, &EvalLimits::default())
        .map_err(|error| format!("error[{}]: {}", error.code, error.message))
}

fn describe_assert_failure(
    env: &mut FunctionEnv,
    expr: &Expr,
    locals: &BTreeMap<String, PureType>,
    values: &BTreeMap<String, PureValue>,
) -> Result<Option<String>, String> {
    let Expr::Binary {
        op, left, right, ..
    } = expr
    else {
        return Ok(None);
    };
    if !matches!(
        op,
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
    ) {
        return Ok(None);
    }
    let left_value = eval_checked(env, "assert", locals, values, left, None)?;
    let right_value = eval_checked(env, "assert", locals, values, right, None)?;
    Ok(Some(format!(
        "left {} {} right {}",
        format_pure(&left_value),
        op_text(*op),
        format_pure(&right_value)
    )))
}

fn format_pure(value: &PureValue) -> String {
    match value {
        PureValue::Unit => "()".to_owned(),
        PureValue::Bool(value) => value.to_string(),
        PureValue::I64(value) => value.to_string(),
        PureValue::F64(value) => value.to_string(),
        PureValue::String(value) => format!("{value:?}"),
        PureValue::Duration(value) => value.to_string(),
        other => format!("{other:?}"),
    }
}

fn duration_literal(expr: &Expr) -> Result<Duration, String> {
    let Expr::Literal {
        value: Literal::Number {
            value,
            unit: Some(unit),
        },
        ..
    } = expr
    else {
        return Err("expected a duration literal such as `500ms` or `5s`".to_owned());
    };
    let factor = match unit.as_str() {
        "ns" => 1.0,
        "us" => 1_000.0,
        "ms" => 1_000_000.0,
        "s" => 1_000_000_000.0,
        other => {
            return Err(format!(
                "unsupported duration unit `{other}`; use `ns`, `us`, `ms` or `s`"
            ));
        }
    };
    if !value.is_finite() || *value < 0.0 {
        return Err("duration must be finite and non-negative".to_owned());
    }
    let nanos = *value * factor;
    if nanos > i64::MAX as f64 {
        return Err("duration is too large".to_owned());
    }
    Ok(Duration::from_nanos(nanos.round() as i64))
}

fn compare_i64(op: BinaryOp, actual: i64, expected: i64) -> bool {
    match op {
        BinaryOp::Eq => actual == expected,
        BinaryOp::Ne => actual != expected,
        BinaryOp::Lt => actual < expected,
        BinaryOp::Le => actual <= expected,
        BinaryOp::Gt => actual > expected,
        BinaryOp::Ge => actual >= expected,
        _ => false,
    }
}

fn op_text(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
        BinaryOp::Pipe => "|>",
    }
}

fn source_text(source: &str, span: Span) -> String {
    source
        .get(span.start..span.end)
        .unwrap_or("")
        .trim()
        .trim_end_matches(';')
        .to_owned()
}

fn duration_label(duration: Duration) -> String {
    duration.to_string()
}

fn format_effect(effect: &EffectRecord) -> String {
    let payload = effect
        .payload
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(" ");
    if payload.is_empty() {
        format!("{} [{}]", effect.operator, effect.label)
    } else {
        format!("{} [{}] {payload}", effect.operator, effect.label)
    }
}

fn format_cause(cause: &TraceCause) -> String {
    match cause {
        TraceCause::External { endpoint, value } => format!("external {endpoint}={value}"),
        TraceCause::Tick { clock } => format!("tick {clock}"),
        TraceCause::Action { scope, actions } => {
            let targets = actions
                .iter()
                .map(|action| action.target.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            match scope {
                Some(scope) => format!("action scope={scope} [{targets}]"),
                None => format!("action [{targets}]"),
            }
        }
        TraceCause::Wakeup { operator } => format!("wakeup {operator}"),
    }
}

fn trace_excerpt(session: &SimulationSession, effects: &[EffectRecord]) -> Vec<String> {
    let mut lines = vec![format!(
        "now={} commits={} effects={}",
        duration_label(session.now()),
        session.commits().len(),
        effects.len()
    )];
    if let Some(trace) = session.trace() {
        let start = trace.events.len().saturating_sub(8);
        if start > 0 {
            lines.push(format!("... {start} earlier trace events omitted"));
        }
        for event in &trace.events[start..] {
            lines.push(format!("{} {}", event.tag, format_cause(&event.cause)));
        }
    } else {
        lines.push("trace recording not started".to_owned());
    }
    let start = effects.len().saturating_sub(8);
    if start > 0 {
        lines.push(format!("... {start} earlier effects omitted"));
    }
    for effect in &effects[start..] {
        lines.push(format!("{} effect {}", effect.tag, format_effect(effect)));
    }
    for diagnostic in session.diagnostics() {
        if diagnostic.severity == fugue_lang_core::ir::Severity::Error {
            lines.push(format!("diagnostic {diagnostic}"));
        }
    }
    lines
}
