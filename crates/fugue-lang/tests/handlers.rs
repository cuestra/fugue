//! Reactive handler budget boundaries and timing harness.

use std::time::Instant;

use fugue_lang_core::compiler::compile;
use fugue_lang_core::ir::Endpoint;
use fugue_lang_core::runtime::Executor;

fn graph() -> fugue_lang_core::ir::Graph {
    let source = r#"
fn double(value: F64) -> F64 { value * 2.0 }
module Keeper {
    input go: Event<F64>;
    signal out: Signal<F64> = 0.0;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
    on go(value) {
        let label = "budget-check";
        let next = double(value);
        count.emit(count + next);
        out.emit(next);
    }
}
event go: Event<F64> = host::event();
let k = Keeper { go: go; };
"#;
    let registry = fugue_lang_core::demo::fixture::registry();
    let output = compile("handler-budget", source, &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    output.graph.expect("compiled graph")
}

fn executor() -> (Executor, Endpoint, Endpoint, Endpoint) {
    let registry = fugue_lang_core::demo::fixture::registry();
    let graph = graph();
    let go = Endpoint::new("go", "out");
    let count = Endpoint::new("k__count", "out");
    let out = Endpoint::new("k__out", "out");
    let mut exec = Executor::new(graph, &registry).expect("executor");
    for endpoint in [&count, &out] {
        exec.observe(endpoint).unwrap();
    }
    exec.start().unwrap();
    (exec, go, count, out)
}

#[test]
fn handler_budget_boundaries_commit_nothing_and_leave_executor_usable() {
    let (mut exec, go, count, out) = executor();
    exec.handler_limits_mut().max_steps = 0;
    let result = exec.emit(&go, 2.0);
    assert!(result.is_err(), "zero-step limit must fail");
    assert_eq!(
        exec.latest(&count),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );
    assert_eq!(
        exec.latest(&out),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );
    assert_eq!(exec.commits().len(), 2, "only the event tag committed");
    assert!(
        exec.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code == "E_HANDLER_FAULT")
    );

    exec.handler_limits_mut().max_steps = 10_000;
    exec.emit(&go, 2.0).expect("executor remains usable");
    assert_eq!(
        exec.latest(&count),
        Some(&fugue_lang_core::ir::Value::F64(4.0))
    );
    assert_eq!(
        exec.latest(&out),
        Some(&fugue_lang_core::ir::Value::F64(4.0))
    );

    let (mut exec, go, count, out) = executor();
    exec.handler_limits_mut().max_bytes = 0;
    assert!(exec.emit(&go, 2.0).is_err());
    assert_eq!(
        exec.latest(&count),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );
    assert_eq!(
        exec.latest(&out),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );

    let (mut exec, go, count, out) = executor();
    exec.limits_mut().max_handler_actions = 0;
    assert!(exec.emit(&go, 2.0).is_err());
    assert_eq!(
        exec.latest(&count),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );
    assert_eq!(
        exec.latest(&out),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );

    // Find the exact step boundary for this fixture.
    let mut passing = None;
    for limit in 0..200 {
        let (mut exec, go, count, out) = executor();
        exec.handler_limits_mut().max_steps = limit;
        if exec.emit(&go, 2.0).is_ok() {
            passing = Some(limit);
            assert_eq!(
                exec.latest(&count),
                Some(&fugue_lang_core::ir::Value::F64(4.0))
            );
            assert_eq!(
                exec.latest(&out),
                Some(&fugue_lang_core::ir::Value::F64(4.0))
            );
            break;
        }
        assert_eq!(
            exec.latest(&count),
            Some(&fugue_lang_core::ir::Value::F64(0.0))
        );
        assert_eq!(
            exec.latest(&out),
            Some(&fugue_lang_core::ir::Value::F64(0.0))
        );
    }
    let passing = passing.expect("fixture fits a 200-step budget");
    assert!(passing > 0, "the fixture must consume at least one step");
}

#[test]
fn handler_can_bind_record_returned_by_pure_lookup() {
    let source = r#"
record Look { wash: F64; foot: F64; }
fn look_for(cue: I64) -> Look {
    match cue {
        1 => Look { wash: 0.45; foot: 0.25; },
        _ => Look { wash: 0.05; foot: 0.0; },
    }
}
event go: Event<I64> = host::event();
signal wash: Signal<F64> = 0.0;
signal foot: Signal<F64> = 0.0;
on go(cue) {
    let look = look_for(cue);
    wash.emit(look.wash);
    foot.emit(look.foot);
}
"#;
    let registry = fugue_lang_core::demo::fixture::registry();
    let output = compile("handler-record", source, &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.expect("compiled graph");
    let go = Endpoint::new("go", "out");
    let wash = Endpoint::new("wash", "out");
    let foot = Endpoint::new("foot", "out");
    let mut exec = Executor::new(graph, &registry).expect("executor");
    exec.observe(&wash).unwrap();
    exec.observe(&foot).unwrap();
    exec.start().unwrap();
    exec.emit(&go, 1).unwrap();
    assert_eq!(
        exec.latest(&wash),
        Some(&fugue_lang_core::ir::Value::F64(0.45))
    );
    assert_eq!(
        exec.latest(&foot),
        Some(&fugue_lang_core::ir::Value::F64(0.25))
    );
    exec.emit(&go, 0).unwrap();
    assert_eq!(
        exec.latest(&wash),
        Some(&fugue_lang_core::ir::Value::F64(0.05))
    );
    assert_eq!(
        exec.latest(&foot),
        Some(&fugue_lang_core::ir::Value::F64(0.0))
    );
}

#[test]
fn const_values_feed_handlers_signals_and_structures() {
    let source = r#"
record Look { wash: F64; foot: F64; }
const PRESHOW: Look = Look { wash: 0.05; foot: 0.0; };
const LOOKS: List<Look> = [
    PRESHOW,
    Look { wash: 0.45; foot: 0.25; },
];
const START: F64 = 0.05;
fn look(cue: I64) -> Look { list.get_or(LOOKS, cue, PRESHOW) }
event go: Event<I64> = host::event();
signal wash: Signal<F64> = START;
signal foot: Signal<F64> = 0.0;
structure sheet: List<Look> = LOOKS;
on go(cue) {
    let picked = look(cue);
    wash.emit(picked.wash);
    foot.emit(picked.foot);
}
"#;
    let registry = fugue_lang_core::demo::fixture::registry();
    let output = compile("handler-const", source, &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.expect("compiled graph");
    let stage = graph
        .structures
        .iter()
        .find(|structure| structure.id == "sheet")
        .expect("const-backed structure");
    assert!(matches!(
        &stage.value,
        fugue_lang_core::ir::StructureValue::List(items) if items.len() == 2
    ));
    let go = Endpoint::new("go", "out");
    let wash = Endpoint::new("wash", "out");
    let foot = Endpoint::new("foot", "out");
    let mut exec = Executor::new(graph, &registry).expect("executor");
    exec.observe(&wash).unwrap();
    exec.observe(&foot).unwrap();
    exec.start().unwrap();
    assert_eq!(
        exec.latest(&wash),
        Some(&fugue_lang_core::ir::Value::F64(0.05))
    );
    exec.emit(&go, 1).unwrap();
    assert_eq!(
        exec.latest(&wash),
        Some(&fugue_lang_core::ir::Value::F64(0.45))
    );
    assert_eq!(
        exec.latest(&foot),
        Some(&fugue_lang_core::ir::Value::F64(0.25))
    );
    exec.emit(&go, 5).unwrap();
    assert_eq!(
        exec.latest(&wash),
        Some(&fugue_lang_core::ir::Value::F64(0.05))
    );
}

#[test]
#[ignore]
fn handler_timings() {
    let (mut exec, go, count, _) = executor();
    exec.limits_mut().max_microsteps_per_instant = 1_000_000;
    for step in 0..100 {
        exec.emit(&go, 1.0 + f64::from(step)).unwrap();
    }
    let iterations = 10_000u32;
    let start = Instant::now();
    for step in 0..iterations {
        exec.emit(&go, 1.0 + f64::from(step % 100)).unwrap();
    }
    let elapsed = start.elapsed();
    println!(
        "handler_timings: {iterations} handler events in {:.3} ms, average {:.2} us/event, count={}",
        elapsed.as_secs_f64() * 1_000.0,
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iterations),
        exec.latest(&count).unwrap()
    );
}
