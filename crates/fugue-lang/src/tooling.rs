//! Shared tooling descriptors and read-only projections.
//!
//! The compiler/runtime remain authoritative. These tools inspect pinned
//! graphs and registries, and expose descriptors for drafting, simulation and
//! testing. No descriptor in the default catalog performs physical I/O.

use fugue_lang_core::ir::Graph;
use fugue_lang_core::sdk::Registry;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub name: &'static str,
    pub description: &'static str,
    /// True for draft/source changes that are not applied without review.
    pub mutates_draft: bool,
    /// True only for tools that can touch physical devices or networks.
    pub physical_io: bool,
}

pub fn descriptors() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "registry.describe",
            description: "Describe registered operators, ports, actions, capabilities and asset kinds.",
            mutates_draft: false,
            physical_io: false,
        },
        ToolDescriptor {
            name: "graph.inspect",
            description: "Inspect a pinned graph's operators, inputs and structural descriptors.",
            mutates_draft: false,
            physical_io: false,
        },
        ToolDescriptor {
            name: "source.check",
            description: "Check source and return structured diagnostics without publishing edits.",
            mutates_draft: false,
            physical_io: false,
        },
        ToolDescriptor {
            name: "graph.simulate",
            description: "Run a graph with virtual clocks and virtual adapters.",
            mutates_draft: false,
            physical_io: false,
        },
        ToolDescriptor {
            name: "test.run",
            description: "Run deterministic tests and return diagnostics and trace references.",
            mutates_draft: false,
            physical_io: false,
        },
        ToolDescriptor {
            name: "draft.edit",
            description: "Propose source or semantic draft edits for review; never applies silently.",
            mutates_draft: true,
            physical_io: false,
        },
    ]
}

pub fn inspect_graph(graph: &Graph) -> Value {
    json!({
        "graph": graph.name,
        "operators": graph.operators.iter().map(|operator| json!({
            "id": operator.id.to_string(),
            "kind": operator.kind,
            "version": operator.version
        })).collect::<Vec<_>>(),
        "inputs": graph.inputs.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "structures": graph.structures.iter().map(|structure| json!({
            "id": structure.id,
            "schema": structure.schema
        })).collect::<Vec<_>>()
    })
}

pub fn describe_registry(registry: &Registry) -> Value {
    let operators = registry
        .entries()
        .into_iter()
        .filter_map(|(kind, version)| {
            registry
                .resolve(&kind, Some(&version))
                .ok()
                .map(|descriptor| {
                    json!({
                        "kind": descriptor.kind,
                        "version": descriptor.version,
                        "execution": format!("{:?}", descriptor.execution).to_lowercase(),
                        "capabilities": descriptor.capabilities,
                        "summary": descriptor.summary
                    })
                })
        })
        .collect::<Vec<_>>();
    let asset_kinds = registry
        .asset_kinds()
        .map(|asset| {
            json!({
                "name": asset.name,
                "version": asset.version,
                "summary": asset.summary
            })
        })
        .collect::<Vec<_>>();
    json!({"operators": operators, "asset_kinds": asset_kinds})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tool_catalog_has_no_physical_io() {
        let tools = descriptors();
        assert!(!tools.is_empty());
        assert!(tools.iter().all(|tool| !tool.physical_io));
        assert!(tools.iter().any(|tool| tool.name == "graph.inspect"));
        assert!(tools.iter().any(|tool| tool.name == "graph.simulate"));
        assert!(tools.iter().any(|tool| tool.name == "test.run"));
    }
}
