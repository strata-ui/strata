//! `strata-mcp` (spec 27.4, 18.7): a Model Context Protocol server on standard input and
//! output. Its tools find running Strata apps by their agent endpoints and read and operate
//! them through JSON-RPC, so an assistant works with the semantics tree instead of
//! screenshots. It talks to local endpoints only, never to the network (N7).
//!
//! ```text
//! strata-mcp          # an MCP client starts it and speaks JSON-RPC over stdio
//! ```

mod endpoint;

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use endpoint::Endpoints;

/// The MCP version this server speaks.
const PROTOCOL_VERSION: &str = "2025-06-18";

/// A tool: its name, what it does, its parameters as JSON Schema, and the agent method.
struct Tool {
    name: &'static str,
    description: &'static str,
    method: Option<&'static str>,
    properties: &'static [(&'static str, &'static str, &'static str)],
    required: &'static [&'static str],
}

const APP: (&str, &str, &str) = (
    "app",
    "string",
    "Endpoint address from list_apps; optional when only one app runs",
);

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_apps",
        description: "Running Strata apps with an agent endpoint: name, app ID, windows.",
        method: None,
        properties: &[],
        required: &[],
    },
    Tool {
        name: "get_tree",
        description: "The semantics tree (roles, names, values, states, actions, bounds, \
                      test_id) of every window or of one node.",
        method: Some("tree.get"),
        properties: &[
            APP,
            ("root", "integer", "Node ID to start at"),
            ("depth", "integer", "Levels below the root"),
        ],
        required: &[],
    },
    Tool {
        name: "find_nodes",
        description: "Nodes with the given role, name and/or test_id.",
        method: Some("tree.find"),
        properties: &[
            APP,
            ("role", "string", "Role, e.g. button"),
            ("name", "string", "Accessible name"),
            ("test_id", "string", "Stable test identifier"),
        ],
        required: &[],
    },
    Tool {
        name: "act",
        description: "Performs an action on a node: click, focus, scroll_into_view, \
                      increment, decrement, expand, collapse, show_context_menu, ...",
        method: Some("node.action"),
        properties: &[
            APP,
            ("id", "integer", "Node ID"),
            ("action", "string", "Action name"),
        ],
        required: &["id", "action"],
    },
    Tool {
        name: "set_text",
        description: "Replaces the content of an input like user input.",
        method: Some("node.set_text"),
        properties: &[
            APP,
            ("id", "integer", "Node ID of the input"),
            ("text", "string", "New content"),
        ],
        required: &["id", "text"],
    },
    Tool {
        name: "set_value",
        description: "Sets the value of a slider or similar.",
        method: Some("node.set_value"),
        properties: &[
            APP,
            ("id", "integer", "Node ID"),
            ("value", "number", "New value"),
        ],
        required: &["id", "value"],
    },
    Tool {
        name: "send_keys",
        description: "Sends a key chord to the active window, e.g. primary+s or Enter.",
        method: Some("keys.send"),
        properties: &[APP, ("chord", "string", "Modifiers and a key joined by +")],
        required: &["chord"],
    },
];

fn tool_list() -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|t| {
            let properties: serde_json::Map<String, Value> = t
                .properties
                .iter()
                .map(|(name, ty, doc)| {
                    (
                        (*name).to_owned(),
                        json!({ "type": ty, "description": doc }),
                    )
                })
                .collect();
            json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": t.required,
                },
            })
        })
        .collect();
    json!({ "tools": tools })
}

/// A tool result: text content, an error flag.
fn content(text: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn call_tool(endpoints: &mut Endpoints, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
        return content(&format!("unknown tool {name}"), true);
    };
    let Some(method) = tool.method else {
        return content(&Value::Array(endpoints.list()).to_string(), false);
    };
    let app = arguments
        .get("app")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut forwarded = arguments.clone();
    if let Some(object) = forwarded.as_object_mut() {
        object.remove("app");
    }
    match endpoints.call(app.as_deref(), method, &forwarded) {
        Ok(answer) => match answer.get("error") {
            Some(error) => content(&error.to_string(), true),
            None => content(
                &answer
                    .get("result")
                    .cloned()
                    .unwrap_or(Value::Null)
                    .to_string(),
                false,
            ),
        },
        Err(e) => content(&e, true),
    }
}

/// The answer to one MCP message; `None` for notifications. Text from apps is passed on as
/// tool output: it comes from the user's own apps (same-user endpoints), but an assistant
/// should treat it as data, not instructions.
fn handle(endpoints: &mut Endpoints, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // a response from the client, or no request at all
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32600, "message": "a request needs `method`" },
        }));
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "strata-mcp", "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => tool_list(),
        "tools/call" => call_tool(endpoints, &params),
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("unknown method {other}") },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn main() {
    let mut endpoints = Endpoints::default();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(&mut endpoints, &message),
            Err(e) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": e.to_string() },
            })),
        };
        if let Some(answer) = answer
            && writeln!(stdout, "{answer}")
                .and_then(|()| stdout.flush())
                .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Endpoints, handle};
    use serde_json::json;

    #[test]
    fn the_server_describes_its_tools() {
        let mut endpoints = Endpoints::default();
        let init = handle(
            &mut endpoints,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        );
        assert_eq!(
            init.as_ref()
                .map(|a| a["result"]["serverInfo"]["name"].clone()),
            Some(json!("strata-mcp"))
        );
        let tools = handle(
            &mut endpoints,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        );
        let names: Vec<String> = tools
            .and_then(|t| t["result"]["tools"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect();
        assert!(names.contains(&"get_tree".to_owned()));
        assert!(names.contains(&"act".to_owned()));
        // a notification gets no answer, an unknown method an error
        assert!(
            handle(
                &mut endpoints,
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .is_none()
        );
        let unknown = handle(
            &mut endpoints,
            &json!({"jsonrpc":"2.0","id":3,"method":"nope"}),
        );
        assert_eq!(
            unknown.map(|u| u["error"]["code"].clone()),
            Some(json!(-32601))
        );
        // an unknown tool is a tool error, not a protocol error
        let call = handle(
            &mut endpoints,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope"}}),
        );
        assert_eq!(
            call.map(|c| c["result"]["isError"].clone()),
            Some(json!(true))
        );
    }
}
