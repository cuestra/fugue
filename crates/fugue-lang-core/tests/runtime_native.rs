use fugue_lang_core::ir::Graph;
use fugue_lang_core::pure::{NativeDescriptor, PureType, PureValue};
use fugue_lang_core::runtime::{ExecError, Executor};
use fugue_lang_core::sdk::Registry;

fn requirement() -> fugue_lang_core::ir::NativeRequirement {
    NativeDescriptor::new(
        "test::echo",
        "1.0.0",
        vec![PureType::String],
        PureType::String,
    )
    .cost(10)
    .build(|args| match &args[0] {
        PureValue::String(value) => Ok(PureValue::String(value.clone())),
        _ => Err("not a string".to_owned()),
    })
    .requirement()
}

#[test]
fn native_requirements_fail_closed_when_missing_or_incompatible() {
    let mut graph = Graph::new("native");
    graph.native_requirements.push(requirement());
    let registry = Registry::new();
    let error = Executor::new(graph.clone(), &registry).err().unwrap();
    assert!(matches!(error, ExecError::ContractMismatch { .. }));

    let mut registry = Registry::new();
    let function = NativeDescriptor::new(
        "test::echo",
        "1.0.0",
        vec![PureType::String],
        PureType::String,
    )
    .cost(10)
    .build(|args| Ok(args[0].clone()));
    registry.register_pure(function).unwrap();
    Executor::new(graph, &registry).expect("matching requirement is accepted");

    let mut duplicate = Registry::new();
    let function = NativeDescriptor::new("test::echo", "1.0.0", vec![], PureType::Unit)
        .build(|_| Ok(PureValue::Unit));
    duplicate.register_pure(function.clone()).unwrap();
    assert!(duplicate.register_pure(function).is_err());
}
