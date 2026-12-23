//! Minimal read-only MCP JSON-RPC adapter over `fugue-tooling`.
//!
//! The default server advertises inspect/check/simulate/test/draft tools and
//! has no physical arm/start/device commands. `tools/call` accepts optional
//! pinned graph/registry context; it never creates or arms a deployment.

use crate::tooling::{ToolDescriptor, describe_registry, descriptors, inspect_graph};
use fugue_lang_core::ir::Graph;
use fugue_lang_core::sdk::Registry;
use serde_json::{Value, json};

pub struct McpServer;

impl McpServer {
    pub fn handle(
        &self,
        request: &Value,
        graph: Option<&Graph>,
        registry: Option<&Registry>,
    ) -> Value {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fugue", "version": env!("CARGO_PKG_VERSION")}
            })),
            "tools/list" => {
                Ok(json!({"tools": descriptors().iter().map(tool_json).collect::<Vec<_>>()}))
            }
            "tools/call" => {
                let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return error_response(id, -32602, "tools/call requires a tool name");
                };
                call_tool(&params, name, graph, registry)
            }
            other => Err((-32601, format!("unknown method `{other}`"))),
        };
        match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => error_response(id, code, &message),
        }
    }
}

fn tool_json(tool: &ToolDescriptor) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": {"type": "object", "additionalProperties": true},
        "annotations": {
            "readOnlyHint": !tool.mutates_draft,
            "destructiveHint": false,
            "openWorldHint": tool.physical_io
        }
    })
}

fn call_tool(
    _params: &Value,
    name: &str,
    graph: Option<&Graph>,
    registry: Option<&Registry>,
) -> Result<Value, (i32, String)> {
    let output = match name {
        "graph.inspect" => {
            let graph =
                graph.ok_or_else(|| (-32602, "graph.inspect needs a pinned graph".to_owned()))?;
            inspect_graph(graph)
        }
        "registry.describe" => {
            let registry = registry
                .ok_or_else(|| (-32602, "registry.describe needs a registry".to_owned()))?;
            describe_registry(registry)
        }
        "source.check" | "graph.simulate" | "test.run" | "draft.edit" => {
            return Err((
                -32603,
                format!(
                    "tool `{name}` requires a host execution context not available in this request"
                ),
            ));
        }
        other => {
            return Err((-32602, format!("unknown or unauthorized tool `{other}`")));
        }
    };
    Ok(json!({"content": [{"type": "text", "text": output.to_string()}]}))
}

fn error_response(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_list_is_read_only_by_default() {
        let server = McpServer;
        let response = server.handle(&json!({"id": 1, "method": "tools/list"}), None, None);
        let tools = response["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "graph.inspect"));
        assert!(tools.iter().any(|tool| tool["name"] == "test.run"));
        assert!(
            tools
                .iter()
                .all(|tool| tool["annotations"]["openWorldHint"] == false)
        );
        assert!(!tools.iter().any(|tool| {
            tool["name"]
                .as_str()
                .is_some_and(|name| name.contains("arm") || name.contains("device"))
        }));
    }

    #[test]
    fn graph_inspect_uses_pinned_context() {
        let graph = Graph::new("pinned");
        let server = McpServer;
        let response = server.handle(
            &json!({
                "id": 2,
                "method": "tools/call",
                "params": {"name": "graph.inspect", "arguments": {}}
            }),
            Some(&graph),
            None,
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"graph\":\"pinned\""), "{text}");
    }

    #[test]
    fn physical_tool_name_is_rejected() {
        let server = McpServer;
        let response = server.handle(
            &json!({
                "id": 3,
                "method": "tools/call",
                "params": {"name": "device.arm", "arguments": {}}
            }),
            None,
            None,
        );
        assert!(response.get("error").is_some());
    }
}
