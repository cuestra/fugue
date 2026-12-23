//! Resolver and v1 lowering diagnostics.

use std::sync::Arc;

use fugue_lang_core::compiler::{PackageRegistry, compile, compile_with_packages};
use fugue_lang_core::ir::{
    ExecutionClass, ParamMap, PortSchema, Severity, Trigger, TypeSchema, schema::signal_of,
};
use fugue_lang_core::sdk::{
    ActionDescriptor, ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError,
    OutputBatch, Registry,
    registry::{AssetKindDescriptor, OperatorDescriptor},
};

fn registry() -> Registry {
    let mut registry = Registry::new();
    fugue_lang_core::spatial::register_math_operators(&mut registry).unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |value| value * 2.0)
        .unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.inc1", "0.1.0", |value| value + 1.0)
        .unwrap();
    registry
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
}

fn event_registry() -> Registry {
    struct EventSource;

    impl ControlOperator for EventSource {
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

    let mut registry = registry();
    registry
        .register(
            OperatorDescriptor::new(
                "test.command",
                "0.1.0",
                Vec::new(),
                ExecutionClass::Effect,
                Arc::new(
                    |_params: &ParamMap| Ok(Box::new(EventSource) as Box<dyn ControlOperator>),
                ),
            )
            .with_action(
                ActionDescriptor::new("set", "test.command")
                    .parameter("level", TypeSchema::F64)
                    .fixed("channel", 1i64),
            ),
        )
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
            Arc::new(|_params: &ParamMap| Ok(Box::new(EventSource) as Box<dyn ControlOperator>)),
        ))
        .unwrap();
    registry
}

fn time_packages() -> PackageRegistry {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package("time", include_str!("fixtures/std-time-sequence.fugue"))
        .unwrap();
    packages
}

fn errors(source: &str) -> Vec<&'static str> {
    compile("fixture", source, &registry())
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn a_scalar_control_graph_lowers() {
    let source = r#"
node A;
node B;
clock show = monotonic(period: 20ms);
signal x: Signal<F64> = 0.0;
@A let a = test.mul2(x);
@B let b = test.inc1(x);
@A let c = test.add(a, b);
"#;
    let output = compile("fixture", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.name, "fixture");
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.clocks.len(), 1);
    assert_eq!(graph.inputs.len(), 1);
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("c"))
            .is_some()
    );
    assert_eq!(graph.edges.len(), 4);
}

#[test]
fn unknown_operators_and_bindings_are_diagnosed() {
    let unknown = errors("signal x: Signal<F64> = 0.0;\nlet y = missing.op(x);\n");
    assert!(unknown.contains(&"E_UNKNOWN_OPERATOR"), "{unknown:?}");

    let duplicate = errors("signal x: Signal<F64> = 0.0;\nsignal x: Signal<F64> = 1.0;\n");
    assert!(duplicate.contains(&"E_DUPLICATE_BINDING"), "{duplicate:?}");
}

#[test]
fn unknown_packages_are_diagnosed() {
    assert!(errors("import missing;\n").contains(&"E_UNKNOWN_PACKAGE"));
}

#[test]
fn duplicate_modules_are_diagnosed() {
    let found = errors("import time;\nimport time;\n");
    assert!(found.contains(&"E_DUPLICATE_MODULE"), "{found:?}");
}

#[test]
fn type_units_and_unsupported_constructs_are_diagnosed() {
    assert!(errors("signal x: Signal<F64> = true;\n").contains(&"E_TYPE_MISMATCH"));
    assert!(errors("signal x: Signal<F64> = 2dB;\n").contains(&"E_UNSUPPORTED_UNIT"));
    assert!(errors("event go: Signal<Unit> = 0.0;\n").contains(&"E_EVENT_TYPE"));
    assert!(errors("scene room { }\n").contains(&"E_UNSUPPORTED_LOWERING"));
}

#[test]
fn audio_asset_declarations_lower_to_compiler_assets() {
    let source = "asset track: Audio = \"assets/track.wav\";\n";
    let output = compile("assets", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.assets.len(), 1);
    assert_eq!(output.assets[0].name, "track");
    assert_eq!(output.assets[0].kind, "Audio");
    assert_eq!(output.assets[0].path, "assets/track.wav");

    assert!(errors("asset x: Video = \"clip.mp4\";\n").contains(&"E_UNSUPPORTED_ASSET_KIND"));
    assert!(
        errors("asset x: Audio = \"a.wav\";\nasset x: Audio = \"b.wav\";\n")
            .contains(&"E_DUPLICATE_ASSET")
    );
}

#[test]
fn native_asset_kinds_participate_in_elaboration() {
    let mut registry = registry();
    registry
        .register_asset_kind(AssetKindDescriptor::new("Gdtf", "0.1.0"))
        .unwrap();
    let source = r#"
record ProfileHolder {
    profile: Asset<Gdtf>;
}
asset spot: Gdtf = "fixtures/spot.gdtf";
structure holder: ProfileHolder = ProfileHolder {
    profile: spot;
};
"#;
    let output = compile("assets", source, &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let structure = &graph.structures[0];
    let fugue_lang_core::ir::StructureValue::Record(fields) = &structure.value else {
        panic!("expected record");
    };
    let Some(fugue_lang_core::ir::StructureValue::Asset(asset)) = fields.get("profile") else {
        panic!("expected asset value");
    };
    assert_eq!(asset.kind, "Gdtf");
    assert_eq!(asset.locator, "fixtures/spot.gdtf");
}

#[test]
fn optional_record_fields_and_defaults_elaborate_structures() {
    let mut registry = registry();
    registry
        .register_asset_kind(AssetKindDescriptor::new("Gdtf", "0.1.0"))
        .unwrap();
    let source = r#"
record Holder {
    id: String;
    profile: Option<Asset<Gdtf>> = None;
    level: Option<F64> = None;
    pin: String = "";
}
asset spot: Gdtf = "fixtures/spot.gdtf";
structure legacy: Holder = Holder { id: "a"; profile: spot; level: 1.5; };
structure sensor: Holder = Holder { id: "b"; pin: "17"; };
"#;
    let output = compile("optional", source, &registry);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let fugue_lang_core::ir::StructureValue::Record(legacy) = &graph.structures[0].value else {
        panic!("expected record");
    };
    let Some(fugue_lang_core::ir::StructureValue::Option(Some(profile))) = legacy.get("profile")
    else {
        panic!("expected some profile");
    };
    assert!(matches!(
        profile.as_ref(),
        fugue_lang_core::ir::StructureValue::Asset(_)
    ));
    assert!(matches!(
        legacy.get("level"),
        Some(fugue_lang_core::ir::StructureValue::Option(Some(_)))
    ));
    let fugue_lang_core::ir::StructureValue::Record(sensor) = &graph.structures[1].value else {
        panic!("expected record");
    };
    assert!(matches!(
        sensor.get("profile"),
        Some(fugue_lang_core::ir::StructureValue::Option(None))
    ));
    assert!(matches!(
        sensor.get("pin"),
        Some(fugue_lang_core::ir::StructureValue::String(value)) if value == "17"
    ));
}

#[test]
fn scalar_arithmetic_expressions_are_lowered_to_pure_operators() {
    let source = r#"
signal base: Signal<F64> = 2.0;
signal result: Signal<F64> = (base * 3.0) + 1.0;
"#;
    let output = compile("math", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let kinds = graph
        .operators
        .iter()
        .map(|operator| operator.kind.as_str())
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"math.mul"), "{kinds:?}");
    assert!(kinds.contains(&"math.add"), "{kinds:?}");
    assert!(kinds.contains(&"fugue.core.constant"), "{kinds:?}");
}

#[test]
fn constant_arithmetic_folds_before_lowering() {
    let output = compile(
        "math",
        "signal result: Signal<F64> = (2.0 + 3.0) * 4.0;\n",
        &registry(),
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.operators.len(), 1);
    assert_eq!(
        graph.operators[0].params.get("initial"),
        Some(&fugue_lang_core::ir::ParamValue::F64(20.0))
    );
}

#[test]
fn time_sequence_constructor_lowers_action_handlers() {
    let source = r#"
import time;
signal rms: Signal<F64> = 0.0;
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step {
            at: 0s;
            action: => { rms.emit(0.05); };
        },
        time::Step {
            at: 2s;
            action: => { rms.emit(0.30); };
        },
    ];
};
"#;
    let output = compile_with_packages("sequence", source, &registry(), &time_packages());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.schedules.len(), 2);
    let graph = output.graph.as_ref().unwrap();
    assert_eq!(graph.handlers.len(), 4);
    match &graph.handlers[1].actions[0].target {
        fugue_lang_core::ir::HandlerActionTarget::Schedule {
            scope,
            delay,
            actions,
        } => {
            assert_eq!(scope, "look");
            assert_eq!(*delay, fugue_lang_core::ir::Duration::from_secs(0));
            assert_eq!(actions[0].target.to_string(), "rms.out");
            assert_eq!(
                actions[0].arguments,
                vec![(
                    "value".to_owned(),
                    fugue_lang_core::ir::HandlerActionValue::Constant(
                        fugue_lang_core::ir::Value::F64(0.05)
                    )
                )]
            );
        }
        other => panic!("expected schedule target, got {other}"),
    }
    match &graph.handlers[2].actions[0].target {
        fugue_lang_core::ir::HandlerActionTarget::Schedule { delay, actions, .. } => {
            assert_eq!(*delay, fugue_lang_core::ir::Duration::from_secs(2));
            assert_eq!(
                actions[0].arguments,
                vec![(
                    "value".to_owned(),
                    fugue_lang_core::ir::HandlerActionValue::Constant(
                        fugue_lang_core::ir::Value::F64(0.30)
                    )
                )]
            );
        }
        other => panic!("expected schedule target, got {other}"),
    }
}

#[test]
fn sequence_effect_actions_lower_to_scheduled_action_plans() {
    let source = r#"
import time;
let fixture = test.command();
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step {
            at: 1s;
            action: => { fixture.set(level: 0.5); };
        },
    ];
};
"#;
    let output = compile_with_packages(
        "sequence-action",
        source,
        &event_registry(),
        &time_packages(),
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.schedules.len(), 2);
    let graph = output.graph.as_ref().unwrap();
    assert_eq!(graph.handlers.len(), 3);
    match &graph.handlers[1].actions[0].target {
        fugue_lang_core::ir::HandlerActionTarget::Schedule {
            scope,
            delay,
            actions,
        } => {
            assert_eq!(scope, "look");
            assert_eq!(*delay, fugue_lang_core::ir::Duration::from_secs(1));
            match &actions[0].target {
                fugue_lang_core::ir::HandlerActionTarget::Effect { action, label, .. } => {
                    assert_eq!(action, "set");
                    assert_eq!(label, "test.command");
                }
                other => panic!("expected effect target, got {other}"),
            }
            assert_eq!(
                actions[0].arguments,
                vec![(
                    "level".to_owned(),
                    fugue_lang_core::ir::HandlerActionValue::Constant(
                        fugue_lang_core::ir::Value::F64(0.5)
                    )
                )]
            );
        }
        other => panic!("expected schedule target, got {other}"),
    }
}

#[test]
fn structural_descriptors_lower_to_graph_metadata() {
    let source = r#"
record Point {
    x: F64;
    y: F64;
}

record Scene {
    name: String;
    points: List<Point>;
}

structure stage: Scene = Scene {
    name: "stage";
    points: [
        Point { x: 1.0; y: 2.0; },
        Point { x: 3.0; y: 4.0; },
    ];
};
"#;
    let output = compile("structure", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.structures.len(), 1);
    let structure = &graph.structures[0];
    assert_eq!(structure.id, "stage");
    assert_eq!(structure.schema, "Scene");
    let fugue_lang_core::ir::StructureValue::Record(fields) = &structure.value else {
        panic!("expected record structure");
    };
    assert_eq!(
        fields.get("name"),
        Some(&fugue_lang_core::ir::StructureValue::String(
            "stage".to_owned()
        ))
    );
    let Some(fugue_lang_core::ir::StructureValue::List(points)) = fields.get("points") else {
        panic!("expected points list");
    };
    assert_eq!(points.len(), 2);
}

#[test]
fn user_records_and_action_values_expand() {
    let source = r#"
record Config {
    name: String;
    gain: F64;
}

module ConfigArray(configs: List<Config>) {
    expand (index, config) in configs {
        signal level: Signal<F64> = config.gain;
    }
}

let array = ConfigArray {
    configs: [
        Config { name: "a"; gain: 0.5; },
        Config { name: "b"; gain: 0.75; },
    ];
};
"#;
    let output = compile("records", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("array__step0__level"))
            .is_some()
    );
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("array__step1__level"))
            .is_some()
    );
}

#[test]
fn pure_functions_lift_over_scalar_signals_with_source_digests() {
    let source = r#"
fn double(value: F64) -> F64 { value * 2.0 }
signal x: Signal<F64> = 1.0;
let y = double(x);
let out = test.inc1(y);
"#;
    let output = compile("lift", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let lift = graph
        .operator(&fugue_lang_core::ir::OperatorId::new("y"))
        .expect("lifted operator");
    assert_eq!(lift.kind, fugue_lang_core::sdk::builder::PURE_KIND);
    assert_eq!(lift.params.string("function"), Some("__program::double"));
    assert!(graph.pure_functions.iter().any(|f| f.name == "double"));
    let digest = graph.pure_functions[0].source_digest;

    let changed = r#"
fn double(value: F64) -> F64 { value * 3.0 }
signal x: Signal<F64> = 1.0;
let y = double(x);
let out = test.inc1(y);
"#;
    let output = compile("lift", changed, &registry());
    let graph = output.graph.unwrap();
    assert_ne!(graph.pure_functions[0].source_digest, digest);

    let bad = r#"
fn make(value: F64) -> Status { Status { active: true; } }
record Status { active: Bool; }
signal x: Signal<F64> = 1.0;
let y = make(x);
"#;
    let output = compile("lift-record", bad, &registry());
    assert!(output.has_errors());
    assert!(output.diagnostics.iter().any(|d| d.code == "E_PURE_TYPE"));
}

#[test]
fn handler_locals_and_pure_calls_lower_to_checked_expressions() {
    let source = r#"
fn double(value: F64) -> F64 { value * 2.0 }
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on changed(value) {
    let doubled = double(value);
    out.emit(doubled + 1.0);
}
"#;
    let output = compile("handler-expressions", source, &event_registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let handler = &graph.handlers[0];
    assert_eq!(handler.bindings.len(), 1);
    assert_eq!(handler.bindings[0].name, "doubled");
    assert!(matches!(
        handler.actions[0].arguments[0].1,
        fugue_lang_core::ir::HandlerActionValue::Expression(_)
    ));
    assert!(graph.pure_functions.iter().any(|f| f.name == "double"));
}

#[test]
fn event_priority_and_host_event_sources_lower() {
    let source = r#"
event go: Event<Unit> = host::event(priority: 10) capability "cue.go";
event tick: Event<Unit> = time::every(period: 1s, priority: 4);
event later: Event<Unit> = time::after(delay: 2s, priority: 2);
signal out: Signal<F64> = 0.0;
on go { out.emit(1.0); }
on tick { out.emit(2.0); }
on later { out.emit(3.0); }
"#;
    let output = compile("priority", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .inputs
            .contains(&fugue_lang_core::ir::Endpoint::new("go", "out"))
    );
    let priority = |id: &str| {
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new(id))
            .and_then(|op| op.params.i64("priority"))
    };
    assert_eq!(priority("go"), Some(10));
    assert_eq!(priority("tick"), Some(4));
    assert_eq!(priority("later"), Some(2));
    let go = graph
        .operator(&fugue_lang_core::ir::OperatorId::new("go"))
        .unwrap();
    assert_eq!(go.capabilities, vec!["cue.go".to_owned()]);
}

#[test]
fn guarded_handler_blocks_lower_and_check_every_branch() {
    let source = r#"
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on changed(value) {
    if value > 0.5 {
        out.emit(1.0);
    } else if value > 0.0 {
        out.emit(0.5);
    } else {
        out.emit(0.0);
    }
}
"#;
    let output = compile("guards", source, &event_registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(graph.handlers[0].actions.is_empty());
    assert_eq!(graph.handlers[0].steps.len(), 1);
    assert!(matches!(
        graph.handlers[0].steps[0],
        fugue_lang_core::ir::HandlerStep::If { .. }
    ));

    let bad = r#"
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on changed(value) {
    if value > 0.5 {
        out.emit(1.0);
    } else {
        missing.emit(1.0);
    }
}
"#;
    let output = compile("bad-guard", bad, &event_registry());
    assert!(output.has_errors());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|d| d.code == "E_HANDLER_TARGET")
    );
}

#[test]
fn handler_expression_errors_have_source_spans() {
    let source = r#"
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on changed(value) {
    let bad = missing(value);
    out.emit(bad);
}
"#;
    let output = compile("bad-handler", source, &event_registry());
    assert!(output.has_errors());
    let diagnostic = output
        .diagnostics
        .iter()
        .find(|d| d.code == "E_PURE_UNKNOWN")
        .expect("unknown pure call diagnostic");
    assert!(diagnostic.span.is_some());

    let source = r#"
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on changed(value) {
    out.emit(value > 0.0);
}
"#;
    let output = compile("bad-handler-type", source, &event_registry());
    assert!(output.has_errors());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|d| d.code == "E_TYPE_MISMATCH")
    );
}

#[test]
fn action_values_can_be_named_and_used_by_handlers() {
    let source = r#"
let fixture = test.command();
let stop = => {
    fixture.set(level: 0.0);
};

event go: Event<Unit> = time::after(1s);
on go {
    do stop;
}
"#;
    let output = compile("action-values", source, &event_registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.handlers.len(), 1);
    assert_eq!(graph.handlers[0].actions.len(), 1);
    assert_eq!(
        graph.handlers[0].actions[0].target.to_string(),
        "fixture.set"
    );
}

#[test]
fn list_step_parameters_are_type_checked() {
    let source = r#"
record Step {
    at: Duration;
    action: Action;
}

module Bad(steps: List<Step>) {
}

let bad = Bad { steps: [1.0]; };
"#;
    let output = compile("bad-list", source, &registry());
    assert!(output.has_errors());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_ELAB_TYPE"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn event_bindings_and_handlers_lower_to_graph_metadata() {
    let source = r#"
signal level: Signal<F64> = 0.0;
event changed: Event<F64> = test.changes(level);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
let fixture = test.command();
on changed(value) {
    out.emit(value);
    fixture.set(level: value);
}
"#;
    let output = compile("events", source, &event_registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.handlers.len(), 1);
    let handler = &graph.handlers[0];
    assert_eq!(handler.event.to_string(), "changed.out");
    assert_eq!(handler.actions.len(), 2);
    assert_eq!(handler.actions[0].target.to_string(), "out.out");
    assert_eq!(
        handler.actions[0].arguments,
        vec![(
            "value".to_owned(),
            fugue_lang_core::ir::HandlerActionValue::EventPayload
        )]
    );
    assert_eq!(handler.actions[1].target.to_string(), "fixture.set");
    assert_eq!(
        handler.actions[1].arguments,
        vec![(
            "level".to_owned(),
            fugue_lang_core::ir::HandlerActionValue::EventPayload
        )]
    );
    match &handler.actions[1].target {
        fugue_lang_core::ir::HandlerActionTarget::Effect {
            action,
            label,
            fixed,
            ..
        } => {
            assert_eq!(action, "set");
            assert_eq!(label, "test.command");
            assert_eq!(
                fixed,
                &vec![("channel".to_owned(), fugue_lang_core::ir::Value::I64(1))]
            );
        }
        other => panic!("expected effect target, got {other}"),
    }
}

#[test]
fn one_shot_timers_and_module_state_lower() {
    let source = r#"
module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;

    on tick {
        count.emit(1.0);
    }
}

event go: Event<Unit> = time::after(1s);
let counter = Counter { tick: go; };
let out = test.inc1(counter.result);
"#;
    let output = compile("stateful-counter", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.handlers.len(), 1);
    assert_eq!(graph.handlers[0].event.to_string(), "go.out");
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("counter__count"))
            .is_some()
    );
    assert_eq!(output.schedules.len(), 1);
    assert_eq!(
        output.schedules[0].at,
        fugue_lang_core::ir::Duration::from_secs(1)
    );
    assert_eq!(output.schedules[0].action.target.to_string(), "go.out");
}

#[test]
fn module_state_is_private_and_supports_records() {
    let source = r#"
record Status { active: Bool; label: F64; }
module Keeper {
    input go: Event<F64>;
    signal out: Signal<F64> = 0.0;
    state status: Status = Status { active: false; label: 0.0; };
    output result: Signal<F64>;
    result <- out;
    on go(name) {
        status.emit(Status { active: true; label: status.label + name; });
        out.emit(status.label + name);
    }
}
signal level: Signal<F64> = 0.0;
event go: Event<F64> = test.changes(level);
let k = Keeper { go: go; };
"#;
    let output = compile("record-state", source, &event_registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.states.len(), 1);
    assert!(matches!(
        graph.states[0].ty,
        fugue_lang_core::ir::pure::PureType::Record(_)
    ));
    assert!(graph.states[0].endpoint.is_none());
    assert!(
        !graph
            .inputs
            .iter()
            .any(|input| input.operator.as_str().contains("status"))
    );

    let source = r#"
module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    on tick { count.emit(count + 1.0); }
}
event go: Event<Unit> = time::after(1s);
let c = Counter { tick: go; };
"#;
    let output = compile("private-state", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.states.len(), 1);
    assert!(graph.states[0].endpoint.is_some());
    assert!(
        !graph
            .inputs
            .iter()
            .any(|input| input.operator.as_str() == "c__count")
    );
}

#[test]
fn time_every_lowers_to_a_clock_event_source() {
    let source = r#"
event beat: Event<Unit> = time::every(500ms);
signal out: Signal<F64> = 0.0;
let result = test.inc1(out);
on beat {
    out.emit(1.0);
}
"#;
    let output = compile("timer", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.clocks.len(), 1);
    assert_eq!(graph.clocks[0].kind, "timer");
    assert_eq!(
        graph.clocks[0].period,
        Some(fugue_lang_core::ir::Duration::from_millis(500))
    );
    let source = graph
        .operator(&fugue_lang_core::ir::OperatorId::new("beat"))
        .expect("timer source");
    assert_eq!(source.kind, fugue_lang_core::sdk::builder::CLOCK_EVENT_KIND);
    assert_eq!(graph.handlers.len(), 1);
}

#[test]
fn module_declarations_are_parsed_and_bounded_checked() {
    let source = r#"
module Clamp {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- test.mul2(value);
}
"#;
    let output = compile("module", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.modules.len(), 1);
    assert_eq!(output.modules[0].name, "Clamp");
    assert_eq!(output.modules[0].inputs, vec!["value"]);
    assert_eq!(output.modules[0].outputs, vec!["result"]);
}

#[test]
fn a_module_constructor_elaborates_its_output_ports() {
    let source = r#"
module Clamp {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- test.mul2(value);
}

signal level: Signal<F64> = 0.0;
let c = Clamp { value: level; };
let out = test.inc1(c.result);
"#;
    let output = compile("module", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("out"))
            .is_some()
    );
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("__expr1"))
            .is_some()
    );
}

#[test]
fn source_package_modules_are_available_after_import() {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package(
            "lib",
            r#"
module Gain {
    input value: Signal<F64>;
    output result: Signal<F64>;
    let scaled = test.mul2(value);
    result <- scaled;
}
"#,
        )
        .unwrap();
    let source = r#"
import lib;
signal level: Signal<F64> = 0.0;
let g = lib::Gain { value: level; };
let out = test.inc1(g.result);
"#;
    let output = compile_with_packages("package", source, &registry(), &packages);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("g__scaled"))
            .is_some()
    );
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("out"))
            .is_some()
    );
}

#[test]
fn use_directives_alias_package_modules() {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package(
            "lib",
            r#"
module Gain {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- test.mul2(value);
}
module Identity {
    input value: Signal<F64>;
    output result: Signal<F64>;
    result <- value;
}
"#,
        )
        .unwrap();
    let source = r#"
import lib;
use lib::{Gain as G, Identity};
signal level: Signal<F64> = 0.0;
let a = G { value: level; };
let b = Identity { value: a.result; };
let out = test.inc1(b.result);
"#;
    let output = compile_with_packages("use", source, &registry(), &packages);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("out"))
            .is_some()
    );
}

#[test]
fn use_of_unknown_or_unimported_module_is_diagnosed() {
    let source = "import time;\nuse time::Missing;\n";
    let output = compile("use", source, &registry());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_UNKNOWN_USE")
    );
}

#[test]
fn parameterized_modules_and_body_bindings_expand_with_stable_ids() {
    let source = r#"
module Level(initial: F64) {
    signal value: Signal<F64> = initial;
    output result: Signal<F64>;
    result <- value;
}
module Double {
    input value: Signal<F64>;
    output result: Signal<F64>;
    let scaled = test.mul2(value);
    result <- scaled;
}

signal level: Signal<F64> = 0.0;
let a = Level { initial: 0.4; };
let b = Double { value: a.result; };
let c = Double { value: b.result; };
"#;
    let output = compile("modules", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("a__value"))
            .is_some()
    );
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("b__scaled"))
            .is_some()
    );
    assert!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("c__scaled"))
            .is_some()
    );
}

#[test]
fn duplicate_module_names_and_ports_are_diagnosed() {
    let source = r#"
module M {
    input x: Signal<F64>;
    input x: Signal<F64>;
}
module M { }
"#;
    let found = errors(source);
    assert!(found.contains(&"E_DUPLICATE_PORT"), "{found:?}");
    assert!(found.contains(&"E_DUPLICATE_MODULE"), "{found:?}");
}

#[test]
fn old_sequence_syntax_is_removed() {
    let output = compile(
        "sequence",
        "signal rms: Signal<F64> = 0.0;\nsequence look { at 0s { rms.emit(0.1); } }\n",
        &registry(),
    );
    assert!(output.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "E_PARSE" && diagnostic.message.contains("time::Sequence")
    }));
}

#[test]
fn multiple_top_level_parse_errors_are_reported_without_a_graph() {
    let output = compile("fixture", "let x = ;\nlet y = ;\n", &registry());
    assert!(output.graph.is_none());
    assert_eq!(
        output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "E_PARSE")
            .count(),
        2
    );
}

#[test]
fn negative_scalar_initial_values_are_constants() {
    let source = "signal x: Signal<F64> = -2.5;\n";
    let output = compile("fixture", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(
        graph
            .operator(&fugue_lang_core::ir::OperatorId::new("x"))
            .unwrap()
            .params
            .get("initial"),
        Some(&fugue_lang_core::ir::ParamValue::F64(-2.5))
    );
}

#[test]
fn placement_and_deploy_checks_are_structured() {
    assert!(
        errors("signal x: Signal<F64> = 0.0;\n@Missing let y = test.mul2(x);\n")
            .contains(&"E_UNKNOWN_NODE")
    );
    assert!(
        errors("node A;\nsignal x: Signal<F64> = 0.0;\ndeploy { place x on Missing; }\n")
            .contains(&"E_UNKNOWN_NODE")
    );
    assert!(
        errors("node A;\nsignal x: Signal<F64> = 0.0;\nlet y = test.mul2(x);\ny.x <- x;\n")
            .contains(&"E_MULTIPLE_PRODUCERS")
    );
    assert!(
        errors(
            "node A;\nclock show = monotonic(period: 20ms);\nsignal x: Signal<F64> = 0.0;\n\
         let y = test.mul2(x);\ndeploy { edge y.x <- x { clock: missing; } }\n"
        )
        .contains(&"E_UNKNOWN_CLOCK")
    );
}

#[test]
fn capability_is_attached_to_a_host_input() {
    let source = "signal secret: Signal<F64> = 0.0 capability \"lighting.control\";\nlet out = test.mul2(secret);\n";
    let output = compile("fugue", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let input = graph.inputs.first().expect("host input");
    let operator = graph.operator(&input.operator).unwrap();
    assert_eq!(operator.capabilities, vec!["lighting.control"]);
}

#[test]
fn capability_on_let_is_rejected() {
    let source = "let out = test.mul2(1.0) capability \"x\";\n";
    let output = compile("fugue", source, &registry());
    assert!(output.has_errors());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|item| item.code == "E_INPUT_CAPABILITY")
    );
}

#[test]
fn module_input_capability_propagates_to_the_host_source() {
    let source = r#"
module Guard {
    input value: Signal<F64> capability "lighting.control";
    output result: Signal<F64>;
    result <- value;
}
signal level: Signal<F64> = 0.0;
let guard = Guard { value: level; };
let out = test.mul2(guard.result);
"#;
    let output = compile("fugue", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let input = graph.inputs.first().expect("host input");
    let operator = graph.operator(&input.operator).unwrap();
    assert_eq!(operator.capabilities, vec!["lighting.control"]);
}

#[test]
fn module_input_capability_walks_upstream_operators() {
    let source = r#"
module Guard {
    input value: Signal<F64> capability "lighting.control";
    output result: Signal<F64>;
    result <- value;
}
signal level: Signal<F64> = 0.0;
let scaled = test.mul2(level);
let guard = Guard { value: scaled.out; };
let out = test.mul2(guard.result);
"#;
    let output = compile("fugue", source, &registry());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    let input = graph.inputs.first().expect("host input");
    let operator = graph.operator(&input.operator).unwrap();
    assert_eq!(operator.capabilities, vec!["lighting.control"]);
}

#[test]
fn positional_step_constructor_and_fat_arrow_actions_lower() {
    let source = r#"
import time;
signal rms: Signal<F64> = 0.0;
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step(0s, => {
            rms.emit(0.25);
        }),
        time::Step(2s, => {
            rms.emit(0.75);
        }),
    ];
};
"#;
    let output = compile_with_packages("sequence", source, &registry(), &time_packages());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(output.schedules.len(), 2);
    let graph = output.graph.as_ref().unwrap();
    let schedule = graph
        .handlers
        .iter()
        .flat_map(|handler| &handler.actions)
        .find_map(|action| match &action.target {
            fugue_lang_core::ir::HandlerActionTarget::Schedule { delay, actions, .. }
                if *delay == fugue_lang_core::ir::Duration::from_secs(2) =>
            {
                Some(actions)
            }
            _ => None,
        })
        .expect("scheduled second step");
    assert_eq!(
        schedule[0].arguments,
        vec![(
            "value".to_owned(),
            fugue_lang_core::ir::HandlerActionValue::Constant(fugue_lang_core::ir::Value::F64(
                0.75
            ))
        )]
    );
}

#[test]
fn record_call_constructors_are_positional_only() {
    let source = r#"
import time;
signal rms: Signal<F64> = 0.0;
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = time::Sequence {
    start: start;
    stop: stop;
    steps: [
        time::Step(at: 0s, action: => {
            rms.emit(0.05);
        }),
    ];
};
"#;
    let output = compile_with_packages("sequence", source, &registry(), &time_packages());
    assert!(output.has_errors());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|item| item.code == "E_CONSTRUCTOR_ARGUMENT")
    );
}

#[test]
fn action_keyword_is_no_longer_accepted() {
    let source = "let a = action { };\n";
    let output = compile("action", source, &registry());
    assert!(output.has_errors());
}

#[test]
fn use_imports_modules_and_records_by_name() {
    let source = r#"
import time;
use time::{Sequence, Step};

signal rms: Signal<F64> = 0.0;
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = Sequence {
    start: start;
    stop: stop;
    steps: [
        Step(0s, => { rms.emit(0.25); }),
    ];
};
"#;
    let output = compile_with_packages("use-records", source, &registry(), &time_packages());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert!(!output.schedules.is_empty());
}

#[test]
fn use_glob_imports_modules_and_records() {
    let source = r#"
import time;
use time::*;

signal rms: Signal<F64> = 0.0;
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let look = Sequence {
    start: start;
    stop: stop;
    steps: [
        Step(1s, => { rms.emit(0.5); }),
    ];
};
"#;
    let output = compile_with_packages("use-glob", source, &registry(), &time_packages());
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert!(!output.schedules.is_empty());
}

#[test]
fn package_pure_functions_validate_separately_from_graph_lowering() {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package(
            "policy",
            r#"
record EntryPreset {
    production: String;
    production_version: String;
}

fn matches_production(preset: EntryPreset, id: String, version: String) -> Bool {
    preset.production == id && preset.production_version == version
}
"#,
        )
        .unwrap();
    let output = compile_with_packages(
        "pure-functions",
        "import policy;\nnode A;\n",
        &registry(),
        &packages,
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert!(fugue_lang_core::compiler::pure::check_package(&packages, "policy").is_empty());

    let mut invalid = PackageRegistry::stdlib();
    invalid
        .register_source_package(
            "invalid",
            r#"
record Boxed { value: F64; }
fn bad(flag: Bool) -> F64 {
    if flag { 1.0 } else { "no" }
}
fn recursive(value: F64) -> F64 { recursive(value) }
fn effect(value: F64) -> F64 { demo.sacn(value) }
"#,
        )
        .unwrap();
    let errors = fugue_lang_core::compiler::pure::check_package(&invalid, "invalid");
    let codes = errors.iter().map(|error| error.code).collect::<Vec<_>>();
    assert!(codes.contains(&"E_PURE_BRANCH"), "{codes:?}");
    assert!(codes.contains(&"E_PURE_RECURSION"), "{codes:?}");
    assert!(codes.contains(&"E_PURE_EFFECT"), "{codes:?}");
    assert!(errors.iter().all(|error| error.span.is_some()));
    assert!(errors.iter().all(|error| error.function.is_some()));
}

#[test]
fn compiled_source_validates_pure_functions_with_spans() {
    let direct = compile(
        "direct-pure",
        r#"
record Boxed { value: F64; }
fn bad(flag: Bool) -> F64 {
    if flag { 1.0 } else { "no" }
}
"#,
        &registry(),
    );
    assert!(direct.graph.is_none());
    assert!(
        direct
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_PURE_BRANCH" && diagnostic.span.is_some()),
        "{:?}",
        direct.diagnostics
    );

    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package(
            "broken",
            "fn effect(value: F64) -> F64 { demo.sacn(value) }\n",
        )
        .unwrap();
    let imported = compile_with_packages(
        "import-broken",
        "import broken;\nnode A;\n",
        &registry(),
        &packages,
    );
    assert!(imported.graph.is_none());
    assert!(
        imported
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_PURE_EFFECT" && diagnostic.span.is_some()),
        "{:?}",
        imported.diagnostics
    );
}

#[test]
fn pure_elaboration_matches_host_without_runtime_operators() {
    use fugue_lang_core::compiler::pure::{PureValue, call_function};
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package("calc", "fn twice(x: F64) -> F64 { x * 2.0 }")
        .unwrap();
    let PureValue::F64(expected) = call_function(
        &packages,
        "calc",
        "twice",
        vec![PureValue::F64(10.0)],
        &Default::default(),
    )
    .unwrap() else {
        panic!()
    };
    let output = compile_with_packages(
        "fold",
        r#"
import calc;
use calc::twice as double;
fn plus_one(x: F64) -> F64 { x + 1.0 }
let seed = plus_one(9.0);
signal result: Signal<F64> = double(seed);
"#,
        &registry(),
        &packages,
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.operators.len(), 1);
    assert_eq!(
        graph.operators[0].params.get("initial"),
        Some(&fugue_lang_core::ir::ParamValue::F64(expected))
    );
}

#[test]
fn pure_elaboration_rejects_dynamic_inputs_and_reports_errors() {
    for (arg, code) in [
        ("source", "E_PURE_TYPE"),
        ("true", "E_PURE_TYPE"),
        ("1.0", "E_PURE_OPTION"),
    ] {
        let output = compile(
            "bad",
            &format!(
                "fn fail(v: F64) -> F64 {{ let n: Option<F64> = None; option.value(n) }} signal source: Signal<F64> = 1.0; signal result: Signal<F64> = fail({arg});"
            ),
            &registry(),
        );
        assert!(
            output
                .diagnostics
                .iter()
                .any(|d| d.code == code && d.span.is_some()),
            "{:?}",
            output.diagnostics
        );
    }
}

#[test]
fn qualified_pure_calls_in_module_parameters() {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package("calc", "fn twice(x: F64) -> F64 { x * 2.0 }")
        .unwrap();
    let output = compile_with_packages(
        "module",
        r#"
import calc;
module Level(initial: F64) {
    signal value: Signal<F64> = calc::twice(initial);
    output result: Signal<F64>;
    result <- value;
}
let a = Level { initial: calc::twice(2.0); };
"#,
        &registry(),
        &packages,
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    assert_eq!(
        output.graph.unwrap().operators[0].params.get("initial"),
        Some(&fugue_lang_core::ir::ParamValue::F64(8.0))
    );
}

#[test]
fn multiple_parse_errors_are_reported_without_lowering() {
    let source = r#"
module Room {
    input broken: ;
    input good: Signal<F64>;
}
signal outside: Signal<F64> = ;
"#;
    let output = compile("fixture", source, &registry());
    assert!(output.graph.is_none());
    assert!(output.diagnostics.len() >= 2, "{:?}", output.diagnostics);
    assert_eq!(
        output
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "E_PARSE")
            .count(),
        output.diagnostics.len()
    );
    assert!(
        output
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.span.is_some())
    );
    assert!(
        output
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.is_empty())
    );
}
