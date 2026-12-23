//! Semantic conformance for the things that are easy to get subtly wrong:
//! absence versus zero, replacement versus change, microstep ordering when two
//! causes land on one instant, and the guards that stop a bad graph from
//! hanging.

use std::sync::Arc;

use fugue_lang_core::ir::{
    ClockId, Duration, ExecutionClass, ParamMap, PortSchema, Trigger, Value, schema::signal_of,
};
use fugue_lang_core::runtime::{ExecError, Executor};
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

fn arithmetic_registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
    registry
}

/// A clock-triggered counter, used to give an instant two independent causes.
struct Ticker {
    ticks: f64,
}

impl ControlOperator for Ticker {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        self.ticks += 1.0;
        outputs
            .set("out", self.ticks)
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

fn ticker_registry() -> Registry {
    let mut registry = arithmetic_registry();
    registry
        .register(
            OperatorDescriptor::new(
                "test.ticker",
                "0.1.0",
                vec![PortSchema::output("out", signal_of::<f64>())],
                ExecutionClass::Stateful {
                    trigger: Trigger::OnClock(ClockId::new("beat")),
                },
                Arc::new(|_params: &ParamMap| {
                    Ok(Box::new(Ticker { ticks: 0.0 }) as Box<dyn ControlOperator>)
                }),
            )
            .summary("counts clock ticks"),
        )
        .unwrap();
    registry
}

#[test]
fn an_input_without_an_initial_value_is_absent_not_zero() {
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("absence", &registry);
    // No initial value: the signal is absent until the host writes it (§5).
    let x = builder.declare_input::<f64>("x", None::<f64>).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    // The pure lift had no input update, so it wrote nothing: silence is not a
    // value, and certainly not zero.
    assert_eq!(exec.latest(a.endpoint()), None);
    assert!(exec.history(a.endpoint()).is_empty());

    exec.emit(x.endpoint(), 3.0).unwrap();
    assert_eq!(exec.latest(a.endpoint()), Some(&Value::F64(6.0)));
}

#[test]
fn a_signal_update_is_a_replacement_not_a_change_filter() {
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("replacement", &registry);
    let x = builder.declare_input::<f64>("x", Some(1.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.emit(x.endpoint(), 10.0).unwrap();
    exec.emit(x.endpoint(), 10.0).unwrap();

    // Committing the same value twice still commits twice. §5 makes
    // "did it actually change?" the job of an explicit `changes()` operator,
    // not of the commit rule.
    let values: Vec<f64> = exec
        .values(a.endpoint())
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert_eq!(values, vec![2.0, 20.0, 20.0]);
    assert_eq!(exec.commits().len(), 3);
}

#[test]
fn a_tick_and_a_host_write_on_one_instant_are_separate_microsteps() {
    let registry = ticker_registry();
    let mut builder = GraphBuilder::new("instants", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let ticker = builder
        .instantiate("tick", "test.ticker", ParamMap::new())
        .unwrap();
    let ticks = builder.signal::<f64>(&ticker, "out").unwrap();
    let x = builder.declare_input::<f64>("x", None::<f64>).unwrap();
    let doubled = builder.fn1::<f64, f64>("double", "test.mul2", &x).unwrap();
    builder.export(&ticks).unwrap();
    builder.export(&doubled).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    // The clock-triggered ticker has not run yet: it reports its declared
    // initial outputs (none), so nothing about it is published at logical zero.
    assert!(exec.history(ticks.endpoint()).is_empty());

    // A host write timestamped for exactly the same instant as the tick.
    exec.schedule_input(x.endpoint(), 10.0, Duration::from_secs(1))
        .unwrap();
    exec.advance_by(Duration::from_secs(1)).unwrap();

    let commits: Vec<(i64, u32)> = exec
        .commits()
        .iter()
        .map(|tag| (tag.logical_ns, tag.microstep))
        .collect();
    assert_eq!(
        commits,
        vec![(0, 0), (1_000_000_000, 0), (1_000_000_000, 1)],
        "one instant, two causes, two microsteps"
    );

    // Ordering follows §5: priority, then stable origin, then sequence. The
    // tick's origin (`clock:beat`) sorts before the host's, so the tick
    // computes against the pre-write graph and the host write follows in the
    // next microstep of the same instant.
    let tick_record = exec.history(ticks.endpoint())[0].clone();
    assert_eq!(tick_record.0.microstep, 0);
    assert_eq!(tick_record.1, Value::F64(1.0));

    let doubled_record = exec.history(doubled.endpoint())[0].clone();
    assert_eq!(doubled_record.0.microstep, 1);
    assert_eq!(doubled_record.1, Value::F64(20.0));
    assert_eq!(doubled_record.0.logical_ns, tick_record.0.logical_ns);
}

#[test]
fn a_declared_source_priority_beats_arrival_order() {
    // §5 orders simultaneous occurrences by declared priority first, then by
    // stable origin, then by sequence. Two host writes carry the same origin,
    // so without a declaration they would run in arrival order; the declaration
    // is what makes `urgent` run first even though it was scheduled second.
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("priorities", &registry);
    let urgent = builder.declare_input::<f64>("urgent", None::<f64>).unwrap();
    builder.set_source_priority(&urgent, 10).unwrap();
    let background = builder
        .declare_input::<f64>("background", None::<f64>)
        .unwrap();
    builder.export(&urgent).unwrap();
    builder.export(&background).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.schedule_input(background.endpoint(), 1.0, Duration::from_secs(1))
        .unwrap();
    exec.schedule_input(urgent.endpoint(), 2.0, Duration::from_secs(1))
        .unwrap();
    exec.advance_by(Duration::from_secs(1)).unwrap();

    let urgent_tag = exec.history(urgent.endpoint())[0].0;
    let background_tag = exec.history(background.endpoint())[0].0;
    assert_eq!(urgent_tag.logical_ns, background_tag.logical_ns);
    assert_eq!(
        urgent_tag.microstep, 0,
        "the declared priority wins, not the arrival order"
    );
    assert_eq!(background_tag.microstep, 1);
}

#[test]
fn writes_without_a_declared_priority_keep_arrival_order() {
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("priorities", &registry);
    let first = builder.declare_input::<f64>("first", None::<f64>).unwrap();
    let second = builder.declare_input::<f64>("second", None::<f64>).unwrap();
    builder.export(&first).unwrap();
    builder.export(&second).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.schedule_input(first.endpoint(), 1.0, Duration::from_secs(1))
        .unwrap();
    exec.schedule_input(second.endpoint(), 2.0, Duration::from_secs(1))
        .unwrap();
    exec.advance_by(Duration::from_secs(1)).unwrap();

    assert_eq!(exec.history(first.endpoint())[0].0.microstep, 0);
    assert_eq!(exec.history(second.endpoint())[0].0.microstep, 1);
}

#[test]
fn a_past_instant_is_rejected_rather_than_applied_late() {
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("late", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.advance_by(Duration::from_secs(2)).unwrap();

    match exec.schedule_input(x.endpoint(), 1.0, Duration::from_secs(1)) {
        Err(ExecError::LateInput { at_ns, now_ns, .. }) => {
            assert_eq!(at_ns, 1_000_000_000);
            assert_eq!(now_ns, 2_000_000_000);
        }
        other => panic!("expected a late-input rejection, got {other:?}"),
    }
    // Rejected, not applied: the committed value is untouched.
    assert_eq!(exec.latest(a.endpoint()), Some(&Value::F64(0.0)));
}

#[test]
fn the_microstep_and_evaluation_budgets_bite() {
    let registry = arithmetic_registry();
    let mut builder = GraphBuilder::new("bounds", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    let b = builder.fn1::<f64, f64>("b", "test.mul2", &x).unwrap();
    builder.export(&a).unwrap();
    builder.export(&b).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph.clone(), &registry).unwrap();
    exec.limits_mut().max_microsteps_per_instant = 2;
    exec.start().unwrap();
    exec.emit(x.endpoint(), 1.0).unwrap();
    match exec.emit(x.endpoint(), 2.0) {
        Err(ExecError::MicrostepLimit { instant_ns, limit }) => {
            assert_eq!(instant_ns, 0);
            assert_eq!(limit, 2);
        }
        other => panic!("expected the microstep limit, got {other:?}"),
    }

    let mut exec = Executor::new(graph.clone(), &registry).unwrap();
    exec.limits_mut().max_operator_evaluations_per_tag = 1;
    match exec.start() {
        Err(ExecError::TagBudgetExceeded { limit, .. }) => assert_eq!(limit, 1),
        other => panic!("expected the tag budget, got {other:?}"),
    }
}
