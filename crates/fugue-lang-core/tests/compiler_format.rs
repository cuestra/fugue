//! Canonical source formatting.

use fugue_lang_core::compiler::{compile, format_source, parse};
use fugue_lang_core::sdk::Registry;

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.inc1", "0.1.0", |value| value + 1.0)
        .unwrap();
    registry
}

#[test]
fn formatting_is_canonical_and_idempotent() {
    let messy = r#"// leading
import std::{Constant,Identity};
node foh; // trailing
signal x:Signal<F64> = 0.0;
let c=Constant { value:0.5; };
let out=demo.clamp(c.result);
on x { out.emit( - 1.0 ); }
"#;
    let expected = r#"// leading
import std::{Constant, Identity};
node foh;
// trailing
signal x: Signal<F64> = 0.0;
let c = Constant {
    value: 0.5;
};
let out = demo.clamp(c.result);
on x {
    out.emit(-1.0);
}
"#;
    let formatted = format_source(messy).unwrap();
    assert_eq!(formatted, expected);
    assert_eq!(format_source(&formatted).unwrap(), formatted);
}

#[test]
fn formatting_preserves_the_compiled_graph() {
    let source = r#"
node A;
signal x: Signal<F64> = 0.0;
let y = test.inc1(x);
let z = test.inc1(y);
"#;
    let registry = registry();
    let original = compile("format", source, &registry);
    assert!(!original.has_errors(), "{:?}", original.diagnostics);
    let formatted = format_source(source).unwrap();
    let formatted = compile("format", &formatted, &registry);
    assert!(!formatted.has_errors(), "{:?}", formatted.diagnostics);
    assert_eq!(formatted.graph, original.graph);
}

#[test]
fn malformed_source_is_not_formatted() {
    let error = format_source("let x = ;\n").unwrap_err();
    assert_eq!(error.code, "E_PARSE");
}

#[test]
fn pure_function_examples_round_trip_without_semantic_changes() {
    let messy = r#"
record Diagnostic{code:String;message:String;}
fn matches_production(preset:EntryPreset,id:String,version:String)->Bool{preset.production==id&&preset.production_version==version}
fn errors(ok:Bool)->List<Diagnostic>{
let items=if!ok{[Diagnostic{code:"E";message:"x";}]}else{[]};
items
}
"#;
    let formatted = format_source(messy).unwrap();
    assert!(formatted.contains("-> Bool {"), "{formatted}");
    assert!(formatted.contains("if !ok {"), "{formatted}");
    assert!(formatted.contains("List<Diagnostic>"), "{formatted}");
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    parse(&formatted).unwrap();
}

#[test]
fn rehearsal_package_is_canonically_formatted() {
    let source = include_str!("fixtures/rehearsal-preset.fugue");
    assert_eq!(format_source(source).unwrap(), source);
    parse(source).unwrap();
}

#[test]
fn virtual_test_declarations_format_canonically() {
    let messy = r#"test "timed" using virtual{emit start;advance 5s;assert x==1.0;assert effects count==2;assert effects order==["a","b"];assert no effects during 2s;assert eventually within 2s x==1.0;assert always for 500ms x<=1.0;}"#;
    let expected = r#"test "timed" using virtual {
    emit start;
    advance 5s;
    assert x == 1.0;
    assert effects count == 2;
    assert effects order == [
        "a",
        "b"
    ];
    assert no effects during 2s;
    assert eventually within 2s x == 1.0;
    assert always for 500ms x <= 1.0;
}
"#;
    let formatted = format_source(messy).unwrap();
    assert_eq!(formatted, expected);
    assert_eq!(format_source(&formatted).unwrap(), formatted);
}
