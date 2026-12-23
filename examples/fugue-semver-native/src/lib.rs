use std::collections::BTreeMap;
use fugue_lang_core::pure::{NativeDescriptor, PureType, PureValue};
use fugue_lang_core::sdk::{ModuleError, NativeModule, NativeModuleDescriptor, Registry};

pub fn module() -> SemverExtModule { SemverExtModule }

#[derive(Clone, Debug, Default)]
pub struct SemverExtModule;

impl NativeModule for SemverExtModule {
    fn descriptor(&self) -> NativeModuleDescriptor {
        NativeModuleDescriptor::new("semver_ext", "0.1.0")
            .crate_name("fugue-semver-native")
            .pure_functions(vec!["semver_ext::parse".to_owned()])
            .finish()
    }
    fn register(&self, registry: &mut Registry) -> Result<(), ModuleError> {
        let version = PureType::Record("VersionInfo".to_owned());
        let function = NativeDescriptor::new(
            "semver_ext::parse",
            "1.0.0",
            vec![PureType::String],
            PureType::Result(Box::new(version), Box::new(PureType::String)),
        )
        .cost(256)
        .max_bytes(4096)
        .max_collection(64)
        .reactive_safe()
        .build(|args| {
            let PureValue::String(text) = &args[0] else { return Err("expected String".into()); };
            match semver::Version::parse(text) {
                Ok(parsed) => Ok(PureValue::ResultOk(Box::new(PureValue::Record(BTreeMap::from([
                    ("major".to_owned(), PureValue::F64(parsed.major as f64)),
                    ("minor".to_owned(), PureValue::F64(parsed.minor as f64)),
                    ("patch".to_owned(), PureValue::F64(parsed.patch as f64)),
                ]))))),
                Err(error) => Ok(PureValue::ResultErr(Box::new(PureValue::String(error.to_string())))),
            }
        });
        registry.register_pure(function).map_err(|e| ModuleError::new(e.to_string()))
    }
}
