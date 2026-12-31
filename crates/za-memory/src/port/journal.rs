//! One immutable record per observed model request. The controller's WAL
//! remains authoritative for execution, including a crash before this projection.
use super::ZamMemory;
use crate::{
    Ctx, Method,
    session::{AGENT, AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding},
    session_id,
};
use serde_json::{Value, json};
use std::time::Duration;
use za_core::{
    memory::JournalTurn,
    text::{Clean, clean_invisible},
};
use za_protocol::{Event, EventKind, RunId};

pub(super) fn scope(value: &str) -> Option<String> {
    let hash = value.strip_prefix("full:")?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("history:{hash}"))
}

fn step(event: &Event, usage: &Value, turn: JournalTurn, mask: &za_secrets::SecretMasker) -> Value {
    let clean = |s: &str| {
        let (s, _) = clean_invisible(s, Clean::Untrusted);
        mask.mask(&s).into_owned()
    };
    let calls=turn.calls.into_iter().map(|(name,summary,failed)|{
        let result=clean(&summary);
        json!({"name":clean(&name),"args":"","result_head":result,"result_tail":"","result_len":result.len(),"result_sha16":"","is_error":failed})
    }).collect::<Vec<_>>();
    let tokens = |k: &str| usage["usage"][k].as_u64().unwrap_or_default();
    let input = tokens("input");
    let cached = tokens("cached").min(input);
    let mut partial = turn.partial;
    let mut field = |raw: Option<String>| {
        raw.map(|s| {
            let mut v = clean(&s);
            if v.len() > 32768 {
                partial = true;
                v.truncate(v.floor_char_boundary(32736));
                v.push_str(" [see local journal]");
            }
            v
        })
    };
    let prompt = field(turn.prompt);
    let answer = field(turn.answer);
    json!({"seq":event.seq.0,"step_id":event.id.0.simple().to_string(),"agent":AGENT,
        "turn_key":turn.root.to_string(),"class":"main","mode":"normal",
        "started_at":event.ts.to_string(),"ms":usage["duration_ms"].as_u64().unwrap_or_default(),
        "status":200,"partial":partial,"history_reset":false,"prompt":prompt,"answer":answer,"calls":calls,
        "usage":{"input_fresh":input-cached,"cache_read":cached,"output":tokens("output"),"reasoning":tokens("reasoning")},"quota":{}})
}

impl ZamMemory {
    pub(super) async fn queue_turn(&self, turn: JournalTurn) {
        let Some(queue) = scope(&turn.scope) else {
            return;
        };
        let binding = turn.scope.clone();
        let run = turn.run;
        let sid = session_id(&self.parts.binding.project_id, run);
        if !self.note_permissions().0
            || !self.link.has("memory_proxy")
            || !matches!(self.access(), Some((_, true)))
            || self.state().guarded_session.as_deref() != Some(&sid)
        {
            return;
        }
        let Some(store) = &self.parts.store else {
            return;
        };
        let Ok(Some(req)) = store.latest_event(run, EventKind::ModelRequest).await else {
            return;
        };
        let Ok(Some(usage)) = store.latest_event(run, EventKind::ModelUsage).await else {
            return;
        };
        if usage.payload["effect_key"] != req.payload["effect_key"] || usage.seq <= req.seq {
            return;
        }
        let key = format!("history:{}", req.id.0.simple());
        let record = step(&req, &usage.payload, turn, &self.parts.masker.current());
        let bytes = serde_json::to_vec(&(run, record)).expect("journal JSON");
        if store.outbox_put(queue, key, bytes).await.is_err() {
            tracing::warn!(%run,"Cannot enqueue the session step. The local execution journal is retained");
            return;
        }
        // Never block the execution loop on an unreachable memory server.
        let _ = tokio::time::timeout(Duration::from_millis(300), self.drain_turns(&binding)).await;
    }

    /// Called only with the revalidated full-memory scope of this project.
    pub async fn drain_turns(&self, binding: &str) {
        let Some(queue) = scope(binding) else { return };
        let Some(store) = &self.parts.store else {
            return;
        };
        if !matches!(self.access(), Some((_, true)))
            || !self.link.has("memory_proxy")
            || !self.ensure_hooks().await
            || !self.note_permissions().0
        {
            return;
        }
        let b = &self.parts.binding;
        while let Ok(Some(row)) = store.outbox_first(queue.clone()).await {
            let Ok((run, record)) = serde_json::from_slice::<(RunId, Value)>(&row.request) else {
                return;
            };
            let Some(key) = record["step_id"].as_str() else {
                return;
            };
            if format!("history:{key}") != row.key || record["agent"] != AGENT {
                return;
            }
            let sid = session_id(&b.project_id, run);
            let path = format!("{SESSIONS_PATH}/{sid}");
            let cx = Ctx {
                session: None,
                solution: b.solution.as_deref(),
                area: b.area.as_deref(),
            };
            let session = match self
                .parts
                .client
                .probe_json(&path, &cx, SESSION_LIMIT, true)
                .await
            {
                Ok(s) => Some(s),
                Err(e) if e.kind == crate::error::ErrorKind::NotFound => None,
                Err(_) => return,
            };
            if !session
                .as_ref()
                .is_some_and(|s| matches_binding(s, &sid, b) && s["agent_type"] == AGENT_TYPE_TOP)
            {
                // A deleted or reassigned session is not a transient failure.
                // Never recreate it, never stall unrelated work behind it.
                if !matches!(
                    store
                        .outbox_mark(
                            row.id,
                            "failed",
                            Some("session unavailable or changed".into()),
                            None
                        )
                        .await,
                    Ok(true)
                ) {
                    return;
                }
                continue;
            }
            let body = json!({"agent":AGENT,"solution":b.solution,"steps":[record]});
            if !self.note_permissions().0 || !matches!(self.access(), Some((_, true))) {
                return;
            }
            let reply = self
                .parts
                .client
                .send_json(
                    Method::POST,
                    &format!("{path}/steps"),
                    &body,
                    &cx,
                    None,
                    None,
                    SESSION_LIMIT,
                )
                .await;
            let Ok((200, v)) = reply else { return };
            if !(v["renumbered"] == 0
                && ((v["accepted"] == 1 && v["duplicates"] == 0)
                    || (v["accepted"] == 0 && v["duplicates"] == 1)))
            {
                return;
            }
            if !matches!(
                store.outbox_mark(row.id, "sent", None, None).await,
                Ok(true)
            ) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unrelated_work_is_not_part_of_a_new_conversation() {
        let text = "### Задачи\nkeep\n### Прошлая работа (за 24 ч)\nmiss\n### Правила\nkeep\n";
        assert_eq!(
            super::super::without_other_sessions(text).as_deref(),
            Some("### Задачи\nkeep\n### Правила\nkeep\n")
        );
        assert_eq!(
            super::super::without_other_sessions("### Previous work\nmiss"),
            Some(String::new())
        );
        assert!(super::super::without_other_sessions("### Rules\nkeep").is_none());
    }
    #[test]
    fn scopes_never_mix() {
        let id = "c".repeat(64);
        assert!(super::scope(&format!("full:{id}")).is_some());
        for v in ["read:", "full:offline:", "hints:", ""] {
            assert!(super::scope(&format!("{v}{id}")).is_none());
        }
    }
}
