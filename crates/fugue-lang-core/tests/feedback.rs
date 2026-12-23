//! Delayed feedback, virtual time, and the clock trigger that makes feedback
//! possible at all.
//!
//! §5 rejects cycles of instantaneous dependencies and requires "an explicit
//! delay or state operator that reads a previous committed value". This file
//! exercises both halves of that sentence: the feedback edge is explicitly
//! delayed, and the operator that reads it is stateful with a declared clock
//! trigger. Remove either and the graph does not run — one is a validation
//! error, the other a graph that silently never advances.

use std::sync::Arc;

use fugue_lang_core::ir::{
    ClockId, Duration, ExecutionClass, ParamMap, PortSchema, Trigger, Update, Value,
    schema::signal_of,
};
use fugue_lang_core::runtime::Executor;
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

/// A counter that emits its state every tick and advances by `step` whenever
/// the delayed self-edge delivers a value.
///
/// The interesting case is the first tick: the delayed input has no previous
/// commit to report, so the operator sees an explicit no-change and keeps its
/// declared initial state. It must not treat silence as zero — that
/// distinction is the whole point of §5's progress rule.
struct Counter {
    step: f64,
    state: f64,
}

impl Counter {
    fn new(step: f64, initial: f64) -> Self {
        Self {
            step,
            state: initial,
        }
    }
}

impl ControlOperator for Counter {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let delivered = inputs
            .update::<f64>("prev")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        if let Update::Value(_) = delivered {
            self.state += self.step;
        }
        outputs
            .set("out", self.state)
            .map_err(|error| OperatorError::new(error.to_string()))
    }

    fn initial_outputs(&self) -> Vec<(String, Value)> {
        vec![("out".to_owned(), Value::F64(self.state))]
    }
}

fn registry(clock: &str) -> Registry {
    let mut registry = Registry::new();
    let clock = ClockId::new(clock);
    registry
        .register(
            OperatorDescriptor::new(
                "test.counter",
                "0.1.0",
                vec![
                    PortSchema::input("prev", signal_of::<f64>()),
                    PortSchema::output("out", signal_of::<f64>()),
                ],
                ExecutionClass::Stateful {
                    trigger: Trigger::OnClock(clock),
                },
                Arc::new(|params: &ParamMap| {
                    let step = params.f64("step").unwrap_or(1.0);
                    let initial = params.f64("initial").unwrap_or(0.0);
                    Ok(Box::new(Counter::new(step, initial)) as Box<dyn ControlOperator>)
                }),
            )
            .summary("counts ticks, fed by an explicitly delayed self edge"),
        )
        .unwrap();
    registry
}

#[test]
fn delayed_self_edge_advances_once_per_tick() {
    let registry = registry("beat");
    let mut builder = GraphBuilder::new("feedback", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let counter = builder
        .instantiate(
            "count",
            "test.counter",
            ParamMap::new().with("step", 1.0).with("initial", 0.0),
        )
        .unwrap();
    let out = builder.signal::<f64>(&counter, "out").unwrap();
    let prev = builder.sink::<f64>(&counter, "prev").unwrap();
    builder
        .connect_delayed(&out, &prev, Duration::from_secs(1))
        .unwrap();
    builder.export(&out).unwrap();

    // The delayed edge takes the cycle out of the instantaneous order, so the
    // graph validates; and the consumer is clock-triggered, so it is not one of
    // the "dirty-triggered consumer of a delayed edge" warnings.
    let report = builder.validate();
    assert!(report.is_ok(), "{report}");
    assert!(
        !report.has_code("W_DELAYED_INTO_DIRTY_TRIGGER"),
        "a clock-triggered consumer is exactly the right shape: {report}"
    );
    assert!(!report.has_code("W_DELAY_SHORTER_THAN_TRIGGER"), "{report}");

    let graph = builder.build().unwrap();
    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    exec.advance_by(Duration::from_secs(3)).unwrap();

    let history = exec.history(out.endpoint());
    let values: Vec<f64> = history
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(values, vec![0.0, 1.0, 2.0, 3.0]);

    let instants: Vec<i64> = history.iter().map(|(tag, _)| tag.logical_ns).collect();
    assert_eq!(
        instants,
        vec![0, 1_000_000_000, 2_000_000_000, 3_000_000_000]
    );

    // One commit per tick plus the initial commit: virtual time does not spin.
    assert_eq!(exec.commits().len(), 4);
    assert_eq!(exec.current_instant(), 3_000_000_000);
    assert_eq!(exec.now(), Duration::from_secs(3));
}

#[test]
fn absolute_advance_uses_the_same_tick_boundaries() {
    let registry = registry("beat");
    let mut builder = GraphBuilder::new("absolute-time", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let counter = builder
        .instantiate(
            "count",
            "test.counter",
            ParamMap::new().with("step", 1.0).with("initial", 0.0),
        )
        .unwrap();
    let out = builder.signal::<f64>(&counter, "out").unwrap();
    let prev = builder.sink::<f64>(&counter, "prev").unwrap();
    builder
        .connect_delayed(&out, &prev, Duration::from_secs(1))
        .unwrap();
    builder.export(&out).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    assert_eq!(exec.next_clock_deadline_ns(), Some(1_000_000_000));

    exec.advance_to(2_000_000_000).unwrap();
    assert_eq!(exec.current_instant(), 2_000_000_000);
    assert_eq!(exec.commits().len(), 3);
    assert_eq!(exec.next_clock_deadline_ns(), Some(3_000_000_000));

    exec.advance_to(2_000_000_000).unwrap();
    assert_eq!(exec.commits().len(), 3);
    assert!(exec.advance_to(1_999_999_999).is_err());
}

#[test]
fn clock_does_not_advance_without_advance_by() {
    let registry = registry("beat");
    let mut builder = GraphBuilder::new("feedback", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let counter = builder
        .instantiate(
            "count",
            "test.counter",
            ParamMap::new().with("step", 1.0).with("initial", 5.0),
        )
        .unwrap();
    let out = builder.signal::<f64>(&counter, "out").unwrap();
    let prev = builder.sink::<f64>(&counter, "prev").unwrap();
    builder
        .connect_delayed(&out, &prev, Duration::from_secs(1))
        .unwrap();
    builder.export(&out).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();

    // Nothing advances on its own: waiting is not a cause, and the executor
    // has no wall clock to consult.
    assert_eq!(exec.latest(out.endpoint()), Some(&Value::F64(5.0)));
    assert_eq!(exec.commits().len(), 1);

    exec.advance_by(Duration::from_secs(2)).unwrap();
    let values: Vec<f64> = exec
        .values(out.endpoint())
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert_eq!(values, vec![5.0, 6.0, 7.0]);
}

#[test]
fn a_shorter_delay_than_the_trigger_interval_is_reported() {
    let registry = registry("beat");
    let mut builder = GraphBuilder::new("feedback", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let counter = builder
        .instantiate("count", "test.counter", ParamMap::new())
        .unwrap();
    let out = builder.signal::<f64>(&counter, "out").unwrap();
    let prev = builder.sink::<f64>(&counter, "prev").unwrap();
    // Declaring 1ms of delay on a 1s trigger does not give a 1ms delay
    // locally: the consumer only runs each tick, so it sees the previous
    // commit, which is a full tick old. That gap is reported rather than
    // passed off as the declared number (§6: timing claims are conditional on
    // measured bounds).
    builder
        .connect_delayed(&out, &prev, Duration::from_millis(1))
        .unwrap();
    builder.export(&out).unwrap();

    let report = builder.validate();
    assert!(report.is_ok(), "{report}");
    assert!(
        report.has_code("W_DELAY_SHORTER_THAN_TRIGGER"),
        "expected the delay/trigger mismatch warning, got: {report}"
    );
}

#[test]
fn a_dirty_triggered_consumer_of_a_delayed_edge_is_reported() {
    let mut registry = registry("beat");
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();

    let mut builder = GraphBuilder::new("feedback", &registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let counter = builder
        .instantiate("count", "test.counter", ParamMap::new())
        .unwrap();
    let out = builder.signal::<f64>(&counter, "out").unwrap();
    let prev = builder.sink::<f64>(&counter, "prev").unwrap();
    builder
        .connect_delayed(&out, &prev, Duration::from_secs(1))
        .unwrap();

    // A *pure* consumer whose only input arrives over a delayed edge: it is
    // dirty-triggered, but nothing dirty reaches it in the same tag, so it may
    // never run at all. This is the shape §5 warns about.
    let double = builder
        .instantiate("double", "test.mul2", ParamMap::new())
        .unwrap();
    let double_in = builder.sink::<f64>(&double, "x").unwrap();
    builder
        .connect_delayed(&out, &double_in, Duration::from_secs(1))
        .unwrap();
    let doubled = builder.signal::<f64>(&double, "out").unwrap();
    builder.export(&out).unwrap();
    builder.export(&doubled).unwrap();

    let report = builder.validate();
    assert!(report.is_ok(), "{report}");
    assert!(report.has_code("W_DELAYED_INTO_DIRTY_TRIGGER"), "{report}");

    // The warning is not hypothetical: the counter runs (it has a clock
    // trigger), the pure consumer never does.
    let graph = builder.build().unwrap();
    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.advance_by(Duration::from_secs(3)).unwrap();

    let counter_values: Vec<f64> = exec
        .values(out.endpoint())
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert_eq!(counter_values, vec![0.0, 1.0, 2.0, 3.0]);
    assert!(
        exec.history(doubled.endpoint()).is_empty(),
        "the pure consumer never observed the delayed value"
    );
}
