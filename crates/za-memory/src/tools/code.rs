//! Чтение снимка решения. Клиент задаёт заголовки, модель задаёт только цель поиска.
use serde_json::{Value, json};

const INVALID: &str =
    "memory_code: map [query], symbol/refs query=name or file#qual, impact query=file";

fn path(s: &str) -> Result<(), String> {
    if s.len() > 1024
        || s.contains([':', '\\', '#'])
        || s.split('/').any(|p| matches!(p, "" | "." | ".."))
    {
        return Err("expected a relative project path with /".into());
    }
    Ok(())
}

pub(super) fn validate(v: &mut Value) -> Result<(), String> {
    let m = v.as_object_mut().ok_or(INVALID)?;
    if m.keys()
        .any(|k| !matches!(k.as_str(), "action" | "query" | "path" | "budget_tokens"))
    {
        return Err(INVALID.into());
    }
    for k in ["query", "path"] {
        if let Some(val) = m.get(k) {
            let s = val.as_str().ok_or(INVALID)?;
            if s.trim().is_empty()
                || s.trim() != s
                || s.chars().count() > 2000
                || s.chars().any(char::is_control)
            {
                return Err(INVALID.into());
            }
            if k == "path" {
                path(s)?;
            }
        }
    }
    if m.get("budget_tokens")
        .is_some_and(|v| !v.as_u64().is_some_and(|n| n > 0))
    {
        return Err(INVALID.into());
    }
    let a = m.get("action").and_then(Value::as_str).ok_or(INVALID)?;
    if a != "map" && m.contains_key("budget_tokens") {
        return Err("budget_tokens is only supported for map".into());
    }
    match a {
        "map" => {
            if let Some(text) = m.remove("query") {
                m.insert("focus".into(), json!({"text": text}));
            }
        }
        "symbol" | "refs" => {
            let q = m.get("query").and_then(Value::as_str).ok_or(INVALID)?;
            let address = q.split_once('#');
            if let Some((file, qual)) = address {
                path(file)?;
                if qual.is_empty() || qual.contains('#') {
                    return Err(INVALID.into());
                }
            } else if q.contains(['/', '\\']) || q.contains(":/") {
                return Err(INVALID.into());
            }
            if (address.is_some() || q.bytes().all(|b| b.is_ascii_digit()))
                && m.contains_key("path")
            {
                return Err("use path only with a symbol name".into());
            }
        }
        "impact" => {
            if let Some(q) = m.remove("query") {
                path(q.as_str().ok_or(INVALID)?)?;
                if m.insert("path".into(), q).is_some() {
                    return Err(INVALID.into());
                }
            }
            if !m.contains_key("path") {
                return Err(INVALID.into());
            }
        }
        _ => return Err(INVALID.into()),
    }
    Ok(())
}

// Символы и влияние в MCP не принимают budget_tokens. Ограничиваем ответ
// локально по той же оценке, что использует агент, до помещения в историю.
pub(super) fn fit(mut text: String, budget: u32) -> String {
    const END: &str = "\n[truncated]";
    let bytes = budget as usize * 4;
    if text.len() > bytes {
        text.truncate(text.floor_char_boundary(bytes.saturating_sub(END.len())));
        if bytes >= END.len() {
            text.push_str(END);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize() {
        let mut v = json!({"action":"map","query":"parse","path":"src","budget_tokens":500});
        validate(&mut v).unwrap();
        assert_eq!(
            v,
            json!({"action":"map","focus":{"text":"parse"},"path":"src","budget_tokens":500})
        );
        let mut v = json!({"action":"impact","query":"src/a.rs"});
        validate(&mut v).unwrap();
        assert_eq!(v, json!({"action":"impact","path":"src/a.rs"}));
        for action in ["symbol", "refs"] {
            for query in ["Type::parse", "src/a.rs#Type::parse", "123"] {
                assert!(validate(&mut json!({"action":action,"query":query})).is_ok());
            }
        }
        let cut = fit("形".repeat(300), 22);
        assert!(cut.len() <= 88 && cut.ends_with("[truncated]"));
    }

    #[test]
    fn refuses_external_or_ambiguous_targets() {
        for mut bad in [
            json!({"action":"sync"}),
            json!({"action":"map","solution":"other"}),
            json!({"action":"map","area":"other"}),
            json!({"action":"map","session_id":"other"}),
            json!({"action":"map","budget_tokens":-1}),
            json!({"action":"symbol","query":"../a.rs#f"}),
            json!({"action":"refs","query":"a.rs#f","path":"b.rs"}),
            json!({"action":"refs","query":"123","path":"b.rs"}),
            json!({"action":"refs","query":"x:/a#f"}),
            json!({"action":"impact","files":[{"path":"file"}]}),
            json!({"action":"impact","path":"/tmp/x"}),
            json!({"action":"impact","path":"a/../x"}),
            json!({"action":"impact","path":"C:\\x"}),
            json!({"action":"impact","path":"a","query":"b"}),
            json!({"action":"impact","query":null}),
            json!({"action":"symbol"}),
        ] {
            assert!(validate(&mut bad).is_err(), "{bad}");
        }
    }
}
