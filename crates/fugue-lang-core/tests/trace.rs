//! Trace recording and replay (DESIGN.md §14, §17, §18.2).
//!
//! The acceptance criterion is stronger than "the same values come out": a
//! replay must reproduce the same tags, the same commits, the same effects and
//! the same diagnostics, because those are what a show recorder and a
//! simulation harness compare. The late-priority case is the one that catches a
//! replay built by re-scheduling inputs instead of replaying applied causes: a
//! higher-priority write that arrived after its instant had already committed
//! cannot be moved ahead of the tick that committed first.

use std::sync::Arc;

use fugue_lang_core::ir::{
    ClockId, Duration, Endpoint, ExecutionClass, Graph, ParamMap, PortSchema, Trigger,
    schema::signal_of,
};
use fugue_lang_core::runtime::{ExecError, Executor, TraceCause};
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

/// A clock-triggered counter, so an instant has a cause the host did not write.
struct Ticker {
    ticks: f64,
}

impl Ticker {
    fn new() -> Self {
        Self { ticks: 0.0 }
    }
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

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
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
                    Ok(Box::new(Ticker::new()) as Box<dyn ControlOperator>)
                }),
            )
            .summary("counts clock ticks"),
        )
        .unwrap();
    registry
}

fn graph(registry: &Registry) -> (Graph, Endpoint) {
    let mut builder = GraphBuilder::new("trace", registry);
    builder
        .declare_clock("beat", "monotonic", Some(Duration::from_secs(1)))
        .unwrap();
    let ticker = builder
        .instantiate("tick", "test.ticker", ParamMap::new())
        .unwrap();
    let ticks = builder.signal::<f64>(&ticker, "out").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    // The write is more urgent than a tick, but that only matters when both
    // are waiting at the same instant before it starts.
    builder.set_source_priority(&x, 10).unwrap();
    let doubled = builder.fn1::<f64, f64>("double", "test.mul2", &x).unwrap();
    builder
        .capture::<f64>("tap", "double-tap", &doubled)
        .unwrap();
    builder.export(&ticks).unwrap();
    builder.export(&x).unwrap();
    builder.export(&doubled).unwrap();
    (builder.build().unwrap(), x.endpoint().clone())
}

fn run(exec: &mut Executor, x: &Endpoint) -> Result<(), ExecError> {
    exec.start()?;
    // At 1s the tick commits first; the host write then arrives for an instant
    // that is already in progress and must stay after it despite priority 10.
    exec.advance_by(Duration::from_secs(1))?;
    exec.emit(x, 3.0)?;
    // At 2s the write is waiting before the instant starts, so priority wins.
    exec.schedule_input(x, 5.0, Duration::from_secs(2))?;
    exec.advance_by(Duration::from_secs(1))?;
    // Time with only a clock tick.
    exec.advance_by(Duration::from_secs(1))?;
    Ok(())
}

#[test]
fn replay_reproduces_tags_commits_effects_and_diagnostics() {
    let registry = registry();
    let (graph, x) = graph(&registry);

    let mut original = Executor::new(graph.clone(), &registry).unwrap();
    original.start_recording();
    run(&mut original, &x).unwrap();
    original.stop_recording();
    let trace = original.trace().expect("recording was started");

    // The trace records applied causes with their tags, not API calls.
    let recorded: Vec<(i64, u32, &str)> = trace
        .events
        .iter()
        .map(|event| {
            let kind = match &event.cause {
                TraceCause::External { .. } => "external",
                TraceCause::Tick { .. } => "tick",
                TraceCause::Action { .. } => "action",
                TraceCause::Wakeup { .. } => "wakeup",
            };
            (event.tag.logical_ns, event.tag.microstep, kind)
        })
        .collect();
    assert_eq!(
        recorded,
        vec![
            (1_000_000_000, 0, "tick"),
            (1_000_000_000, 1, "external"),
            (2_000_000_000, 0, "external"),
            (2_000_000_000, 1, "tick"),
            (3_000_000_000, 0, "tick"),
        ],
        "the late write stays after the tick that already committed"
    );
    assert_eq!(trace.ended_at, Duration::from_secs(3));

    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.commits(), original.commits());
    assert_eq!(replayed.effects(), original.effects());
    assert_eq!(replayed.diagnostics(), original.diagnostics());
    assert_eq!(replayed.now(), trace.ended_at);
    for endpoint in &graph.exports {
        assert_eq!(
            replayed.history(endpoint),
            original.history(endpoint),
            "history differs for {endpoint}"
        );
    }

    // Replay is itself deterministic, not merely close to the original.
    let again = trace.replay(&registry).unwrap();
    assert_eq!(again.commits(), replayed.commits());
    assert_eq!(again.effects(), replayed.effects());
    for endpoint in &graph.exports {
        assert_eq!(again.history(endpoint), replayed.history(endpoint));
    }
}

#[test]
fn a_trace_ends_when_recording_stops() {
    let registry = registry();
    let (graph, _x) = graph(&registry);

    let mut executor = Executor::new(graph, &registry).unwrap();
    executor.start_recording();
    executor.start().unwrap();
    executor.advance_by(Duration::from_secs(1)).unwrap();
    executor.stop_recording();
    // Time after recording stopped is not part of the trace.
    executor.advance_by(Duration::from_secs(10)).unwrap();

    let trace = executor.trace().unwrap();
    assert_eq!(trace.ended_at, Duration::from_secs(1));
    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.now(), Duration::from_secs(1));
    assert_eq!(
        replayed.commits().len(),
        2,
        "the initial commit and the one recorded tick, not the ticks after stop"
    );
}

#[test]
fn replay_refuses_a_different_graph_artifact() {
    let registry = registry();
    let (graph, x) = graph(&registry);

    let mut original = Executor::new(graph.clone(), &registry).unwrap();
    original.start_recording();
    run(&mut original, &x).unwrap();
    let trace = original.trace().unwrap();

    let mut different = graph.clone();
    different.name = "renamed".to_owned();
    let error = trace
        .replay_with_graph(&different, &registry)
        .err()
        .expect("a different graph must be refused");
    assert!(
        matches!(error, ExecError::TraceMismatch { .. }),
        "a trace is only deterministic for the artifact it was recorded against: {error}"
    );
}

/// An operator that faults on its second evaluation, then recovers.
struct Flaky {
    calls: std::cell::Cell<u32>,
}

impl Flaky {
    fn new() -> Self {
        Self {
            calls: std::cell::Cell::new(0),
        }
    }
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
            return Err(OperatorError::new(format!(
                "refusing to evaluate `{value}`"
            )));
        }
        outputs
            .set("out", value)
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

#[test]
fn replay_continues_after_a_recorded_fault() {
    let mut registry = Registry::new();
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
                    Ok(Box::new(Flaky::new()) as Box<dyn ControlOperator>)
                }),
            )
            .summary("faults after the first evaluation"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("faults", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let out = builder
        .instantiate("flaky", "test.flaky", ParamMap::new())
        .unwrap();
    let sink = builder.sink::<f64>(&out, "x").unwrap();
    builder.connect(&x, &sink).unwrap();
    let signal = builder.signal::<f64>(&out, "out").unwrap();
    builder.export(&signal).unwrap();
    let graph = builder.build().unwrap();

    let mut original = Executor::new(graph.clone(), &registry).unwrap();
    original.start_recording();
    original.start().unwrap();
    // The initial commit already counted as the first evaluation; this one is
    // recorded, faults, and rolls its tag back.
    assert!(matches!(
        original.emit(x.endpoint(), 1.0),
        Err(ExecError::OperatorFault { .. })
    ));
    // The executor stays usable, and the trace describes what actually ran.
    original.emit(x.endpoint(), 2.0).unwrap();
    original.emit(x.endpoint(), 3.0).unwrap();
    let trace = original.trace().unwrap();

    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.commits(), original.commits());
    assert_eq!(replayed.diagnostics(), original.diagnostics());
    assert_eq!(
        replayed.history(signal.endpoint()),
        original.history(signal.endpoint())
    );
}
