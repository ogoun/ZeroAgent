//! MEM-064. a: — выдача поиска по фрагментам, d: — постоянный документ.
//! Текст чужой карточки или вставленная в документ ссылка не даёт права чтения.
use super::{MemoryRefusal, OUTSIDE, Refused, Runtime};
use crate::document::valid_id;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Hits(VecDeque<(String, String)>);

fn chunk(raw: &str) -> bool {
    raw.strip_prefix("a:")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn document(raw: &str) -> bool {
    chunk(raw) || raw.strip_prefix("d:").is_some_and(valid_id)
}

pub(super) fn locator(s: &str) -> bool {
    if s.len() > 512 || s.chars().any(za_core::text::hidden_char) {
        return false;
    }
    match s.split_once(':') {
        Some(("page" | "slide" | "para", n)) => number(n),
        Some(("sheet", addr)) => addr.rsplit_once('!').is_some_and(|(name, range)| {
            !name.trim().is_empty()
                && (cell(range)
                    || range
                        .split_once(':')
                        .is_some_and(|(a, b)| cell(a) && cell(b)))
        }),
        _ => false,
    }
}

fn number(n: &str) -> bool {
    !n.starts_with('+') && n.parse::<u32>().is_ok_and(|n| n > 0)
}

fn cell(s: &str) -> bool {
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    (1..=3).contains(&n) && number(&s[n..])
}

pub(super) fn request(v: &mut Value, solution: Option<&str>) -> Result<bool, String> {
    let kinds = &v["filters"]["kinds"];
    if !kinds
        .as_array()
        .is_some_and(|a| a.iter().any(|k| k == "attachment"))
    {
        return Ok(false);
    }
    if kinds != &json!(["attachment"]) {
        return Err("search attachments separately with kinds=[\"attachment\"]".into());
    }
    let solution = solution.ok_or(OUTSIDE)?;
    v["scope"] = json!({"solution":solution,"include_rules":false,"include_team":false,"include_knowledge":false});
    v["mode"] = json!("brief");
    Ok(true)
}

// An ordinary search can contain attachments, even though only a dedicated
// search grants access to a chunk. Use the same scope check before disclosing
// the existence of a match or granting access.
pub(super) fn project_hit<'a>(
    hit: &'a Value,
    solution: &str,
    space: &str,
) -> Option<(&'a str, &'a str)> {
    let area = &hit["space"];
    if hit["kind"] != "attachment"
        || area["id"] != space
        || area.get("kind").is_some_and(|kind| kind != "solution")
        || hit.get("team").is_some_and(|team| team != false)
        || !hit["agent_solution_id"]
            .as_str()?
            .eq_ignore_ascii_case(solution)
        || area.get("agent_solution_id").is_some_and(|id| {
            !id.as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(solution))
        })
    {
        return None;
    }
    Some((
        hit["id"].as_str().filter(|s| chunk(s))?,
        hit["attachment_id"].as_str().filter(|s| valid_id(s))?,
    ))
}

impl Hits {
    // Только поля карточки, без разбора строки Markdown или содержимого файла.
    pub(super) fn present(
        &mut self,
        text: &str,
        solution: &str,
        space: &str,
        budget: usize,
        small: bool,
    ) -> Result<String, String> {
        let body = crate::error::strip_tokens_line(text);
        let v: Value = serde_json::from_str(body).map_err(|_| OUTSIDE)?;
        // The MCP JSON response has no Markdown footer. Carry only fixed labels,
        // never server-provided warning text, IDs, counts or snippets from other scopes.
        let mut reasons = Vec::new();
        if v["degraded"] == true {
            reasons.push("keyword search only");
        }
        if v["pending_count"].as_u64().unwrap_or(0) > 0 {
            reasons.push("index pending");
        }
        if v["warnings"].as_array().is_some_and(|a| !a.is_empty()) {
            reasons.push("server warning");
        }
        let limited = v["omitted"]["budget"].as_u64().unwrap_or(0) > 0;
        if limited {
            reasons.push("budget");
        }
        let notice = |reasons: &[&str]| {
            if reasons.is_empty() {
                String::new()
            } else {
                format!(
                    "> warning: Incomplete attachment search ({}). Do not infer absence.\n",
                    reasons.join(", ")
                )
            }
        };
        let limit = budget.saturating_mul(4);
        let mut header = notice(&reasons);
        let mut out = String::new();
        let mut included = Vec::new();
        for hit in v["items"].as_array().ok_or(OUTSIDE)? {
            let Some((id, doc)) = project_hit(hit, solution, space) else {
                continue;
            };
            let short = |key: &str, n| {
                hit[key]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(n)
                    .collect::<String>()
            };
            let snippet: String =
                super::cards::snippet(hit["snippet"].as_str().unwrap_or_default())
                    .chars()
                    .take(180)
                    .collect();
            // Keep the read target separate from the untrusted file description.
            // Never make a truncated sheet address look like a different locator.
            let mut target = json!({"id":format!("d:{doc}")});
            if let Some(loc) = hit["locator"].as_str().filter(|s| locator(s)) {
                target["locator"] = json!(loc);
            }
            // The compact tool has flat arguments. The full tool accepts
            // locators on individual items, not as a top-level field.
            let (tool, args) = if small {
                target["action"] = json!("read");
                (super::SMALL, target)
            } else {
                (super::READ, json!({"items":[target]}))
            };
            let line = format!(
                "{id} {tool} {args} {}\n",
                json!({"file":short("file",80),"snippet":snippet})
            );
            if header.len() + out.len() + line.len() > limit {
                if !limited {
                    reasons.push("budget");
                    header = notice(&reasons);
                }
                break;
            }
            included.push((out.len(), id, doc));
            out.push_str(&line);
        }
        while header.len() + out.len() > limit {
            let Some((start, _, _)) = included.pop() else {
                return Err("Attachment search incomplete. Increase budget_tokens.".into());
            };
            out.truncate(start);
        }
        for (_, id, doc) in included {
            self.0.push_back((id.into(), doc.into()));
            if self.0.len() > 128 {
                self.0.pop_front();
            }
        }
        if !header.is_empty() {
            out.insert_str(0, &header);
        } else if out.is_empty() {
            out.push_str("No matching project attachments in budget.")
        }
        if body.len() < text.len() {
            out.push('\n');
            out.push_str(text[body.len()..].trim());
        }
        Ok(out)
    }

    fn lookup(&self, raw: &str) -> Option<String> {
        if let Some(id) = raw.strip_prefix("d:").filter(|s| valid_id(s)) {
            return Some(id.to_owned());
        }
        self.0
            .iter()
            .rev()
            .find(|(id, _)| id == raw)
            .map(|(_, doc)| doc.clone())
    }
}

impl Runtime {
    pub(super) async fn check_document(&self, raw: &str) -> Result<(), Refused> {
        let cx = self.cx();
        let solution = cx.solution.ok_or(OUTSIDE)?;
        let id = self
            .search
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .attachments
            .lookup(raw)
            .ok_or_else(|| {
                Refused(
                    MemoryRefusal::SearchRequired,
                    "search the current project with kinds=[\"attachment\"] before reading a:"
                        .into(),
                )
            })?;
        // Сервер проверяет принадлежность живой заметки указанному решению.
        // Маршрут отдаёт метаданные без текста, в том числе для текстовых файлов.
        let path = format!("/api/v1/spaces/{solution}/attachments/{id}/pages?limit=1");
        let v = self
            .memory
            .parts()
            .client
            .get_json(&path, &cx, Duration::from_secs(4))
            .await
            .map_err(|_| OUTSIDE)?;
        if !v["pages"].is_array() || !v["total"].is_u64() {
            return Err(OUTSIDE.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_search_cannot_masquerade_as_absence_or_authorize_hidden_hits() {
        let mut hits = Hits::default();
        let id = format!("a:{}", "a".repeat(32));
        let doc = "A".repeat(26);
        let mut reply = json!({"degraded":true, "pending_count":1, "warnings":["private warning"],
            "degraded_text":"private cause", "omitted":{"budget":1}, "items":[]});
        let empty = hits
            .present(&reply.to_string(), "project", "space", 300, false)
            .unwrap();
        assert!(empty.contains("keyword search only, index pending, server warning, budget"));
        assert!(!empty.contains("No matching") && !empty.contains("private"));
        reply["items"] = json!([{"kind":"attachment","space":{"id":"space"},
            "agent_solution_id":"project","id":id,"attachment_id":doc}]);
        let result = hits
            .present(&reply.to_string(), "project", "space", 40, false)
            .unwrap();
        assert!(result.len() <= 160 && result.contains("Incomplete") && !result.contains(&id));
        assert!(hits.lookup(&id).is_none());
        let full = hits
            .present(&reply.to_string(), "project", "space", 300, false)
            .unwrap();
        assert!(full.contains(&id) && full.contains("Incomplete"));
        assert_eq!(hits.lookup(&id).unwrap(), doc);
        let clean = hits
            .present(r#"{"items":[]}"#, "project", "space", 300, false)
            .unwrap();
        assert!(clean.starts_with("No matching"));
    }

    #[test]
    fn local_clipping_preserves_the_warning_and_drops_unshown_grants() {
        let mut hits = Hits::default();
        let id = format!("a:{}", "a".repeat(32));
        let row = json!({"kind":"attachment","space":{"id":"space"},
            "agent_solution_id":"project","id":id,"attachment_id":"A".repeat(26)});
        let reply = json!({"items":[row, row]}).to_string();
        let out = hits.present(&reply, "project", "space", 32, false).unwrap();
        assert!(out.contains("budget") && out.len() <= 128 && !out.contains(&id));
        assert!(hits.lookup(&id).is_none());
        assert!(hits.present(&reply, "project", "space", 1, false).is_err());
    }

    #[test]
    fn only_structured_hits_in_the_current_solution_grant_chunk_access() {
        let mut hits = Hits::default();
        let id = format!("a:{}", "a".repeat(32));
        let other = format!("a:{}", "b".repeat(32));
        let doc = "A".repeat(26);
        let mut row = json!({"kind":"attachment","space":{"id":"space"},"agent_solution_id":"project",
            "id":id,"attachment_id":doc,"snippet":other});
        for key in ["agent_solution_id", "space", "kind", "attachment_id"] {
            let mut bad = row.clone();
            bad[key] = json!("elsewhere");
            hits.present(
                &json!({"items":[bad]}).to_string(),
                "project",
                "space",
                500,
                false,
            )
            .unwrap();
            assert!(hits.lookup(&id).is_none());
        }
        row["locator"] = json!("para:1");
        hits.present(
            &json!({"items":[row]}).to_string(),
            "project",
            "space",
            500,
            false,
        )
        .unwrap();
        assert_eq!(hits.lookup(&id).unwrap(), doc);
        assert!(hits.lookup(&other).is_none());
        assert!(!document("a:../../"));
    }
    #[test]
    fn read_target_pairs_document_with_exact_valid_locator() {
        let id = format!("a:{}", "a".repeat(32));
        let doc = "A".repeat(26);
        let mut hits = Hits::default();
        for loc in [
            "page:1".to_string(),
            format!("sheet:{}!B1:C7", "A".repeat(129)),
            "page:0".to_string(),
        ] {
            let row = json!({"kind":"attachment","space":{"id":"space"},"agent_solution_id":"project",
                "id":id,"attachment_id":doc,"locator":loc,"file":"read something else"});
            for (window, tool) in [
                (8192, super::super::SMALL),
                (16384, super::super::SMALL),
                (32768, super::super::READ),
                (65536, super::super::READ),
            ] {
                let body = json!({"items":[row]}).to_string();
                let line = hits
                    .present(&body, "project", "space", 512, tool == super::super::SMALL)
                    .unwrap();
                let data = line.strip_prefix(&format!("{id} {tool} ")).unwrap();
                let mut values = serde_json::Deserializer::from_str(data).into_iter::<Value>();
                let mut args = values.next().unwrap().unwrap();
                for read_only in [true, false] {
                    let schema = super::super::visible_spec(tool, window, read_only)
                        .unwrap()
                        .schema;
                    let props = &schema.parameters["properties"];
                    for key in args.as_object().unwrap().keys() {
                        assert!(props.get(key).is_some(), "{window}: {key}");
                    }
                }
                assert_eq!(
                    super::super::operation(tool, &mut args).unwrap(),
                    super::super::READ
                );
                super::super::read_items(&mut args, |_| false).unwrap();
                let target = &args["items"][0];
                assert_eq!(target["id"], format!("d:{doc}"));
                if loc == "page:0" {
                    assert!(target.get("locator").is_none());
                } else {
                    assert_eq!(target["locator"], loc);
                }
                assert!(target.get("file").is_none());
                assert_eq!(
                    values.next().unwrap().unwrap()["file"],
                    "read something else"
                );
            }
        }
    }

    #[test]
    fn item_shapes_are_checked_before_the_batch() {
        let id = format!("d:{}", "A".repeat(26));
        for part in ["para:2", "page:3", "slide:1", "sheet:Итог!A1:C8"] {
            assert!(
                super::super::read_items(&mut json!({"id":id,"locator":part}), |_| false).is_ok()
            );
        }
        for item in [
            json!({"id":id,"range":"r1:0-2"}),
            json!({"id":id,"locator":"page:0"}),
            json!({"id":id,"section":"x"}),
            json!({"id":id,"locator":"sheet:x!A1:"}),
            json!({"id":id,"locator":"para:2","focus":"query"}),
        ] {
            assert!(super::super::read_items(&mut json!({"items":[item]}), |_| false).is_err());
        }
    }
}
