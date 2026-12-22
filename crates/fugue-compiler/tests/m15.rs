use fugue_compiler::{PackageRegistry, pure};
use fugue_pure::{EvalLimits, PureValue};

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
    let error = pure::check_package(&package("fn wrong() -> F64 { 1 }"), "m15");
    assert!(error.iter().any(|e| e.code == "E_PURE_TYPE"), "{error:?}");
}
