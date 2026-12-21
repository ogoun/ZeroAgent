//! Single-use stdio MCP peer for local evaluations. No process or network APIs.
//! The operator starts a Python simulator in a separate disposable directory.
//! Only the protocol and these fixed filenames are exchanged with the simulator.
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::time::{Duration, Instant};
use std::{fs, thread};

fn load(name: &str) -> io::Result<Value> {
    let entry = fs::symlink_metadata(name)?;
    if !entry.is_file() || entry.len() > (1 << 20) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(serde_json::from_reader(
        fs::File::open(name)?.take(1 << 20),
    )?)
}

fn invoke(params: &Value, tools: &[Value]) -> io::Result<Value> {
    let name = &params["name"];
    let args = &params["arguments"];
    if !name.is_string() || !tools.iter().any(|t| t["name"] == *name) || !args.is_object() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let body = serde_json::to_vec(&json!({"name": name, "args": args}))?;
    let id = blake3::hash(&body).to_hex().to_string();
    if fs::symlink_metadata("response.json").is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let mut file = fs::File::create_new("outgoing.tmp")?;
    serde_json::to_writer(&mut file, &json!({"id":id, "name":name, "args":args}))?;
    drop(file);
    fs::rename("outgoing.tmp", "request.json")?;
    let start = Instant::now();
    loop {
        match load("response.json") {
            Ok(reply) if reply["id"] == id && reply["text"].is_string() => {
                return Ok(json!({"resultType":"complete",
                    "content":[{"type":"text","text":reply["text"]}]}));
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && start.elapsed() < Duration::from_secs(6) =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--digest") {
        println!("{}", blake3::hash(&fs::read(std::env::current_exe()?)?));
        return Ok(());
    }
    let catalog = load("catalog.json")?;
    let tools = catalog.as_array().ok_or(io::ErrorKind::InvalidData)?;
    let mut called = false;
    let mut input = io::stdin().lock().take(1 << 20);
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 {
        let request: Value = serde_json::from_str(&line)?;
        let result = match request["method"].as_str() {
            Some("server/discover") => json!({
                "resultType":"complete", "capabilities":{"tools":{}},
                "supportedVersions":["2026-07-28"],
                "serverInfo":{"name":"local-arena","version":"1"}
            }),
            Some("tools/list") => json!({"resultType":"complete", "tools":tools}),
            Some("tools/call") if !called => {
                called = true;
                invoke(&request["params"], tools)?
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":request["id"], "result":result})
        );
        io::stdout().flush()?;
        line.clear();
    }
    Ok(())
}
