//! Timed behavioural test runner integration coverage.

use std::process::ExitCode;
use std::sync::Arc;

use fugue_lang_core::ir::{ExecutionClass, ParamMap};
use fugue_lang_core::sdk::{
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
    let mut registry = fugue_lang::builtin_registry();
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
    let result = fugue_lang::run_with_registry(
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

const TEMPORAL_SOURCE: &str = r#"
import time;

let command = test.command();
signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);

event boost: Event<Unit> = time::after(1s);
event late: Event<Unit> = time::after(2s);
on boost { level.emit(1.0); }
on late { command.alpha(); }

test "eventually samples commits and advances the whole interval" using virtual {
    assert eventually within 2s clamped == 1.0;
    assert effects count == 1;
    assert effects order == ["alpha"];
}

test "always holds before the inclusive endpoint" using virtual {
    assert always for 999ms clamped <= 0.5;
}

test "always allows changes that satisfy the predicate" using virtual {
    assert always for 2s clamped >= 0.0;
}
"#;

#[test]
fn temporal_tests_sample_committed_observations_across_the_interval() {
    let code = run_timed(TEMPORAL_SOURCE, "temporal-pass").unwrap();
    assert_eq!(code, ExitCode::SUCCESS);

    let endpoint = TEMPORAL_SOURCE.replace(
        "assert always for 999ms clamped <= 0.5;",
        "assert always for 1s clamped <= 0.5;",
    );
    let code = run_timed(&endpoint, "temporal-endpoint-fail").unwrap();
    assert_eq!(code, ExitCode::from(1));

    let always_start = TEMPORAL_SOURCE.replace(
        "assert always for 999ms clamped <= 0.5;",
        "assert always for 2s clamped > 0.5;",
    );
    let code = run_timed(&always_start, "temporal-always-start-fail").unwrap();
    assert_eq!(code, ExitCode::from(1));

    let never = TEMPORAL_SOURCE.replace(
        "assert eventually within 2s clamped == 1.0;",
        "assert eventually within 2s clamped == 0.75;",
    );
    let code = run_timed(&never, "temporal-never-fail").unwrap();
    assert_eq!(code, ExitCode::from(1));
}

const MISSING_OBSERVATION_SOURCE: &str = r#"
event ping: Event<Bool> = host::event();

test "missing observation never satisfies eventually" using virtual {
    assert eventually within 1s true || ping;
}
"#;

#[test]
fn temporal_tests_never_accept_a_missing_observation() {
    let code = run_timed(MISSING_OBSERVATION_SOURCE, "temporal-missing-eventually").unwrap();
    assert_eq!(code, ExitCode::from(1));

    let source = MISSING_OBSERVATION_SOURCE.replace(
        "assert eventually within 1s true || ping;",
        "assert always for 1s true || ping;",
    );
    let code = run_timed(&source, "temporal-missing-always").unwrap();
    assert_eq!(code, ExitCode::from(1));
}
