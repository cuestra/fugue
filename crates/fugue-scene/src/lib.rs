//! Validation and snapshot helpers for Fugue scene descriptors.
//!
//! The compiler emits generic `Graph.structures`; this library applies the
//! spatial schema rules. The runtime does not depend on this crate.

use std::collections::{BTreeMap, BTreeSet};

use fugue_ir::{Endpoint, Graph, Structure, StructureValue};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneDiagnostic {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for SceneDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

/// Validate every spatial scene descriptor in a graph.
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
pub struct SceneObjectSnapshot {
    pub id: String,
    pub schema: String,
    pub parent: String,
    pub position: (f64, f64, f64),
    pub properties: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneSnapshot {
    pub scene_id: String,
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
                Some((
                    string_field(property, "name")?,
                    string_field(property, "port")?,
                ))
            })
            .collect();
        result.push(SceneObjectSnapshot {
            id,
            schema,
            parent,
            position: (x, y, z),
            properties,
        });
    }
    Some(SceneSnapshot {
        scene_id: structure.id.clone(),
        objects: result,
    })
}

pub fn is_spatial_scene(schema: &str) -> bool {
    matches!(
        schema,
        "spatial::Scene" | "spatial.Scene" | "spatial.scene@1"
    )
}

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

fn error(code: &'static str, message: String) -> SceneDiagnostic {
    SceneDiagnostic { code, message }
}
