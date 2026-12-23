//! A two-node scenario trace replays over a fresh memory link and reproduces
//! both nodes' histories and commit lists.

use fugue_lang_core::dist::{SimStep, SimTrace, fixture};
use fugue_lang_core::ir::{Duration, NodeName, Value};

fn compare(
    left: &fugue_lang_core::dist::Sim,
    right: &fugue_lang_core::dist::Sim,
    plan: &fugue_lang_core::dist::DeploymentPlan,
) {
    for node in &plan.nodes {
        let left_node = left.node(node.node.as_str()).unwrap();
        let right_node = right.node(node.node.as_str()).unwrap();
        assert_eq!(
            left_node.executor().commits(),
            right_node.executor().commits(),
            "commit lists differ on {}",
            node.node
        );
        for endpoint in &node.graph.exports {
            assert_eq!(
                left_node.executor().history(endpoint),
                right_node.executor().history(endpoint),
                "history differs on {}",
                endpoint
            );
        }
    }
    assert_eq!(left.fault(), right.fault());
}

#[test]
fn a_scenario_trace_replays_the_two_node_diamond() {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let mut trace = SimTrace::new(&fixture.plan);
    trace
        .push(SimStep::Start)
        .push(SimStep::Submit {
            at: Duration::ZERO,
            writes: vec![(fixture.x.clone(), Value::F64(10.0))],
        })
        .push(SimStep::Submit {
            at: Duration::ZERO,
            writes: vec![(fixture.x.clone(), Value::F64(20.0))],
        });

    let first = trace.run(&registry).unwrap();
    let second = trace.run(&registry).unwrap();
    assert!(first.fault().is_none());
    assert!(second.fault().is_none());
    compare(&first, &second, &fixture.plan);

    let c_values: Vec<f64> = first
        .node("A")
        .unwrap()
        .executor()
        .history(&fixture.c)
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(c_values, vec![1.0, 31.0, 61.0]);
    assert!(!c_values.contains(&51.0));
}

#[test]
fn a_trace_with_duplication_and_reordering_replays() {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let mut trace = SimTrace::new(&fixture.plan);
    trace
        .push(SimStep::Start)
        .push(SimStep::Duplicate(true))
        .push(SimStep::ReorderEvery(3))
        .push(SimStep::Submit {
            at: Duration::ZERO,
            writes: vec![(fixture.x.clone(), Value::F64(10.0))],
        });

    let first = trace.run(&registry).unwrap();
    let second = trace.run(&registry).unwrap();
    compare(&first, &second, &fixture.plan);
    assert!(first.fault().is_none());
    assert_eq!(
        first
            .node("A")
            .unwrap()
            .executor()
            .latest(&fixture.c)
            .and_then(Value::as_f64),
        Some(31.0)
    );
}

#[test]
fn a_trace_with_partition_heal_replays() {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let mut trace = SimTrace::new(&fixture.plan);
    trace
        .push(SimStep::Start)
        .push(SimStep::Partition(NodeName::new("B")))
        .push(SimStep::SubmitQuiet {
            at: Duration::ZERO,
            writes: vec![(fixture.x.clone(), Value::F64(10.0))],
        })
        .push(SimStep::AdvanceTo(100_000_000))
        .push(SimStep::Heal(NodeName::new("B")))
        .push(SimStep::Run);

    let first = trace.run(&registry).unwrap();
    let second = trace.run(&registry).unwrap();
    compare(&first, &second, &fixture.plan);
    assert!(first.fault().is_none());
    assert_eq!(
        first
            .node("A")
            .unwrap()
            .executor()
            .latest(&fixture.c)
            .and_then(Value::as_f64),
        Some(31.0)
    );
}
