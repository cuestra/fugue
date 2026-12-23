//! Future sequence actions, including effect plans.

use std::sync::Arc;

use fugue_lang_core::ir::{
    Duration, ExecutionClass, HandlerAction, HandlerActionTarget, HandlerActionValue, OperatorId,
    ParamMap, TypeSchema, Value,
};
use fugue_lang_core::runtime::Executor;
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, GraphBuilder, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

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
        .register(OperatorDescriptor::new(
            "test.command",
            "0.1.0",
            Vec::new(),
            ExecutionClass::Effect,
            Arc::new(|_params: &ParamMap| Ok(Box::new(NoopEffect) as Box<dyn ControlOperator>)),
        ))
        .unwrap();
    registry
}

#[test]
fn a_scheduled_effect_action_commits_at_its_instant_and_replays() {
    let registry = registry();
    let mut builder = GraphBuilder::new("scheduled-actions", &registry);
    builder
        .instantiate("fixture", "test.command", ParamMap::new())
        .unwrap();
    let graph = builder.build().unwrap();

    let action = HandlerAction {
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
    };

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start_recording();
    exec.start().unwrap();
    exec.schedule_action(action, Duration::from_secs(1))
        .unwrap();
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
    assert_eq!(exec.effects()[0].payload[1].1.schema(), TypeSchema::F64);

    exec.stop_recording();
    let trace = exec.trace().expect("recording was started");
    let replayed = trace.replay(&registry).unwrap();
    assert_eq!(replayed.effects(), exec.effects());
}
