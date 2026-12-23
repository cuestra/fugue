//! In-process two-node control: the diamond, a fault, and stale progress.

use std::sync::Arc;

use fugue_lang_core::dist::{Envelope, Frame, NodeRuntime, PeerId, Sim, plan};
use fugue_lang_core::ir::{
    Duration, EdgeId, Endpoint, Epoch, ExecutionClass, ParamMap, PortSchema, Tag, Value,
    schema::signal_of,
};
use fugue_lang_core::runtime::RemoteUpdate;
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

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

struct Diamond {
    graph: fugue_lang_core::ir::Graph,
    x: Endpoint,
    a: Endpoint,
    b: Endpoint,
    c: Endpoint,
    x_to_b: EdgeId,
}

fn diamond(registry: &Registry) -> Diamond {
    let mut builder = GraphBuilder::new("diamond", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder
        .instantiate("a", "test.mul2", ParamMap::new())
        .unwrap();
    let b = builder
        .instantiate("b", "test.inc1", ParamMap::new())
        .unwrap();
    let c = builder
        .instantiate("c", "test.add", ParamMap::new())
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
    builder.export(&a_out).unwrap();
    builder.export(&b_out).unwrap();
    builder.export(&c_out).unwrap();

    Diamond {
        graph: builder.build().unwrap(),
        x: x.endpoint().clone(),
        a: a_out.endpoint().clone(),
        b: b_out.endpoint().clone(),
        c: c_out.endpoint().clone(),
        x_to_b,
    }
}

fn latest(executor: &fugue_lang_core::runtime::Executor, endpoint: &Endpoint) -> Option<f64> {
    executor.latest(endpoint).and_then(Value::as_f64)
}

#[test]
fn the_two_node_diamond_publishes_only_consistent_values() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    assert!(sim.fault().is_none(), "{:?}", sim.fault());
    assert!(sim.is_idle());
    assert_eq!(
        latest(sim.node("A").unwrap().executor(), &diamond.a),
        Some(0.0)
    );
    assert_eq!(
        latest(sim.node("B").unwrap().executor(), &diamond.b),
        Some(1.0)
    );
    assert_eq!(
        latest(sim.node("A").unwrap().executor(), &diamond.c),
        Some(1.0)
    );

    sim.submit(
        Duration::from_secs(2),
        vec![(diamond.x.clone(), Value::F64(10.0))],
    )
    .unwrap();
    assert!(sim.fault().is_none(), "{:?}", sim.fault());
    assert_eq!(
        latest(sim.node("A").unwrap().executor(), &diamond.c),
        Some(31.0)
    );

    sim.submit(
        Duration::from_secs(2),
        vec![(diamond.x.clone(), Value::F64(20.0))],
    )
    .unwrap();
    assert!(sim.fault().is_none(), "{:?}", sim.fault());
    assert_eq!(
        latest(sim.node("A").unwrap().executor(), &diamond.c),
        Some(61.0)
    );

    let a = sim.node("A").unwrap();
    let b = sim.node("B").unwrap();
    let tags: Vec<(i64, u32)> = a
        .executor()
        .commits()
        .iter()
        .map(|tag| (tag.logical_ns, tag.microstep))
        .collect();
    assert_eq!(
        tags,
        vec![(0, 0), (2_000_000_000, 0), (2_000_000_000, 1)],
        "simultaneous transactions take increasing microsteps"
    );
    let c_values: Vec<f64> = a
        .executor()
        .history(&diamond.c)
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(c_values, vec![1.0, 31.0, 61.0]);
    assert!(!c_values.contains(&51.0));

    let b_values: Vec<f64> = b
        .executor()
        .history(&diamond.b)
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(b_values, vec![1.0, 11.0, 21.0]);

    assert_eq!(a.executor().commits().len(), 3);
    assert_eq!(b.executor().commits().len(), 3);
    assert!(a.pending_tag().is_none());
    assert!(b.pending_tag().is_none());
    assert!(sim.coordinator().is_idle());
}

#[test]
fn a_node_fault_aborts_the_other_node_and_publishes_nothing() {
    struct Flaky {
        calls: std::cell::Cell<u32>,
    }
    impl ControlOperator for Flaky {
        fn evaluate(
            &mut self,
            _ctx: &EvalContext,
            inputs: &InputSnapshot<'_>,
            outputs: &mut OutputBatch<'_>,
            _effects: &mut EffectBatch<'_>,
        ) -> Result<(), OperatorError> {
            let calls = self.calls.get() + 1;
            self.calls.set(calls);
            let value = inputs
                .required::<f64>("x")
                .map_err(|error| OperatorError::new(error.to_string()))?;
            if calls == 2 {
                return Err(OperatorError::new("refusing the second evaluation"));
            }
            outputs
                .set("out", value)
                .map_err(|error| OperatorError::new(error.to_string()))
        }
    }

    let mut registry = registry();
    registry
        .register(
            OperatorDescriptor::new(
                "test.flaky",
                "0.1.0",
                vec![
                    PortSchema::input("x", signal_of::<f64>()),
                    PortSchema::output("out", signal_of::<f64>()),
                ],
                ExecutionClass::Stateful {
                    trigger: fugue_lang_core::ir::Trigger::OnDirty,
                },
                Arc::new(|_params: &ParamMap| {
                    Ok(Box::new(Flaky {
                        calls: std::cell::Cell::new(0),
                    }) as Box<dyn ControlOperator>)
                }),
            )
            .summary("faults on the second evaluation"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("fault", &registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder
        .instantiate("a", "test.mul2", ParamMap::new())
        .unwrap();
    let b = builder
        .instantiate("b", "test.flaky", ParamMap::new())
        .unwrap();
    let c = builder
        .instantiate("c", "test.add", ParamMap::new())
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

    let deployment = plan(&builder.build().unwrap()).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    let before = latest(sim.node("A").unwrap().executor(), c_out.endpoint());

    sim.submit(
        Duration::from_secs(2),
        vec![(x.endpoint().clone(), Value::F64(10.0))],
    )
    .unwrap();

    assert!(sim.fault().is_some());
    assert!(sim.node("A").unwrap().is_faulted());
    assert!(sim.node("B").unwrap().is_faulted());
    assert!(sim.node("A").unwrap().pending_tag().is_none());
    assert_eq!(
        latest(sim.node("A").unwrap().executor(), c_out.endpoint()),
        before,
        "the failed tag must not publish a join"
    );
    assert_eq!(sim.node("A").unwrap().executor().commits().len(), 1);
    assert_eq!(sim.node("B").unwrap().executor().commits().len(), 1);
}

#[test]
fn duplicate_and_old_progress_markers_are_ignored() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();

    // Feed node B by hand so the duplicate is delivered while its tag is
    // pending, not only after the coordinator has moved on.
    let mut b = NodeRuntime::new(deployment.node("B").unwrap().clone(), &registry).unwrap();
    let begin = Envelope::new(
        PeerId::Coordinator,
        PeerId::node("B"),
        Frame::Begin {
            epoch: Epoch(0),
            tag: Tag::start(Epoch(0)),
            initial: true,
            writes: Vec::new(),
        },
    );
    assert!(b.handle(begin).unwrap().is_empty());

    let provisional = Envelope::new(
        PeerId::node("A"),
        PeerId::node("B"),
        Frame::Provisional {
            epoch: Epoch(0),
            tag: Tag::start(Epoch(0)),
            edge: diamond.x_to_b.clone(),
            sequence: 1,
            update: RemoteUpdate::Value(Value::F64(5.0)),
        },
    );
    let first = b.handle(provisional.clone()).unwrap();
    assert!(
        first
            .iter()
            .any(|envelope| matches!(envelope.frame, Frame::Ready { .. }))
    );
    // Same marker again: the executor is idempotent, the node does not fault.
    assert!(b.handle(provisional).unwrap().is_empty());
    assert!(b.fault().is_none());

    let commit = Envelope::new(
        PeerId::Coordinator,
        PeerId::node("B"),
        Frame::Commit {
            epoch: Epoch(0),
            tag: Tag::start(Epoch(0)),
        },
    );
    assert!(
        b.handle(commit)
            .unwrap()
            .iter()
            .any(|envelope| matches!(envelope.frame, Frame::Committed { .. }))
    );
    assert_eq!(
        latest(b.executor(), &diamond.b),
        Some(6.0),
        "the duplicate did not change the committed value"
    );

    // A marker for the already committed tag is stale and ignored.
    let old = Envelope::new(
        PeerId::node("A"),
        PeerId::node("B"),
        Frame::Provisional {
            epoch: Epoch(0),
            tag: Tag::start(Epoch(0)),
            edge: diamond.x_to_b,
            sequence: 2,
            update: RemoteUpdate::Value(Value::F64(99.0)),
        },
    );
    assert!(b.handle(old).unwrap().is_empty());
    assert!(b.fault().is_none());
    assert_eq!(latest(b.executor(), &diamond.b), Some(6.0));

    // The coordinator side ignores a stale marker too.
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    let stale = Envelope::new(
        PeerId::node("B"),
        PeerId::Coordinator,
        Frame::Ready {
            epoch: Epoch(0),
            tag: Tag::new(Epoch(0), 999, 0),
        },
    );
    sim.send_frame(stale.from, stale.to, stale.frame).unwrap();
    sim.run().unwrap();
    assert!(sim.fault().is_none());
}
