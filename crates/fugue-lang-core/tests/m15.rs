use fugue_lang_core::compiler::{PackageRegistry, pure};
use fugue_lang_core::pure::{EvalLimits, PureValue};

fn package(source: &str) -> PackageRegistry {
    let mut registry = PackageRegistry::stdlib();
    registry.register_source_package("m15", source).unwrap();
    registry
}

fn call(
    registry: &PackageRegistry,
    name: &str,
    args: Vec<PureValue>,
) -> Result<PureValue, pure::PureError> {
    pure::call_function(registry, "m15", name, args, &EvalLimits::default())
}

#[test]
fn integer_literals_and_numeric_conversions() {
    let registry = package(
        r#"
fn sum() -> I64 { 2 + 3 * 4 }
fn convert(value: F64) -> I64 { number.from_f64(value) }
fn widen(value: I64) -> F64 { number.to_f64(value) }
fn bad_convert() -> I64 { number.from_f64(1.5) }
fn finite(value: F64) -> Bool { number.is_finite(value) }
fn integer(value: F64) -> Bool { number.is_integer(value) }
"#,
    );
    assert_eq!(call(&registry, "sum", vec![]).unwrap(), PureValue::I64(14));
    assert_eq!(
        call(&registry, "convert", vec![PureValue::F64(7.0)]).unwrap(),
        PureValue::I64(7)
    );
    assert_eq!(
        call(&registry, "widen", vec![PureValue::I64(7)]).unwrap(),
        PureValue::F64(7.0)
    );
    assert_eq!(
        call(&registry, "bad_convert", vec![]).unwrap_err().code,
        "E_PURE_ARITHMETIC"
    );
    assert_eq!(
        call(&registry, "finite", vec![PureValue::F64(1.5)]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "finite", vec![PureValue::F64(f64::INFINITY)]).unwrap(),
        PureValue::Bool(false)
    );
    assert_eq!(
        call(&registry, "integer", vec![PureValue::F64(7.0)]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "integer", vec![PureValue::F64(7.5)]).unwrap(),
        PureValue::Bool(false)
    );
    let error = pure::check_package(&package("fn wrong() -> F64 { 1 }"), "m15");
    assert!(error.iter().any(|e| e.code == "E_PURE_TYPE"), "{error:?}");
}

#[test]
fn enums_construct_and_match_exhaustively() {
    let registry = package(
        r#"
enum Outcome {
    Matched { new_id: String; },
    Ambiguous,
    Orphaned,
}
fn pick(outcome: Outcome) -> String {
    match outcome {
        Outcome::Matched { new_id } => new_id,
        Outcome::Ambiguous => "ambiguous",
        Outcome::Orphaned => "orphaned",
    }
}
fn matched() -> String { pick(Outcome::Matched { new_id: "ok"; }) }
fn ambiguous() -> String { pick(Outcome::Ambiguous) }
"#,
    );
    assert_eq!(
        call(&registry, "matched", vec![]).unwrap(),
        PureValue::String("ok".into())
    );
    assert_eq!(
        call(&registry, "ambiguous", vec![]).unwrap(),
        PureValue::String("ambiguous".into())
    );

    let bad = package(
        r#"
enum Outcome { A, B }
fn missing(value: Outcome) -> I64 { match value { Outcome::A => 1 } }
"#,
    );
    let errors = pure::check_package(&bad, "m15");
    assert!(
        errors.iter().any(|e| e.code == "E_PURE_MATCH"),
        "{errors:?}"
    );
}

#[test]
fn string_builtins_and_ordering_are_deterministic() {
    let registry = package(
        r#"
fn length() -> I64 { string.length("éx") }
fn parts() -> String { string.join(["a", "b"], "-") }
fn prefix() -> Bool { string.starts_with("hello", "he") }
fn suffix() -> Bool { string.ends_with("hello", "lo") }
fn contains() -> Bool { string.contains("hello", "ell") }
fn ordered() -> Bool { "a" < "b" }
fn num(value: I64) -> String { string.from_i64(value) }
fn real() -> String { string.from_f64(1.5) }
"#,
    );
    assert_eq!(
        call(&registry, "length", vec![]).unwrap(),
        PureValue::I64(3)
    );
    assert_eq!(
        call(&registry, "parts", vec![]).unwrap(),
        PureValue::String("a-b".into())
    );
    assert_eq!(
        call(&registry, "prefix", vec![]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "suffix", vec![]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "contains", vec![]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "ordered", vec![]).unwrap(),
        PureValue::Bool(true)
    );
    assert_eq!(
        call(&registry, "num", vec![PureValue::I64(-7)]).unwrap(),
        PureValue::String("-7".into())
    );
    assert_eq!(
        call(&registry, "real", vec![]).unwrap(),
        PureValue::String("1.5".into())
    );
}
