//! Shared package validator runner.
//!
//! Validators are pure package functions declared in `fugue.toml`
//! `[[validators]]` entries. The host converts structural descriptors and a
//! read-only graph summary into typed immutable values, checks every declared
//! signature up front, and runs validators in deterministic order. Declared
//! validator failures are diagnostics, never a silent fallback.

use std::collections::BTreeMap;
use std::path::Path;

use crate::lighting::{
    ChannelFunction, GdtfError, GdtfMode as RustGdtfMode, GdtfProfile as RustGdtfProfile,
};
use fugue_lang_core::compiler::{CompiledAsset, PackageRegistry, ValidatorDeclaration};
use fugue_lang_core::ir::{EdgeId, ExecutionClass, Graph, OperatorId, SourceSpan, StructureValue};
use fugue_lang_core::pure::{EvalLimits, FugueValue, FunctionEnv, PureType, PureValue};

#[derive(Clone, Debug, PartialEq, FugueValue)]
struct GdtfChannel {
    name: String,
    offset: i64,
    function: String,
    fine: bool,
    minimum: Option<f64>,
    maximum: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
struct GdtfMode {
    name: String,
    footprint: i64,
    channels: Vec<GdtfChannel>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
struct GdtfProfile {
    fixture_type_id: String,
    name: String,
    manufacturer: String,
    modes: Vec<GdtfMode>,
}

#[derive(Clone, Debug, PartialEq, FugueValue)]
enum GdtfProfileResult {
    Loaded {
        profile: GdtfProfile,
    },
    Failed {
        path: String,
        error: String,
        io_message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct SummaryStructure {
    id: String,
    schema: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct SummaryOperator {
    id: String,
    kind: String,
    version: String,
    execution: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct SummaryPort {
    operator: String,
    port: String,
    direction: String,
    ty: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct SummaryAsset {
    name: String,
    kind: String,
    locator: String,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct Summary {
    name: String,
    structures: Vec<SummaryStructure>,
    operators: Vec<SummaryOperator>,
    ports: Vec<SummaryPort>,
    inputs: Vec<String>,
    exports: Vec<String>,
    assets: Vec<SummaryAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq, FugueValue)]
struct DescriptorInfo {
    id: String,
    schema: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationDiagnostic {
    pub code: String,
    pub message: String,
    pub location: Option<SourceSpan>,
}

impl std::fmt::Display for ValidationDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

fn diagnostic_at(
    code: impl Into<String>,
    message: impl Into<String>,
    location: Option<SourceSpan>,
) -> ValidationDiagnostic {
    ValidationDiagnostic {
        code: code.into(),
        message: message.into(),
        location,
    }
}

struct ProducedDiagnostic {
    code: String,
    message: String,
    target: String,
}

fn resolve_target_location(
    target: &str,
    graph: &Graph,
    assets: &[CompiledAsset],
) -> Option<SourceSpan> {
    let (kind, id) = target.split_once(':')?;
    match kind {
        "structure" => graph.source_of_structure(id).cloned(),
        "asset" => assets
            .iter()
            .find(|asset| asset.name == id)
            .and_then(|asset| asset.source.clone()),
        "operator" => graph.source_of_operator(&OperatorId::new(id)).cloned(),
        "edge" => graph.source_of_edge(&EdgeId::new(id)).cloned(),
        _ => None,
    }
}

pub fn validate(
    packages: &PackageRegistry,
    graph: &Graph,
    assets: &[CompiledAsset],
    asset_root: &Path,
) -> Vec<ValidationDiagnostic> {
    validate_with_limits(packages, graph, assets, asset_root, &EvalLimits::default())
}

pub fn validate_with_limits(
    packages: &PackageRegistry,
    graph: &Graph,
    assets: &[CompiledAsset],
    asset_root: &Path,
    limits: &EvalLimits,
) -> Vec<ValidationDiagnostic> {
    let mut validators = packages.validators().iter().collect::<Vec<_>>();
    validators.sort_by(|left, right| {
        (left.order, left.package.as_str(), left.name.as_str()).cmp(&(
            right.order,
            right.package.as_str(),
            right.name.as_str(),
        ))
    });
    let mut diagnostics = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    let mut env = FunctionEnv::new(packages);
    let summary = summary_value(graph, assets);
    let mut prepared_assets: BTreeMap<String, Result<PureValue, String>> = BTreeMap::new();
    for declaration in validators {
        if !names.insert(declaration.name.clone()) {
            diagnostics.push(diagnostic_at(
                "E_VALIDATOR_DUPLICATE",
                format!(
                    "validator `{}` is declared more than once",
                    declaration.name
                ),
                declaration.source.clone(),
            ));
            continue;
        }
        let checked = match env.check_export(&declaration.package, &declaration.function) {
            Ok(checked) => checked,
            Err(error) => {
                let code = if error.code == "E_PURE_UNKNOWN" {
                    "E_VALIDATOR_MISSING"
                } else {
                    "E_VALIDATOR_POLICY"
                };
                diagnostics.push(diagnostic_at(
                    code,
                    format!(
                        "validator `{}` in package `{}` cannot resolve function `{}`: {error}",
                        declaration.name, declaration.package, declaration.function
                    ),
                    declaration.source.clone(),
                ));
                continue;
            }
        };
        if let Err(message) = check_signature(declaration, &checked) {
            diagnostics.push(diagnostic_at(
                "E_VALIDATOR_SIGNATURE",
                format!(
                    "validator `{}` in package `{}` has an incompatible signature: {message}",
                    declaration.name, declaration.package
                ),
                declaration.source.clone(),
            ));
            continue;
        }
        let asset_value = match &declaration.asset {
            None => None,
            Some(kind) => {
                let prepared = prepared_assets
                    .entry(kind.clone())
                    .or_insert_with(|| prepare_assets(kind, graph, assets, asset_root));
                match prepared {
                    Ok(value) => Some(value.clone()),
                    Err(message) => {
                        diagnostics.push(diagnostic_at(
                            "E_VALIDATOR_ASSET",
                            format!(
                                "validator `{}` cannot prepare asset kind `{kind}`: {message}",
                                declaration.name
                            ),
                            declaration.source.clone(),
                        ));
                        continue;
                    }
                }
            }
        };
        if let Some(schema) = &declaration.schema {
            let matching = graph
                .structures
                .iter()
                .filter(|structure| schema_matches(&structure.schema, schema))
                .collect::<Vec<_>>();
            for structure in matching {
                let mut args = vec![
                    DescriptorInfo {
                        id: structure.id.clone(),
                        schema: structure.schema.clone(),
                    }
                    .to_pure(),
                    structure_value(&structure.value),
                    summary.clone(),
                ];
                if let Some(asset_value) = &asset_value {
                    args.push(asset_value.clone());
                }
                let fallback = graph
                    .source_of_structure(&structure.id)
                    .cloned()
                    .or_else(|| declaration.source.clone());
                run_validator(
                    &mut env,
                    declaration,
                    args,
                    limits,
                    &mut diagnostics,
                    ValidatorContext {
                        graph,
                        assets,
                        fallback,
                    },
                );
            }
        } else {
            let mut args = vec![summary.clone()];
            if let Some(asset_value) = &asset_value {
                args.push(asset_value.clone());
            }
            run_validator(
                &mut env,
                declaration,
                args,
                limits,
                &mut diagnostics,
                ValidatorContext {
                    graph,
                    assets,
                    fallback: declaration.source.clone(),
                },
            );
        }
    }
    diagnostics
}

struct ValidatorContext<'a> {
    graph: &'a Graph,
    assets: &'a [CompiledAsset],
    fallback: Option<SourceSpan>,
}

fn run_validator(
    env: &mut FunctionEnv,
    declaration: &ValidatorDeclaration,
    args: Vec<PureValue>,
    limits: &EvalLimits,
    diagnostics: &mut Vec<ValidationDiagnostic>,
    context: ValidatorContext<'_>,
) {
    let result = env.call(&declaration.package, &declaration.function, args, limits);
    match result {
        Ok(value) => match parse_diagnostics(value) {
            Ok(produced) => {
                for item in produced {
                    let location =
                        resolve_target_location(&item.target, context.graph, context.assets)
                            .or_else(|| context.fallback.clone());
                    diagnostics.push(diagnostic_at(item.code, item.message, location));
                }
            }
            Err(message) => diagnostics.push(diagnostic_at(
                "E_VALIDATOR_RESULT",
                format!(
                    "validator `{}` returned an invalid result: {message}",
                    declaration.name
                ),
                context
                    .fallback
                    .clone()
                    .or_else(|| declaration.source.clone()),
            )),
        },
        Err(error) => {
            let code = if error.code == "E_PURE_TYPE" {
                "E_VALIDATOR_VALUE"
            } else {
                "E_VALIDATOR_POLICY"
            };
            diagnostics.push(diagnostic_at(
                code,
                format!("validator `{}` failed: {error}", declaration.name),
                context
                    .fallback
                    .clone()
                    .or_else(|| declaration.source.clone()),
            ));
        }
    }
}

fn check_signature(
    declaration: &ValidatorDeclaration,
    checked: &fugue_lang_core::pure::CheckedFunction,
) -> Result<(), String> {
    let expected_params = if declaration.schema.is_some() {
        let mut expected = vec![
            PureType::Record("check::Descriptor".to_owned()),
            PureType::Record(declaration.schema.clone().unwrap_or_default()),
            PureType::Record("check::GraphSummary".to_owned()),
        ];
        if declaration.asset.is_some() {
            expected.push(PureType::Map(Box::new(PureType::Unit)));
        }
        expected
    } else {
        let mut expected = vec![PureType::Record("check::GraphSummary".to_owned())];
        if declaration.asset.is_some() {
            expected.push(PureType::Map(Box::new(PureType::Unit)));
        }
        expected
    };
    if checked.params.len() != expected_params.len() {
        return Err(format!(
            "expected {} parameters, found {}",
            expected_params.len(),
            checked.params.len()
        ));
    }
    for ((name, actual), expected) in checked.params.iter().zip(&expected_params) {
        let ok = match expected {
            PureType::Map(_) => matches!(actual, PureType::Map(_)),
            other => type_matches(actual, other),
        };
        if !ok {
            return Err(format!(
                "parameter `{name}` is {}, expected {}",
                actual.name(),
                expected.name()
            ));
        }
    }
    let expected_return =
        PureType::List(Box::new(PureType::Record("check::Diagnostic".to_owned())));
    if !type_matches(&checked.return_type, &expected_return) {
        return Err(format!(
            "return type is {}, expected {}",
            checked.return_type.name(),
            expected_return.name()
        ));
    }
    Ok(())
}

fn type_matches(actual: &PureType, expected: &PureType) -> bool {
    match (actual, expected) {
        (PureType::Record(actual), PureType::Record(expected)) => {
            actual == expected
                || expected
                    .rsplit("::")
                    .next()
                    .is_some_and(|suffix| actual.rsplit("::").next() == Some(suffix))
                    && !expected.contains("::")
        }
        (PureType::List(actual), PureType::List(expected)) => type_matches(actual, expected),
        _ => actual == expected,
    }
}

fn parse_diagnostics(value: PureValue) -> Result<Vec<ProducedDiagnostic>, String> {
    let PureValue::List(items) = value else {
        return Err(format!(
            "expected a list, got {}",
            value.value_type().name()
        ));
    };
    let mut diagnostics = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let PureValue::Record(fields) = item else {
            return Err(format!("diagnostic {index} is not a record"));
        };
        if let Some(name) = fields
            .keys()
            .find(|name| !matches!(name.as_str(), "code" | "message" | "target"))
        {
            return Err(format!("diagnostic {index} has unknown field `{name}`"));
        }
        if !fields.contains_key("code") || !fields.contains_key("message") {
            return Err(format!(
                "diagnostic {index} must contain `code` and `message`"
            ));
        }
        let PureValue::String(code) = fields.get("code").unwrap() else {
            return Err(format!("diagnostic {index} `code` must be a String"));
        };
        let PureValue::String(message) = fields.get("message").unwrap() else {
            return Err(format!("diagnostic {index} `message` must be a String"));
        };
        let target = match fields.get("target") {
            None => String::new(),
            Some(PureValue::String(target)) => target.clone(),
            Some(_) => return Err(format!("diagnostic {index} `target` must be a String")),
        };
        if code.is_empty()
            || !code.starts_with("E_")
            || !code
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(format!(
                "diagnostic {index} has invalid code `{code}`; codes must be E_* identifiers"
            ));
        }
        diagnostics.push(ProducedDiagnostic {
            code: code.clone(),
            message: message.clone(),
            target,
        });
    }
    Ok(diagnostics)
}

fn schema_matches(actual: &str, expected: &str) -> bool {
    actual == expected || normalize_schema(actual) == normalize_schema(expected)
}

fn normalize_schema(schema: &str) -> String {
    let schema = schema.split('@').next().unwrap_or(schema);
    if schema.contains("::") {
        schema.to_owned()
    } else {
        schema.replacen('.', "::", 1)
    }
}

fn prepare_assets(
    kind: &str,
    graph: &Graph,
    assets: &[CompiledAsset],
    asset_root: &Path,
) -> Result<PureValue, String> {
    match kind {
        "Gdtf" => prepare_gdtf(graph, assets, asset_root),
        _ => Err(format!("asset kind `{kind}` has no registered preparer")),
    }
}

fn prepare_gdtf(
    graph: &Graph,
    assets: &[CompiledAsset],
    asset_root: &Path,
) -> Result<PureValue, String> {
    let mut locators = std::collections::BTreeSet::new();
    for asset in assets {
        if asset.kind == "Gdtf" {
            locators.insert(asset.path.clone());
        }
    }
    for structure in &graph.structures {
        collect_gdtf_assets(&structure.value, &mut locators);
    }
    let mut result = BTreeMap::new();
    for locator in locators {
        let path = Path::new(&locator);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            asset_root.join(path)
        };
        let prepared = match crate::gdtf::load_path(&resolved) {
            Ok(profile) => GdtfProfileResult::Loaded {
                profile: convert_profile(&profile),
            },
            Err(error) => {
                let io_message = match &error {
                    GdtfError::Io(message) => message.clone(),
                    _ => String::new(),
                };
                GdtfProfileResult::Failed {
                    path: resolved.to_string_lossy().into_owned(),
                    error: error.to_string(),
                    io_message,
                }
            }
        };
        result.insert(locator, prepared.to_pure());
    }
    Ok(PureValue::Map(result))
}

fn collect_gdtf_assets(value: &StructureValue, locators: &mut std::collections::BTreeSet<String>) {
    match value {
        StructureValue::Asset(asset) if asset.kind == "Gdtf" => {
            locators.insert(asset.locator.clone());
        }
        StructureValue::Option(Some(value)) => collect_gdtf_assets(value, locators),
        StructureValue::Record(fields) => {
            for value in fields.values() {
                collect_gdtf_assets(value, locators);
            }
        }
        StructureValue::List(values) => {
            for value in values {
                collect_gdtf_assets(value, locators);
            }
        }
        _ => {}
    }
}

fn convert_profile(profile: &RustGdtfProfile) -> GdtfProfile {
    GdtfProfile {
        fixture_type_id: profile.fixture_type_id.clone(),
        name: profile.name.clone(),
        manufacturer: profile.manufacturer.clone(),
        modes: profile.modes.iter().map(convert_mode).collect(),
    }
}

fn convert_mode(mode: &RustGdtfMode) -> GdtfMode {
    GdtfMode {
        name: mode.name.clone(),
        footprint: i64::from(mode.footprint),
        channels: mode.channels.iter().map(convert_channel).collect(),
    }
}

fn convert_channel(channel: &crate::lighting::GdtfChannel) -> GdtfChannel {
    GdtfChannel {
        name: channel.name.clone(),
        offset: i64::from(channel.offset),
        function: match channel.function {
            ChannelFunction::Pan => "pan",
            ChannelFunction::Tilt => "tilt",
            ChannelFunction::Dimmer => "dimmer",
            ChannelFunction::Red => "red",
            ChannelFunction::Green => "green",
            ChannelFunction::Blue => "blue",
            ChannelFunction::Other => "other",
        }
        .to_owned(),
        fine: channel.fine,
        minimum: channel.minimum,
        maximum: channel.maximum,
    }
}

fn summary_value(graph: &Graph, assets: &[CompiledAsset]) -> PureValue {
    let summary = Summary {
        name: graph.name.clone(),
        structures: graph
            .structures
            .iter()
            .map(|structure| SummaryStructure {
                id: structure.id.clone(),
                schema: structure.schema.clone(),
            })
            .collect(),
        operators: graph
            .operators
            .iter()
            .map(|operator| SummaryOperator {
                id: operator.id.to_string(),
                kind: operator.kind.clone(),
                version: operator.version.clone(),
                execution: execution_label(&operator.execution),
            })
            .collect(),
        ports: graph
            .operators
            .iter()
            .flat_map(|operator| {
                let id = operator.id.to_string();
                operator
                    .inputs()
                    .map(|port| SummaryPort {
                        operator: id.clone(),
                        port: port.name.clone(),
                        direction: "input".to_owned(),
                        ty: port.schema.to_string(),
                    })
                    .chain(operator.outputs().map(|port| SummaryPort {
                        operator: id.clone(),
                        port: port.name.clone(),
                        direction: "output".to_owned(),
                        ty: port.schema.to_string(),
                    }))
                    .collect::<Vec<_>>()
            })
            .collect(),
        inputs: graph.inputs.iter().map(ToString::to_string).collect(),
        exports: graph.exports.iter().map(ToString::to_string).collect(),
        assets: assets
            .iter()
            .map(|asset| SummaryAsset {
                name: asset.name.clone(),
                kind: asset.kind.clone(),
                locator: asset.path.clone(),
            })
            .collect(),
    };
    summary.to_pure()
}

fn execution_label(execution: &ExecutionClass) -> String {
    match execution {
        ExecutionClass::Pure => "pure".to_owned(),
        ExecutionClass::Stateful { trigger } => format!("stateful:{trigger:?}").to_lowercase(),
        ExecutionClass::Effect => "effect".to_owned(),
    }
}

fn structure_value(value: &StructureValue) -> PureValue {
    match value {
        StructureValue::Unit => PureValue::Unit,
        StructureValue::Bool(value) => PureValue::Bool(*value),
        StructureValue::I64(value) => PureValue::I64(*value),
        StructureValue::F64(value) => PureValue::F64(*value),
        StructureValue::String(value) => PureValue::String(value.clone()),
        StructureValue::Duration(value) => PureValue::Duration(*value),
        StructureValue::Asset(asset) => PureValue::Asset(asset.clone()),
        StructureValue::Option(value) => {
            PureValue::Option(value.as_ref().map(|value| Box::new(structure_value(value))))
        }
        StructureValue::Record(fields) => PureValue::Record(
            fields
                .iter()
                .map(|(name, value)| (name.clone(), structure_value(value)))
                .collect(),
        ),
        StructureValue::List(values) => {
            PureValue::List(values.iter().map(structure_value).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_lang_core::compiler::ValidatorDeclaration;

    fn registry(source: &str, validator: ValidatorDeclaration) -> PackageRegistry {
        let check_source = crate::stdlib::require("check/context.fugue");
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("check", check_source)
            .unwrap();
        registry.register_source_package("testpkg", source).unwrap();
        registry.set_validators("testpkg", vec![validator]);
        registry
    }

    fn validator() -> ValidatorDeclaration {
        ValidatorDeclaration {
            package: "testpkg".to_owned(),
            name: "testpkg.graph".to_owned(),
            function: "validate_graph".to_owned(),
            schema: None,
            asset: None,
            order: 100,
            source: None,
        }
    }

    #[test]
    fn declared_validator_runs_and_budget_failure_is_diagnostic() {
        let registry = registry(
            r#"
fn validate_graph(graph: check::GraphSummary) -> List<check::Diagnostic> {
    [
        check::Diagnostic {
            code: "E_TEST_RULE";
            message: graph.name;
        },
    ]
}
"#,
            validator(),
        );
        let graph = Graph::new("show");
        let diagnostics = validate(&registry, &graph, &[], Path::new("."));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "E_TEST_RULE");
        assert_eq!(diagnostics[0].message, "show");

        let limited = EvalLimits {
            max_steps: 1,
            ..Default::default()
        };
        let diagnostics = validate_with_limits(&registry, &graph, &[], Path::new("."), &limited);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "E_VALIDATOR_POLICY");
        assert!(diagnostics[0].message.contains("E_PURE_BUDGET"));
    }

    #[test]
    fn signature_and_result_failures_are_diagnostic() {
        let bad_signature = registry(
            "fn validate_graph() -> List<check::Diagnostic> { [] }\n",
            validator(),
        );
        let diagnostics = validate(&bad_signature, &Graph::new("show"), &[], Path::new("."));
        assert_eq!(diagnostics[0].code, "E_VALIDATOR_SIGNATURE");

        let bad_result = registry(
            r#"
fn validate_graph(_graph: check::GraphSummary) -> List<check::Diagnostic> {
    [
        check::Diagnostic { code: "bad"; message: "nope"; },
    ]
}
"#,
            validator(),
        );
        let diagnostics = validate(&bad_result, &Graph::new("show"), &[], Path::new("."));
        assert_eq!(diagnostics[0].code, "E_VALIDATOR_RESULT");
    }
}

#[cfg(test)]
mod location_tests {
    use super::*;
    use fugue_lang_core::compiler::{CompiledAsset, ValidatorDeclaration};
    use fugue_lang_core::ir::{
        Edge, EdgeId, Endpoint, Graph, HandlerId, OperatorInstance, QueuePolicy, SourceSpan,
        Structure,
    };

    fn span(file: &str, line: u32) -> SourceSpan {
        SourceSpan {
            file: file.to_owned(),
            line,
            column: 1,
            end_line: line,
            end_column: 5,
        }
    }

    #[test]
    fn validator_targets_and_fallbacks_resolve_source_locations() {
        let validator_source = r#"
fn validate_graph(graph: check::GraphSummary) -> List<check::Diagnostic> {
    [
        check::Diagnostic { code: "E_TARGET"; message: "structure"; target: "structure:scene"; },
        check::Diagnostic { code: "E_TARGET"; message: "asset"; target: "asset:track"; },
        check::Diagnostic { code: "E_TARGET"; message: "operator"; target: "operator:op"; },
        check::Diagnostic { code: "E_TARGET"; message: "edge"; target: "edge:e1"; },
        check::Diagnostic { code: "E_TARGET"; message: "default"; },
        check::Diagnostic { code: "E_TARGET"; message: "unknown"; target: "structure:missing"; },
    ]
}
"#;
        let check_source = crate::stdlib::require("check/context.fugue");
        let mut registry = PackageRegistry::stdlib();
        registry
            .register_source_package("check", check_source)
            .unwrap();
        registry
            .register_source_package("testpkg", validator_source)
            .unwrap();
        registry.set_validators(
            "testpkg",
            vec![ValidatorDeclaration {
                package: "testpkg".to_owned(),
                name: "testpkg.graph".to_owned(),
                function: "validate_graph".to_owned(),
                schema: None,
                asset: None,
                order: 100,
                source: Some(span("lib/fugue/testpkg/fugue.toml", 9)),
            }],
        );

        let mut graph = Graph::new("show");
        graph.structures.push(Structure {
            id: "scene".to_owned(),
            schema: "spatial::Scene".to_owned(),
            value: StructureValue::Unit,
        });
        graph
            .sources
            .structures
            .insert("scene".to_owned(), span("main.fugue", 3));
        let mut operator = OperatorInstance {
            id: OperatorId::new("op"),
            kind: "test.op".to_owned(),
            version: "0.1.0".to_owned(),
            params: Default::default(),
            ports: Vec::new(),
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: false,
            label: None,
            source: Some(span("main.fugue", 4)),
        };
        let _ = &mut operator;
        graph.operators.push(operator);
        let edge_id = EdgeId::new("e1");
        graph.edges.push(Edge {
            id: edge_id.clone(),
            from: Endpoint::new("op", "out"),
            to: Endpoint::new("op", "in"),
            consistency: fugue_lang_core::ir::Consistency::Consistent,
            clock: None,
            timeout: None,
            queue: QueuePolicy::default(),
            delay: None,
            label: None,
        });
        graph.sources.edges.insert(edge_id, span("main.fugue", 5));
        let _ = HandlerId::new("unused");
        let assets = vec![CompiledAsset {
            name: "track".to_owned(),
            kind: "Audio".to_owned(),
            path: "tone.wav".to_owned(),
            source: Some(span("main.fugue", 2)),
        }];

        let diagnostics = validate(&registry, &graph, &assets, Path::new("."));
        assert_eq!(diagnostics.len(), 6, "{diagnostics:?}");
        let location = |index: usize| diagnostics[index].location.as_ref().unwrap();
        assert_eq!(location(0), &span("main.fugue", 3));
        assert_eq!(location(1), &span("main.fugue", 2));
        assert_eq!(location(2), &span("main.fugue", 4));
        assert_eq!(location(3), &span("main.fugue", 5));
        assert_eq!(location(4), &span("lib/fugue/testpkg/fugue.toml", 9));
        assert_eq!(location(5), &span("lib/fugue/testpkg/fugue.toml", 9));
    }
}
