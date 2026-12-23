//! Placement planning: the split must be exact, and the static checks must
//! fail before a node runtime is ever started.

use std::collections::BTreeSet;
use std::sync::Arc;

use fugue_lang_core::dist::{DistError, NodeRuntime, REMOTE_SOURCE_KIND, plan};
use fugue_lang_core::ir::pure::{
    CheckedFunction, NativeRequirement, NativeSignature, PureExpr, PureKind, PureType, PureValue,
};
use fugue_lang_core::ir::{
    ClockId, Consistency, Duration, EdgeId, ExecutionClass, Graph, Handler, HandlerAction,
    HandlerActionTarget, HandlerActionValue, HandlerBinding, HandlerId, HandlerStateVar,
    ModuleName, ModuleRequirement, NativeModuleRequirement, OverflowPolicy, ParamValue,
    QueuePolicy, SourceSpan, Span, StateDecl, Structure, StructureValue, Trigger, TypeSchema,
    Value, validate,
};
use fugue_lang_core::runtime::ExecError;
use fugue_lang_core::sdk::{GraphBuilder, NativeModuleDescriptor, Registry};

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
        fugue_lang_core::ir::Endpoint::new(format!("__remote_in:{b_to_c}"), "out")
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
        fugue_lang_core::ir::Endpoint::new(format!("__remote_in:{edge}"), "out")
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
    let mut graph = builder.build().unwrap();
    graph
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "f")
        .unwrap()
        .source = Some(SourceSpan {
        file: "show.fugue".to_owned(),
        line: 4,
        column: 2,
        end_line: 4,
        end_column: 12,
    });

    let error = plan(&graph).expect_err("planning must fail");
    assert!(error.report.has_code("E_UNPLACED_OPERATOR"), "{error}");
    let reported: Vec<&str> = error
        .report
        .errors()
        .filter(|diagnostic| diagnostic.code == "E_UNPLACED_OPERATOR")
        .filter_map(|diagnostic| diagnostic.operator.as_ref().map(|id| id.as_str()))
        .collect();
    assert_eq!(reported, vec!["f"]);
    let diagnostic = error
        .report
        .errors()
        .find(|diagnostic| diagnostic.code == "E_UNPLACED_OPERATOR")
        .unwrap();
    let source = diagnostic.source.as_ref().expect("planner source location");
    assert_eq!(source.file, "show.fugue");
    assert_eq!(source.line, 4);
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
    let mut graph = builder.build().unwrap();
    graph.sources.edges.insert(
        edge.clone(),
        SourceSpan {
            file: "show.fugue".to_owned(),
            line: 6,
            column: 5,
            end_line: 6,
            end_column: 20,
        },
    );
    let error = plan(&graph).expect_err("cross-node delay must fail");
    assert!(error.report.has_code("E_CROSS_NODE_DELAY"), "{error}");
    let diagnostic = error
        .report
        .errors()
        .find(|diagnostic| diagnostic.code == "E_CROSS_NODE_DELAY")
        .unwrap();
    let source = diagnostic.source.as_ref().expect("planner edge source");
    assert_eq!(source.file, "show.fugue");
    assert_eq!(source.line, 6);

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
fn a_clock_triggered_operator_can_be_distributed() {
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

    let deployment = plan(&graph).expect("local clock triggers are distributable");
    let b = deployment.node("B").expect("node B");
    assert!(
        b.graph
            .operators
            .iter()
            .any(|operator| operator.id.as_str() == "f")
    );
}

#[test]
fn a_synthetic_source_id_collision_is_rejected() {
    let registry = registry();
    let (mut graph, x_to_b, _) = diamond(&registry);
    // Add a spare operator on B and rename it to the id the planner will need
    // for the x→B remote source. It has no edges, so the graph stays valid.
    let spare_id = fugue_lang_core::ir::OperatorId::new("spare");
    let mut spare = graph
        .operators
        .iter()
        .find(|operator| operator.id.as_str() == "a")
        .unwrap()
        .clone();
    spare.id = spare_id.clone();
    spare.placement = Some(fugue_lang_core::ir::NodeName::new("B"));
    graph.operators.push(spare);

    graph
        .operators
        .iter_mut()
        .find(|operator| operator.id == spare_id)
        .unwrap()
        .id = fugue_lang_core::ir::OperatorId::new(format!("__remote_in:{x_to_b}"));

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
    assert_eq!(node.node.as_str(), fugue_lang_core::dist::DEFAULT_NODE);
    assert!(node.incoming.is_empty());
    assert!(node.outgoing.is_empty());
    assert_eq!(node.graph.operators.len(), graph.operators.len());
    assert!(validate(&node.graph).is_ok());
}

fn native_requirement(version: &str, interface_digest: u64, cost: u32) -> NativeRequirement {
    NativeRequirement {
        name: "test::echo".to_owned(),
        version: version.to_owned(),
        signature: NativeSignature {
            params: vec![PureType::String],
            return_type: PureType::String,
        },
        interface_digest,
        cost,
        max_bytes: 4096,
        max_collection: 64,
        reactive: true,
    }
}

fn simple_graph(registry: &Registry) -> Graph {
    let mut builder = GraphBuilder::new("revision", registry);
    builder
        .declare_clock("show", "monotonic", Some(Duration::from_millis(20)))
        .unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let y = builder.fn1::<f64, f64>("y", "test.mul2", &x).unwrap();
    builder.export(&y).unwrap();
    builder.build().unwrap()
}

#[test]
fn operator_parameters_and_native_contracts_change_the_revision() {
    let registry = registry();
    let base = simple_graph(&registry);
    let base_revision = plan(&base).unwrap().revision();

    let mut one = base.clone();
    one.operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "y")
        .unwrap()
        .params
        .insert("gain", 1.0);
    let one_revision = plan(&one).unwrap().revision();
    assert_ne!(
        base_revision, one_revision,
        "operator parameters are semantic"
    );

    let mut two = base.clone();
    two.operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "y")
        .unwrap()
        .params
        .insert("gain", 2.0);
    let two_revision = plan(&two).unwrap().revision();
    assert_ne!(one_revision, two_revision, "parameter values are semantic");
    assert_eq!(one_revision, plan(&one).unwrap().revision());

    let mut typed = base.clone();
    typed
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "y")
        .unwrap()
        .params
        .insert("schema", ParamValue::Type(TypeSchema::F64));
    assert_ne!(
        base_revision,
        plan(&typed).unwrap().revision(),
        "typed parameters are semantic"
    );

    let mut with_module = base.clone();
    with_module.native_modules.push(NativeModuleRequirement {
        name: "test.module".to_owned(),
        version: "1.0.0".to_owned(),
        interface_digest: 7,
    });
    let module_revision = plan(&with_module).unwrap().revision();
    assert_ne!(
        base_revision, module_revision,
        "native modules are semantic"
    );

    let mut changed_module = with_module.clone();
    changed_module.native_modules[0].version = "2.0.0".to_owned();
    assert_ne!(
        module_revision,
        plan(&changed_module).unwrap().revision(),
        "native module versions are semantic"
    );
    changed_module.native_modules[0].version = "1.0.0".to_owned();
    changed_module.native_modules[0].interface_digest = 8;
    assert_ne!(
        module_revision,
        plan(&changed_module).unwrap().revision(),
        "native module interface digests are semantic"
    );

    let mut with_requirement = base.clone();
    with_requirement
        .native_requirements
        .push(native_requirement("1.0.0", 11, 10));
    let requirement_revision = plan(&with_requirement).unwrap().revision();
    assert_ne!(
        base_revision, requirement_revision,
        "native requirements are semantic"
    );

    let mut changed_requirement = with_requirement.clone();
    changed_requirement.native_requirements[0].version = "2.0.0".to_owned();
    assert_ne!(
        requirement_revision,
        plan(&changed_requirement).unwrap().revision(),
        "native requirement versions are semantic"
    );
    changed_requirement.native_requirements[0].version = "1.0.0".to_owned();
    changed_requirement.native_requirements[0].interface_digest = 12;
    assert_ne!(
        requirement_revision,
        plan(&changed_requirement).unwrap().revision(),
        "native requirement interface digests are semantic"
    );
    changed_requirement.native_requirements[0].interface_digest = 11;
    changed_requirement.native_requirements[0].cost = 11;
    assert_ne!(
        requirement_revision,
        plan(&changed_requirement).unwrap().revision(),
        "native requirement budgets are semantic"
    );
}

#[test]
fn edge_semantics_change_the_revision_but_editor_metadata_does_not() {
    let registry = registry();
    let base = simple_graph(&registry);
    let base_revision = plan(&base).unwrap().revision();

    let mut metadata = base.clone();
    let operator = metadata
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "y")
        .unwrap();
    operator.label = Some("editor label".to_owned());
    operator.source = Some(SourceSpan {
        file: "show.fugue".to_owned(),
        line: 4,
        column: 2,
        end_line: 4,
        end_column: 12,
    });
    metadata.edges[0].label = Some("edge label".to_owned());
    metadata.sources.edges.insert(
        metadata.edges[0].id.clone(),
        SourceSpan {
            file: "show.fugue".to_owned(),
            line: 5,
            column: 3,
            end_line: 5,
            end_column: 15,
        },
    );
    assert_eq!(
        base_revision,
        plan(&metadata).unwrap().revision(),
        "labels and source spans are editor metadata"
    );
    metadata
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "y")
        .unwrap()
        .source = Some(SourceSpan {
        file: "elsewhere.fugue".to_owned(),
        line: 99,
        column: 7,
        end_line: 99,
        end_column: 20,
    });
    assert_eq!(
        base_revision,
        plan(&metadata).unwrap().revision(),
        "source positions do not affect the revision"
    );

    let mut queue_overflow = base.clone();
    queue_overflow.edges[0].queue = QueuePolicy::bounded(8, OverflowPolicy::Backpressure);
    let queue_revision = plan(&queue_overflow).unwrap().revision();
    assert_ne!(
        base_revision, queue_revision,
        "queue overflow policy is semantic"
    );
    queue_overflow.edges[0].queue = QueuePolicy::bounded(9, OverflowPolicy::Backpressure);
    assert_ne!(
        queue_revision,
        plan(&queue_overflow).unwrap().revision(),
        "queue depth is semantic"
    );

    let mut clocked = base.clone();
    clocked.edges[0].clock = Some(ClockId::new("show"));
    assert_ne!(
        base_revision,
        plan(&clocked).unwrap().revision(),
        "edge clock domain is semantic"
    );

    let mut delayed = base.clone();
    delayed.edges[0].delay = Some(Duration::from_millis(5));
    assert_ne!(
        base_revision,
        plan(&delayed).unwrap().revision(),
        "edge delay is semantic"
    );

    let mut timeout = base.clone();
    timeout.edges[0].timeout = Some(Duration::from_millis(250));
    assert_ne!(
        base_revision,
        plan(&timeout).unwrap().revision(),
        "edge timeout is semantic"
    );
}

fn deployable_graph(registry: &Registry) -> Graph {
    let mut builder = GraphBuilder::new("deployable", registry);
    let go = builder.declare_input::<f64>("go", None).unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let y = builder.fn1::<f64, f64>("y", "test.mul2", &x).unwrap();
    builder.export(&y).unwrap();
    let mut graph = builder.build().unwrap();
    let go_operator = graph
        .operators
        .iter_mut()
        .find(|operator| operator.id.as_str() == "go")
        .unwrap();
    assert_eq!(go_operator.id.as_str(), go.endpoint().operator.as_str());
    go_operator.ports[0].schema = TypeSchema::event(TypeSchema::F64);

    graph.modules.push(ModuleRequirement {
        module: ModuleName::new("demo"),
        version: "0.1.0".to_owned(),
    });
    graph.structures.push(Structure {
        id: "scene".to_owned(),
        schema: "spatial::Scene".to_owned(),
        value: StructureValue::Record(std::collections::BTreeMap::from([(
            "name".to_owned(),
            StructureValue::String("stage".to_owned()),
        )])),
    });
    graph.pure_functions.push(CheckedFunction {
        package: "test".to_owned(),
        name: "identity".to_owned(),
        source_digest: 1,
        span: Span::new(0, 1),
        params: vec![("value".to_owned(), PureType::F64)],
        return_type: PureType::F64,
        body: Arc::new(PureExpr {
            ty: PureType::F64,
            kind: PureKind::Var("value".to_owned()),
            span: Span::new(0, 1),
        }),
    });
    graph.states.push(StateDecl {
        id: "count".to_owned(),
        ty: PureType::F64,
        initial: PureValue::F64(0.0),
        endpoint: None,
    });
    graph.handlers.push(Handler {
        id: HandlerId::new("on_go"),
        event: fugue_lang_core::ir::Endpoint::new("go", "out"),
        payload_name: Some("value".to_owned()),
        state_vars: vec![HandlerStateVar {
            name: "current".to_owned(),
            state: "count".to_owned(),
        }],
        bindings: vec![HandlerBinding {
            name: "next".to_owned(),
            ty: PureType::F64,
            value: PureExpr {
                ty: PureType::F64,
                kind: PureKind::Var("value".to_owned()),
                span: Span::new(0, 1),
            },
        }],
        actions: vec![HandlerAction {
            target: HandlerActionTarget::State {
                state: "count".to_owned(),
            },
            arguments: vec![(
                "value".to_owned(),
                HandlerActionValue::Constant(Value::F64(1.0)),
            )],
        }],
        steps: Vec::new(),
    });
    graph
        .native_requirements
        .push(native_requirement("1.0.0", 11, 10));
    graph.native_modules.push(NativeModuleRequirement {
        name: "test.module".to_owned(),
        version: "1.0.0".to_owned(),
        interface_digest: 7,
    });
    graph
}

#[test]
fn planning_preserves_states_pure_functions_and_native_contracts() {
    let registry = registry();
    let graph = deployable_graph(&registry);

    let deployment = plan(&graph).expect("a graph with state and handlers must plan");
    let node = &deployment.nodes[0];
    assert_eq!(node.node.as_str(), fugue_lang_core::dist::DEFAULT_NODE);
    assert_eq!(node.graph.modules, graph.modules);
    assert_eq!(node.graph.structures, graph.structures);
    assert_eq!(node.graph.pure_functions, graph.pure_functions);
    assert_eq!(node.graph.states, graph.states);
    assert_eq!(node.graph.handlers, graph.handlers);
    assert_eq!(node.graph.native_requirements, graph.native_requirements);
    assert_eq!(node.graph.native_modules, graph.native_modules);
    assert!(validate(&node.graph).is_ok());
}

#[test]
fn changing_state_and_handler_fields_changes_the_revision() {
    let registry = registry();
    let graph = deployable_graph(&registry);
    let base = plan(&graph).unwrap().revision();

    let mut moved_span = graph.clone();
    moved_span.handlers[0].bindings[0].value.span = Span::new(5, 9);
    moved_span.pure_functions[0].span = Span::new(5, 9);
    moved_span.pure_functions[0].source_digest = 99;
    assert_eq!(
        base,
        plan(&moved_span).unwrap().revision(),
        "expression spans and source digests are provenance metadata"
    );

    let mut payload = graph.clone();
    payload.handlers[0].payload_name = Some("renamed".to_owned());
    assert_ne!(
        base,
        plan(&payload).unwrap().revision(),
        "handler payload names are semantic"
    );

    let mut state_var = graph.clone();
    state_var.handlers[0].state_vars[0].state = "other".to_owned();
    assert_ne!(
        base,
        plan(&state_var).unwrap().revision(),
        "handler state bindings are semantic"
    );

    let mut binding = graph.clone();
    binding.handlers[0].bindings[0].name = "different".to_owned();
    assert_ne!(
        base,
        plan(&binding).unwrap().revision(),
        "handler bindings are semantic"
    );

    let mut state_initial = graph.clone();
    state_initial.states[0].initial = PureValue::F64(2.0);
    assert_ne!(
        base,
        plan(&state_initial).unwrap().revision(),
        "state initial values are semantic"
    );

    let mut body = graph.clone();
    body.pure_functions[0].body = Arc::new(PureExpr {
        ty: PureType::F64,
        kind: PureKind::Const(PureValue::F64(3.0)),
        span: Span::new(0, 1),
    });
    assert_ne!(
        base,
        plan(&body).unwrap().revision(),
        "checked pure function bodies are semantic"
    );
}

fn registry_with_module(version: &str) -> Registry {
    let mut registry = registry();
    registry
        .register_module(
            NativeModuleDescriptor::new("test.module", version).finish(),
            |_| Ok(()),
        )
        .unwrap();
    registry
}

#[test]
fn a_node_with_a_missing_or_mismatched_native_module_is_rejected_before_execution() {
    let matching = registry_with_module("1.0.0");
    let mut builder = GraphBuilder::new("native-node", &matching);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let y = builder.fn1::<f64, f64>("y", "test.mul2", &x).unwrap();
    builder.export(&y).unwrap();
    let mut graph = builder.build().unwrap();
    graph.native_modules = matching
        .modules()
        .map(|module| NativeModuleRequirement {
            name: module.name.clone(),
            version: module.version.clone(),
            interface_digest: module.interface_digest,
        })
        .collect();

    let deployment = plan(&graph).expect("the graph plans");
    let node = deployment.nodes[0].clone();
    assert_eq!(node.graph.native_modules, graph.native_modules);
    NodeRuntime::new(node.clone(), &matching).expect("matching native modules are accepted");

    let missing = registry();
    let error = NodeRuntime::new(node.clone(), &missing)
        .err()
        .expect("missing module must fail");
    assert!(
        matches!(
            error,
            DistError::Exec(ExecError::ContractMismatch { ref operator, .. })
                if operator.as_str() == "native-modules"
        ),
        "{error}"
    );

    let mismatched = registry_with_module("2.0.0");
    let error = NodeRuntime::new(node, &mismatched)
        .err()
        .expect("mismatched module must fail");
    assert!(
        matches!(
            error,
            DistError::Exec(ExecError::ContractMismatch { ref operator, .. })
                if operator.as_str() == "native-modules"
        ),
        "{error}"
    );
}
