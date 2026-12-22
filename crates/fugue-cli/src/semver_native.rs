//! Example native pure function wrapping the crates.io `semver` crate.

use fugue_pure::{NativeDescriptor, NativeFunction, PureType, PureValue};
use std::collections::BTreeMap;

/// `semver::parse(String) -> Result<VersionInfo, String>` where VersionInfo is
/// `{ major: F64, minor: F64, patch: F64 }`.
pub fn parse_function() -> NativeFunction {
    let version = PureType::Record("VersionInfo".to_owned());
    NativeDescriptor::new(
        "semver::parse",
        "1.0.0",
        vec![PureType::String],
        PureType::Result(Box::new(version), Box::new(PureType::String)),
    )
    .cost(256)
    .max_bytes(4096)
    .max_collection(64)
    .reactive_safe()
    .build(|args| {
        let PureValue::String(text) = &args[0] else {
            return Err("expected a String".to_owned());
        };
        match semver::Version::parse(text) {
            Ok(parsed) => Ok(PureValue::ResultOk(Box::new(PureValue::Record(
                BTreeMap::from([
                    ("major".to_owned(), PureValue::F64(parsed.major as f64)),
                    ("minor".to_owned(), PureValue::F64(parsed.minor as f64)),
                    ("patch".to_owned(), PureValue::F64(parsed.patch as f64)),
                ]),
            )))),
            Err(error) => Ok(PureValue::ResultErr(Box::new(PureValue::String(
                error.to_string(),
            )))),
        }
    })
}
