use fugue_lang_core::ir::Span;
use fugue_lang_core::ir::pure::{PureCallTarget, PureExpr, PureKind, PureType, PureValue};
use fugue_lang_core::pure::{EvalLimits, FunctionEnv, NativeDescriptor};

fn native_expr(
    cost: u32,
    max_bytes: u32,
    callback: impl Fn(&[PureValue]) -> Result<PureValue, String> + Send + Sync + 'static,
) -> (FunctionEnv, PureExpr) {
    let mut env = FunctionEnv::from_checked(Vec::new());
    let function = NativeDescriptor::new(
        "test::native",
        "1.0.0",
        vec![PureType::String],
        PureType::String,
    )
    .cost(cost)
    .max_bytes(max_bytes)
    .max_collection(4)
    .build(callback);
    assert_eq!(function.requirement().name, "test::native");
    env.add_native(function);
    let expr = PureExpr {
        ty: PureType::String,
        kind: PureKind::Call {
            target: PureCallTarget::Native {
                name: "test::native".to_owned(),
                version: "1.0.0".to_owned(),
            },
            args: vec![PureExpr {
                ty: PureType::String,
                kind: PureKind::Const(PureValue::String("input".to_owned())),
                span: Span::new(0, 5),
            }],
        },
        span: Span::new(0, 15),
    };
    (env, expr)
}

#[test]
fn native_errors_panics_bounds_and_costs_are_faults() {
    let mut locals = std::collections::BTreeMap::new();
    let limits = EvalLimits::default();

    let (mut env, expr) = native_expr(10, 64, |_| Err("bad input".to_owned()));
    let error = env
        .eval_expression(&expr, &std::mem::take(&mut locals), &limits)
        .unwrap_err();
    assert_eq!(error.code, "E_NATIVE");
    assert!(error.message.contains("bad input"));

    let (mut env, expr) = native_expr(10, 64, |_| panic!("boom"));
    let error = env.eval_expression(&expr, &locals, &limits).unwrap_err();
    assert_eq!(error.code, "E_NATIVE_PANIC");
    assert!(error.message.contains("panicked"));

    let (mut env, expr) = native_expr(10, 64, |_| Ok(PureValue::F64(1.0)));
    let error = env.eval_expression(&expr, &locals, &limits).unwrap_err();
    assert_eq!(error.code, "E_NATIVE_TYPE");

    let (mut env, expr) = native_expr(10, 3, |_| Ok(PureValue::String("input".to_owned())));
    let error = env.eval_expression(&expr, &locals, &limits).unwrap_err();
    assert_eq!(error.code, "E_NATIVE_BUDGET");

    let (mut env, expr) = native_expr(1000, 64, |_| Ok(PureValue::String("ok".to_owned())));
    let tight = EvalLimits {
        max_steps: 100,
        ..EvalLimits::default()
    };
    let error = env.eval_expression(&expr, &locals, &tight).unwrap_err();
    assert_eq!(error.code, "E_PURE_BUDGET");

    let (mut env, expr) = native_expr(10, 64, |_| Ok(PureValue::String("ok".to_owned())));
    let value = env.eval_expression(&expr, &locals, &limits).unwrap();
    assert_eq!(value, PureValue::String("ok".to_owned()));
}

#[test]
#[ignore]
fn native_timings() {
    use std::time::Instant;
    let limits = EvalLimits::default();
    let locals = std::collections::BTreeMap::new();
    let (mut env, expr) = native_expr(10, 64, |args| match &args[0] {
        PureValue::String(value) => Ok(PureValue::String(value.clone())),
        _ => Err("expected String".to_owned()),
    });
    for _ in 0..100 {
        let _ = env.eval_expression(&expr, &locals, &limits).unwrap();
    }
    let iterations = 10_000;
    let start = Instant::now();
    for _ in 0..iterations {
        let _ = env.eval_expression(&expr, &locals, &limits).unwrap();
    }
    let elapsed = start.elapsed();
    println!(
        "native_timings: {iterations} calls in {:.3} ms, average {:.2} us/call",
        elapsed.as_secs_f64() * 1000.0,
        elapsed.as_secs_f64() * 1_000_000.0 / iterations as f64
    );
}
