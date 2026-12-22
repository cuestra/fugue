//! Timed behavioural test runner integration coverage.

use std::process::ExitCode;
use std::sync::Arc;

use fugue_ir::{ExecutionClass, ParamMap};
use fugue_sdk::{
    ActionDescriptor, ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError,
    OutputBatch, Registry, registry::OperatorDescriptor,
};

struct Noop;

impl ControlOperator for Noop {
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
    let mut registry = fugue_host::builtin_registry();
    registry
        .register(
            OperatorDescriptor::new(
                "test.command",
                "0.1.0",
                Vec::new(),
                ExecutionClass::Effect,
                Arc::new(|_params: &ParamMap| Ok(Box::new(Noop) as Box<dyn ControlOperator>)),
            )
            .with_action(ActionDescriptor::new("alpha", "alpha"))
            .with_action(ActionDescriptor::new("beta", "beta")),
        )
        .unwrap();
    registry
}

fn run_timed(source: &str, name: &str) -> Result<ExitCode, String> {
    let path = std::env::temp_dir().join(format!(
        "fugue-timed-test-{}-{name}.fugue",
        std::process::id()
    ));
    std::fs::write(&path, source).unwrap();
    let result = fugue_host::run_with_registry(
        &["test".to_owned(), path.to_string_lossy().into_owned()],
        registry(),
    );
    let _ = std::fs::remove_file(path);
    result
}

const ORDER_SOURCE: &str = r#"
import time;
use time::{Sequence, Step};

let command = test.command();
event start: Event<Unit> = host::event();
event stop: Event<Unit> = host::event();

let show = Sequence {
    start: start;
    stop: stop;
    steps: [
        Step { at: 1s; action: => { command.alpha(); }; },
        Step { at: 2s; action: => { command.beta(); }; },
    ];
};

test "effect labels are observed in order" using virtual {
    emit start;
    advance 2s;
    assert effects count == 2;
    assert effects order == ["alpha", "beta"];
}
"#;

#[test]
fn timed_tests_assert_distinct_effect_labels_in_order() {
    let code = run_timed(ORDER_SOURCE, "order-pass").unwrap();
    assert_eq!(code, ExitCode::SUCCESS);

    let reversed = ORDER_SOURCE.replace(
        "assert effects order == [\"alpha\", \"beta\"];",
        "assert effects order == [\"beta\", \"alpha\"];",
    );
    let code = run_timed(&reversed, "order-fail").unwrap();
    assert_eq!(code, ExitCode::from(1));
}
