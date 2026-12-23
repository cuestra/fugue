//! Source metadata populated by the compiler and package source file mapping.

use fugue_lang_core::compiler::{PackageRegistry, compile_file_with_packages};
use fugue_lang_core::ir::SourceSpan;
use fugue_lang_core::sdk::Registry;

fn registry() -> Registry {
    let mut registry = Registry::new();
    fugue_lang_core::spatial::register_math_operators(&mut registry).unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |value| value * 2.0)
        .unwrap();
    registry
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
}

fn assert_line_contains(source: &str, span: &SourceSpan, needle: &str) {
    assert_eq!(span.file, "show.fugue");
    assert!(span.line >= 1 && span.column >= 1, "{span:?}");
    assert!(
        (span.end_line > span.line)
            || (span.end_line == span.line && span.end_column >= span.column),
        "{span:?}"
    );
    let line = source
        .lines()
        .nth(span.line.saturating_sub(1) as usize)
        .unwrap_or("");
    assert!(line.contains(needle), "line `{line}` for {span:?}");
}

#[test]
fn compiler_populates_source_metadata_for_all_lowered_items() {
    let source = r#"node foh;
clock show = monotonic(period: 20ms);
asset track: Audio = "tone.wav";
signal level: Signal<F64> = 0.0;
event go: Event<Unit> = host::event();
let doubled = test.mul2(level);
let summed = test.add(doubled, 1.0);
on go {
    level.emit(1.0);
}
module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
    on tick {
        count.emit(1.0);
    }
}
let counter = Counter {
    tick: go;
};
let out = test.mul2(counter.result);
record Boxed { value: F64; }
structure box: Boxed = Boxed { value: 2.0; };
"#;
    let output = compile_file_with_packages(
        "fixture",
        "show.fugue",
        source,
        &registry(),
        &PackageRegistry::stdlib(),
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.as_ref().expect("graph compiled");

    let level = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "level")
        .expect("level operator");
    let level_span = level.source.as_ref().expect("signal source");
    assert_line_contains(source, level_span, "signal level");

    let go = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "go")
        .expect("go operator");
    assert_line_contains(source, go.source.as_ref().unwrap(), "event go");

    let doubled = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "doubled")
        .expect("doubled operator");
    assert_line_contains(source, doubled.source.as_ref().unwrap(), "test.mul2");

    let summed = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "summed")
        .expect("summed operator");
    assert_line_contains(source, summed.source.as_ref().unwrap(), "test.add");

    let state_operator = graph
        .operators
        .iter()
        .find(|operator| {
            operator.kind == "fugue.core.source" && operator.id.as_str().contains("count")
        })
        .expect("state operator");
    assert_line_contains(
        source,
        state_operator.source.as_ref().unwrap(),
        "state count",
    );

    assert!(
        graph
            .operators
            .iter()
            .all(|operator| operator.source.is_some())
    );
    assert!(
        graph
            .edges
            .iter()
            .all(|edge| graph.source_of_edge(&edge.id).is_some())
    );
    assert!(
        graph
            .handlers
            .iter()
            .all(|handler| graph.source_of_handler(&handler.id).is_some())
    );
    assert!(
        graph
            .structures
            .iter()
            .all(|structure| graph.source_of_structure(&structure.id).is_some())
    );
    assert!(
        graph
            .clocks
            .iter()
            .all(|clock| graph.source_of_clock(&clock.id).is_some())
    );
    assert!(
        graph
            .states
            .iter()
            .all(|state| graph.source_of_state(&state.id).is_some())
    );

    let handler = &graph.handlers[0];
    assert_line_contains(
        source,
        graph.source_of_handler(&handler.id).unwrap(),
        "on go",
    );
    let structure = &graph.structures[0];
    assert_line_contains(
        source,
        graph.source_of_structure(&structure.id).unwrap(),
        "structure box",
    );
    let clock = graph.source_of_clock(&graph.clocks[0].id).unwrap();
    assert_line_contains(source, clock, "clock show");
    assert!(
        output
            .assets
            .iter()
            .all(|asset| asset.source.as_ref().is_some()),
        "{:?}",
        output.assets
    );
    assert_line_contains(
        source,
        output.assets[0].source.as_ref().unwrap(),
        "asset track",
    );
}

#[test]
fn package_module_sources_resolve_to_package_file_ranges() {
    let package_source = r#"module Gain {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- test.mul2(value);
}
"#;
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package_files(
            "guest",
            &[("guest/gain.fugue".to_owned(), package_source.to_owned())],
        )
        .unwrap();
    let source = r#"import guest;
signal level: Signal<F64> = 1.0;
let gain = guest::Gain { value: level; };
"#;
    let output =
        compile_file_with_packages("fixture", "show.fugue", source, &registry(), &packages);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.as_ref().expect("graph compiled");
    let from_package = graph
        .operators
        .iter()
        .filter_map(|operator| operator.source.as_ref())
        .filter(|span| span.file == "guest/gain.fugue")
        .collect::<Vec<_>>();
    assert!(!from_package.is_empty(), "{:?}", graph.operators);
    for span in from_package {
        assert_eq!(span.line, 4, "{span:?}");
        assert!(span.column >= 14, "{span:?}");
        assert_eq!(span.end_line, 4, "{span:?}");
        assert!(span.end_column > span.column, "{span:?}");
    }
    let main = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "level")
        .and_then(|operator| operator.source.as_ref())
        .expect("main source span");
    assert_eq!(main.file, "show.fugue");
    assert_eq!(main.line, 2);
}

#[test]
fn compiler_and_package_diagnostics_carry_source_locations() {
    let source = "signal level: Signal<F64> = 0.0;\nlet broken = missing.op(level);\n";
    let output = compile_file_with_packages(
        "fixture",
        "show.fugue",
        source,
        &registry(),
        &PackageRegistry::stdlib(),
    );
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "E_UNKNOWN_OPERATOR")
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    let location = diagnostic.location.as_ref().expect("compiler location");
    assert_eq!(location.file, "show.fugue");
    assert_eq!(location.line, 2);
    assert!(location.column >= 14, "{location:?}");
    assert_eq!(location.end_line, 2);
    assert!(location.end_column > location.column, "{location:?}");

    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package_files(
            "guest",
            &[(
                "guest/gain.fugue".to_owned(),
                "fn bad() -> F64 { \"no\" }\n".to_owned(),
            )],
        )
        .unwrap();
    let output = compile_file_with_packages(
        "fixture",
        "show.fugue",
        "import guest;\nnode foh;\n",
        &registry(),
        &packages,
    );
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "E_PURE_TYPE")
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    let location = diagnostic.location.as_ref().expect("package location");
    assert_eq!(location.file, "guest/gain.fugue");
    assert_eq!(location.line, 1);
}

#[test]
fn core_validation_diagnostics_resolve_sources_from_the_graph() {
    let source = "signal level: Signal<F64> = 0.0;\nlet doubled = test.mul2(level);\n";
    let output = compile_file_with_packages(
        "fixture",
        "show.fugue",
        source,
        &registry(),
        &PackageRegistry::stdlib(),
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let mut graph = output.graph.unwrap();
    graph.edges[0].to.port = "missing".to_owned();
    let report = fugue_lang_core::ir::validate(&graph);
    let diagnostic = report
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "E_UNKNOWN_PORT")
        .unwrap_or_else(|| panic!("{:?}", report.diagnostics));
    let location = diagnostic.source.as_ref().expect("validation location");
    assert_eq!(location.file, "show.fugue");
    assert_eq!(location.line, 2);
}
