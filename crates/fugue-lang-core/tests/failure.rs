//! Failure injection: delay, duplication, drop, partition/heal, deadlines,
//! bounded queues, early progress and wrong epochs.

use fugue_lang_core::dist::{
    DistError, Envelope, Frame, LinkError, NodeRuntime, Overflow, PeerId, Sim, plan,
};
use fugue_lang_core::ir::{Duration, EdgeId, Endpoint, Epoch, Tag, Value};
use fugue_lang_core::runtime::RemoteUpdate;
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

struct Diamond {
    graph: fugue_lang_core::ir::Graph,
    x: Endpoint,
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
    builder.export(&b_out).unwrap();
    builder.export(&c_out).unwrap();

    Diamond {
        graph: builder.build().unwrap(),
        x: x.endpoint().clone(),
        b: b_out.endpoint().clone(),
        c: c_out.endpoint().clone(),
        x_to_b,
    }
}

fn latest(sim: &Sim, endpoint: &Endpoint) -> Option<f64> {
    sim.node("A")
        .and_then(|node| node.executor().latest(endpoint))
        .and_then(Value::as_f64)
}

#[test]
fn duplicate_and_reordered_delivery_is_idempotent() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.network().set_duplicate(true);
    sim.network().set_reorder_every(3);
    sim.network().set_reorder_extra(Duration::from_millis(10));
    sim.start().unwrap();
    sim.submit(Duration::ZERO, vec![(diamond.x.clone(), Value::F64(10.0))])
        .unwrap();

    assert!(sim.fault().is_none(), "{:?}", sim.fault());
    assert_eq!(latest(&sim, &diamond.c), Some(31.0));
    assert!(sim.coordinator().is_idle());
}

#[test]
fn a_missed_deadline_aborts_without_publishing_a_join() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    let before = latest(&sim, &diamond.c);

    // Every frame is later than the 500ms edge deadline.
    sim.network().set_delay(Duration::from_secs(1));
    sim.submit(Duration::ZERO, vec![(diamond.x.clone(), Value::F64(10.0))])
        .unwrap();

    assert!(sim.fault().is_some());
    assert!(sim.node("A").unwrap().is_faulted());
    assert!(sim.node("B").unwrap().is_faulted());
    assert_eq!(
        latest(&sim, &diamond.c),
        before,
        "the timed-out tag never committed"
    );
}

#[test]
fn dropped_frames_fault_on_the_deadline() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    let before = latest(&sim, &diamond.c);

    sim.network().set_drop_all(true);
    sim.submit_quiet(Duration::ZERO, vec![(diamond.x.clone(), Value::F64(10.0))])
        .unwrap();
    // The Begin frames were dropped; let the deadline fire and the Abort
    // through.
    sim.network().set_drop_all(false);
    sim.run().unwrap();

    assert!(sim.fault().is_some());
    assert!(sim.node("A").unwrap().is_faulted());
    assert!(sim.node("B").unwrap().is_faulted());
    assert_eq!(latest(&sim, &diamond.c), before);
}

#[test]
fn a_partition_healed_before_the_deadline_completes_the_tag() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    sim.network().partition(PeerId::node("B"));
    sim.submit_quiet(Duration::ZERO, vec![(diamond.x.clone(), Value::F64(10.0))])
        .unwrap();
    sim.network().advance_to(100_000_000);
    sim.network().heal(PeerId::node("B"));
    sim.run().unwrap();

    assert!(sim.fault().is_none(), "{:?}", sim.fault());
    assert_eq!(latest(&sim, &diamond.c), Some(31.0));
}

#[test]
fn a_provisional_before_its_begin_is_buffered() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut b = NodeRuntime::new(deployment.node("B").unwrap().clone(), &registry).unwrap();

    let early = Envelope::new(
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
    assert!(b.handle(early).unwrap().is_empty());
    assert!(b.fault().is_none());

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
    let out = b.handle(begin).unwrap();
    assert!(
        out.iter()
            .any(|env| matches!(env.frame, Frame::Ready { .. }))
    );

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
            .any(|env| matches!(env.frame, Frame::Committed { .. }))
    );
    assert_eq!(
        b.executor().latest(&diamond.b).and_then(Value::as_f64),
        Some(6.0)
    );
}

#[test]
fn transport_queue_overflow_is_bounded_and_faults_when_declared() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();

    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    sim.network().set_capacity(8);
    sim.network().set_overflow(Overflow::Fault);
    for _ in 0..100 {
        sim.send_frame(
            PeerId::node("A"),
            PeerId::Coordinator,
            Frame::Ready {
                epoch: Epoch(0),
                tag: Tag::start(Epoch(0)),
            },
        )
        .unwrap();
    }
    sim.run().unwrap();
    assert!(sim.network().dropped() > 0);
    assert!(sim.fault().is_some());

    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    sim.network().set_capacity(8);
    sim.network().set_overflow(Overflow::DropNewest);
    for _ in 0..100 {
        sim.send_frame(
            PeerId::node("A"),
            PeerId::Coordinator,
            Frame::Ready {
                epoch: Epoch(0),
                tag: Tag::start(Epoch(0)),
            },
        )
        .unwrap();
    }
    sim.run().unwrap();
    assert!(sim.network().dropped() > 0);
    assert!(sim.fault().is_none());
    assert!(sim.coordinator().is_idle());

    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    sim.network().set_capacity(8);
    sim.network().set_overflow(Overflow::DropOldest);
    for _ in 0..100 {
        sim.send_frame(
            PeerId::node("A"),
            PeerId::Coordinator,
            Frame::Ready {
                epoch: Epoch(0),
                tag: Tag::start(Epoch(0)),
            },
        )
        .unwrap();
    }
    sim.run().unwrap();
    assert!(sim.network().dropped() > 0);
    assert!(sim.fault().is_none());
    assert!(sim.coordinator().is_idle());

    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();
    sim.network().set_capacity(8);
    sim.network().set_overflow(Overflow::Backpressure);
    let mut saw_full = false;
    for _ in 0..100 {
        match sim.send_frame(
            PeerId::node("A"),
            PeerId::Coordinator,
            Frame::Ready {
                epoch: Epoch(0),
                tag: Tag::start(Epoch(0)),
            },
        ) {
            Ok(()) => {}
            Err(DistError::Link(LinkError::Full { .. })) => {
                saw_full = true;
                break;
            }
            Err(other) => panic!("unexpected send error: {other}"),
        }
    }
    assert!(saw_full, "backpressure must reject the overflowing send");
    sim.run().unwrap();
    assert!(sim.fault().is_none());
}

#[test]
fn frames_from_the_wrong_epoch_are_ignored() {
    let registry = registry();
    let diamond = diamond(&registry);
    let deployment = plan(&diamond.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    let wrong = Epoch(1);
    let wrong_tag = Tag::new(wrong, 0, 0);
    sim.send_frame(
        PeerId::Coordinator,
        PeerId::node("B"),
        Frame::Begin {
            epoch: wrong,
            tag: wrong_tag,
            initial: true,
            writes: Vec::new(),
        },
    )
    .unwrap();
    sim.send_frame(
        PeerId::node("A"),
        PeerId::node("B"),
        Frame::Provisional {
            epoch: wrong,
            tag: wrong_tag,
            edge: diamond.x_to_b,
            sequence: 1,
            update: RemoteUpdate::Value(Value::F64(99.0)),
        },
    )
    .unwrap();
    sim.send_frame(
        PeerId::node("B"),
        PeerId::Coordinator,
        Frame::Ready {
            epoch: wrong,
            tag: wrong_tag,
        },
    )
    .unwrap();
    sim.run().unwrap();

    assert!(sim.fault().is_none());
    assert!(sim.coordinator().is_idle());
    assert!(sim.node("B").unwrap().pending_tag().is_none());
}
