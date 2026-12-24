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
fn match_accepts_scalar_literals_and_wildcards() {
    let registry = package(
        r#"
fn cue(cue: I64) -> String {
    match cue {
        0 => "preshow",
        1 => "curtain",
        -1 => "negative",
        _ => "other",
    }
}
fn flag(value: Bool) -> I64 {
    match value {
        true => 1,
        _ => 0,
    }
}
fn name(value: String) -> I64 {
    match value {
        "warm" => 2,
        _ => 0,
    }
}
fn timing(value: Duration) -> String {
    match value {
        500ms => "half",
        _ => "other",
    }
}
fn real(value: F64) -> String {
    match value {
        1.5 => "one and a half",
        _ => "other",
    }
}
"#,
    );
    let cases = [
        (
            "cue",
            PureValue::I64(0),
            PureValue::String("preshow".into()),
        ),
        (
            "cue",
            PureValue::I64(1),
            PureValue::String("curtain".into()),
        ),
        (
            "cue",
            PureValue::I64(-1),
            PureValue::String("negative".into()),
        ),
        ("cue", PureValue::I64(9), PureValue::String("other".into())),
        ("flag", PureValue::Bool(true), PureValue::I64(1)),
        ("flag", PureValue::Bool(false), PureValue::I64(0)),
        ("name", PureValue::String("warm".into()), PureValue::I64(2)),
        ("name", PureValue::String("cold".into()), PureValue::I64(0)),
        (
            "timing",
            PureValue::Duration(fugue_lang_core::ir::Duration::from_nanos(500_000_000)),
            PureValue::String("half".into()),
        ),
        (
            "real",
            PureValue::F64(1.5),
            PureValue::String("one and a half".into()),
        ),
    ];
    for (name, input, expected) in cases {
        assert_eq!(call(&registry, name, vec![input]).unwrap(), expected);
    }

    let missing_wildcard = package("fn pick(value: I64) -> I64 { match value { 1 => 1, 2 => 2 } }");
    assert!(
        pure::check_package(&missing_wildcard, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_MATCH"),
        "{:?}",
        pure::check_package(&missing_wildcard, "m15")
    );
    let duplicate =
        package("fn pick(value: I64) -> I64 { match value { 1 => 1, 1 => 2, _ => 0 } }");
    assert!(
        pure::check_package(&duplicate, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_MATCH"),
        "{:?}",
        pure::check_package(&duplicate, "m15")
    );
    let wrong_type = package("fn pick(value: I64) -> I64 { match value { \"one\" => 1, _ => 0 } }");
    assert!(
        pure::check_package(&wrong_type, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_MATCH"),
        "{:?}",
        pure::check_package(&wrong_type, "m15")
    );
    let enum_literal = package(
        r#"
enum Outcome { A, B }
fn pick(value: Outcome) -> I64 { match value { 1 => 1, _ => 0 } }
"#,
    );
    assert!(
        pure::check_package(&enum_literal, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_MATCH"),
        "{:?}",
        pure::check_package(&enum_literal, "m15")
    );
}

#[test]
fn constants_and_collection_lookups_work_in_pure_code() {
    let registry = package(
        r#"
record Look { wash: F64; foot: F64; }
const PRESHOW: Look = Look { wash: 0.05; foot: 0.0; };
const LOOKS: List<Look> = [
    PRESHOW,
    Look { wash: 0.45; foot: 0.25; },
    Look { wash: 1.0; foot: 0.85; },
];
const MAX_CUE: I64 = 2;
fn look(cue: I64) -> Look { list.get_or(LOOKS, cue, PRESHOW) }
fn wash(cue: I64) -> F64 { let picked = look(cue); picked.wash }
fn foot(cue: I64) -> F64 { let picked = look(cue); picked.foot }
fn maybe_wash(cue: I64) -> F64 {
    let picked = option.value_or(list.get(LOOKS, cue), PRESHOW);
    picked.wash
}
fn bounds() -> I64 { MAX_CUE }
"#,
    );
    assert_eq!(
        call(&registry, "wash", vec![PureValue::I64(1)]).unwrap(),
        PureValue::F64(0.45)
    );
    assert_eq!(
        call(&registry, "foot", vec![PureValue::I64(2)]).unwrap(),
        PureValue::F64(0.85)
    );
    assert_eq!(
        call(&registry, "wash", vec![PureValue::I64(99)]).unwrap(),
        PureValue::F64(0.05)
    );
    assert_eq!(
        call(&registry, "wash", vec![PureValue::I64(-1)]).unwrap(),
        PureValue::F64(0.05)
    );
    assert_eq!(
        call(&registry, "maybe_wash", vec![PureValue::I64(2)]).unwrap(),
        PureValue::F64(1.0)
    );
    assert_eq!(
        call(&registry, "maybe_wash", vec![PureValue::I64(7)]).unwrap(),
        PureValue::F64(0.05)
    );
    assert_eq!(
        call(&registry, "bounds", vec![]).unwrap(),
        PureValue::I64(2)
    );

    let bad_type = package("const COUNT: I64 = \"many\";");
    assert!(
        pure::check_package(&bad_type, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_TYPE"),
        "{:?}",
        pure::check_package(&bad_type, "m15")
    );
    let recursive = package("const A: I64 = B;\nconst B: I64 = A;");
    assert!(
        pure::check_package(&recursive, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_RECURSION"),
        "{:?}",
        pure::check_package(&recursive, "m15")
    );
    let bad_index = package("fn pick(items: List<I64>) -> I64 { list.get_or(items, \"one\", 0) }");
    assert!(
        pure::check_package(&bad_index, "m15")
            .iter()
            .any(|error| error.code == "E_PURE_TYPE"),
        "{:?}",
        pure::check_package(&bad_index, "m15")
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
