//! Compatibility re-exports; implementation lives in `fugue-pure`.

pub use crate::pure::*;

#[allow(unused_imports)]
use std::collections::BTreeMap;
#[allow(unused_imports)]
use std::sync::Arc;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::compiler::PackageRegistry;

    fn package(source: &str) -> PackageRegistry {
        let mut registry = PackageRegistry::stdlib();
        registry.register_source_package("testpkg", source).unwrap();
        registry
    }

    fn registry() -> PackageRegistry {
        package(
            r#"
record Boxed { value: F64; }

fn matches(boxed: Boxed, id: String) -> Bool {
    boxed.value > 0.5 && id == "yes"
}

fn choose(flag: Bool) -> String {
    if flag { "yes" } else { "no" }
}
"#,
        )
    }

    fn call(
        registry: &PackageRegistry,
        package: &str,
        name: &str,
        args: Vec<PureValue>,
    ) -> Result<PureValue, PureError> {
        call_function(registry, package, name, args, &EvalLimits::default())
    }

    #[test]
    fn checks_and_calls_a_pure_function() {
        let registry = registry();
        let checked = check_function(&registry, "testpkg", "matches").unwrap();
        assert_eq!(checked.return_type, PureType::Bool);
        let args = vec![
            PureValue::Record(BTreeMap::from([("value".to_owned(), PureValue::F64(0.75))])),
            PureValue::String("yes".to_owned()),
        ];
        assert_eq!(
            call(&registry, "testpkg", "matches", args).unwrap(),
            PureValue::Bool(true)
        );
    }

    #[test]
    fn if_evaluates_only_the_selected_branch() {
        let registry = registry();
        let value = call(&registry, "testpkg", "choose", vec![PureValue::Bool(false)]).unwrap();
        assert_eq!(value, PureValue::String("no".to_owned()));
        let error = call(
            &registry,
            "testpkg",
            "choose",
            vec![PureValue::String("not-bool".to_owned())],
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert_eq!(error.function.as_deref(), Some("testpkg::choose"));
        assert!(error.span.is_some());
    }

    #[test]
    fn wrong_argument_types_mismatched_branches_and_return_types_have_spans() {
        let registry = package(
            r#"
fn accepted(value: F64) -> F64 { value }
fn branch(flag: Bool) -> F64 {
    if flag { 1.0 } else { "no" }
}
fn wrong_return() -> String { 1.0 }
fn bad_condition() -> F64 {
    if 1.0 { 1.0 } else { 2.0 }
}
fn bad_logic() -> Bool { 1.0 && true }
"#,
        );
        let error = check_function(&registry, "testpkg", "branch").unwrap_err();
        assert_eq!(error.code, "E_PURE_BRANCH");
        assert!(error.span.is_some());
        assert!(error.function.is_some());
        let error = check_function(&registry, "testpkg", "wrong_return").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = call(
            &registry,
            "testpkg",
            "accepted",
            vec![PureValue::String("bad".to_owned())],
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "bad_condition").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "bad_logic").unwrap_err();
        assert_eq!(error.code, "E_PURE_TYPE");
        assert!(error.span.is_some());
    }

    #[test]
    fn direct_and_mutual_recursion_are_rejected() {
        let registry = package(
            r#"
fn loop(x: F64) -> F64 { loop(x) }
fn first(x: F64) -> F64 { second(x) }
fn second(x: F64) -> F64 { first(x) }
"#,
        );
        let error = check_function(&registry, "testpkg", "loop").unwrap_err();
        assert_eq!(error.code, "E_PURE_RECURSION");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "first").unwrap_err();
        assert_eq!(error.code, "E_PURE_RECURSION");
        assert!(error.span.is_some());
    }

    #[test]
    fn graph_effects_and_action_blocks_are_rejected() {
        let registry = package(
            r#"
fn operator(x: F64) -> F64 {
    demo.sacn(x)
}
fn action(x: F64) -> F64 {
    => { demo.sacn(x); }
}
"#,
        );
        let error = check_function(&registry, "testpkg", "operator").unwrap_err();
        assert_eq!(error.code, "E_PURE_EFFECT");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "action").unwrap_err();
        assert_eq!(error.code, "E_PURE_EFFECT");
        assert!(error.span.is_some());
    }

    #[test]
    fn unknown_calls_and_fields_have_spans() {
        let registry = package(
            r#"
record Boxed { value: F64; }
fn unknown_call() -> F64 { missing(1.0) }
fn unknown_field(boxed: Boxed) -> F64 { boxed.missing }
"#,
        );
        let error = check_function(&registry, "testpkg", "unknown_call").unwrap_err();
        assert_eq!(error.code, "E_PURE_UNKNOWN");
        assert!(error.span.is_some());
        let error = check_function(&registry, "testpkg", "unknown_field").unwrap_err();
        assert_eq!(error.code, "E_PURE_FIELD");
        assert!(error.span.is_some());
    }

    #[test]
    fn imported_functions_and_records_resolve_across_packages() {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package(
                "base",
                r#"
record Boxed { value: F64; }
fn double(value: F64) -> F64 { value * 2.0 }
"#,
            )
            .unwrap();
        registry
            .register_source_package(
                "consumer",
                r#"
record Wrapped { inner: base::Boxed; }
fn compute(boxed: base::Boxed) -> F64 {
    base::double(boxed.value)
}
fn wrap(value: F64) -> Wrapped {
    Wrapped { inner: base::Boxed { value: value; }; }
}
"#,
            )
            .unwrap();
        assert!(check_all(&registry).is_empty());
        let boxed = PureValue::Record(BTreeMap::from([("value".to_owned(), PureValue::F64(3.0))]));
        assert_eq!(
            call(&registry, "consumer", "compute", vec![boxed]).unwrap(),
            PureValue::F64(6.0)
        );
        let wrapped = call(&registry, "consumer", "wrap", vec![PureValue::F64(4.0)]).unwrap();
        let PureValue::Record(fields) = wrapped else {
            panic!("expected a record");
        };
        let agent = &fields["inner"];
        assert_eq!(agent.as_record().unwrap()["value"], PureValue::F64(4.0));
    }

    #[test]
    fn changing_a_package_body_changes_the_result_without_rust_changes() {
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("body", "fn value() -> Bool { true }\n")
            .unwrap();
        let limits = EvalLimits::default();
        let mut env = FunctionEnv::new(&registry);
        let revision = env.revision();
        assert_eq!(
            env.call("body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(true)
        );
        registry
            .register_source_package("body", "fn value() -> Bool { false }\n")
            .unwrap();
        assert_ne!(registry.revision(), revision);
        env.sync(&registry);
        assert_eq!(
            env.call("body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(false)
        );
        assert_eq!(
            call_function(&registry, "body", "value", Vec::new(), &limits).unwrap(),
            PureValue::Bool(false)
        );
    }

    #[test]
    fn malformed_host_records_are_rejected_recursively() {
        let registry = registry();
        let wrong_field = PureValue::Record(BTreeMap::from([(
            "value".to_owned(),
            PureValue::String("no".to_owned()),
        )]));
        for value in [
            PureValue::Record(BTreeMap::new()),
            wrong_field,
            PureValue::Record(BTreeMap::from([
                ("value".to_owned(), PureValue::F64(1.0)),
                ("extra".to_owned(), PureValue::F64(2.0)),
            ])),
        ] {
            let error = call(
                &registry,
                "testpkg",
                "matches",
                vec![value, PureValue::String("yes".to_owned())],
            )
            .unwrap_err();
            assert_eq!(error.code, "E_PURE_TYPE");
            assert_eq!(error.function.as_deref(), Some("testpkg::matches"));
        }
    }

    #[test]
    fn immutable_collections_maps_options_and_results_work() {
        let registry = package(
            r#"
record Signal { port: String; value: F64; }

fn positive(value: F64, threshold: F64) -> Bool {
    value > threshold
}

fn positives(values: List<F64>) -> List<F64> {
    list.filter_with(values, "positive", 0.0)
}

fn add(total: F64, value: F64, ignored: F64) -> F64 {
    total + value
}

fn total(values: List<F64>) -> F64 {
    list.fold_with(values, 0.0, "add", 0.0)
}

fn first_positive(values: List<F64>) -> Option<F64> {
    list.find_with(values, "positive", 0.0)
}

fn missing(current: Map<F64>, port: String) -> Bool {
    option.is_none(map.get(current, port))
}

fn observed_value(current: Map<F64>, port: String) -> Result<F64, String> {
    let observed = map.get(current, port);
    if option.is_none(observed) {
        Err("missing")
    } else {
        Ok(option.value(observed))
    }
}

fn updated(values: List<F64>) -> List<F64> {
    list.append(values, 4.0)
}
"#,
        );
        assert!(check_package(&registry, "testpkg").is_empty());
        let values = vec![
            PureValue::F64(-1.0),
            PureValue::F64(2.0),
            PureValue::F64(3.0),
        ];
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "positives",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::List(vec![PureValue::F64(2.0), PureValue::F64(3.0)])
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "total",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::F64(4.0)
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "first_positive",
                vec![PureValue::List(values.clone())]
            )
            .unwrap(),
            PureValue::Option(Some(Box::new(PureValue::F64(2.0))))
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "updated",
                vec![PureValue::List(vec![PureValue::F64(1.0)])]
            )
            .unwrap(),
            PureValue::List(vec![PureValue::F64(1.0), PureValue::F64(4.0)])
        );

        let empty = PureValue::Map(BTreeMap::new());
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "missing",
                vec![empty.clone(), PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::Bool(true)
        );
        let zero = PureValue::Map(BTreeMap::from([("port".to_owned(), PureValue::F64(0.0))]));
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "missing",
                vec![zero.clone(), PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::Bool(false)
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "observed_value",
                vec![zero, PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::ResultOk(Box::new(PureValue::F64(0.0)))
        );
        assert_eq!(
            call(
                &registry,
                "testpkg",
                "observed_value",
                vec![empty, PureValue::String("port".to_owned())]
            )
            .unwrap(),
            PureValue::ResultErr(Box::new(PureValue::String("missing".to_owned())))
        );
    }

    #[test]
    fn option_and_result_accessors_fail_explicitly_on_the_wrong_variant() {
        let registry = package(
            r#"
fn none_value() -> F64 {
    let value: Option<F64> = None;
    option.value(value)
}
fn bad_result() -> String {
    let value: Result<F64, String> = Ok(1.0);
    result.error(value)
}
"#,
        );
        assert!(check_all(&registry).is_empty());
        let error = call(&registry, "testpkg", "none_value", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert!(error.function.is_some());
        assert!(error.span.is_some());
        let error = call(&registry, "testpkg", "bad_result", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_RESULT");
        assert!(error.function.is_some());
        assert!(error.span.is_some());
    }

    #[test]
    fn arguments_evaluate_left_to_right_and_unselected_branches_do_not_run() {
        let registry = package(
            r#"
fn bad_option() -> F64 {
    let value: Option<F64> = None;
    option.value(value)
}

fn bad_result() -> F64 {
    let value: Result<F64, String> = Err("bad");
    result.value(value)
}

fn result_then_option() -> F64 {
    bad_result() + bad_option()
}

fn option_then_result() -> F64 {
    bad_option() + bad_result()
}

fn branch(flag: Bool) -> F64 {
    if flag { 1.0 } else { bad_option() }
}
"#,
        );
        let error = call(&registry, "testpkg", "result_then_option", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_RESULT");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_result"));
        let error = call(&registry, "testpkg", "option_then_result", Vec::new()).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_option"));
        assert_eq!(
            call(&registry, "testpkg", "branch", vec![PureValue::Bool(true)]).unwrap(),
            PureValue::F64(1.0)
        );
        let error = call(&registry, "testpkg", "branch", vec![PureValue::Bool(false)]).unwrap_err();
        assert_eq!(error.code, "E_PURE_OPTION");
        assert_eq!(error.function.as_deref(), Some("testpkg::bad_option"));
    }

    #[test]
    fn budget_steps_are_enforced_at_and_beyond_the_boundary() {
        let registry = package("fn identity(value: F64) -> F64 { value }\n");
        let ok = EvalLimits {
            max_steps: 2,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(
                &registry,
                "testpkg",
                "identity",
                vec![PureValue::F64(1.0)],
                &ok
            )
            .unwrap(),
            PureValue::F64(1.0)
        );
        let exceeded = EvalLimits {
            max_steps: 1,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "identity",
            vec![PureValue::F64(1.0)],
            &exceeded,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::identity"));
        assert!(error.span.is_some());
    }

    #[test]
    fn budget_depth_and_collection_limits_are_enforced() {
        let registry = package(
            r#"
fn depth3(value: F64) -> F64 { value }
fn depth2(value: F64) -> F64 { depth3(value) }
fn depth1(value: F64) -> F64 { depth2(value) }
fn items() -> List<F64> { [1.0, 2.0, 3.0] }
"#,
        );
        let at_depth = EvalLimits {
            max_depth: 3,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(
                &registry,
                "testpkg",
                "depth1",
                vec![PureValue::F64(1.0)],
                &at_depth
            )
            .unwrap(),
            PureValue::F64(1.0)
        );
        let too_shallow = EvalLimits {
            max_depth: 2,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "depth1",
            vec![PureValue::F64(1.0)],
            &too_shallow,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert!(error.function.is_some());
        assert!(error.span.is_some());

        let at_collection = EvalLimits {
            max_collection: 3,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(&registry, "testpkg", "items", Vec::new(), &at_collection).unwrap(),
            PureValue::List(vec![
                PureValue::F64(1.0),
                PureValue::F64(2.0),
                PureValue::F64(3.0)
            ])
        );
        let too_small = EvalLimits {
            max_collection: 2,
            ..EvalLimits::default()
        };
        let error =
            call_function(&registry, "testpkg", "items", Vec::new(), &too_small).unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::items"));
        assert!(error.span.is_some());
    }

    #[test]
    fn budget_byte_limit_and_host_bounds_are_enforced() {
        let registry = package(
            r#"
fn text() -> String { "abcde" }
fn echo_text(value: String) -> String { value }
fn count(values: List<F64>) -> I64 { list.length(values) }
"#,
        );
        let at_bytes = EvalLimits {
            max_bytes: 5,
            ..EvalLimits::default()
        };
        assert_eq!(
            call_function(&registry, "testpkg", "text", Vec::new(), &at_bytes).unwrap(),
            PureValue::String("abcde".to_owned())
        );
        let too_small = EvalLimits {
            max_bytes: 4,
            ..EvalLimits::default()
        };
        let error =
            call_function(&registry, "testpkg", "text", Vec::new(), &too_small).unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::text"));
        assert!(error.span.is_some());

        let small_collection = EvalLimits {
            max_collection: 1,
            ..EvalLimits::default()
        };
        let error = call_function(
            &registry,
            "testpkg",
            "count",
            vec![PureValue::List(vec![
                PureValue::F64(1.0),
                PureValue::F64(2.0),
            ])],
            &small_collection,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::count"));
        let error = call_function(
            &registry,
            "testpkg",
            "echo_text",
            vec![PureValue::String("too long".to_owned())],
            &too_small,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_PURE_BUDGET");
        assert_eq!(error.function.as_deref(), Some("testpkg::echo_text"));
    }

    #[test]
    fn integer_errors_are_diagnostics() {
        for (expr, a, b) in [
            ("a+b", i64::MAX, 1),
            ("a-b", i64::MIN, 1),
            ("a*b", i64::MAX, 2),
            ("a/b", 1, 0),
            ("a/b", i64::MIN, -1),
            ("-a", i64::MIN, 0),
        ] {
            let r = package(&format!("fn calc(a: I64, b: I64) -> I64 {{ {expr} }}"));
            let err = FunctionEnv::new(&r)
                .call(
                    "testpkg",
                    "calc",
                    vec![PureValue::I64(a), PureValue::I64(b)],
                    &EvalLimits::default(),
                )
                .unwrap_err();
            assert_eq!(err.code, "E_PURE_ARITHMETIC");
            assert!(err.span.is_some() && err.function.is_some());
        }
    }

    #[test]
    fn independent_registries_invalidate_dependency_bodies() {
        let registry = |flag: bool| {
            let mut r = package("fn run() -> Bool { dep::flag() }");
            r.register_source_package("dep", &format!("fn flag() -> Bool {{ {flag} }}"))
                .unwrap();
            r
        };
        let mut env = FunctionEnv::new(&registry(true));
        for flag in [true, false, true] {
            let r = registry(flag);
            assert_eq!(env.revision(), r.revision());
            env.sync(&r);
            assert_eq!(
                env.call("testpkg", "run", vec![], &EvalLimits::default())
                    .unwrap(),
                PureValue::Bool(flag)
            );
        }
    }

    #[test]
    fn shared_map_reads_do_not_copy_the_payload() {
        let r = package(
            r#"fn has(m: Map<F64>) -> Bool { map.contains(m, "x") }
 fn twice(m: Map<F64>) -> Bool { let local = m; has(local) && has(local) }"#,
        );
        let m = PureValue::Map(BTreeMap::from([("x".into(), PureValue::F64(1.0))]));
        let limits = EvalLimits {
            max_bytes: value_bytes(&m),
            ..Default::default()
        };
        assert_eq!(
            call_function(&r, "testpkg", "twice", vec![m], &limits).unwrap(),
            PureValue::Bool(true)
        );
    }

    #[test]
    fn map_insertion_replaces_without_mutating_the_source() {
        let r = package(
            r#"fn replace(m: Map<F64>) -> List<F64> {
 let updated = map.insert(map.insert(m, "b", 2.0), "a", 3.0);
 map.values(updated) + map.values(m)
 }"#,
        );
        let m = PureValue::Map(BTreeMap::from([("a".into(), PureValue::F64(1.0))]));
        assert_eq!(
            call(&r, "testpkg", "replace", vec![m]).unwrap(),
            PureValue::List(vec![
                PureValue::F64(3.0),
                PureValue::F64(2.0),
                PureValue::F64(1.0)
            ])
        );
    }

    #[test]
    fn branch_locals_and_typed_callbacks_round_trip() {
        let source=crate::compiler::format_source("fn yes(v: F64, min: F64) -> Bool { v > min }
 fn run() -> List<F64> { let n=1.0; if true { let values=[n,2.0]; list.filter_with(values, yes, n) } else { [] } }").unwrap();
        assert_eq!(
            call(&package(&source), "testpkg", "run", vec![]).unwrap(),
            PureValue::List(vec![PureValue::F64(2.0)])
        );
        assert!(!check_all(&package(&source.replace("yes, n", "missing, n"))).is_empty());
        assert!(
            !check_all(&package(
                "fn leak() -> F64 { if true { let n=1.0; n } else { n } }"
            ))
            .is_empty()
        );
    }

    #[test]
    fn ordered_collection_helpers() {
        let r = package(
            r#"fn key(s:String)->String { string.trim(s) }
 fn yes(s:String)->Bool { s=="a" }
 fn twice(s:String)->List<String>{[s,s]}
 fn run()->List<String>{
 let xs=list.map([" a ","b","a"],key);
 let keys=map.keys(list.group_by(xs,key));
 if list.any(xs,yes) && !list.all(xs,yes) && list.contains(keys,"b") {
 list.flat_map(list.distinct(xs),twice)
 } else { [] }
 }"#,
        );
        assert_eq!(
            call(&r, "testpkg", "run", vec![]).unwrap(),
            PureValue::List(
                ["a", "a", "b", "b"]
                    .map(|s| PureValue::String(s.into()))
                    .to_vec()
            )
        );
        for src in [
            "fn wrong(x:F64)->Bool{true} fn run()->Bool{list.any([true],wrong)}",
            "fn wrong(x:F64)->Bool{true} fn run()->List<Bool>{list.flat_map([1.0],wrong)}",
        ] {
            assert!(!check_all(&package(src)).is_empty());
        }
    }

    #[test]
    fn assets_are_typed_metadata_only() {
        let r = package(
            "record Lamp { profile: Asset<Gdtf>; } fn read(l: Lamp) -> String { l.profile.kind + l.profile.locator }",
        );
        let run = |kind, path| {
            call(
                &r,
                "testpkg",
                "read",
                vec![PureValue::Record(BTreeMap::from([(
                    "profile".into(),
                    PureValue::Asset(crate::ir::AssetRef::new(kind, path)),
                )]))],
            )
        };
        assert_eq!(
            run("Gdtf", "absent.gdtf").unwrap(),
            PureValue::String("Gdtfabsent.gdtf".into())
        );
        assert!(run("Audio", "file").is_err());
        assert!(run("Gdtf", " ").is_err());
    }
}
