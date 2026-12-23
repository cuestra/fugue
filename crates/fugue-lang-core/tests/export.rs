use fugue_lang_core::compiler::{PackageRegistry, pure};
use fugue_lang_core::pure::FugueValue;

#[derive(Debug, PartialEq, FugueValue)]
struct Pair {
    left: f64,
    right: f64,
}

fn registry() -> PackageRegistry {
    let mut registry = PackageRegistry::stdlib();
    registry
        .register_source_package(
            "typed",
            r#"
record Pair { left: F64; right: F64; }
fn total(p: Pair, extra: F64) -> F64 { p.left + p.right + extra }
"#,
        )
        .unwrap();
    registry
}

#[test]
fn typed_export_handles_check_and_convert() {
    let registry = registry();
    let mut env = pure::FunctionEnv::new(&registry);
    let handle = env
        .resolve_export::<(Pair, f64), f64>("typed", "total")
        .unwrap();
    let result = env
        .call_export(
            &handle,
            (
                Pair {
                    left: 1.5,
                    right: 2.5,
                },
                3.0,
            ),
            &pure::EvalLimits::default(),
        )
        .unwrap();
    assert_eq!(result, 7.0);

    let error = env
        .resolve_export::<(f64,), f64>("typed", "total")
        .unwrap_err();
    assert_eq!(error.code, "E_EXPORT_SIGNATURE");
    assert!(error.message.contains("Pair, F64"), "{}", error.message);

    let missing = env
        .resolve_export::<(Pair, f64), f64>("typed", "missing")
        .expect_err("missing export");
    assert!(missing.message.contains("missing"), "{}", missing.message);
}

mod wrong {
    use super::FugueValue;
    #[derive(Debug, FugueValue)]
    pub struct Pair {
        pub only_one: f64,
    }
}

#[test]
fn typed_export_reports_result_conversion_paths_and_stale_handles() {
    let mut registry = registry();
    let mut env = pure::FunctionEnv::new(&registry);
    let handle = env
        .resolve_export::<(Pair, f64), wrong::Pair>("typed", "total")
        .expect_err("scalar return is not a record");
    assert_eq!(handle.code, "E_EXPORT_SIGNATURE");

    registry
        .register_source_package(
            "typed",
            r#"
record Pair { left: F64; right: F64; }
fn total(p: Pair, extra: F64) -> Pair { Pair { left: p.left; right: p.right + extra; } }
"#,
        )
        .unwrap();
    let mut env = pure::FunctionEnv::new(&registry);
    let handle = env
        .resolve_export::<(Pair, f64), Pair>("typed", "total")
        .unwrap();
    let result = env
        .call_export(
            &handle,
            (
                Pair {
                    left: 1.0,
                    right: 2.0,
                },
                3.0,
            ),
            &pure::EvalLimits::default(),
        )
        .unwrap();
    assert_eq!(
        result,
        Pair {
            left: 1.0,
            right: 5.0
        }
    );

    // Same short record name, wrong Rust fields: conversion fails with path info.
    let wrong_handle = env
        .resolve_export::<(Pair, f64), wrong::Pair>("typed", "total")
        .unwrap();
    let error = env
        .call_export(
            &wrong_handle,
            (
                Pair {
                    left: 1.0,
                    right: 2.0,
                },
                3.0,
            ),
            &pure::EvalLimits::default(),
        )
        .unwrap_err();
    assert_eq!(error.code, "E_EXPORT_VALUE");
    assert!(
        error.message.contains("left") && error.message.contains("unknown field"),
        "{}",
        error.message
    );

    // Changing the package signature invalidates an existing handle.
    registry
        .register_source_package(
            "typed",
            r#"
record Pair { left: F64; right: F64; }
fn total(p: Pair, extra: F64) -> F64 { p.left + p.right + extra }
"#,
        )
        .unwrap();
    env.sync(&registry);
    let stale = env
        .call_export(
            &handle,
            (
                Pair {
                    left: 1.0,
                    right: 2.0,
                },
                3.0,
            ),
            &pure::EvalLimits::default(),
        )
        .unwrap_err();
    assert_eq!(stale.code, "E_EXPORT_STALE");
}
