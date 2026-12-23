use fugue_lang_core::compiler::{PackageRegistry, compile};
use fugue_lang_core::pure::{NativeDescriptor, NativeFunction, PureType, PureValue};
use fugue_lang_core::sdk::Registry;

fn native(reactive: bool) -> NativeFunction {
    let descriptor =
        NativeDescriptor::new("test::double", "1.0.0", vec![PureType::F64], PureType::F64).cost(12);
    let descriptor = if reactive {
        descriptor.reactive_safe()
    } else {
        descriptor.host_only()
    };
    descriptor.build(|args| match &args[0] {
        PureValue::F64(value) => Ok(PureValue::F64(value * 2.0)),
        _ => Err("expected F64".to_owned()),
    })
}

fn registry(function: NativeFunction) -> Registry {
    let mut registry = Registry::new();
    registry.register_pure(function).unwrap();
    registry
}

#[test]
fn native_calls_type_check_record_requirements_and_enforce_reactive_policy() {
    let source = r#"
module Counter {
    input go: Event<F64>;
    signal out: Signal<F64> = 0.0;
    on go(value) {
        out.emit(test::double(value));
    }
}
event go: Event<F64> = host::event();
let c = Counter { go: go; };
"#;
    let output = compile("native-handler", source, &registry(native(true)));
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.native_requirements.len(), 1);
    assert_eq!(graph.native_requirements[0].name, "test::double");

    let output = compile("native-host-only", source, &registry(native(false)));
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "E_NATIVE_REACTIVE"),
        "{:?}",
        output.diagnostics
    );

    let lift = r#"
fn double(value: F64) -> F64 { test::double(value) }
signal x: Signal<F64> = 1.0;
let y = double(x);
"#;
    let output = compile("native-lift", lift, &registry(native(true)));
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let graph = output.graph.unwrap();
    assert_eq!(graph.native_requirements.len(), 1);
    let output = compile("native-lift-host", lift, &registry(native(false)));
    assert!(
        output
            .diagnostics
            .iter()
            .any(|d| d.code == "E_NATIVE_REACTIVE")
    );

    let bad = r#"
module Counter {
    input go: Event<F64>;
    signal out: Signal<F64> = 0.0;
    on go(value) {
        out.emit(test::double(value, value));
    }
}
event go: Event<F64> = host::event();
let c = Counter { go: go; };
"#;
    let output = compile("native-arity", bad, &registry(native(true)));
    assert!(output.diagnostics.iter().any(|d| d.code == "E_PURE_CALL"));
    let _ = PackageRegistry::stdlib();
}
