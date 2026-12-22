use std::collections::BTreeMap;

use fugue_pure::{ConversionError, FugueValue, PureType, PureValue};

#[derive(Debug, PartialEq, FugueValue)]
struct Child {
    name: String,
    values: Vec<Option<i64>>,
}

#[derive(Debug, PartialEq, FugueValue)]
struct Parent {
    child: Child,
    labels: BTreeMap<String, f64>,
    outcome: Result<bool, String>,
}

#[test]
fn derived_records_round_trip_and_report_paths() {
    let value = Parent {
        child: Child {
            name: "x".to_owned(),
            values: vec![Some(1), None],
        },
        labels: BTreeMap::from([("a".to_owned(), 1.5)]),
        outcome: Ok(true),
    };
    let pure = value.to_pure();
    assert_eq!(Parent::from_pure(&pure).unwrap(), value);
    assert_eq!(Parent::pure_type(), PureType::Record("Parent".to_owned()));

    let mut broken = pure.clone();
    if let PureValue::Record(fields) = &mut broken
        && let Some(PureValue::Record(child)) = fields.get_mut("child")
        && let Some(PureValue::List(values)) = child.get_mut("values")
        && let Some(PureValue::Option(Some(item))) = values.get_mut(0)
    {
        *item = Box::new(PureValue::String("wrong".to_owned()));
    }
    let error = Parent::from_pure(&broken).unwrap_err();
    assert!(error.path.contains("child.values[0]"), "{}", error.path);

    let mut extra = pure;
    if let PureValue::Record(fields) = &mut extra {
        fields.insert("surprise".to_owned(), PureValue::Unit);
    }
    assert_eq!(
        Parent::from_pure(&extra),
        Err(ConversionError::field(
            "surprise",
            "unknown field for record `Parent`"
        ))
    );
}
