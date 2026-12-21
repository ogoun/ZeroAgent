//! Agent Client Protocol v1. One bound project, independent conversations, one active turn.
mod turn;
pub(crate) use turn::{Turn, cancelled};

use crate::{
    interactive::files::visible,
    rpc::{self, error},
    run::canonical_project,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::sync::watch;
use turn::{Reply, Session};

const TRUST: &str = "Open the project in bfg and review trust before connecting.";
const INVALID: &str = "Invalid session, content or project path";
const BUSY: &str = "Finish or cancel the current prompt first";

struct Options {
    home: PathBuf,
    project: PathBuf,
    read: bool,
    model: Option<String>,
}

// A resource link is a reference in the user message, never an instruction
// to download a URL or attach bytes behind the regular read policy.
fn prompt(project: &Path, p: &Value) -> Option<String> {
    let mut task = String::new();
    for block in p.as_array()? {
        match block["type"].as_str()? {
            "text" => task.push_str(block["text"].as_str()?),
            "resource_link" => {
                let uri = url::Url::parse(block["uri"].as_str()?).ok()?;
                if uri.scheme() != "file"
                    || uri.host().is_some()
                    || uri.query().is_some()
                    || uri.fragment().is_some()
                {
                    return None;
                }
                let path = uri.to_file_path().ok()?;
                let rel = path.strip_prefix(project).ok()?.to_str()?;
                if !visible(rel) || rel.len() > 512 {
                    return None;
                }
                task.push('\n');
                task.push_str(&rel.replace('\\', "/"));
                task.push('\n');
            }
            _ => return None,
        }
    }
    (!task.trim().is_empty() && task.len() <= 32768 && !task.contains('\0')).then_some(task)
}

fn valid_id(id: &Value) -> bool {
    id.is_u64() || id.is_i64() || id.as_str().is_some_and(|s| s.len() <= 256)
}

async fn active(
    cfg: &Options,
    session: &mut Session,
    sid: &str,
    task: String,
    input: &mut rpc::Input,
) -> Result<Option<Reply>, &'static str> {
    let (tx, rx) = watch::channel(false);
    let mut running = std::pin::pin!(session.prompt(cfg, task, rx));
    let mut cancelled = false;
    let mut closed = false;
    let mut failure = None;
    loop {
        tokio::select! {
            result=&mut running => {
                if let Some(e)=failure{return Err(e)}
                return Ok(if cancelled {Some(Reply::stopped("cancelled"))} else {result});
            },
            incoming=input.recv(),if !closed => {
                match incoming {
                    Some(Ok(v)) if v.is_null()=>{rpc::send(&error(&Value::Null,-32700,"Parse error"))?;continue;},
                    Some(Ok(v)) if v.get("id").is_some() => {
                        let id=&v["id"];
                        rpc::send(&error(if valid_id(id){id}else{&Value::Null},-32000,BUSY))?;
                        continue;
                    }
                    Some(Ok(v)) if v["jsonrpc"]=="2.0" && v["method"]=="session/cancel"
                        && v["params"]["sessionId"]==sid => {},
                    Some(Ok(_)) => continue,
                    other=>{
                        closed=true;
                        failure=other.and_then(Result::err);
                    }
                }
                cancelled=true;
                tx.send_replace(true);
            }
        }
    }
}

fn finish(id: &Value, sid: &str, reply: Reply) -> Result<(), &'static str> {
    if let Some(text) = reply.text {
        rpc::send(
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}),
        )?;
    }
    rpc::send(&json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":reply.reason}}))
}

struct Editor {
    options: Options,
    initialized: bool,
    sessions: HashMap<String, Session>,
}

impl Editor {
    async fn request(&mut self, req: Value, input: &mut rpc::Input) -> Result<(), &'static str> {
        let id = &req["id"];
        if req.is_null() {
            return rpc::send(&error(&Value::Null, -32700, "Parse error"));
        }
        if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
            return rpc::send(&error(&Value::Null, -32600, "Invalid request"));
        }
        if req.get("id").is_none() {
            return Ok(());
        }
        if !valid_id(id) {
            return rpc::send(&error(&Value::Null, -32600, "Invalid request id"));
        }
        let p = &req["params"];
        let method = req["method"].as_str().unwrap_or_default();
        let bad = || rpc::send(&error(id, -32602, INVALID));
        let result = match method {
            "initialize" if !self.initialized => {
                if p["protocolVersion"].as_u64().is_none() {
                    return bad();
                }
                self.initialized = true;
                json!({"protocolVersion":1,"agentInfo":{"name":"ZeroAgent","version":env!("CARGO_PKG_VERSION")},
                    "agentCapabilities":{"loadSession":false,"promptCapabilities":{}},"authMethods":[]})
            }
            _ if !self.initialized => return rpc::send(&error(id, -32002, "Initialize first")),
            "session/new" => {
                let Some(cwd) = p["cwd"].as_str() else {
                    return bad();
                };
                if Path::new(cwd) != self.options.project
                    || p.get("mcpServers")
                        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
                {
                    return bad();
                }
                if self.sessions.len() >= 32 {
                    return rpc::send(&error(id, -32000, "Session limit reached"));
                }
                let Some(grant) = self.options.grant().await else {
                    return rpc::send(&error(id, -32001, TRUST));
                };
                let sid = uuid::Uuid::now_v7().to_string();
                self.sessions.insert(sid.clone(), Session::new(grant));
                json!({"sessionId":sid})
            }
            "session/prompt" => {
                let Some(sid) = p["sessionId"].as_str() else {
                    return bad();
                };
                let Some(session) = self.sessions.get_mut(sid) else {
                    return bad();
                };
                let Some(task) = prompt(&self.options.project, &p["prompt"]) else {
                    return bad();
                };
                let Some(reply) = active(&self.options, session, sid, task, input).await? else {
                    return rpc::send(&error(
                        id,
                        -32603,
                        "No answer. Check the model, journal and project trust in bfg.",
                    ));
                };
                return finish(id, sid, reply);
            }
            _ => return rpc::send(&error(id, -32601, "Method not found")),
        };
        rpc::send(&json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

/// Run the local ACP adapter on stdin/stdout.
pub async fn serve(
    home: &Path,
    project: &Path,
    read: bool,
    model: Option<String>,
) -> Result<(), &'static str> {
    let options = Options {
        home: home.to_owned(),
        project: canonical_project(project).map_err(|_| INVALID)?,
        read,
        model,
    };
    let mut editor = Editor {
        options,
        initialized: false,
        sessions: HashMap::new(),
    };
    let mut input = rpc::listen()?;
    while let Some(request) = input.recv().await {
        editor.request(request?, &mut input).await?;
    }
    Ok(())
}
