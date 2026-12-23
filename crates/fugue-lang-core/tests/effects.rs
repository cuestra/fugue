//! Effects are queued after commit, and a fault rolls the whole tag back.
//!
//! DESIGN.md §7: "Effects are queued after commit; failed effects produce
//! diagnostics, not rollback of physical actions." §11: a runtime error is a
//! structured diagnostic with operator id and tag. Both properties are
//! observable from the outside, which is how they are tested here.

use std::sync::Arc;

use fugue_lang_core::ir::{
    Duration, ExecutionClass, ParamMap, PortSchema, Value, schema::signal_of,
};
use fugue_lang_core::runtime::{ExecError, Executor};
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
fn capture_records_committed_values_with_their_tags() {
    let registry = registry();
    let mut builder = GraphBuilder::new("capture", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder.fn1::<f64, f64>("a", "test.mul2", &x).unwrap();
    let b = builder.fn1::<f64, f64>("b", "test.mul2", &x).unwrap();
    let c = builder
        .fn2::<f64, f64, f64>("c", "test.add", &a, &b)
        .unwrap();
    let capture = builder.capture::<f64>("tap", "c-tap", &c).unwrap();
    builder.export(&c).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    exec.emit(x.endpoint(), 5.0).unwrap();
    exec.emit(x.endpoint(), 7.0).unwrap();

    let effects = exec.take_effects();
    let payloads: Vec<f64> = effects
        .iter()
        .map(|effect| effect.payload[0].1.as_f64().unwrap())
        .collect();
    assert_eq!(payloads, vec![0.0, 20.0, 28.0]);
    assert!(
        effects
            .iter()
            .all(|effect| effect.operator == *capture.id())
    );
    assert!(effects.iter().all(|effect| effect.label == "c-tap"));

    // Each effect carries the tag whose commit justified it, and that tag is
    // one of the commits the executor published.
    for effect in &effects {
        assert!(exec.commits().contains(&effect.tag), "{effect:?}");
    }
    assert_eq!(exec.commits().len(), 3);

    // Draining is destructive: the host owns them now.
    assert!(exec.effects().is_empty());
}

/// An operator that fails on every evaluation after the first.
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
        if calls > 1 {
            return Err(OperatorError::new(format!(
                "refusing to evaluate `{value}` a second time"
            )));
        }
        outputs
            .set("out", value)
            .map_err(|error| OperatorError::new(error.to_string()))
    }
}

#[test]
fn an_operator_fault_discards_the_tag() {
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
                ExecutionClass::Pure,
                Arc::new(|_params: &ParamMap| Ok(Box::new(Flaky::new()))),
            )
            .summary("fails on every evaluation after the first"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("fault", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let flaky = builder.fn1::<f64, f64>("flaky", "test.flaky", &x).unwrap();
    let _capture = builder.capture::<f64>("tap", "flaky-tap", &flaky).unwrap();
    builder.export(&flaky).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    exec.start().unwrap();
    assert_eq!(exec.commits().len(), 1);

    let error = exec.emit(x.endpoint(), 4.0).unwrap_err();
    match &error {
        ExecError::OperatorFault {
            operator,
            tag,
            source,
            ..
        } => {
            assert_eq!(operator.as_str(), "flaky");
            assert_eq!(tag.logical_ns, 0);
            assert_eq!(tag.microstep, 1, "the emit is the second microstep");
            assert!(source.message.contains("refusing to evaluate"));
        }
        other => panic!("expected an operator fault, got {other:?}"),
    }

    // Nothing about the failed tag was published: no commit, no committed
    // value change, and no effect for that tag. The only effect in the queue
    // belongs to the initial commit that did succeed.
    assert_eq!(exec.commits().len(), 1);
    assert_eq!(exec.values(flaky.endpoint()), vec![Value::F64(0.0)]);
    assert_eq!(exec.effects().len(), 1);
    assert_eq!(exec.effects()[0].tag.microstep, 0);
    assert!(
        !exec
            .effects()
            .iter()
            .any(|effect| effect.tag.logical_ns == 0 && effect.tag.microstep == 1),
        "the capture sits downstream of the faulty operator, so the failed tag \
         never reached it"
    );

    // The fault is recorded with operator id and tag (§11), so a host can
    // report it without reproducing it.
    let diagnostic = exec.diagnostics().last().expect("fault recorded");
    assert_eq!(diagnostic.code, "E_OPERATOR_FAULT");
    assert_eq!(diagnostic.operator.as_ref().unwrap().as_str(), "flaky");
    assert!(diagnostic.message.contains("test.flaky"));
}

#[test]
fn a_failed_tag_does_not_poison_the_next_one() {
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
                ExecutionClass::Pure,
                Arc::new(|_params: &ParamMap| Ok(Box::new(AlwaysFails))),
            )
            .summary("always fails"),
        )
        .unwrap();

    let mut builder = GraphBuilder::new("fault", &registry);
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let flaky = builder.fn1::<f64, f64>("flaky", "test.flaky", &x).unwrap();
    builder.export(&flaky).unwrap();
    let graph = builder.build().unwrap();

    let mut exec = Executor::new(graph, &registry).unwrap();
    // The very first evaluation fails, which would otherwise leave the
    // executor mid-tag for ever.
    assert!(exec.start().is_err());
    assert!(exec.commits().is_empty());

    // Per-tag state was discarded, so the executor is usable again: a second
    // start is rejected as lifecycle misuse rather than silently running a
    // half-seeded graph.
    assert!(matches!(exec.start(), Err(ExecError::AlreadyStarted)));

    // And time still moves: a tick with no clock is a no-op, not a panic.
    exec.advance_by(Duration::from_millis(10)).unwrap();
}

struct AlwaysFails;

impl ControlOperator for AlwaysFails {
    fn evaluate(
        &mut self,
        _ctx: &EvalContext,
        _inputs: &InputSnapshot<'_>,
        _outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        Err(OperatorError::new("always fails"))
    }
}
