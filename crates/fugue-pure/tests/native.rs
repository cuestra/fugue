use fugue_ir::Span;
use fugue_ir::pure::{PureCallTarget, PureExpr, PureKind, PureType, PureValue};
use fugue_pure::{EvalLimits, FunctionEnv, NativeDescriptor};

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
