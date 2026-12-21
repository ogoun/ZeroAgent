//! Render structured search results directly. The Markdown transport turns
//! query matches into **...**, which can split literal service names, CLI
//! flags and versions. Strip only the two ZAM highlighter marks in snippets.
use super::OUTSIDE;
use crate::document::valid_id;
use serde_json::Value;

fn inline(text: &str) -> String {
    text.replace(['\r', '\n', '\t'], " ")
}

pub(super) fn snippet(text: &str) -> String {
    inline(&text.replace(['\u{e000}', '\u{e001}'], ""))
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn card(row: &Value, solution: &str, space: &str) -> Option<String> {
    if row["team"] == true {
        return None;
    }
    let project = field(row, "agent_solution_id");
    let kind = field(row, "kind");
    if kind == "cache" {
        // Cache cards have a space name instead of a space object. No
        // author details, raw session identifiers or stale contents.
        if !project.eq_ignore_ascii_case(solution)
            && !(row["agent_solution_id"].is_null()
                && matches!(field(row, "space"), "Knowledge" | "Rules"))
        {
            return None;
        }
        let query = inline(field(row, "query"));
        return match field(row, "state") {
            "valid" => Some(format!("[cache] {query}\n  {}\n", row["text"].as_str()?)),
            "stale" => Some(format!("[cache, stale] {query}\n")),
            _ => None,
        };
    }
    let area = match field(&row["space"], "kind") {
        "solution"
            if row["space"]["id"] == space
                && project.eq_ignore_ascii_case(solution)
                && row["space"]["agent_solution_id"]
                    .as_str()
                    .is_none_or(|s| s.eq_ignore_ascii_case(solution)) =>
        {
            ""
        }
        "rules" if row["agent_solution_id"].is_null() => "rules/",
        "knowledge" if row["agent_solution_id"].is_null() => "knowledge/",
        _ => return None,
    };
    let prefix = match kind {
        "note" => "n",
        "folder" => "f",
        "insight" => "i",
        "task" => "k",
        "changelog" => "c",
        "release" => "r",
        "term" => "t",
        "question" => "q",
        "idea" => "w",
        _ => return None,
    };
    let node = matches!(kind, "note" | "folder");
    let id = field(row, if node { "node_id" } else { "entry_id" });
    if !valid_id(id) {
        return None;
    }
    let mut name = inline(field(row, if node { "path" } else { "title" }));
    if node && !field(row, "heading_path").is_empty() {
        name.push_str(" › ");
        name.push_str(&inline(field(row, "heading_path")));
    }
    let mut line = format!("{prefix}:{id} {area}{kind} {name}");
    if let Some(score) = row["score"].as_f64().filter(|v| (0.0..=1.0).contains(v)) {
        line.push_str(&format!(" [{score:.2}]"));
    }
    if let Some(count) = row["child_count"].as_u64() {
        line.push_str(&format!(" {count} children"));
    }
    if let Some(rev) = row["rev"].as_u64().filter(|v| *v > 0) {
        line.push_str(&format!(" r{rev}"));
    }
    for key in ["insight_kind", "status", "certainty", "updated_at"] {
        if let Some(s) = row[key]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "active")
        {
            line.push(' ');
            line.push_str(&inline(s));
        }
    }
    if let Some(count) = row["tokens"].as_u64() {
        line.push_str(&format!(" {count}t"));
    }
    if row["stale_refs"].as_array().is_some_and(|v| !v.is_empty()) {
        line.push_str(" [stale references, verify before use]");
    }
    if row["seen"] == true {
        line.push_str(" (seen)");
    }
    if row["in_cache"] == true {
        line.push_str(" (in cache)");
    }
    if row["text_truncated"] == true {
        line.push_str(" (truncated)");
    }
    line.push('\n');
    if let Some(s) = row["text"].as_str().or_else(|| row["l0"].as_str()) {
        line.push_str(s);
        line.push('\n');
    } else if let Some(s) = row["snippet"].as_str() {
        line.push_str("  ");
        line.push_str(&snippet(s));
        line.push('\n');
    }
    Some(line)
}

pub(super) fn present(
    text: &str,
    solution: &str,
    space: &str,
    budget: usize,
    kinds: bool,
) -> Result<String, String> {
    let v: Value =
        serde_json::from_str(crate::error::strip_tokens_line(text)).map_err(|_| OUTSIDE)?;
    let rows = v["items"].as_array().ok_or(OUTSIDE)?;
    let mut result = String::new();
    if v["degraded"] == true {
        result.push_str("> degraded: keyword search only\n");
    }
    if v["pending_count"].as_u64().unwrap_or(0) > 0 {
        result.push_str("> warning: indexing pending\n");
    }
    if v["warnings"].as_array().is_some_and(|a| !a.is_empty()) {
        result.push_str("> warning: server warning\n");
    }
    let mut incomplete = v["omitted"]["budget"].as_u64().unwrap_or(0) > 0;
    let limit = budget.saturating_mul(4);
    let mut attachment = false;
    let mut ends = vec![result.len()];
    for item in rows {
        let Some(line) = card(item, solution, space) else {
            attachment |= super::attachments::project_hit(item, solution, space).is_some();
            incomplete = true;
            continue;
        };
        if result.len() + line.len() > limit {
            incomplete = true;
            continue;
        }
        result.push_str(&line);
        ends.push(result.len());
    }
    if incomplete {
        let notice = "> warning: incomplete results\n";
        let size = ends
            .into_iter()
            .rev()
            .find(|n| n + notice.len() <= limit)
            .ok_or(OUTSIDE)?;
        result.truncate(size);
        result.push_str(notice);
        if attachment {
            let hint = if kinds {
                "Project attachment matched. Repeat this search with kinds=[\"attachment\"].\n"
            } else {
                "Project attachment matched. Repeat this search with kind=\"attachment\".\n"
            };
            if result.len() + hint.len() <= limit {
                result.push_str(hint);
            }
        }
    }
    if result.is_empty() {
        result.push_str("no matches");
    }
    if result.len() > limit {
        return Err(OUTSIDE.into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn hit() -> Value {
        json!({"agent_solution_id":"project","space":{"kind":"solution","id":"space"},
              "entry_id":"A".repeat(26),"kind":"insight","title":"Plan","tokens":711,
              "snippet":"\u{e000}service\u{e001}-1234 and **raw**_name."})
    }

    fn show(items: Vec<Value>) -> String {
        present(
            &json!({"items":items}).to_string(),
            "project",
            "space",
            512,
            true,
        )
        .unwrap()
    }

    #[test]
    fn search_keeps_identifier_and_literal_markdown() {
        let line = show(vec![hit()]);
        assert!(line.contains("service-1234 and **raw**_name."));
        assert!(line.contains("711t"));
        assert!(line.contains(&format!("i:{}", "A".repeat(26))));
        assert!(!line.contains('\u{e000}'));
        assert_eq!(snippet("\u{e000}a\u{e001}\u{e000}_b\u{e001}.md"), "a_b.md");
        assert_eq!(snippet("**x**-z\nfoo  bar"), "**x**-z foo  bar");
        assert_eq!(show(vec![]), "no matches");
    }

    #[test]
    fn project_attachments_request_an_explicit_filter_without_disclosing_content() {
        let row = json!({"kind":"attachment","space":{"kind":"solution","id":"space"},
            "agent_solution_id":"project","id":format!("a:{}", "a".repeat(32)),
            "attachment_id":"A".repeat(26),"file":"private.png","snippet":"private"});
        let full = show(vec![row.clone(), row.clone()]);
        assert_eq!(full.matches("kinds=[\"attachment\"]").count(), 1);
        assert!(!full.contains("private") && !full.contains("a:"));
        let body = json!({"items":[row]}).to_string();
        let compact = present(&body, "project", "space", 100, false).unwrap();
        assert!(compact.contains("kind=\"attachment\""));
        let warning = "> warning: incomplete results\n";
        assert_eq!(
            present(&body, "project", "space", 9, true).unwrap(),
            warning
        );
        for (field, value) in [
            ("team", json!(true)),
            ("agent_solution_id", json!("other")),
            ("space", json!({"kind":"human","id":"space"})),
            (
                "space",
                json!({"kind":"solution","id":"space","agent_solution_id":"other"}),
            ),
            ("space", json!({"kind":"solution","id":"other"})),
            ("id", json!("untrusted")),
            ("attachment_id", json!("invalid")),
        ] {
            let mut bad = row.clone();
            bad[field] = value;
            assert_eq!(show(vec![bad]), warning);
        }
    }

    #[test]
    fn search_does_not_render_filtered_or_private_data() {
        for (key, value) in [
            ("team", json!(true)),
            ("agent_solution_id", json!("other")),
            ("space", json!({"kind":"human"})),
            ("space", json!({"kind":"solution","id":"other"})),
            ("entry_id", json!("invalid")),
            ("kind", json!("report")),
        ] {
            let mut foreign = hit();
            foreign[key] = value;
            let out = show(vec![foreign]);
            assert_eq!(out, "> warning: incomplete results\n");
        }
        let mut stale = hit();
        stale["kind"] = json!("cache");
        stale["state"] = json!("stale");
        stale["text"] = json!("obsolete");
        let s = show(vec![stale]);
        assert!(s.contains("stale") && !s.contains("obsolete"));
    }

    #[test]
    fn search_preserves_revisions_status_and_warnings_and_fits() {
        let mut note = hit();
        note["kind"] = json!("note");
        note["node_id"] = json!("B".repeat(26));
        note["rev"] = json!(7);
        note["path"] = json!("status.md");
        note["stale_refs"] = json!(["changed"]);
        let s = show(vec![note]);
        assert!(s.contains("status.md r7") && s.contains("stale references"));
        let v = json!({"items":[hit(),hit()],"degraded":true,"warnings":["private warning"],"pending_count":1});
        let out = present(&v.to_string(), "project", "space", 51, true).unwrap();
        assert!(out.len() <= 204 && out.contains("degraded") && out.contains("incomplete"));
        assert!(out.contains("indexing pending") && !out.contains("private warning"));
        assert!(present(&v.to_string(), "project", "space", 2, true).is_err());
    }
}
