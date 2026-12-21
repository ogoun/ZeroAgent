//! ZAM .41 returns the task body in MCP Markdown. A full single-task read
//! can also show the next step from the scoped, masked entry fetched by target().
use crate::fit::approx_tokens;
use serde_json::Value;

pub(super) struct Step {
    id: String,
    rev: u64,
    status: String,
    next: String,
}

impl Step {
    pub(super) fn from_entry(id: &str, rev: u64, entry: &Value) -> Option<Self> {
        let status = entry["status"].as_str()?;
        if !matches!(status, "open" | "in_progress" | "blocked") {
            return None;
        }
        let next = entry["data"]["next_step"].as_str()?.trim();
        if next.is_empty() || next.len() > 4096 {
            return None;
        }
        Some(Self {
            id: id.into(),
            rev,
            status: status.into(),
            next: next.into(),
        })
    }

    pub(super) fn append(self, text: &mut String, budget: u64) {
        let Some((head, body)) = text.split_once('\n') else {
            return;
        };
        let Some((title, meta)) = head.rsplit_once("  ") else {
            return;
        };
        if !title.starts_with(&format!("### {} task ", self.id))
            || !meta.starts_with(&format!("{} · rev{} · ~", self.status, self.rev))
            || !meta.ends_with(" tok")
            || body.contains(&self.next)
        {
            return;
        }
        let Some((content, footer)) = text.trim_end().rsplit_once("\n~") else {
            return;
        };
        let Some(tokens) = footer
            .strip_suffix(" tok")
            .and_then(|v| v.parse::<u32>().ok())
        else {
            return;
        };
        // One quoted value. Embedded newlines cannot create new task headers.
        let line = format!("next_step: {}\n", Value::String(self.next));
        let cost = approx_tokens(&line);
        if u64::from(tokens.max(approx_tokens(content))) + u64::from(cost) > budget {
            return;
        }
        let Some((_, rest)) = content.split_once('\n') else {
            return;
        };
        *text = format!(
            "{head}\n{line}{rest}\n~{} tok\n",
            tokens.saturating_add(cost)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEXT: &str = "### k:ABC task «Example»  open · rev1 · ~3 tok\nbody\n\n~20 tok\n";

    fn read(original: &str, step: &str, budget: u64) -> String {
        let mut result = original.to_string();
        let entry = json!({"status":"open", "data":{"next_step":step}});
        if let Some(extra) = Step::from_entry("k:ABC", 1, &entry) {
            extra.append(&mut result, budget);
        }
        result
    }

    #[test]
    fn exact_revision_within_budget_only() {
        let step = "check Cargo.lock";
        let result = read(TEXT, step, 100);
        assert!(result.contains("next_step: \"check Cargo.lock\"\nbody"));
        assert!(result.ends_with("~28 tok\n"));
        assert_eq!(read(TEXT, step, 27), TEXT);
        assert_eq!(read(TEXT, "body", 100), TEXT);
        assert_eq!(read(TEXT, "  ", 100), TEXT);
        assert_eq!(read(TEXT, &"x".repeat(4097), 4000), TEXT);
        assert!(
            Step::from_entry(
                "k:ABC",
                1,
                &json!({"status":"done","data":{"next_step":step}})
            )
            .is_none()
        );
    }

    #[test]
    fn changed_or_partial_response_does_not_mix_versions() {
        for s in [
            TEXT.replace("rev1", "rev10"),
            TEXT.replace("open", "blocked"),
            TEXT.replace("k:ABC", "k:ABCD"),
            TEXT.replace(" · ~", " · focus · ~"),
            TEXT.replace("3 tok", "3 tok · already shown"),
            TEXT.replace("20 tok", "?"),
            format!("untrusted\n{TEXT}"),
            "not modified".into(),
        ] {
            assert_eq!(read(&s, "expected", 200), s);
        }
        let s = read(TEXT, "next\n### k:XYZ task «not a header»", 200);
        assert!(s.contains("next\\n###"));
    }
}
