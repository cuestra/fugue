//! Executable events and `on` handlers.

use std::sync::Arc;

use fugue_lang_core::ir::{
    Duration, Endpoint, ExecutionClass, Handler, HandlerAction, HandlerActionTarget,
    HandlerActionValue, HandlerId, OperatorId, ParamMap, PortSchema, Trigger, TypeSchema, Value,
    schema::signal_of,
};
use fugue_lang_core::runtime::Executor;
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

#[derive(Default)]
struct Changes {
    previous: Option<f64>,
}

impl ControlOperator for Changes {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let (value, changed) = inputs
            .raw("value")
            .map_err(|error| OperatorError::new(error.to_string()))?;
        if !changed {
            return Ok(());
        }
        let Some(value) = value else {
            self.previous = None;
            return Ok(());
        };
        let current = value
            .as_f64()
            .ok_or_else(|| OperatorError::new("changes value is not an f64"))?;
        if self.previous.is_some_and(|previous| previous != current) {
            outputs
                .set_raw("out", Value::F64(current))
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        self.previous = Some(current);
        Ok(())
    }
}

struct NoopEffect;

impl ControlOperator for NoopEffect {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        Ok(())
    }
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.identity", "0.1.0", |value| value)
        .unwrap();
    registry
        .register(OperatorDescriptor::new(
            "test.command",
            "0.1.0",
            Vec::new(),
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(NoopEffect) as Box<dyn ControlOperator>)),
        ))
        .unwrap();
    registry
        .register(OperatorDescriptor::new(
            "test.changes",
            "0.1.0",
            vec![
                PortSchema::input("value", signal_of::<f64>()),
                PortSchema::output("out", TypeSchema::event(TypeSchema::F64)),
            ],
            ExecutionClass::Stateful {
                trigger: Trigger::OnDirty,
            },
            Arc::new(|_params: &ParamMap| {
                Ok(Box::new(Changes::default()) as Box<dyn ControlOperator>)
            }),
        ))
        .unwrap();
    registry
}

#[test]
fn a_committed_event_runs_its_handler_in_a_following_microstep() {
    let registry = registry();
    let mut builder = GraphBuilder::new("events", &registry);
    let level = builder.declare_input::<f64>("level", Some(0.0)).unwrap();
    let out = builder.declare_input::<f64>("out", Some(0.0)).unwrap();
    let changed = builder
        .instantiate("changed", "test.changes", ParamMap::new())
        .unwrap();
    let value = builder.sink::<f64>(&changed, "value").unwrap();
    builder.connect(&level, &value).unwrap();
    let result = builder
        .fn1::<f64, f64>("result", "test.identity", &out)
        .unwrap();
    builder
        .instantiate("fixture", "test.command", ParamMap::new())
        .unwrap();

    builder.add_handler(Handler {
        id: HandlerId::new("on-change"),
        event: Endpoint::new("changed", "out"),
        payload_name: None,
        state_vars: Vec::new(),
        bindings: Vec::new(),
        steps: Vec::new(),
        actions: vec![
            HandlerAction {
                target: HandlerActionTarget::Input {
                    endpoint: out.endpoint().clone(),
                },
                arguments: vec![("value".to_owned(), HandlerActionValue::EventPayload)],
            },
            HandlerAction {
                target: HandlerActionTarget::Effect {
                    operator: OperatorId::new("fixture"),
                    action: "set".to_owned(),
                    label: "test.command".to_owned(),
                    fixed: vec![("channel".to_owned(), Value::I64(1))],
                },
                arguments: vec![("level".to_owned(), HandlerActionValue::EventPayload)],
            },
        ],
    });
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.observe(result.endpoint()).unwrap();
    exec.start_recording();
    exec.start().unwrap();
    assert_eq!(exec.latest(result.endpoint()), Some(&Value::F64(0.0)));

    exec.emit(level.endpoint(), 0.5).unwrap();
    assert_eq!(
        exec.latest(&Endpoint::new("changed", "out")),
        Some(&Value::F64(0.5))
    );
    assert_eq!(exec.latest(result.endpoint()), Some(&Value::F64(0.5)));
    assert_eq!(exec.commits().len(), 3, "initial, event and handler tags");
    assert_eq!(exec.effects().len(), 1);
    assert_eq!(exec.effects()[0].label, "test.command");
    assert_eq!(exec.effects()[0].operator, OperatorId::new("fixture"));
    assert_eq!(
        exec.effects()[0].payload,
        vec![
            ("channel".to_owned(), Value::I64(1)),
            ("level".to_owned(), Value::F64(0.5)),
        ]
    );

    // Repeating an equal value is not an event, so the handler does not run.
    exec.emit(level.endpoint(), 0.5).unwrap();
    assert_eq!(exec.commits().len(), 4);
    assert_eq!(exec.latest(result.endpoint()), Some(&Value::F64(0.5)));

    exec.emit(level.endpoint(), 0.75).unwrap();
    assert_eq!(exec.commits().len(), 6, "second event and its handler");
    assert_eq!(exec.latest(result.endpoint()), Some(&Value::F64(0.75)));

    exec.stop_recording();
    let trace = exec.trace().expect("recording was started");
    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.commits(), exec.commits());
    assert_eq!(
        replayed.latest(result.endpoint()),
        exec.latest(result.endpoint())
    );
    assert_eq!(replayed.effects(), exec.effects());
}

#[test]
fn a_handler_can_schedule_a_batch_and_replay_it() {
    let registry = registry();
    let mut builder = GraphBuilder::new("scheduled-handler", &registry);
    let level = builder.declare_input::<f64>("level", Some(0.0)).unwrap();
    let changed = builder
        .instantiate("changed", "test.changes", ParamMap::new())
        .unwrap();
    let value = builder.sink::<f64>(&changed, "value").unwrap();
    builder.connect(&level, &value).unwrap();
    builder
        .instantiate("fixture", "test.command", ParamMap::new())
        .unwrap();

    builder.add_handler(Handler {
        id: HandlerId::new("on-change"),
        event: Endpoint::new("changed", "out"),
        payload_name: None,
        state_vars: Vec::new(),
        bindings: Vec::new(),
        steps: Vec::new(),
        actions: vec![HandlerAction {
            target: HandlerActionTarget::Schedule {
                scope: "look".to_owned(),
                delay: Duration::from_secs(1),
                actions: vec![HandlerAction {
                    target: HandlerActionTarget::Effect {
                        operator: OperatorId::new("fixture"),
                        action: "set".to_owned(),
                        label: "test.command".to_owned(),
                        fixed: vec![("channel".to_owned(), Value::I64(1))],
                    },
                    arguments: vec![(
                        "level".to_owned(),
                        HandlerActionValue::Constant(Value::F64(0.5)),
                    )],
                }],
            },
            arguments: Vec::new(),
        }],
    });
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start_recording();
    exec.start().unwrap();
    exec.emit(level.endpoint(), 0.5).unwrap();
    exec.advance_by(Duration::from_secs(1)).unwrap();

    assert_eq!(exec.effects().len(), 1);
    assert_eq!(exec.effects()[0].tag.logical_ns, 1_000_000_000);
    assert_eq!(exec.effects()[0].label, "test.command");
    assert_eq!(
        exec.effects()[0].payload,
        vec![
            ("channel".to_owned(), Value::I64(1)),
            ("level".to_owned(), Value::F64(0.5)),
        ]
    );

    exec.stop_recording();
    let trace = exec.trace().expect("recording was started");
    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.effects(), exec.effects());
}
