//! Read-only replay. A path from the journal never authorizes reading a file.
use super::{MAX_CHANGES, Roots, StoreSecrets, edited_file, reply, settings};
use axum::response::Response;
use serde_json::{Value, json};
use std::path::Path;
use za_protocol::{Actor, EffectClass, EffectKey, Event, EventKind, SCHEMA_V};
use za_store::ProjectStore;

fn valid(event: &Event, actor: Actor) -> bool {
    event.schema_v == SCHEMA_V && !event.tainted && event.actor == actor
}

pub(super) async fn show(
    store: ProjectStore,
    home: &Path,
    project: &Path,
    seq: u64,
    token: Option<za_memory::Token>,
) -> Option<Response> {
    let events = store.recent_file_changes(MAX_CHANGES).await.ok()?;
    let run = events.iter().find(|e| e.seq.0 == seq)?.run_id;
    let roots = crate::home::with_user_home(Roots::canonical(project, home).ok()?).ok()?;
    let (cfg, _, _) = settings::base(home)?;
    let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
    let masker = secrets.masker();
    let steps: Vec<_> = events
        .iter()
        .rev()
        .filter(|e| e.run_id == run && valid(e, Actor::Tool))
        .filter_map(|e| {
            Some((
                e,
                edited_file(&roots, &masker, e.payload["path"].as_str()?)?,
            ))
        })
        .collect();
    let i = steps.iter().position(|(e, _)| e.seq.0 == seq)?;
    let (event, name) = &steps[i];
    let detail = detail(&store, event, &secrets).await;
    Some(reply(json!({
        "name":name, "index":i+1, "count":steps.len(), "limited":events.len()==MAX_CHANGES,
        "prev":i.checked_sub(1).map(|p|steps[p].0.seq.0),
        "next":steps.get(i+1).map(|(e,_)|e.seq.0),
        "detail":detail
    })))
}

// A call id is model-controlled and may repeat. Verify both journal boundaries,
// the effect key and the postcondition before using the tool's saved diff.
async fn detail(store: &ProjectStore, event: &Event, secrets: &StoreSecrets) -> Option<Value> {
    let run = event.run_id;
    let call = event.payload["call_id"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    let finished = store
        .recent_by_kind(run, EventKind::ToolFinished, MAX_CHANGES)
        .await
        .ok()?
        .into_iter()
        .rev()
        .find(|e| e.seq > event.seq && e.payload["call_id"] == call)?;
    if !valid(&finished, Actor::Tool)
        || finished.payload["is_error"] != false
        || finished.payload["tainted"] == true
    {
        return None;
    }
    let tool = match finished.payload["name"].as_str()? {
        "edit" => "edit",
        "multi_edit" => "multi_edit",
        _ => return None,
    };
    let key = EffectKey(finished.payload["effect_key"].as_str()?.to_owned());
    let row = store
        .verified_effect(run, &key, tool, event.seq)
        .await
        .ok()??;
    if row.class != EffectClass::Idempotent || row.receipt_seq? <= finished.seq {
        return None;
    }
    let cp = store
        .recent_by_kind(run, EventKind::CheckpointCreated, MAX_CHANGES)
        .await
        .ok()?
        .into_iter()
        .find(|e| e.seq < event.seq && e.payload["call_id"] == call)?;
    if !valid(&cp, Actor::Runtime)
        || cp.seq <= row.intent_seq
        || !matches!(cp.payload["kind"].as_str(), Some("files" | "git"))
        || !cp.payload["secret_skipped"].is_null()
    {
        return None;
    }
    let receipt = row.result?;
    let value = &receipt["value"];
    if receipt["outcome"] != "ok"
        || value["is_error"] != false
        || value["private"] == true
        || value["external"] == true
    {
        return None;
    }
    let [post] = value["post"].as_array()?.as_slice() else {
        return None;
    };
    if post["kind"] != "file_hash"
        || post["path"] != event.payload["path"]
        || post["blake3"] != event.payload["blake3"].as_str()?
    {
        return None;
    }
    let content = value["content"].as_str()?;
    if secrets.checkpoint_filter().matches(content.as_bytes())
        || secrets.masker().mask(content) != content
    {
        return None;
    }
    let (added, removed, diff, truncated) = excerpt(content)?;
    Some(json!({"tool":tool,"added":added,"removed":removed,"diff":diff,"truncated":truncated}))
}

// Only expose unified diff hunks from edit::render_output. The header may
// contain an absolute path, and optional match notes are not file contents.
fn excerpt(content: &str) -> Option<(u32, u32, String, bool)> {
    let mut lines = content.lines();
    let header = lines.next()?;
    let (added, tail) = header.rsplit_once(": +")?.1.split_once(" -")?;
    let removed = tail.split_once(" lines, blake3 ")?.0;
    let mut diff = String::new();
    let mut truncated = false;
    for (i, line) in lines
        .skip_while(|line| !line.starts_with("@@ -"))
        .enumerate()
    {
        if i >= 60 || diff.len() + line.len() + 1 > 8192 {
            truncated = true;
            break;
        }
        if !(line.starts_with("@@ -") || line.starts_with(['+', '-', ' '])) {
            return None;
        }
        diff.push_str(line);
        diff.push('\n');
    }
    if diff.is_empty() {
        return None;
    }
    Some((added.parse().ok()?, removed.parse().ok()?, diff, truncated))
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn short_hunks_only() {
        let header = "edited /private/data: +80 -1 lines, blake3 abc->def\nmatch note\n";
        let text = format!("{header}@@ -1 +1,80 @@\n-old\n{}", "+new\n".repeat(80));
        let (added, removed, diff, short) = excerpt(&text).unwrap();
        assert_eq!(
            (added, removed, diff.lines().count(), short),
            (80, 1, 60, true)
        );
        assert!(diff.starts_with("@@ -1 +1,80 @@\n-old\n+new\n"));
        assert!(excerpt(header).is_none());
        assert!(excerpt(&format!("{header}@@ -1 +1 @@\nmetadata\n")).is_none());
        let long = format!("{header}@@ -1 +1 @@\n-old\n+{}\n", "я".repeat(5000));
        let (_, _, diff, short) = excerpt(&long).unwrap();
        assert!(short && diff.ends_with("-old\n"));
    }
}
