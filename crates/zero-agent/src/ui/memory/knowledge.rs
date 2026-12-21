//! Explicit previews for a general conversation. No current solution, no
//! session, no tool execution and no direct channel from here to a model.
use super::{Profile, Response, Value, ZamClient, error, json, reply};
use za_secrets::SecretMasker;

const RECENT: &str = "/api/v1/spaces/knowledge/entries?kind=insight&status=active&limit=30";

fn excerpt(text: &str, limit: usize, mask: &SecretMasker) -> String {
    let safe = mask.mask(text);
    let mut chars = safe.chars().filter(|&ch| {
        (!ch.is_control() || matches!(ch, '\n' | '\t'))
            && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    });
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

fn note(row: &Value, mask: &SecretMasker) -> Option<Value> {
    if row["kind"] != "insight"
        || row["status"] != "active"
        || row["data"].get("recipe").is_some()
        || row["data"].get("tool").is_some()
    {
        return None;
    }
    let title = excerpt(row["title"].as_str()?.trim(), 160, mask);
    let text = excerpt(row["body"].as_str()?.trim(), 1200, mask);
    (!title.is_empty() && !text.is_empty()).then(|| json!({"title":title,"text":text}))
}

pub(super) async fn list(profile: &Profile, utilities: bool) -> Response {
    let cfg = profile.state().cfg.clone().filter(|c| c.enabled);
    let (Some(cfg), Some(token)) = (cfg, profile.token()) else {
        return error("Подключите ZeroAIMemory в проекте.");
    };
    let Ok(client) = ZamClient::new(&cfg, Some(token.clone())) else {
        return error("Проверьте подключение к памяти.");
    };
    let mask = za_memory::process_mask(Some(&token)).current();
    if utilities {
        let Ok(items) = crate::memory::registry::descriptions(&client).await else {
            return error("Не удалось получить и проверить реестр утилит.");
        };
        let rows: Vec<_> = items
            .iter()
            .take(100)
            .map(|s| json!({"title":"Утилита", "text":excerpt(s, 800, &mask)}))
            .collect();
        return reply(json!({"rows":rows,"more":items.len()>100}));
    }
    let Ok(feed) = client
        .get_json(
            RECENT,
            &za_memory::Ctx::default(),
            za_memory::transport::STATUS_LIMIT,
        )
        .await
    else {
        return error("Нет доступа к общим знаниям. Проверьте соединение и права токена.");
    };
    let Some(items) = feed["items"].as_array() else {
        return error("Не удалось прочитать список записей.");
    };
    let rows: Vec<_> = items
        .iter()
        .take(30)
        .filter_map(|row| note(row, &mask))
        .collect();
    reply(json!({"rows":rows,"more":items.len()>30 || !feed["next_cursor"].is_null()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_filter_private_fields_and_mask_before_clipping() {
        let value = ["random", "credential"].join("-");
        let mask = SecretMasker::new(vec![("demo".into(), value.clone())]);
        let mut row = json!({"title":"x\u{202e}y", "kind":"insight","status":"active",
            "body":format!("{}{}{}", "я".repeat(1190),value,"z".repeat(80)),
            "data":{"kind":"pattern","extra":"private"}});
        let safe = note(&row, &mask).unwrap();
        assert_eq!(safe["title"], "xy");
        assert!(!safe.to_string().contains("random"));
        assert!(!safe.to_string().contains("private"));
        assert_eq!(safe["text"].as_str().unwrap().chars().count(), 1201);
        row["data"]["tool"] = json!({});
        assert!(note(&row, &mask).is_none());
        row["data"] = json!({});
        row["status"] = json!("retracted");
        assert!(note(&row, &mask).is_none());
    }
}
