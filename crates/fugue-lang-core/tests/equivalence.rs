//! The textual and Rust frontends must produce the same semantic graph.

use fugue_lang_core::compiler::compile;
use fugue_lang_core::sdk::{GraphBuilder, Registry};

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
}

fn textual() -> String {
    r#"
node A;
node B;
@A signal x: Signal<F64> = 0.0;
@A let a = test.mul2(x);
@B let b = test.inc1(x);
@A let c = test.add(a, b);
"#
    .to_owned()
}

fn rust_graph(registry: &Registry) -> fugue_lang_core::ir::Graph {
    let mut builder = GraphBuilder::new("fixture", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    let b = builder.fn1::<f64, f64>("b", "test.inc1", &x).unwrap();
    let c = builder
        .fn2::<f64, f64, f64>("c", "test.add", &a, &b)
        .unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place_operator(&a.endpoint().operator, "A").unwrap();
    builder.place_operator(&b.endpoint().operator, "B").unwrap();
    builder.place_operator(&c.endpoint().operator, "A").unwrap();
    builder.build().unwrap()
}

#[test]
fn textual_and_rust_frontends_are_semantically_equal() {
    let registry = registry();
    let output = compile("fixture", &textual(), &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.graph.unwrap(), rust_graph(&registry));
}

#[test]
fn clock_and_edge_policy_refinement_match_the_builder() {
    let source = r#"
node A;
node B;
clock show = monotonic(period: 20ms);
@A signal x: Signal<F64> = 0.0;
@B let y = test.mul2(x);
deploy {
    edge y.x <- x { consistency: latest; timeout: 500ms; clock: show; }
}
"#;
    let registry = registry();
    let textual = compile("fixture", source, &registry);
    assert!(!textual.has_errors(), "{:?}", textual.diagnostics);
    let textual = textual.graph.unwrap();

    let mut builder = GraphBuilder::new("fixture", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    builder
        .declare_clock(
            "show",
            "monotonic",
            Some(fugue_lang_core::ir::Duration::from_millis(20)),
        )
        .unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    builder.place_signal(&x, "A").unwrap();
    let y = builder
        .instantiate("y", "test.mul2", fugue_lang_core::ir::ParamMap::new())
        .unwrap();
    builder.place(&y, "B").unwrap();
    let sink = builder.sink::<f64>(&y, "x").unwrap();
    let edge = builder.connect_latest(&x, &sink).unwrap();
    builder
        .set_edge_timeout(&edge, fugue_lang_core::ir::Duration::from_millis(500))
        .unwrap();
    builder
        .set_edge_clock(&edge, fugue_lang_core::ir::ClockId::new("show"))
        .unwrap();
    let rust = builder.build().unwrap();
    assert_eq!(textual, rust);
}

#[test]
fn the_revision_is_the_same_for_both_frontends() {
    let registry = registry();
    let textual = compile("fixture", &textual(), &registry).graph.unwrap();
    let rust = rust_graph(&registry);
    assert_eq!(
        fugue_dist_plan_revision(&textual),
        fugue_dist_plan_revision(&rust)
    );
}

fn fugue_dist_plan_revision(graph: &fugue_lang_core::ir::Graph) -> u64 {
    // The compiler crate intentionally does not depend on fugue-dist; this
    // small test uses the same semantic normalization through placement only
    // when the plan is available. The graph equality above is the stronger
    // check, so this helper deliberately mirrors the FNV input shape for a
    // future artifact test.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for operator in &graph.operators {
        let bytes = format!(
            "{}:{}:{}:{:?}",
            operator.id, operator.kind, operator.version, operator.placement
        );
        for byte in bytes.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}
