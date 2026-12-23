//! Pipeline and member-call elaboration against registered operators.

use fugue_lang_core::compiler::compile;
use fugue_lang_core::ir::{Endpoint, OperatorId};
use fugue_lang_core::sdk::Registry;

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |value| value * 2.0)
        .unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.inc1", "0.1.0", |value| value + 1.0)
        .unwrap();
    registry
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
        .register_fn1::<f64, f64, _>("play", "0.1.0", |value| value)
        .unwrap();
    registry
}

fn assert_edge(graph: &fugue_lang_core::ir::Graph, from: (&str, &str), to: (&str, &str)) {
    let from = Endpoint::new(OperatorId::new(from.0), from.1);
    let to = Endpoint::new(OperatorId::new(to.0), to.1);
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.from == from && edge.to == to),
        "missing edge {from} -> {to}: {:?}",
        graph.edges
    );
}

#[test]
fn pipelines_elaborate_left_to_right_and_can_be_named_bindings() {
    let source = r#"
node A;
signal x: Signal<F64> = 0.0;
@A let p = test.mul2(x);
@A let q = p |> test.inc1 |> test.mul2;
@A signal y: Signal<F64> = p |> test.inc1;
"#;
    let output = compile("pipeline", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_edge(&graph, ("x", "out"), ("p", "x"));
    assert_edge(&graph, ("p", "out"), ("__expr1", "x"));
    assert_edge(&graph, ("__expr1", "out"), ("q", "x"));
    assert_edge(&graph, ("p", "out"), ("y", "x"));
    assert!(graph.operator(&OperatorId::new("q")).is_some());
    assert!(graph.operator(&OperatorId::new("y")).is_some());
}

#[test]
fn named_pipeline_arguments_map_around_the_piped_value() {
    let source = r#"
signal x: Signal<F64> = 0.0;
let p = test.mul2(x);
let q = p |> test.add(b: x);
"#;
    let output = compile("pipeline", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_edge(&graph, ("p", "out"), ("q", "a"));
    assert_edge(&graph, ("x", "out"), ("q", "b"));
}

#[test]
fn a_member_call_inserts_its_receiver_as_the_first_argument() {
    let source = r#"
signal x: Signal<F64> = 0.0;
let p = test.mul2(x);
let r = p.play();
"#;
    let output = compile("member", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_edge(&graph, ("p", "out"), ("r", "x"));
    assert_eq!(graph.operator(&OperatorId::new("r")).unwrap().kind, "play");
}

#[test]
fn named_arguments_must_follow_positional_arguments() {
    let source = r#"
signal x: Signal<F64> = 0.0;
let q = test.add(b: x, x);
"#;
    let output = compile("arguments", source, &registry());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_ARGUMENT_ORDER")
    );
}
