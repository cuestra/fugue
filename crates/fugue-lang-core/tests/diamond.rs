//! The §13 conformance case: a diamond must never publish a mixed version.
//!
//! > x changing 10→20 with a=2*x and b=x+1 must yield c=a+b changing 31→61
//! > without publishing 51 in a consistent region.
//!
//! The point of the test is not that `31` and `61` appear — any evaluator gets
//! those eventually — but that *nothing else appears*, that the two branches
//! commit in the same tag, and that the graph commits exactly once per cause.

use fugue_lang_core::ir::{Endpoint, Value};
use fugue_lang_core::runtime::Executor;
use fugue_lang_core::sdk::{GraphBuilder, Registry};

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

fn floats(exec: &Executor, endpoint: &Endpoint) -> Vec<f64> {
    exec.values(endpoint)
        .iter()
        .map(|value| value.as_f64().expect("port carries f64"))
        .collect()
}

#[test]
fn diamond_commits_both_branches_in_one_tag() {
    let registry = registry();
    let mut builder = GraphBuilder::new("diamond", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    let b = builder.fn1::<f64, f64>("b", "test.inc1", &x).unwrap();
    let c = builder
        .fn2::<f64, f64, f64>("c", "test.add", &a, &b)
        .unwrap();
    builder.export(&a).unwrap();
    builder.export(&b).unwrap();
    builder.export(&c).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    // The initial commit is the graph taking its declared initial value.
    assert_eq!(floats(&exec, c.endpoint()), vec![1.0]);
    assert_eq!(exec.commits().len(), 1);

    exec.emit(x.endpoint(), 10.0).unwrap();
    exec.emit(x.endpoint(), 20.0).unwrap();

    // Exactly one commit per cause: no intermediate publication.
    assert_eq!(exec.commits().len(), 3);

    let c_history = exec.history(c.endpoint());
    let c_values: Vec<f64> = c_history
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(&c_values[1..], &[31.0, 61.0]);
    assert!(
        !c_values.contains(&51.0),
        "51 is the mixed-version sum (40 + 11) and must never be published: {c_values:?}"
    );

    // Both branches and the join belong to the same tag, so the observer never
    // sees a=40 committed against b=11.
    let tag_10 = c_history[1].0;
    let tag_20 = c_history[2].0;
    assert_eq!(exec.history(a.endpoint())[1], (tag_10, Value::F64(20.0)));
    assert_eq!(exec.history(b.endpoint())[1], (tag_10, Value::F64(11.0)));
    assert_eq!(exec.history(a.endpoint())[2], (tag_20, Value::F64(40.0)));
    assert_eq!(exec.history(b.endpoint())[2], (tag_20, Value::F64(21.0)));

    // Both writes landed on the same logical instant, and §5's microstep rule
    // kept them apart instead of letting them race.
    assert_eq!(tag_10.logical_ns, 0);
    assert_eq!(tag_20.logical_ns, 0);
    assert!(tag_10.microstep < tag_20.microstep);

    // x is an input, not an export, so nothing about it is published to
    // observers even though it drives everything.
    assert!(exec.history(x.endpoint()).is_empty());
}

#[test]
fn unobserved_ports_are_not_recorded() {
    let registry = registry();
    let mut builder = GraphBuilder::new("diamond", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    let b = builder.fn1::<f64, f64>("b", "test.inc1", &x).unwrap();
    let c = builder
        .fn2::<f64, f64, f64>("c", "test.add", &a, &b)
        .unwrap();
    builder.export(&c).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.emit(x.endpoint(), 10.0).unwrap();

    assert_eq!(floats(&exec, c.endpoint()), vec![1.0, 31.0]);
    assert!(exec.history(a.endpoint()).is_empty());

    // Observing can be turned on later without changing execution.
    exec.observe(a.endpoint()).unwrap();
    exec.emit(x.endpoint(), 20.0).unwrap();
    assert_eq!(floats(&exec, a.endpoint()), vec![40.0]);
    assert_eq!(floats(&exec, c.endpoint()), vec![1.0, 31.0, 61.0]);
}
