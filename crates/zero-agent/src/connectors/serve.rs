//! Read-only project MCP server. Newline-delimited JSON-RPC on stdin/stdout.
mod project;
use super::stdio::{LEGACY, MODERN};
use crate::rpc::{self, error};
use project::Project;
use serde_json::{Value, json};
use std::path::Path;

const PROTOCOL: &str = "io.modelcontextprotocol/protocolVersion";

#[derive(PartialEq, Eq)]
enum Phase {
    Start,
    Initializing,
    Legacy,
}

async fn handle(project: &Project, phase: &mut Phase, request: Value) -> Option<Value> {
    let id = &request["id"];
    let Some(method) = request["method"]
        .as_str()
        .filter(|_| request["jsonrpc"] == "2.0")
    else {
        return Some(error(&Value::Null, -32600, "Invalid request"));
    };
    if request.get("id").is_none() {
        if method == "notifications/initialized" && *phase == Phase::Initializing {
            *phase = Phase::Legacy;
        }
        return None;
    }
    if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)) {
        return Some(error(&Value::Null, -32600, "Invalid id"));
    }
    let empty = json!({});
    let p = request.get("params").unwrap_or(&empty);
    if !p.is_object() {
        return Some(error(id, -32602, "Invalid params"));
    }
    let version = &p["_meta"][PROTOCOL];
    let modern = version == MODERN;
    let supported: Vec<_> = std::iter::once(MODERN).chain(LEGACY).collect();
    if !version.is_null() && !modern {
        let mut reply = error(id, -32022, "Unsupported protocol version");
        reply["error"]["data"] = json!({"supported":supported, "requested":version});
        return Some(reply);
    }
    let info = json!({"name":"ZeroAgent","version":env!("CARGO_PKG_VERSION")});
    let capabilities = json!({"resources":{},"tools":{}});
    let mut result = match method {
        "ping" => json!({}),
        "server/discover" if modern => {
            json!({"supportedVersions":supported,"serverInfo":info,"capabilities":capabilities})
        }
        "initialize" if *phase == Phase::Start && !modern => {
            let Some(version) = p["protocolVersion"].as_str() else {
                return Some(error(id, -32602, "Missing protocol version"));
            };
            let version = if LEGACY.contains(&version) {
                version
            } else {
                LEGACY[0]
            };
            *phase = Phase::Initializing;
            json!({"protocolVersion":version,"capabilities":capabilities,"serverInfo":info})
        }
        "tools/list"
        | "tools/call"
        | "resources/list"
        | "resources/read"
        | "resources/templates/list" => {
            if !modern && *phase != Phase::Legacy {
                return Some(error(id, -32002, "Initialize the connection first"));
            }
            if !p["cursor"].is_null() {
                return Some(error(id, -32602, "Invalid cursor"));
            }
            let Some(value) = project.invoke(method, p).await else {
                return Some(error(
                    id,
                    -32001,
                    "Check trust, journal availability and shared paths",
                ));
            };
            value
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    if modern {
        result["resultType"] = json!("complete");
    }
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub(super) async fn run(path: &Path, names: Vec<String>) -> Result<(), &'static str> {
    let project = Project::open(path, names).await?;
    let mut phase = Phase::Start;
    let mut input = rpc::listen()?;
    while let Some(request) = input.recv().await {
        let request = request?;
        let response = if request.is_null() {
            Some(error(&Value::Null, -32700, "Parse error"))
        } else {
            handle(&project, &mut phase, request).await
        };
        if let Some(reply) = response {
            rpc::send(&reply)?;
        }
    }
    Ok(())
}
