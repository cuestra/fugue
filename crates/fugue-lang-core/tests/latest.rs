//! Latest edges: depth-1 coalescing, tag-boundary sampling and staleness.

use fugue_lang_core::dist::{Envelope, Frame, NodeRuntime, PeerId, Sim, plan};
use fugue_lang_core::ir::{Duration, EdgeId, Endpoint, Epoch, Tag, Value};
use fugue_lang_core::sdk::{GraphBuilder, Registry};

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
    registry
}

struct LatestGraph {
    graph: fugue_lang_core::ir::Graph,
    track: Endpoint,
    use_out: Endpoint,
    edge: EdgeId,
}

fn latest_graph(registry: &Registry) -> LatestGraph {
    let mut builder = GraphBuilder::new("latest", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let track = builder.declare_input::<f64>("track", None::<f64>).unwrap();
    let use_op = builder
        .instantiate("use", "test.mul2", Default::default())
        .unwrap();
    let use_in = builder.sink::<f64>(&use_op, "x").unwrap();
    let use_out = builder.signal::<f64>(&use_op, "out").unwrap();
    let edge = builder.connect_latest(&track, &use_in).unwrap();
    builder.place_signal(&track, "A").unwrap();
    builder.place(&use_op, "B").unwrap();
    builder.export(&use_out).unwrap();
    LatestGraph {
        graph: builder.build().unwrap(),
        track: track.endpoint().clone(),
        use_out: use_out.endpoint().clone(),
        edge,
    }
}

fn latest_value(sim: &Sim, endpoint: &Endpoint) -> Option<f64> {
    sim.node("B")
        .and_then(|node| node.executor().latest(endpoint))
        .and_then(Value::as_f64)
}

fn send_latest(sim: &mut Sim, edge: &EdgeId, at_ns: i64, sequence: u64, value: f64) {
    sim.send_frame(
        PeerId::node("A"),
        PeerId::node("B"),
        Frame::Latest {
            epoch: Epoch(0),
            tag: Tag::new(Epoch(0), at_ns, 0),
            edge: edge.clone(),
            sequence,
            value: Value::F64(value),
        },
    )
    .unwrap();
}

#[test]
fn latest_updates_coalesce_and_are_sampled_at_the_next_tag() {
    let registry = registry();
    let latest = latest_graph(&registry);
    let deployment = plan(&latest.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    // One hundred updates arrive with no tag in between. The depth-1 cache
    // keeps only the newest.
    for index in 0u64..100 {
        send_latest(
            &mut sim,
            &latest.edge,
            index as i64,
            index + 1,
            index as f64 + 1.0,
        );
    }
    sim.run().unwrap();
    let cached = sim.node("B").unwrap().latest_cached(&latest.edge).unwrap();
    assert_eq!(cached.value, Value::F64(100.0));
    assert_eq!(cached.sequence, 100);

    // An older update arriving later is dropped.
    send_latest(&mut sim, &latest.edge, 50, 999, 999.0);
    sim.run().unwrap();
    assert_eq!(
        sim.node("B")
            .unwrap()
            .latest_cached(&latest.edge)
            .unwrap()
            .value,
        Value::F64(100.0)
    );

    // A tag samples the cache once, not once per update.
    sim.submit(Duration::from_secs(1), Vec::new()).unwrap();
    assert_eq!(latest_value(&sim, &latest.use_out), Some(200.0));
    let status = sim.node("B").unwrap().latest_status(&latest.edge).unwrap();
    assert_eq!(status.value, Value::F64(100.0));
    assert_eq!(status.tag, Tag::new(Epoch(0), 99, 0));
    assert_eq!(status.sampled_at, Tag::new(Epoch(0), 1_000_000_000, 0));
    assert_eq!(status.staleness_ns, 1_000_000_000 - 99);

    // The same held value is sampled again on the next tag; staleness grows
    // but the graph value does not change.
    sim.submit(Duration::from_secs(2), Vec::new()).unwrap();
    assert_eq!(latest_value(&sim, &latest.use_out), Some(200.0));
    let status = sim.node("B").unwrap().latest_status(&latest.edge).unwrap();
    assert_eq!(status.sampled_at, Tag::new(Epoch(0), 2_000_000_000, 0));
    assert_eq!(status.staleness_ns, 2_000_000_000 - 99);
}

#[test]
fn an_update_that_arrives_during_a_tag_waits_for_the_next_one() {
    let registry = registry();
    let latest = latest_graph(&registry);
    let deployment = plan(&latest.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    send_latest(&mut sim, &latest.edge, 0, 1, 100.0);
    sim.run().unwrap();
    sim.submit(Duration::from_secs(1), Vec::new()).unwrap();
    assert_eq!(latest_value(&sim, &latest.use_out), Some(200.0));

    // A new latest value arrives while no tag is pending. It is cached, but
    // the graph still holds the previous sample until the next Begin.
    send_latest(&mut sim, &latest.edge, 2_000_000_000, 2, 200.0);
    sim.run().unwrap();
    assert_eq!(
        sim.node("B")
            .unwrap()
            .latest_cached(&latest.edge)
            .unwrap()
            .value,
        Value::F64(200.0)
    );
    assert_eq!(
        latest_value(&sim, &latest.use_out),
        Some(200.0),
        "the unsampled update must not reach the graph"
    );
    assert_eq!(
        sim.node("B")
            .unwrap()
            .latest_status(&latest.edge)
            .unwrap()
            .sampled_at,
        Tag::new(Epoch(0), 1_000_000_000, 0)
    );

    sim.submit(Duration::from_secs(2), Vec::new()).unwrap();
    assert_eq!(latest_value(&sim, &latest.use_out), Some(400.0));
    let status = sim.node("B").unwrap().latest_status(&latest.edge).unwrap();
    assert_eq!(status.sampled_at, Tag::new(Epoch(0), 2_000_000_000, 0));
    assert_eq!(status.staleness_ns, 0);
}

#[test]
fn a_sample_becomes_visible_and_counted_only_when_the_tag_commits() {
    let registry = registry();
    let latest = latest_graph(&registry);
    let deployment = plan(&latest.graph).unwrap();
    let mut b = NodeRuntime::new(deployment.node("B").unwrap().clone(), &registry).unwrap();

    let tag0 = Tag::start(Epoch(0));
    let out = b
        .handle(Envelope::new(
            PeerId::Coordinator,
            PeerId::node("B"),
            Frame::Begin {
                epoch: Epoch(0),
                tag: tag0,
                initial: true,
                writes: Vec::new(),
            },
        ))
        .unwrap();
    assert!(out.iter().any(|e| matches!(e.frame, Frame::Ready { .. })));
    b.handle(Envelope::new(
        PeerId::Coordinator,
        PeerId::node("B"),
        Frame::Commit {
            epoch: Epoch(0),
            tag: tag0,
        },
    ))
    .unwrap();

    b.handle(Envelope::new(
        PeerId::node("A"),
        PeerId::node("B"),
        Frame::Latest {
            epoch: Epoch(0),
            tag: Tag::new(Epoch(0), 0, 1),
            edge: latest.edge.clone(),
            sequence: 1,
            value: Value::F64(5.0),
        },
    ))
    .unwrap();

    let tag1 = Tag::new(Epoch(0), 0, 1);
    let out = b
        .handle(Envelope::new(
            PeerId::Coordinator,
            PeerId::node("B"),
            Frame::Begin {
                epoch: Epoch(0),
                tag: tag1,
                initial: false,
                writes: Vec::new(),
            },
        ))
        .unwrap();
    assert!(out.iter().any(|e| matches!(e.frame, Frame::Ready { .. })));
    assert!(
        b.latest_status(&latest.edge).is_none(),
        "a staged sample is not yet a committed sample"
    );
    assert_eq!(
        b.executor().latest(&latest.use_out),
        None,
        "the graph must not see the sample before commit"
    );
    assert_eq!(
        b.latest_cached(&latest.edge).unwrap().value,
        Value::F64(5.0)
    );

    let out = b
        .handle(Envelope::new(
            PeerId::Coordinator,
            PeerId::node("B"),
            Frame::Commit {
                epoch: Epoch(0),
                tag: tag1,
            },
        ))
        .unwrap();
    assert!(
        out.iter()
            .any(|e| matches!(e.frame, Frame::Committed { .. }))
    );
    assert_eq!(
        b.executor().latest(&latest.use_out),
        Some(&Value::F64(10.0))
    );
    assert_eq!(b.latest_status(&latest.edge).unwrap().sampled_at, tag1);
}

#[test]
fn a_real_producer_sends_latest_after_commit_and_the_consumer_one_tag_later() {
    let registry = registry();
    let latest = latest_graph(&registry);
    let deployment = plan(&latest.graph).unwrap();
    let mut sim = Sim::new(&deployment, &registry).unwrap();
    sim.start().unwrap();

    assert_eq!(latest_value(&sim, &latest.use_out), None);
    sim.submit(
        Duration::ZERO,
        vec![(latest.track.clone(), Value::F64(5.0))],
    )
    .unwrap();

    // A sent the latest value after committing; B has it cached but has not
    // sampled it into the graph yet.
    assert_eq!(
        sim.node("B")
            .unwrap()
            .latest_cached(&latest.edge)
            .unwrap()
            .value,
        Value::F64(5.0)
    );
    assert_eq!(latest_value(&sim, &latest.use_out), None);

    sim.submit(Duration::from_secs(1), Vec::new()).unwrap();
    assert_eq!(latest_value(&sim, &latest.use_out), Some(10.0));
    let status = sim.node("B").unwrap().latest_status(&latest.edge).unwrap();
    assert_eq!(status.tag, Tag::new(Epoch(0), 0, 1));
    assert_eq!(status.sampled_at, Tag::new(Epoch(0), 1_000_000_000, 0));
    assert_eq!(status.staleness_ns, 1_000_000_000);
}
