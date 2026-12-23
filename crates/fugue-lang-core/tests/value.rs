use std::collections::BTreeMap;

use fugue_lang_core::pure::{ConversionError, FugueValue, PureType, PureValue};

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
        **item = PureValue::String("wrong".to_owned());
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

#[derive(Debug, PartialEq, FugueValue)]
enum MatchResult {
    Matched { new_id: String },
    Orphaned,
}

#[test]
fn derived_enums_round_trip_and_reject_bad_variants() {
    let value = MatchResult::Matched {
        new_id: "x".to_owned(),
    };
    let pure = value.to_pure();
    assert_eq!(MatchResult::from_pure(&pure).unwrap(), value);
    assert_eq!(
        MatchResult::pure_type(),
        PureType::Enum("MatchResult".to_owned())
    );
    assert_eq!(
        MatchResult::from_pure(&MatchResult::Orphaned.to_pure()).unwrap(),
        MatchResult::Orphaned
    );
    let wrong = PureValue::Enum {
        enum_name: "MatchResult".to_owned(),
        variant: "Unknown".to_owned(),
        fields: BTreeMap::new(),
    };
    assert!(
        MatchResult::from_pure(&wrong)
            .unwrap_err()
            .message
            .contains("unknown variant")
    );
    let missing = PureValue::Enum {
        enum_name: "MatchResult".to_owned(),
        variant: "Matched".to_owned(),
        fields: BTreeMap::new(),
    };
    assert!(
        MatchResult::from_pure(&missing)
            .unwrap_err()
            .path
            .contains("new_id")
    );
}
