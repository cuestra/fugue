//! Validation is the shared gate between frontends and the runtime, so its
//! diagnostics are part of the contract: stable codes, and a message that says
//! what to do about it.
//!
//! Some of what §3–§5 require is enforced by the typed builder before
//! validation ever runs — you cannot write `connect(&Signal<F64>, &Sink<I64>)`
//! at all. The tests below cover the checks the validator owns, which is also
//! the path a text compiler or a hand-edited graph artifact will take.

use fugue_lang_core::ir::{
    Consistency, Duration, Edge, EdgeId, Endpoint, ParamMap, QueuePolicy, validate,
};
use fugue_lang_core::sdk::{BuildError, GraphBuilder, Registry};

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
    registry
        .register_fn1::<i64, i64, _>("test.inc", "0.1.0", |x| x + 1)
        .unwrap();
    registry
}

fn back_edge(id: &str, from: Endpoint, to: Endpoint, delay: Option<Duration>) -> Edge {
    Edge {
        id: EdgeId::new(id),
        from,
        to,
        consistency: Consistency::Consistent,
        clock: None,
        timeout: None,
        queue: QueuePolicy::default(),
        delay,
        label: None,
    }
}

#[test]
fn an_instantaneous_cycle_is_rejected_with_a_concrete_path() {
    let registry = registry();
    let mut builder = GraphBuilder::new("cycle", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder
        .instantiate("a", "test.mul2", ParamMap::new())
        .unwrap();
    let a_in = builder.sink::<f64>(&a, "x").unwrap();
    let a_out = builder.signal::<f64>(&a, "out").unwrap();
    let b = builder
        .instantiate("b", "test.mul2", ParamMap::new())
        .unwrap();
    let b_in = builder.sink::<f64>(&b, "x").unwrap();
    let b_out = builder.signal::<f64>(&b, "out").unwrap();
    builder.connect(&x, &a_in).unwrap();
    builder.connect(&a_out, &b_in).unwrap();
    // Close the loop with no delay: a now depends instantaneously on b as well
    // as on x, so it has two producers *and* a cycle. Both are reported in one
    // pass rather than one error at a time.
    builder.connect(&b_out, &a_in).unwrap();

    let graph = builder.build_unchecked();
    let report = validate(&graph);
    assert!(!report.is_ok());
    assert!(report.has_code("E_INSTANTANEOUS_CYCLE"), "{report}");

    let message = report
        .errors()
        .find(|diagnostic| diagnostic.code == "E_INSTANTANEOUS_CYCLE")
        .unwrap()
        .message
        .clone();
    assert!(message.contains('a') && message.contains('b'), "{message}");
    assert!(
        message.contains("explicit delay or state operator"),
        "the message has to say what to do about it: {message}"
    );

    // a.x also has two producers now, which is the other reason this graph is
    // wrong and worth reporting in the same pass.
    assert!(report.has_code("E_MULTIPLE_PRODUCERS"), "{report}");
}

#[test]
fn a_delayed_back_edge_makes_the_same_cycle_legal() {
    let registry = registry();
    let mut builder = GraphBuilder::new("cycle", &registry);
    let a = builder
        .instantiate("a", "test.mul2", ParamMap::new())
        .unwrap();
    let a_in = builder.sink::<f64>(&a, "x").unwrap();
    let a_out = builder.signal::<f64>(&a, "out").unwrap();
    let b = builder
        .instantiate("b", "test.mul2", ParamMap::new())
        .unwrap();
    let b_in = builder.sink::<f64>(&b, "x").unwrap();
    let b_out = builder.signal::<f64>(&b, "out").unwrap();
    builder.connect(&a_out, &b_in).unwrap();
    builder
        .connect_delayed(&b_out, &a_in, Duration::from_millis(10))
        .unwrap();
    builder.export(&b_out).unwrap();

    let graph = builder.build_unchecked();
    let report = validate(&graph);
    assert!(report.is_ok(), "{report}");
    // `a` is pure and its only input is the delayed value, so it runs only
    // when something else dirties it — which never happens here. The validator
    // says so rather than leaving it to be discovered on stage.
    assert!(report.has_code("W_DELAYED_INTO_DIRTY_TRIGGER"), "{report}");
}

#[test]
fn cross_type_edges_are_reported_by_the_validator() {
    let registry = registry();
    let mut builder = GraphBuilder::new("types", &registry);
    let f = builder
        .instantiate("f", "test.mul2", ParamMap::new())
        .unwrap();
    let f_out = builder.signal::<f64>(&f, "out").unwrap();
    builder
        .instantiate("i", "test.inc", ParamMap::new())
        .unwrap();
    builder.export(&f_out).unwrap();

    // `builder.connect(&f_out, &i_in)` does not compile: the two handles carry
    // different element types. The validator catches the same mistake when it
    // arrives as edited IR instead of Rust source.
    let mut graph = builder.build_unchecked();
    graph.edges.push(back_edge(
        "cross",
        Endpoint::new("f", "out"),
        Endpoint::new("i", "x"),
        None,
    ));

    let report = validate(&graph);
    assert!(report.has_code("E_TYPE_MISMATCH"), "{report}");
    let message = report
        .errors()
        .find(|diagnostic| diagnostic.code == "E_TYPE_MISMATCH")
        .unwrap()
        .message
        .clone();
    assert!(message.contains("Signal<F64>"), "{message}");
    assert!(message.contains("no implicit conversion"), "{message}");
}

#[test]
fn dangling_endpoints_are_reported() {
    let registry = registry();
    let mut builder = GraphBuilder::new("dangling", &registry);
    let f = builder
        .instantiate("f", "test.mul2", ParamMap::new())
        .unwrap();
    let f_out = builder.signal::<f64>(&f, "out").unwrap();
    let _ = f_out;

    let mut graph = builder.build_unchecked();
    graph.edges.push(back_edge(
        "ghost",
        Endpoint::new("nowhere", "out"),
        Endpoint::new("f", "x"),
        None,
    ));
    graph.edges.push(back_edge(
        "typo",
        Endpoint::new("f", "out"),
        Endpoint::new("f", "xx"),
        None,
    ));
    // Producer is an output used as a consumer.
    graph.edges.push(back_edge(
        "reversed",
        Endpoint::new("f", "out"),
        Endpoint::new("f", "out"),
        None,
    ));

    let report = validate(&graph);
    assert!(report.has_code("E_UNKNOWN_OPERATOR"), "{report}");
    assert!(report.has_code("E_UNKNOWN_PORT"), "{report}");
    assert!(report.has_code("E_PORT_DIRECTION"), "{report}");
}

#[test]
fn the_builder_catches_port_contract_mistakes_before_validation() {
    let registry = registry();
    let mut builder = GraphBuilder::new("ports", &registry);
    let f = builder
        .instantiate("f", "test.mul2", ParamMap::new())
        .unwrap();

    // No such port.
    assert!(matches!(
        builder.sink::<f64>(&f, "nope"),
        Err(BuildError::UnknownPort { .. })
    ));
    // Wrong direction: `x` is an input, not something to read.
    assert!(matches!(
        builder.signal::<f64>(&f, "x"),
        Err(BuildError::PortDirection { .. })
    ));
    // Wrong element type for a real port.
    assert!(matches!(
        builder.signal::<i64>(&f, "out"),
        Err(BuildError::SchemaMismatch { .. })
    ));
    // Unknown operator kind.
    assert!(matches!(
        builder.instantiate("g", "test.nonexistent", ParamMap::new()),
        Err(BuildError::UnknownOperatorKind { .. })
    ));
    // Instance ids are stable identities, so they must be unique.
    assert!(matches!(
        builder.instantiate("f", "test.mul2", ParamMap::new()),
        Err(BuildError::DuplicateOperator { .. })
    ));
    // Explicit placement must name a declared node.
    assert!(matches!(
        builder.place(&f, "stage"),
        Err(BuildError::UnknownNode { .. })
    ));
    builder.declare_node("stage").unwrap();
    builder.place(&f, "stage").unwrap();
    let graph = builder.build().unwrap();
    assert_eq!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("f"))
            .unwrap()
            .placement
            .as_ref()
            .unwrap()
            .as_str(),
        "stage"
    );
}

#[test]
fn an_unknown_ir_version_is_refused_rather_than_guessed_at() {
    let registry = registry();
    let mut builder = GraphBuilder::new("version", &registry);
    let _ = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let mut graph = builder.build_unchecked();
    graph.schema_version = 99;

    let report = validate(&graph);
    assert!(report.has_code("E_IR_VERSION"), "{report}");
    assert!(!report.is_ok());
}
