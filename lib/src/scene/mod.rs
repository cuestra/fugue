//! Snapshot helpers for Fugue scene descriptors.
//!
//! Scene policy validation lives in the `spatial` source package and is run by
//! the shared package validator runner. The compiler emits generic
//! `Graph.structures`; this library builds read-only snapshots. The legacy Rust
//! validator remains test-only as a migration oracle.

use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;

#[cfg(test)]
use fugue_lang_core::ir::Structure;
use fugue_lang_core::ir::{Endpoint, Graph, StructureValue, Tag, Value};
use fugue_lang_core::runtime::Executor;

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneDiagnostic {
    pub code: &'static str,
    pub message: String,
}

#[cfg(test)]
impl std::fmt::Display for SceneDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

/// Validate every spatial scene descriptor in a graph.
#[cfg(test)]
pub fn validate_graph(graph: &Graph) -> Vec<SceneDiagnostic> {
    let mut diagnostics = Vec::new();
    for structure in &graph.structures {
        if is_spatial_scene(&structure.schema) {
            validate_scene(structure, graph, &mut diagnostics);
        }
    }
    diagnostics
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScenePropertySnapshot {
    pub name: String,
    pub port: String,
    pub value: Option<Value>,
    pub tag: Option<Tag>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneObjectSnapshot {
    pub id: String,
    pub schema: String,
    pub parent: String,
    /// Optional glTF/GLB asset name; empty means no geometry.
    pub geometry: String,
    pub position: (f64, f64, f64),
    pub properties: Vec<ScenePropertySnapshot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneSnapshot {
    pub scene_id: String,
    /// Monotonic snapshot sequence. Static snapshots use 0; captured live
    /// frames advance with the executor's committed tags.
    pub sequence: u64,
    pub objects: Vec<SceneObjectSnapshot>,
}

/// Build a read-only snapshot from the first spatial scene descriptor.
pub fn snapshot(graph: &Graph) -> Option<SceneSnapshot> {
    let structure = graph
        .structures
        .iter()
        .find(|structure| is_spatial_scene(&structure.schema))?;
    let StructureValue::Record(fields) = &structure.value else {
        return None;
    };
    let StructureValue::List(objects) = fields.get("objects")? else {
        return None;
    };
    let mut result = Vec::new();
    for object in objects {
        let StructureValue::Record(object) = object else {
            return None;
        };
        let id = string_field(object, "id")?;
        let schema = string_field(object, "schema").unwrap_or_default();
        let parent = string_field(object, "parent").unwrap_or_default();
        let geometry = string_field(object, "geometry").unwrap_or_default();
        let StructureValue::Record(position) = object.get("position")? else {
            return None;
        };
        let x = f64_field(position, "x")?;
        let y = f64_field(position, "y")?;
        let z = f64_field(position, "z")?;
        let properties = object
            .get("properties")
            .and_then(|value| match value {
                StructureValue::List(values) => Some(values),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter_map(|property| {
                let StructureValue::Record(property) = property else {
                    return None;
                };
                Some(ScenePropertySnapshot {
                    name: string_field(property, "name")?,
                    port: string_field(property, "port")?,
                    value: None,
                    tag: None,
                })
            })
            .collect();
        result.push(SceneObjectSnapshot {
            id,
            schema,
            parent,
            geometry,
            position: (x, y, z),
            properties,
        });
    }
    Some(SceneSnapshot {
        scene_id: structure.id.clone(),
        sequence: 0,
        objects: result,
    })
}

/// Capture the current committed values for a scene snapshot.
pub fn capture(graph: &Graph, executor: &Executor) -> Option<SceneSnapshot> {
    let mut snapshot = snapshot(graph)?;
    snapshot.sequence = executor.commits().len() as u64;
    let tag = executor.commits().last().copied();
    for object in &mut snapshot.objects {
        for property in &mut object.properties {
            let Some((operator, port)) = property.port.rsplit_once('.') else {
                continue;
            };
            property.value = executor.latest(&Endpoint::new(operator, port)).cloned();
            property.tag = tag;
        }
    }
    Some(snapshot)
}

pub fn is_spatial_scene(schema: &str) -> bool {
    matches!(
        schema,
        "spatial::Scene" | "spatial.Scene" | "spatial.scene@1"
    )
}

#[cfg(test)]
fn validate_scene(structure: &Structure, graph: &Graph, diagnostics: &mut Vec<SceneDiagnostic>) {
    let StructureValue::Record(fields) = &structure.value else {
        diagnostics.push(error(
            "E_SCENE_VALUE",
            format!("scene `{}` must be a record", structure.id),
        ));
        return;
    };
    let Some(StructureValue::List(objects)) = fields.get("objects") else {
        diagnostics.push(error(
            "E_SCENE_OBJECTS",
            format!("scene `{}` must contain an `objects` list", structure.id),
        ));
        return;
    };
    let mut parents = BTreeMap::new();
    let mut object_ids = BTreeSet::new();
    for (index, object) in objects.iter().enumerate() {
        let StructureValue::Record(object) = object else {
            diagnostics.push(error(
                "E_SCENE_OBJECT",
                format!("scene `{}` object {index} must be a record", structure.id),
            ));
            continue;
        };
        let id = string_field(object, "id");
        let Some(id) = id else {
            diagnostics.push(error(
                "E_SCENE_OBJECT_ID",
                format!("scene `{}` object {index} has no string `id`", structure.id),
            ));
            continue;
        };
        if !object_ids.insert(id.clone()) {
            diagnostics.push(error(
                "E_SCENE_DUPLICATE_ID",
                format!("scene `{}` declares object `{id}` twice", structure.id),
            ));
        }
        let parent = string_field(object, "parent").unwrap_or_default();
        if let Some(schema) = object.get("schema").and_then(as_string)
            && schema.trim().is_empty()
        {
            diagnostics.push(error(
                "E_SCENE_SCHEMA",
                format!("scene `{}` object `{id}` has an empty schema", structure.id),
            ));
        }
        if !parent.is_empty() {
            parents.insert(id.clone(), parent);
        } else {
            parents.insert(id.clone(), String::new());
        }
        validate_position(object, &id, &structure.id, diagnostics);
        validate_properties(object, &id, &structure.id, graph, diagnostics);
    }
    for (id, parent) in &parents {
        if !parent.is_empty() && !object_ids.contains(parent) {
            diagnostics.push(error(
                "E_SCENE_PARENT",
                format!(
                    "scene `{}` object `{id}` names missing parent `{parent}`",
                    structure.id
                ),
            ));
        }
    }
    for id in parents.keys() {
        let mut seen = BTreeSet::new();
        let mut current = id.as_str();
        while let Some(parent) = parents.get(current) {
            if parent.is_empty() {
                break;
            }
            if !seen.insert(current.to_owned()) {
                diagnostics.push(error(
                    "E_SCENE_CYCLE",
                    format!(
                        "scene `{}` object `{id}` has a cyclic parent chain",
                        structure.id
                    ),
                ));
                break;
            }
            current = parent;
        }
    }
}

#[cfg(test)]
fn validate_position(
    object: &BTreeMap<String, StructureValue>,
    id: &str,
    scene: &str,
    diagnostics: &mut Vec<SceneDiagnostic>,
) {
    let Some(StructureValue::Record(position)) = object.get("position") else {
        diagnostics.push(error(
            "E_SCENE_POSITION",
            format!("scene `{scene}` object `{id}` has no record `position`"),
        ));
        return;
    };
    for axis in ["x", "y", "z"] {
        if !matches!(position.get(axis), Some(StructureValue::F64(_))) {
            diagnostics.push(error(
                "E_SCENE_POSITION",
                format!("scene `{scene}` object `{id}` position `{axis}` must be F64"),
            ));
        }
    }
}

#[cfg(test)]
fn validate_properties(
    object: &BTreeMap<String, StructureValue>,
    id: &str,
    scene: &str,
    graph: &Graph,
    diagnostics: &mut Vec<SceneDiagnostic>,
) {
    let Some(StructureValue::List(properties)) = object.get("properties") else {
        diagnostics.push(error(
            "E_SCENE_PROPERTIES",
            format!("scene `{scene}` object `{id}` has no `properties` list"),
        ));
        return;
    };
    let mut names = BTreeSet::new();
    for (index, property) in properties.iter().enumerate() {
        let StructureValue::Record(property) = property else {
            diagnostics.push(error(
                "E_SCENE_PROPERTY",
                format!("scene `{scene}` object `{id}` property {index} must be a record"),
            ));
            continue;
        };
        let Some(name) = string_field(property, "name") else {
            diagnostics.push(error(
                "E_SCENE_PROPERTY",
                format!("scene `{scene}` object `{id}` property {index} has no string `name`"),
            ));
            continue;
        };
        if !names.insert(name.clone()) {
            diagnostics.push(error(
                "E_SCENE_PROPERTY",
                format!("scene `{scene}` object `{id}` declares property `{name}` twice"),
            ));
        }
        let Some(port) = string_field(property, "port") else {
            diagnostics.push(error(
                "E_SCENE_PORT",
                format!("scene `{scene}` object `{id}` property `{name}` has no string `port`"),
            ));
            continue;
        };
        let Some((operator, output)) = port.rsplit_once('.') else {
            diagnostics.push(error(
                "E_SCENE_PORT",
                format!("scene `{scene}` object `{id}` property `{name}` port `{port}` is not an endpoint"),
            ));
            continue;
        };
        let endpoint = Endpoint::new(operator, output);
        if graph.port(&endpoint).is_none() {
            diagnostics.push(error(
                "E_SCENE_PORT",
                format!(
                    "scene `{scene}` object `{id}` property `{name}` names missing port `{port}`"
                ),
            ));
        }
    }
}

fn f64_field(fields: &BTreeMap<String, StructureValue>, name: &str) -> Option<f64> {
    match fields.get(name) {
        Some(StructureValue::F64(value)) => Some(*value),
        _ => None,
    }
}

fn string_field(fields: &BTreeMap<String, StructureValue>, name: &str) -> Option<String> {
    fields.get(name).and_then(as_string)
}

fn as_string(value: &StructureValue) -> Option<String> {
    match value {
        StructureValue::String(value) => Some(value.clone()),
        _ => None,
    }
}

#[cfg(test)]
fn error(code: &'static str, message: String) -> SceneDiagnostic {
    SceneDiagnostic { code, message }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fugue_lang_core::ir::{
        ExecutionClass, Graph, OperatorInstance, ParamMap, PortSchema, Structure, StructureValue,
        Value, schema::signal_of,
    };
    use fugue_lang_core::sdk::Registry;
    use fugue_lang_core::sdk::builder::{CORE_VERSION, SOURCE_KIND};

    use super::*;

    #[test]
    fn capture_reads_committed_property_values() {
        let mut graph = Graph::new("scene");
        graph.operators.push(OperatorInstance {
            id: "tracking".into(),
            kind: SOURCE_KIND.to_owned(),
            version: CORE_VERSION.to_owned(),
            params: ParamMap::new().with("initial", 0.2),
            ports: vec![PortSchema::output("out", signal_of::<f64>())],
            execution: ExecutionClass::Pure,
            capabilities: Vec::new(),
            placement: None,
            externally_driven: true,
            label: None,
            source: None,
        });
        graph.inputs.push(Endpoint::new("tracking", "out"));
        let object = StructureValue::Record(BTreeMap::from([
            ("id".to_owned(), StructureValue::String("spot".to_owned())),
            (
                "schema".to_owned(),
                StructureValue::String("lighting.moving_head@1".to_owned()),
            ),
            ("parent".to_owned(), StructureValue::String(String::new())),
            ("geometry".to_owned(), StructureValue::String(String::new())),
            (
                "position".to_owned(),
                StructureValue::Record(BTreeMap::from([
                    ("x".to_owned(), StructureValue::F64(0.0)),
                    ("y".to_owned(), StructureValue::F64(0.0)),
                    ("z".to_owned(), StructureValue::F64(0.0)),
                ])),
            ),
            (
                "properties".to_owned(),
                StructureValue::List(vec![StructureValue::Record(BTreeMap::from([
                    (
                        "name".to_owned(),
                        StructureValue::String("level".to_owned()),
                    ),
                    (
                        "port".to_owned(),
                        StructureValue::String("tracking.out".to_owned()),
                    ),
                ]))]),
            ),
        ]));
        graph.structures.push(Structure {
            id: "venue".to_owned(),
            schema: "spatial::Scene".to_owned(),
            value: StructureValue::Record(BTreeMap::from([(
                "objects".to_owned(),
                StructureValue::List(vec![object]),
            )])),
        });

        let mut exec = Executor::new(graph.clone(), &Registry::new()).unwrap();
        exec.start().unwrap();
        let frame = capture(&graph, &exec).expect("scene frame");
        assert!(frame.sequence > 0);
        assert_eq!(frame.objects[0].properties[0].name, "level");
        assert_eq!(frame.objects[0].properties[0].value, Some(Value::F64(0.2)));
        assert!(frame.objects[0].properties[0].tag.is_some());
    }
}
