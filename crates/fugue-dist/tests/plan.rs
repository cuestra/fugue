//! Placement planning: the split must be exact, and the static checks must
//! fail before a node runtime is ever started.

use std::collections::BTreeSet;

use fugue_dist::{REMOTE_SOURCE_KIND, plan};
use fugue_ir::{
    ClockId, Consistency, Duration, EdgeId, ExecutionClass, Graph, OverflowPolicy, QueuePolicy,
    Trigger, validate,
};
use fugue_sdk::{GraphBuilder, Registry};

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.inc1", "0.1.0", |x| x + 1.0)
        .unwrap();
    registry
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
}

/// x on A, a = 2x on A, b = x + 1 on B, c = a + b on A.
///
/// The cross-node edges are x (A→B, e2) and b (B→A, e4).
fn diamond(registry: &Registry) -> (Graph, EdgeId, EdgeId) {
    let mut builder = GraphBuilder::new("diamond", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();

    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder
        .instantiate("a", "test.mul2", Default::default())
        .unwrap();
    let b = builder
        .instantiate("b", "test.inc1", Default::default())
        .unwrap();
    let c = builder
        .instantiate("c", "test.add", Default::default())
        .unwrap();

    let a_in = builder.sink::<f64>(&a, "x").unwrap();
    let a_out = builder.signal::<f64>(&a, "out").unwrap();
    let b_in = builder.sink::<f64>(&b, "x").unwrap();
    let b_out = builder.signal::<f64>(&b, "out").unwrap();
    let c_a = builder.sink::<f64>(&c, "a").unwrap();
    let c_b = builder.sink::<f64>(&c, "b").unwrap();
    let c_out = builder.signal::<f64>(&c, "out").unwrap();

    builder.connect(&x, &a_in).unwrap();
    let x_to_b = builder.connect(&x, &b_in).unwrap();
    builder.connect(&a_out, &c_a).unwrap();
    let b_to_c = builder.connect(&b_out, &c_b).unwrap();
    builder
        .set_edge_timeout(&x_to_b, Duration::from_millis(500))
        .unwrap();
    builder
        .set_edge_timeout(&b_to_c, Duration::from_millis(500))
        .unwrap();

    builder.place_signal(&x, "A").unwrap();
    builder.place(&a, "A").unwrap();
    builder.place(&b, "B").unwrap();
    builder.place(&c, "A").unwrap();
    builder.export(&c_out).unwrap();

    (builder.build().unwrap(), x_to_b, b_to_c)
}

#[test]
fn a_diamond_splits_into_exact_local_plans() {
    let registry = registry();
    let (graph, x_to_b, b_to_c) = diamond(&registry);

    let deployment = plan(&graph).unwrap();
    assert_eq!(deployment.nodes.len(), 2);
    let a_plan = deployment.node("A").unwrap();
    let b_plan = deployment.node("B").unwrap();

    // Every original operator is on exactly one node.
    let mut seen = BTreeSet::new();
    for plan in &deployment.nodes {
        for operator in &plan.graph.operators {
            if operator.kind != REMOTE_SOURCE_KIND {
                assert!(
                    seen.insert(operator.id.clone()),
                    "{} is in two plans",
                    operator.id
                );
                assert_eq!(operator.placement.as_ref(), Some(&plan.node));
            }
        }
    }
    assert_eq!(seen.len(), graph.operators.len());

    // A keeps x, a and c; B keeps b. Each gains one synthetic source.
    let a_ids: BTreeSet<String> = a_plan
        .graph
        .operators
        .iter()
        .map(|operator| operator.id.as_str().to_owned())
        .collect();
    let b_ids: BTreeSet<String> = b_plan
        .graph
        .operators
        .iter()
        .map(|operator| operator.id.as_str().to_owned())
        .collect();
    assert_eq!(
        a_ids,
        BTreeSet::from([
            "x".to_owned(),
            "a".to_owned(),
            "c".to_owned(),
            format!("__remote_in:{b_to_c}"),
        ])
    );
    assert_eq!(
        b_ids,
        BTreeSet::from(["b".to_owned(), format!("__remote_in:{x_to_b}")])
    );

    // The edges that leave a node are recorded on both sides with the same
    // stable edge id.
    assert_eq!(a_plan.outgoing.len(), 1);
    assert_eq!(a_plan.outgoing[0].remote.id, x_to_b);
    assert_eq!(a_plan.outgoing[0].target_node.as_str(), "B");
    assert_eq!(b_plan.incoming.len(), 1);
    assert_eq!(b_plan.incoming[0].remote.id, x_to_b);
    assert_eq!(b_plan.incoming[0].source_node.as_str(), "A");
    assert_eq!(
        b_plan.incoming[0].local.operator.as_str(),
        format!("__remote_in:{x_to_b}")
    );

    assert_eq!(a_plan.incoming.len(), 1);
    assert_eq!(a_plan.incoming[0].remote.id, b_to_c);
    assert_eq!(a_plan.incoming[0].source_node.as_str(), "B");
    assert_eq!(b_plan.outgoing.len(), 1);
    assert_eq!(b_plan.outgoing[0].remote.id, b_to_c);
    assert_eq!(b_plan.outgoing[0].target_node.as_str(), "A");

    // No subgraph still contains a cross-node edge, and each validates on its
    // own (the synthetic source is an ordinary local producer there).
    for plan in &deployment.nodes {
        let local: BTreeSet<&str> = plan
            .graph
            .operators
            .iter()
            .map(|operator| operator.id.as_str())
            .collect();
        for edge in &plan.graph.edges {
            assert!(local.contains(edge.from.operator.as_str()));
            assert!(local.contains(edge.to.operator.as_str()));
        }
        let report = validate(&plan.graph);
        assert!(report.is_ok(), "{}", report);
    }

    // The incoming edge at A is wired from the synthetic source to c.b, and it
    // is a local consistent edge even though the transport record says
    // Consistent in this case.
    let incoming = a_plan
        .graph
        .edges
        .iter()
        .find(|edge| edge.id == b_to_c)
        .expect("incoming edge is present");
    assert_eq!(
        incoming.from,
        fugue_ir::Endpoint::new(format!("__remote_in:{b_to_c}"), "out")
    );
    assert_eq!(incoming.to.operator.as_str(), "c");
    assert_eq!(incoming.consistency, Consistency::Consistent);
    assert_eq!(
        a_plan.incoming[0].remote.consistency,
        Consistency::Consistent
    );
}

#[test]
fn a_cross_node_latest_edge_is_resampled_locally() {
    let registry = registry();
    let mut builder = GraphBuilder::new("latest", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.mul2", Default::default())
        .unwrap();
    let f_in = builder.sink::<f64>(&f, "x").unwrap();
    let f_out = builder.signal::<f64>(&f, "out").unwrap();
    let edge = builder.connect_latest(&x, &f_in).unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place(&f, "B").unwrap();
    builder.export(&f_out).unwrap();
    let graph = builder.build().unwrap();

    let deployment = plan(&graph).unwrap();
    let b_plan = deployment.node("B").unwrap();
    assert_eq!(b_plan.incoming.len(), 1);
    assert_eq!(b_plan.incoming[0].remote.consistency, Consistency::Latest);

    // The transport record stays latest; the local edge at the synthetic
    // source is tag-aligned, which is the resampling boundary.
    let local = b_plan
        .graph
        .edges
        .iter()
        .find(|candidate| candidate.id == edge)
        .unwrap();
    assert_eq!(local.consistency, Consistency::Consistent);
    assert_eq!(
        local.from,
        fugue_ir::Endpoint::new(format!("__remote_in:{edge}"), "out")
    );
}

#[test]
fn unplaced_operators_are_reported_with_their_ids() {
    let registry = registry();
    let mut builder = GraphBuilder::new("unplaced", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.mul2", Default::default())
        .unwrap();
    let f_in = builder.sink::<f64>(&f, "x").unwrap();
    let edge = builder.connect(&x, &f_in).unwrap();
    builder.place_signal(&x, "A").unwrap();
    // `f` is deliberately left unplaced.
    builder
        .set_edge_timeout(&edge, Duration::from_millis(500))
        .unwrap();
    let graph = builder.build().unwrap();

    let error = plan(&graph).expect_err("planning must fail");
    assert!(error.report.has_code("E_UNPLACED_OPERATOR"), "{error}");
    let reported: Vec<&str> = error
        .report
        .errors()
        .filter(|diagnostic| diagnostic.code == "E_UNPLACED_OPERATOR")
        .filter_map(|diagnostic| diagnostic.operator.as_ref().map(|id| id.as_str()))
        .collect();
    assert_eq!(reported, vec!["f"]);
}

#[test]
fn cross_node_delays_and_clocks_are_rejected() {
    let registry = registry();
    let mut builder = GraphBuilder::new("delayed", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.mul2", Default::default())
        .unwrap();
    let f_in = builder.sink::<f64>(&f, "x").unwrap();
    let edge = builder
        .connect_delayed(&x, &f_in, Duration::from_secs(1))
        .unwrap();
    builder
        .set_edge_timeout(&edge, Duration::from_millis(500))
        .unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place(&f, "B").unwrap();
    let graph = builder.build().unwrap();
    let error = plan(&graph).expect_err("cross-node delay must fail");
    assert!(error.report.has_code("E_CROSS_NODE_DELAY"), "{error}");

    let mut builder = GraphBuilder::new("clocked", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    builder.declare_clock("show", "monotonic", None).unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.mul2", Default::default())
        .unwrap();
    let f_in = builder.sink::<f64>(&f, "x").unwrap();
    let edge = builder.connect(&x, &f_in).unwrap();
    builder
        .set_edge_timeout(&edge, Duration::from_millis(500))
        .unwrap();
    builder.set_edge_clock(&edge, ClockId::new("show")).unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place(&f, "B").unwrap();
    let graph = builder.build().unwrap();
    let error = plan(&graph).expect_err("cross-node clock must fail");
    assert!(error.report.has_code("E_CROSS_NODE_CLOCK"), "{error}");
}

#[test]
fn a_consistent_remote_edge_needs_a_safe_bounded_queue_and_a_timeout() {
    let registry = registry();
    let build = |timeout: Option<Duration>, queue: QueuePolicy| {
        let mut builder = GraphBuilder::new("consistent", &registry);
        builder.declare_node("A").unwrap();
        builder.declare_node("B").unwrap();
        let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
        let f = builder
            .instantiate("f", "test.mul2", Default::default())
            .unwrap();
        let f_in = builder.sink::<f64>(&f, "x").unwrap();
        let edge = builder.connect(&x, &f_in).unwrap();
        if let Some(timeout) = timeout {
            builder.set_edge_timeout(&edge, timeout).unwrap();
        }
        builder.set_edge_queue(&edge, queue).unwrap();
        builder.place_signal(&x, "A").unwrap();
        builder.place(&f, "B").unwrap();
        let graph = builder.build().unwrap();
        (graph, edge)
    };

    let (graph, _) = build(None, QueuePolicy::default());
    let error = plan(&graph).expect_err("a missing timeout must fail");
    assert!(
        error.report.has_code("E_CONSISTENT_EDGE_NO_TIMEOUT"),
        "{error}"
    );

    let (graph, _) = build(
        Some(Duration::from_millis(500)),
        QueuePolicy::bounded(8, OverflowPolicy::DropOldest),
    );
    let error = plan(&graph).expect_err("a dropping queue must fail");
    assert!(
        error.report.has_code("E_UNSAFE_CONSISTENT_QUEUE"),
        "{error}"
    );

    let (graph, _) = build(
        Some(Duration::from_millis(500)),
        QueuePolicy::bounded(0, OverflowPolicy::Fault),
    );
    let error = plan(&graph).expect_err("a zero-depth queue must fail");
    assert!(error.report.has_code("E_INVALID_QUEUE_DEPTH"), "{error}");

    // Backpressure is safe and plans.
    let (graph, _) = build(
        Some(Duration::from_millis(500)),
        QueuePolicy::bounded(8, OverflowPolicy::Backpressure),
    );
    assert!(plan(&graph).is_ok());
}

#[test]
fn a_clock_triggered_operator_cannot_be_distributed_yet() {
    let registry = registry();
    let mut builder = GraphBuilder::new("clocks", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.mul2", Default::default())
        .unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place(&f, "B").unwrap();
    let mut graph = builder.build().unwrap();
    // The planner only reads the IR; this is a valid graph whose operator
    // declares a clock trigger. A real frontend would register it that way.
    graph
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "f")
        .unwrap()
        .execution = ExecutionClass::Stateful {
        trigger: Trigger::OnClock(ClockId::new("beat")),
    };

    let error = plan(&graph).expect_err("distributed clocks are not implemented");
    assert!(error.report.has_code("E_DISTRIBUTED_CLOCK"), "{error}");
    assert!(error.report.errors().any(|diagnostic| {
        diagnostic.code == "E_DISTRIBUTED_CLOCK"
            && diagnostic
                .operator
                .as_ref()
                .is_some_and(|id| id.as_str() == "f")
    }));
}

#[test]
fn a_synthetic_source_id_collision_is_rejected() {
    let registry = registry();
    let (mut graph, x_to_b, _) = diamond(&registry);
    // Add a spare operator on B and rename it to the id the planner will need
    // for the x→B remote source. It has no edges, so the graph stays valid.
    let spare_id = fugue_ir::OperatorId::new("spare");
    let mut spare = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "a")
        .unwrap()
        .clone();
    spare.id = spare_id.clone();
    spare.placement = Some(fugue_ir::NodeName::new("B"));
    graph.operators.push(spare);

    graph
        .operators
        .iter_mut()
        .find(|operator| operator.id == spare_id)
        .unwrap()
        .id = fugue_ir::OperatorId::new(format!("__remote_in:{x_to_b}"));

    let error = plan(&graph).expect_err("a synthetic id collision must fail");
    assert!(error.report.has_code("E_REMOTE_ID_COLLISION"), "{error}");
}

#[test]
fn a_graph_without_nodes_plans_one_default_node() {
    let registry = registry();
    let mut builder = GraphBuilder::new("local", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder.fn1::<f64, f64>("f", "test.mul2", &x).unwrap();
    builder.export(&f).unwrap();
    let graph = builder.build().unwrap();

    let deployment = plan(&graph).unwrap();
    assert_eq!(deployment.nodes.len(), 1);
    let node = &deployment.nodes[0];
    assert_eq!(node.node.as_str(), fugue_dist::DEFAULT_NODE);
    assert!(node.incoming.is_empty());
    assert!(node.outgoing.is_empty());
    assert_eq!(node.graph.operators.len(), graph.operators.len());
    assert!(validate(&node.graph).is_ok());
}
