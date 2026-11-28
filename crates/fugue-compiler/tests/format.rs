//! Canonical source formatting.

use fugue_compiler::{compile, format_source};
use fugue_sdk::Registry;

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
