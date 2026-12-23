//! Resumable tags: begin, deliver remote progress, commit or abort.
//!
//! These tests use an ordinary declared input as the fake remote source, so
//! they exercise the executor without a transport. The graph shape is the same
//! one the node runtime will use: a marked source blocks its dependants until a
//! marker arrives, while unrelated producers are free to run and stage outgoing
//! values.

use std::sync::Arc;

use fugue_lang_core::ir::{
    ClockId, Duration, Epoch, ExecutionClass, ParamMap, PortSchema, Tag, Trigger, Value,
    schema::signal_of,
};
use fugue_lang_core::runtime::{ExecError, Executor, RemoteUpdate};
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
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
}

#[test]
fn a_remote_input_blocks_a_tag_and_then_commits() {
    let registry = registry();
    let mut builder = GraphBuilder::new("resumable", &registry);
    let remote = builder.declare_input::<f64>("remote", None::<f64>).unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let sum = builder
        .fn2::<f64, f64, f64>("sum", "test.add", &x, &remote)
        .unwrap();
    builder.export(&sum).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.mark_remote_input(remote.endpoint()).unwrap();
    exec.begin_initial().unwrap();

    // The join is dirty but cannot run without the remote marker, and it is
    // not observable before commit.
    assert!(!exec.is_ready());
    assert_eq!(exec.awaiting(), vec![remote.endpoint().clone()]);
    assert!(exec.history(sum.endpoint()).is_empty());
    assert!(matches!(exec.commit(), Err(ExecError::NotReady { .. })));

    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(5.0)))
        .unwrap();
    assert!(exec.is_ready());
    exec.commit().unwrap();
    assert_eq!(exec.latest(sum.endpoint()), Some(&Value::F64(5.0)));
    assert_eq!(exec.commits().len(), 1);

    // A later tag with a local write and a no-change remote marker: the join
    // must use the remote source's committed value.
    exec.begin(
        Tag::new(Epoch(0), 0, 1),
        vec![(x.endpoint().clone(), Value::F64(1.0))],
    )
    .unwrap();
    assert!(!exec.is_ready());
    assert_eq!(exec.awaiting(), vec![remote.endpoint().clone()]);
    assert_eq!(
        exec.latest(sum.endpoint()),
        Some(&Value::F64(5.0)),
        "the new tag must not be visible before commit"
    );
    assert!(exec.is_settled(x.endpoint()).unwrap());
    assert!(!exec.is_settled(sum.endpoint()).unwrap());
    assert!(matches!(
        exec.staged(sum.endpoint()),
        Err(ExecError::NotSettled { .. })
    ));

    exec.apply_remote(remote.endpoint(), RemoteUpdate::NoChange)
        .unwrap();
    assert!(exec.is_ready());
    assert!(exec.is_settled(sum.endpoint()).unwrap());
    assert_eq!(
        exec.staged(sum.endpoint()).unwrap(),
        RemoteUpdate::Value(Value::F64(6.0))
    );
    exec.commit().unwrap();
    assert_eq!(exec.latest(sum.endpoint()), Some(&Value::F64(6.0)));
    assert_eq!(exec.commits().len(), 2);
}

#[test]
fn abort_discards_staged_values_and_effects() {
    let registry = registry();
    let mut builder = GraphBuilder::new("abort", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.capture::<f64>("tap", "a-tap", &a).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.take_effects();

    exec.begin(
        Tag::new(Epoch(0), 0, 1),
        vec![(x.endpoint().clone(), Value::F64(3.0))],
    )
    .unwrap();
    assert_eq!(
        exec.staged(a.endpoint()).unwrap(),
        RemoteUpdate::Value(Value::F64(6.0))
    );
    assert!(
        exec.effects().is_empty(),
        "effects are queued, not committed"
    );
    exec.abort().unwrap();

    assert!(exec.effects().is_empty(), "abort drops queued effects");
    assert_eq!(exec.latest(a.endpoint()), Some(&Value::F64(0.0)));
    assert_eq!(exec.commits().len(), 1);
    assert!(exec.pending_tag().is_none());
    assert!(matches!(exec.abort(), Err(ExecError::NotPending)));

    // The same graph does queue an effect when the tag commits.
    exec.begin(
        Tag::new(Epoch(0), 0, 2),
        vec![(x.endpoint().clone(), Value::F64(3.0))],
    )
    .unwrap();
    exec.commit().unwrap();
    assert_eq!(exec.effects().len(), 1);
}

#[test]
fn a_transaction_applies_multiple_writes_atomically() {
    let registry = registry();
    let mut builder = GraphBuilder::new("transaction", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let y = builder.declare_input::<f64>("y", Some(0.0)).unwrap();
    let sum = builder
        .fn2::<f64, f64, f64>("sum", "test.add", &x, &y)
        .unwrap();
    builder.export(&sum).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    exec.begin(
        Tag::new(Epoch(0), 0, 1),
        vec![
            (x.endpoint().clone(), Value::F64(2.0)),
            (y.endpoint().clone(), Value::F64(3.0)),
        ],
    )
    .unwrap();
    assert_eq!(
        exec.staged(sum.endpoint()).unwrap(),
        RemoteUpdate::Value(Value::F64(5.0))
    );
    exec.commit().unwrap();
    assert_eq!(exec.latest(sum.endpoint()), Some(&Value::F64(5.0)));

    // One bad write rejects the whole batch before anything is staged.
    let commits = exec.commits().len();
    let error = exec
        .begin(
            Tag::new(Epoch(0), 0, 2),
            vec![
                (x.endpoint().clone(), Value::F64(4.0)),
                (
                    y.endpoint().clone(),
                    Value::String("not a number".to_owned()),
                ),
            ],
        )
        .expect_err("the batch must fail schema validation");
    assert!(matches!(error, ExecError::SchemaMismatch { .. }), "{error}");
    assert!(exec.pending_tag().is_none());
    assert_eq!(exec.commits().len(), commits);
    assert_eq!(exec.latest(sum.endpoint()), Some(&Value::F64(5.0)));

    let error = exec
        .begin(
            Tag::new(Epoch(0), 0, 2),
            vec![
                (x.endpoint().clone(), Value::F64(6.0)),
                (x.endpoint().clone(), Value::F64(7.0)),
            ],
        )
        .expect_err("a duplicate write is ambiguous");
    assert!(matches!(error, ExecError::DuplicateWrite { .. }), "{error}");
    assert!(exec.pending_tag().is_none());
}

#[test]
fn remote_markers_are_checked_against_source_history() {
    let registry = registry();
    let mut builder = GraphBuilder::new("markers", &registry);
    let remote = builder.declare_input::<f64>("remote", None::<f64>).unwrap();
    builder.export(&remote).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph.clone(), &registry).unwrap();
    exec.mark_remote_input(remote.endpoint()).unwrap();
    exec.begin_initial().unwrap();
    // A source with no committed value must not report NoChange.
    let error = exec
        .apply_remote(remote.endpoint(), RemoteUpdate::NoChange)
        .expect_err("no change without a value is a protocol fault");
    assert!(
        matches!(error, ExecError::RemoteNoChangeWithoutValue { .. }),
        "{error}"
    );
    exec.abort().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.mark_remote_input(remote.endpoint()).unwrap();
    exec.begin_initial().unwrap();
    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(5.0)))
        .unwrap();
    exec.commit().unwrap();

    exec.begin(Tag::new(Epoch(0), 0, 1), Vec::new()).unwrap();
    assert!(matches!(
        exec.apply_remote(remote.endpoint(), RemoteUpdate::Absent),
        Err(ExecError::RemoteAbsentAfterValue { .. })
    ));
    exec.abort().unwrap();

    exec.begin(Tag::new(Epoch(0), 0, 2), Vec::new()).unwrap();
    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(6.0)))
        .unwrap();
    // The same marker is idempotent; a different one is a conflict.
    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(6.0)))
        .unwrap();
    assert!(matches!(
        exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(7.0))),
        Err(ExecError::RemoteConflict { .. })
    ));
    exec.abort().unwrap();
}

#[test]
fn tags_must_increase_and_only_one_is_in_flight() {
    let registry = registry();
    let mut builder = GraphBuilder::new("tags", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    exec.begin(Tag::new(Epoch(0), 0, 1), Vec::new()).unwrap();
    assert!(matches!(
        exec.begin(Tag::new(Epoch(0), 0, 2), Vec::new()),
        Err(ExecError::PendingTag { .. })
    ));
    assert!(matches!(
        exec.emit(x.endpoint(), 1.0),
        Err(ExecError::PendingTag { .. })
    ));
    assert!(matches!(
        exec.advance_by(Duration::from_secs(1)),
        Err(ExecError::PendingTag { .. })
    ));
    exec.abort().unwrap();

    assert!(matches!(
        exec.begin(Tag::new(Epoch(0), 0, 0), Vec::new()),
        Err(ExecError::TagOutOfOrder { .. })
    ));
    assert!(matches!(
        exec.begin(Tag::new(Epoch(1), 0, 2), Vec::new()),
        Err(ExecError::WrongEpoch { .. })
    ));
    exec.begin(Tag::new(Epoch(0), 0, 2), Vec::new()).unwrap();
    exec.commit().unwrap();
    assert_eq!(exec.commits().len(), 2);
    assert!(matches!(exec.commit(), Err(ExecError::NotPending)));
    assert!(matches!(exec.abort(), Err(ExecError::NotPending)));
}

#[test]
fn only_externally_driven_sources_can_be_remote() {
    let registry = registry();
    let mut builder = GraphBuilder::new("sources", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    assert!(matches!(
        exec.mark_remote_input(a.endpoint()),
        Err(ExecError::NotRemoteInput { .. })
    ));
    assert!(matches!(
        exec.apply_remote(x.endpoint(), RemoteUpdate::NoChange),
        Err(ExecError::NotPending)
    ));

    exec.start().unwrap();
    exec.begin(Tag::new(Epoch(0), 0, 1), Vec::new()).unwrap();
    assert!(matches!(
        exec.apply_remote(x.endpoint(), RemoteUpdate::NoChange),
        Err(ExecError::NotRemoteInput { .. })
    ));
    exec.abort().unwrap();

    // Marking a host input makes it network-fed, so a host transaction cannot
    // write it too.
    exec.mark_remote_input(x.endpoint()).unwrap();
    assert!(matches!(
        exec.begin(
            Tag::new(Epoch(0), 0, 2),
            vec![(x.endpoint().clone(), Value::F64(1.0))],
        ),
        Err(ExecError::CannotWriteRemote { .. })
    ));
}

#[test]
fn a_remote_fault_discards_the_tag_and_the_executor_recovers() {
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
                return Err(OperatorError::new(format!("refusing `{value}`")));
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
                    trigger: Trigger::OnDirty,
                },
                Arc::new(|_params: &ParamMap| {
                    Ok(Box::new(Flaky {
                        calls: std::cell::Cell::new(0),
                    }) as Box<dyn ControlOperator>)
                }),
            )
            .summary("faults on its second evaluation"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("fault", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let f = builder
        .instantiate("f", "test.flaky", ParamMap::new())
        .unwrap();
    let f_in = builder.sink::<f64>(&f, "x").unwrap();
    let f_out = builder.signal::<f64>(&f, "out").unwrap();
    builder.connect(&x, &f_in).unwrap();
    builder.export(&f_out).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    let error = exec
        .begin(
            Tag::new(Epoch(0), 0, 1),
            vec![(x.endpoint().clone(), Value::F64(1.0))],
        )
        .expect_err("the operator must fault");
    assert!(matches!(error, ExecError::OperatorFault { .. }), "{error}");
    assert!(exec.pending_tag().is_none());
    assert_eq!(exec.commits().len(), 1);
    assert_eq!(exec.diagnostics().len(), 1);

    // The next tag runs after the fault; the failed tag published nothing.
    exec.begin(
        Tag::new(Epoch(0), 0, 2),
        vec![(x.endpoint().clone(), Value::F64(2.0))],
    )
    .unwrap();
    exec.commit().unwrap();
    assert_eq!(exec.latest(f_out.endpoint()), Some(&Value::F64(2.0)));
    assert_eq!(exec.commits().len(), 2);
}

#[test]
fn the_initial_tag_waits_for_every_marked_remote_input() {
    let registry = registry();
    let mut builder = GraphBuilder::new("two-remotes", &registry);
    let left = builder.declare_input::<f64>("left", None::<f64>).unwrap();
    let right = builder.declare_input::<f64>("right", None::<f64>).unwrap();
    let sum = builder
        .fn2::<f64, f64, f64>("sum", "test.add", &left, &right)
        .unwrap();
    builder.export(&sum).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.mark_remote_input(left.endpoint()).unwrap();
    exec.mark_remote_input(right.endpoint()).unwrap();
    exec.begin_initial().unwrap();

    exec.apply_remote(left.endpoint(), RemoteUpdate::Value(Value::F64(2.0)))
        .unwrap();
    assert!(!exec.is_ready(), "the second edge is still missing");
    assert_eq!(exec.awaiting(), vec![right.endpoint().clone()]);

    exec.apply_remote(right.endpoint(), RemoteUpdate::Value(Value::F64(3.0)))
        .unwrap();
    assert!(exec.is_ready());
    exec.commit().unwrap();
    assert_eq!(exec.latest(sum.endpoint()), Some(&Value::F64(5.0)));
}

#[test]
fn an_operator_downstream_of_an_unresolved_remote_does_not_run_early() {
    // z depends on y, and y depends on the remote r. A local change to w makes
    // z dirty before r has reported. z must wait for r: otherwise it would
    // publish a provisional 3 and then re-run to 7 when r arrives, double
    // evaluating its effect.
    let registry = registry();
    let mut builder = GraphBuilder::new("transitive", &registry);
    let remote = builder.declare_input::<f64>("remote", None::<f64>).unwrap();
    let w = builder.declare_input::<f64>("w", Some(0.0)).unwrap();
    let y = builder.fn1::<f64, f64>("y", "test.mul2", &remote).unwrap();
    let z = builder
        .fn2::<f64, f64, f64>("z", "test.add", &y, &w)
        .unwrap();
    builder.capture::<f64>("tap", "z-tap", &z).unwrap();
    builder.export(&z).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.mark_remote_input(remote.endpoint()).unwrap();
    exec.begin_initial().unwrap();
    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(1.0)))
        .unwrap();
    exec.commit().unwrap();
    exec.take_effects();
    assert_eq!(exec.latest(z.endpoint()), Some(&Value::F64(2.0)));

    exec.begin(
        Tag::new(Epoch(0), 0, 1),
        vec![(w.endpoint().clone(), Value::F64(1.0))],
    )
    .unwrap();
    assert!(!exec.is_ready());
    assert!(
        !exec.is_settled(y.endpoint()).unwrap(),
        "y is downstream of the unresolved remote even though it is not dirty"
    );
    assert!(!exec.is_settled(z.endpoint()).unwrap());
    assert!(matches!(
        exec.staged(z.endpoint()),
        Err(ExecError::NotSettled { .. })
    ));

    exec.apply_remote(remote.endpoint(), RemoteUpdate::Value(Value::F64(3.0)))
        .unwrap();
    exec.commit().unwrap();

    let values: Vec<f64> = exec
        .history(z.endpoint())
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(values, vec![2.0, 7.0], "z never published the early 3");
    let effects = exec.take_effects();
    assert_eq!(effects.len(), 1, "one evaluation, one effect");
    assert_eq!(effects[0].payload[0].1, Value::F64(7.0));
}

#[test]
fn a_clock_is_not_a_distributed_cause_but_the_clocked_initial_still_works() {
    // Sanity check that the resumable initial path keeps the clock-triggered
    // exclusion: a clocked operator reports its declared initial state only
    // when a tick exists.
    let mut registry = registry();
    struct Ticker;
    impl ControlOperator for Ticker {
        fn evaluate(
            &mut self,
            _ctx: &EvalContext,
            _inputs: &InputSnapshot<'_>,
            outputs: &mut OutputBatch<'_>,
            _effects: &mut EffectBatch<'_>,
        ) -> Result<(), OperatorError> {
            outputs
                .set("out", 1.0)
                .map_err(|error| OperatorError::new(error.to_string()))
        }
    }
    registry
        .register(
            OperatorDescriptor::new(
                "test.ticker",
                "0.1.0",
                vec![PortSchema::output("out", signal_of::<f64>())],
                ExecutionClass::Stateful {
                    trigger: Trigger::OnClock(ClockId::new("beat")),
                },
                Arc::new(|_params: &ParamMap| Ok(Box::new(Ticker) as Box<dyn ControlOperator>)),
            )
            .summary("ticks"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("clock", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let ticker = builder
        .instantiate("tick", "test.ticker", ParamMap::new())
        .unwrap();
    let out = builder.signal::<f64>(&ticker, "out").unwrap();
    builder.export(&out).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    assert!(exec.history(out.endpoint()).is_empty());
    exec.advance_by(Duration::from_secs(1)).unwrap();
    assert_eq!(exec.latest(out.endpoint()), Some(&Value::F64(1.0)));
}
