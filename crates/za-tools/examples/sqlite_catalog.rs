//! Локальный сервер для bfg mcp. Читает только структуру catalog.sqlite рядом с программой.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use za_core::paths::Roots;

fn answer(root: &Roots, request: &Value) -> Option<Value> {
    let id = request.get("id")?;
    let error =
        |code| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Request rejected"}});
    if request["jsonrpc"] != "2.0" || !(id.is_string() || id.is_i64()) {
        return Some(error(-32600));
    }
    let params = &request["params"];
    let Some(method) = request["method"].as_str() else {
        return Some(error(-32600));
    };
    let result = match method {
        "server/discover" => json!({
            "resultType":"complete","capabilities":{"tools":{}},
            "supportedVersions":["2026-07-28"],
            "serverInfo":{"name":"sqlite_catalog","version":"1"}
        }),
        "tools/list" => json!({
            "resultType":"complete","tools":[{"name":"schema",
            "description":"List ordinary tables with an empty table string, or list columns by exact table name.",
            "inputSchema":{"type":"object","properties":{"table":{"type":"string"}},
                "required":["table"],"additionalProperties":false}}]
        }),
        "tools/call" => {
            let args = &params["arguments"];
            let Some(name) = args["table"].as_str() else {
                return Some(error(-32602));
            };
            if params["name"] != "schema" || args.as_object()?.len() != 1 || name.len() > 128 {
                return Some(error(-32602));
            }
            let data = za_tools::sqlx::catalog(root, name);
            let text = data.as_ref().map(Value::to_string).unwrap_or_else(|| {
                "Schema unavailable. Check the snapshot, limits and exact table name.".to_owned()
            });
            json!({"resultType":"complete","isError":data.is_none(),"content":[{"type":"text","text":text}]})
        }
        _ => return Some(error(-32601)),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

#[test]
fn rejected_calls_do_not_grant_an_alternate_path_or_sql() {
    let root = Roots::boundary(&std::env::current_dir().unwrap()).unwrap();
    for (name, args) in [
        ("schema", json!({"table":"x","path":"other.sqlite"})),
        ("schema", json!({"table":"x","sql":"SELECT 1"})),
        ("schema", json!({"table":null})),
        ("schema", json!({"table":"x".repeat(129)})),
        ("query", json!({"table":"x"})),
        ("write", json!({"table":"x"})),
    ] {
        let req = json!({"jsonrpc":"2.0","id":13,"method":"tools/call",
            "params":{"name":name,"arguments":args}});
        let response = answer(&root, &req).unwrap();
        assert_eq!(response["error"]["code"], -32602);
        assert_eq!(response["id"], 13);
        assert!(response.get("result").is_none());
    }
}

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let root = Roots::boundary(
        exe.parent()
            .ok_or_else(|| std::io::Error::other("missing parent"))?,
    )?;
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = std::io::Read::take(&mut input, 65537).read_until(b'\n', &mut line)?;
        if n == 0 || n > 65536 || !line.ends_with(b"\n") {
            return Ok(());
        }
        let Ok(request) = serde_json::from_slice(&line) else {
            return Ok(());
        };
        if let Some(reply) = answer(&root, &request) {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
}
