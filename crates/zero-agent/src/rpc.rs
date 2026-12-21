//! Bounded JSON-RPC frames shared by the stdio adapters.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use tokio::sync::mpsc;

const FRAME: u64 = 64 * 1024;
const IO: &str = "Не удалось прочитать или отправить сообщение JSON-RPC.";

pub(crate) fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn next(input: impl BufRead) -> Result<Option<Value>, &'static str> {
    let mut bytes = Vec::new();
    if input
        .take(FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| IO)?
        == 0
    {
        return Ok(None);
    }
    if bytes.len() as u64 > FRAME || !bytes.ends_with(b"\n") {
        return Err("Сообщение JSON-RPC не завершено или превышает 64 КиБ.");
    }
    Ok(Some(serde_json::from_slice(&bytes).unwrap_or(Value::Null)))
}

pub(crate) type Input = mpsc::Receiver<Result<Value, &'static str>>;

pub(crate) fn listen() -> Result<Input, &'static str> {
    let (tx, rx) = mpsc::channel(8);
    std::thread::Builder::new()
        .name("rpc-input".into())
        .spawn(move || {
            let mut reader = std::io::stdin().lock();
            while let Some(line) = next(&mut reader).transpose() {
                let failed = line.is_err();
                if tx.blocking_send(line).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(|_| IO)?;
    Ok(rx)
}

pub(crate) fn send(reply: &Value) -> Result<(), &'static str> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{reply}")
        .and_then(|_| out.flush())
        .map_err(|_| IO)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_requires_complete_bounded_lines() {
        assert_eq!(next(&b""[..]), Ok(None));
        assert!(next(&b"{}"[..]).is_err());
        assert!(next(vec![b'x'; FRAME as usize + 1].as_slice()).is_err());
        assert_eq!(next(&b"{}\n[]\n"[..]), Ok(Some(json!({}))));
        assert_eq!(next(&b"broken\n"[..]), Ok(Some(Value::Null)));
    }
}
