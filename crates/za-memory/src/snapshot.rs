//! Bound, masked snapshots. Never reopen paths supplied by tools or by the model.
use crate::{
    Ctx, GatewayParts, Method, WriteCx, WriteGateway, WriteOp, WriteOutcome, ZamMemory,
    session::{SESSION_LIMIT, SESSIONS_PATH},
    session_id,
};
use serde_json::{Value, json};
use std::sync::Arc;
use za_core::memory::{NoteOutcome, SessionNote};
use za_protocol::{EffectKey, RunId};
use za_secrets::SecretMasker;

fn body(note: &SessionNote, mask: &SecretMasker) -> Value {
    let clean = |s: &str, n: usize| mask.mask(s).chars().take(n).collect::<String>();
    let summary = note.summary.as_ref().map(|s| {
        let s = mask.mask(s);
        s[s.ceil_char_boundary(s.len().saturating_sub(8192))..].to_string()
    });
    let prompts: Vec<_> = note
        .prompts
        .iter()
        .rev()
        .take(5)
        .rev()
        .map(|s| clean(s, 500))
        .collect();
    let files: Vec<_> = note
        .files
        .iter()
        .rev()
        .take(20)
        .rev()
        .filter(|s| safe(s))
        .map(|s| clean(s, 512))
        .collect();
    let commands: Vec<_> = note
        .commands
        .iter()
        .rev()
        .take(10)
        .rev()
        .map(|c| json!({"cmd":clean(&c.cmd,200),"failed":c.failed}))
        .collect();
    let mut v = json!({"taken_at":note.taken_at.map(|t|t.to_string()),"agent":"zero-agent","trigger":note.trigger,
        "status":note.status,"skipped":0,"data":{"prompts":prompts,"commands":commands,"files":files,"compact_summary":summary}});
    while v.to_string().len() > 16384 {
        let d = &mut v["data"];
        if let Some(a) = ["files", "commands", "prompts"]
            .into_iter()
            .find(|k| d[*k].as_array().is_some_and(|a| a.len() > 1))
        {
            d[a].as_array_mut().unwrap().remove(0);
        } else if let Some(s) = d["compact_summary"].as_str().filter(|s| !s.is_empty()) {
            d["compact_summary"] = json!(&s[s.ceil_char_boundary(s.len() / 2 + 1)..]);
        } else {
            break;
        }
    }
    v
}

pub(crate) fn safe(s: &str) -> bool {
    !s.contains([':', '\\'])
        && !s.chars().any(char::is_control)
        && s.split('/').all(|c| !matches!(c, "" | "." | ".."))
}

fn context<'a>(m: &'a ZamMemory, sid: &'a str) -> Ctx<'a> {
    let b = &m.parts().binding;
    Ctx {
        session: Some(sid),
        solution: b.solution.as_deref(),
        area: b.area.as_deref(),
    }
}

pub(crate) async fn send(m: &ZamMemory, run: RunId, note: SessionNote) -> NoteOutcome {
    let mut out = NoteOutcome::default();
    let Some((space, true)) = m.access() else {
        return out;
    };
    if note.trigger == za_protocol::snapshot_trigger::CATCH_UP && !m.ensure_hooks().await {
        return out;
    }
    let (journal, step_allowed) = m.note_permissions();
    if !journal && (!step_allowed || note.task_step.is_none()) {
        return out;
    }
    let p = m.parts();
    let sid = session_id(&p.binding.project_id, run);
    let cx = context(m, &sid);
    if !m.link().available().await {
        return out;
    }
    if journal && m.link().has("snapshot") && note.taken_at.is_some() {
        let path = format!("{SESSIONS_PATH}/{sid}/snapshot");
        let v = body(&note, &p.masker.current());
        let put = || {
            p.client
                .send_json(Method::PUT, &path, &v, &cx, None, None, SESSION_LIMIT)
        };
        let mut r = put().await;
        if note.trigger != za_protocol::snapshot_trigger::CATCH_UP
            && r.as_ref()
                .is_err_and(|e| e.kind == crate::ErrorKind::NotFound)
            && crate::session::register(&p.client, &sid, &p.binding, &cx)
                .await
                .is_ok()
        {
            r = put().await;
        }
        if let Ok((_, reply)) = r {
            out.sent = true;
            if reply["warnings"]
                .as_array()
                .is_some_and(|a| a.iter().any(|w| w == "stale_ignored"))
            {
                out.warnings.push("stale_ignored".into());
            }
        } else {
            out.warnings.push("snapshot_failed".into());
        }
    }
    if step_allowed && let Some(step) = note.task_step {
        match checkpoint(m, run, &sid, &space, &step).await {
            Ok(Some(rev)) => {
                out.revisions.insert(step.task.clone(), rev);
                out.patched.push(step.task);
            }
            Ok(None) => {}
            Err(reason) => out.warnings.push(reason.into()),
        }
    }
    out
}

fn eligible(v: &Value, id: &str, space: &str, sid: &str, rev: u64, now: jiff::Timestamp) -> bool {
    let claim = &v["data"]["claimed_by"];
    v["id"] == id
        && v["space_id"] == space
        && v["kind"] == "task"
        && v["status"] == "in_progress"
        && v["rev"].as_u64() == Some(rev)
        && claim["session"] == sid
        && claim["until"]
            .as_str()
            .and_then(|s| s.parse::<jiff::Timestamp>().ok())
            .is_some_and(|until| until > now)
}

fn direct_gateway(m: &ZamMemory) -> WriteGateway {
    let p = m.parts();
    WriteGateway::new(GatewayParts {
        link: m.link(),
        binding: p.binding.clone(),
        masker: p.masker.clone(),
        queue: Arc::new(crate::gateway::DirectQueue::new(m.link())),
        store: p.store.clone(),
    })
}

pub(crate) async fn sync_work(m: &ZamMemory, card: za_core::memory::WorkTask) -> NoteOutcome {
    let mut out = NoteOutcome::default();
    let Some((_, true)) = m.access() else {
        return out;
    };
    if m.parts().binding.solution.is_none() || m.note_permissions() != (true, true) {
        return out;
    }
    match write_work(m, card).await {
        Ok((id, rev)) => {
            out.revisions.insert(id, rev);
            out.sent = true;
        }
        Err(reason) => out.warnings.push(reason.into()),
    }
    out
}

async fn write_work(
    m: &ZamMemory,
    card: za_core::memory::WorkTask,
) -> Result<(String, u64), &'static str> {
    if !m.link().available().await {
        return Err("task_unavailable");
    }
    let p = m.parts();
    let run = card.run;
    let sid = session_id(&p.binding.project_id, run);
    let gateway = direct_gateway(m);
    let mut cx = WriteCx {
        run,
        session: sid.clone(),
        key: EffectKey(format!("za-work-{run}")),
        untrusted: true,
        origins: Vec::new(),
        area: p.binding.area.clone(),
        deadline: Some(std::time::Instant::now() + SESSION_LIMIT),
        scope_global: false,
    };
    let mask = p.masker.current();
    let title = mask
        .mask(&card.title)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(144)
        .collect::<String>();
    let next = mask
        .mask(card.next.trim())
        .chars()
        .take(500)
        .collect::<String>();
    if title.is_empty() || !matches!(card.status, "in_progress" | "blocked" | "done") {
        return Err("task_invalid");
    }
    let (reference, rev) = if let Some(current) = card.current {
        current
    } else {
        // Stable key and payload across a crash between creation and checkpoint.
        // Never adopt a revision somebody else has edited on the server.
        let op = WriteOp::Log(
            json!({"kind":"task","title":title,"body":format!("ZeroAgent · s:{sid}"),"data":{}}),
        );
        match gateway.write(op, &cx).await {
            Ok(
                WriteOutcome::Written {
                    reference, rev: 1, ..
                }
                | WriteOutcome::Unchanged { reference, .. },
            ) => (reference, 1),
            _ => return Err("task_create_failed"),
        }
    };
    let id = reference
        .strip_prefix("k:")
        .filter(|s| s.len() == 26 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("task_invalid")?;
    let rev = i64::try_from(rev)
        .ok()
        .filter(|v| *v > 0)
        .ok_or("task_invalid")?;
    cx.key = EffectKey(format!("za-work-{run}-{id}-{rev}"));
    let op = WriteOp::Patch {
        id: id.to_owned(),
        rev,
        body: json!({"next_step":next,"status":card.status}),
    };
    match gateway.write(op, &cx).await {
        Ok(WriteOutcome::Written {
            reference: target,
            rev: new,
            ..
        }) if target == reference && new == rev.saturating_add(1) => Ok((reference, new as u64)),
        // An intermediary may lose the response after a committed PATCH.
        // Confirm only this exact step within the original time budget. Never
        // advance If-Match, replay the change or adopt another session's card.
        Err(e)
            if matches!(
                e.kind,
                crate::ErrorKind::Server
                    | crate::ErrorKind::Interrupted
                    | crate::ErrorKind::Timeout
            ) =>
        {
            let Some(limit) = cx
                .deadline
                .and_then(|d| d.checked_duration_since(std::time::Instant::now()))
            else {
                return Err("task_update_failed");
            };
            let v = p
                .client
                .get_json(&format!("/api/v1/entries/{id}"), &context(m, &sid), limit)
                .await
                .map_err(|_| "task_update_failed")?;
            let v = v.get("entry").unwrap_or(&v);
            let Some((space, true)) = m.access() else {
                return Err("task_invalid");
            };
            let expected = rev as u64 + 1;
            if v["id"] == id
                && v["space_id"] == space
                && v["body"] == format!("ZeroAgent · s:{sid}")
                && v["title"] == title
                && confirmed_step(v, &sid, expected, card.status, &next)
            {
                Ok((reference, expected))
            } else {
                Err("task_update_failed")
            }
        }
        _ => Err("task_update_failed"),
    }
}

fn confirmed_step(v: &Value, sid: &str, rev: u64, status: &str, next: &str) -> bool {
    v["kind"] == "task"
        && v["rev"].as_u64() == Some(rev)
        && v["deleted_at"].is_null()
        && v["status"] == status
        && (v["data"]["next_step"] == next
            || (status == "done" && next.is_empty() && v["data"]["next_step"].is_null()))
        && (status != "in_progress" || v["data"]["claimed_by"]["session"] == sid)
}

async fn checkpoint(
    m: &ZamMemory,
    run: RunId,
    sid: &str,
    space: &str,
    step: &za_core::memory::TaskStep,
) -> Result<Option<u64>, &'static str> {
    let p = m.parts();
    let id = step
        .task
        .strip_prefix("k:")
        .filter(|s| s.len() == 26 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or("task_invalid")?;
    let rev = i64::try_from(step.rev)
        .ok()
        .filter(|v| *v > 0)
        .ok_or("task_invalid")?;
    let mask = p.masker.current();
    let next = mask.mask(step.next.trim());
    if next.is_empty() || next.len() > 4096 {
        return Err("task_invalid");
    }
    let deadline = std::time::Instant::now() + SESSION_LIMIT;
    let v = p
        .client
        .get_json(
            &format!("/api/v1/entries/{id}"),
            &context(m, sid),
            SESSION_LIMIT,
        )
        .await
        .map_err(|_| "task_unavailable")?;
    let v = v.get("entry").unwrap_or(&v);
    // GET проверяет право и версию. В If-Match всегда идёт ревизия из работы
    // агента, чтобы сводка не затёрла более свежий шаг.
    if !eligible(v, id, space, sid, step.rev, jiff::Timestamp::now()) {
        return Err("task_changed");
    }
    if v["data"]["next_step"].as_str() == Some(next.as_ref()) {
        return Ok(None);
    }
    let gateway = direct_gateway(m);
    let w = WriteCx {
        run,
        session: sid.to_owned(),
        key: EffectKey(format!("za-{run}-{id}-{rev}")),
        untrusted: true,
        origins: Vec::new(),
        area: p.binding.area.clone(),
        deadline: Some(deadline),
        scope_global: false,
    };
    let op = WriteOp::Patch {
        id: id.to_owned(),
        rev,
        body: json!({"next_step":next}),
    };
    match gateway.write(op, &w).await {
        Ok(WriteOutcome::Written { rev: new, .. }) if new == rev.saturating_add(1) => {
            Ok(Some(new as u64))
        }
        _ => Err("task_update_failed"),
    }
}

pub(crate) async fn changed(m: &ZamMemory, run: RunId, paths: Vec<(String, String)>) -> bool {
    if !matches!(m.access(), Some((_, true))) || paths.is_empty() || !m.link().available().await {
        return false;
    }
    let p = m.parts();
    let sid = session_id(&p.binding.project_id, run);
    let mask = p.masker.current();
    let expected = paths.len();
    let files: Vec<_> = paths
        .into_iter()
        .filter(|(s, h)| {
            safe(s)
                && mask.mask(s) == *s
                && h.len() == 64
                && h.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|(path, hash)| json!({"path":path,"hash":hash}))
        .collect();
    if files.is_empty() {
        return false;
    }
    let complete = files.len() == expected;
    let result = p
        .client
        .send_json(
            Method::POST,
            "/api/v1/files/changed",
            &json!({"solution":p.binding.solution,"files":files}),
            &context(m, &sid),
            None,
            None,
            SESSION_LIMIT,
        )
        .await;
    complete && matches!(result, Ok((_, v)) if v["stale"].is_u64())
}

pub(crate) async fn end(m: &ZamMemory, run: RunId, ended: bool) -> bool {
    if !ended || !matches!(m.access(), Some((_, true))) || !m.link().available().await {
        return false;
    }
    let p = m.parts();
    let sid = session_id(&p.binding.project_id, run);
    p.client
        .send_json(
            Method::PATCH,
            &format!("{SESSIONS_PATH}/{sid}"),
            &json!({"ended":true}),
            &context(m, &sid),
            None,
            None,
            SESSION_LIMIT,
        )
        .await
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_requires_current_lease_and_known_revision() {
        let now = "2026-12-17T19:00:00Z".parse().unwrap();
        let v = json!({"id":"k","kind":"task","status":"in_progress","space_id":"p","rev":4,
                     "data":{"claimed_by":{"session":"s","until":"2026-12-17T19:01:00Z"}}});
        assert!(eligible(&v, "k", "p", "s", 4, now));
        assert!(!eligible(&v, "k", "p", "s", 3, now));
        assert!(!eligible(
            &v,
            "k",
            "p",
            "s",
            4,
            "2026-12-17T19:01:00Z".parse().unwrap()
        ));
        for pointer in [
            "/id",
            "/space_id",
            "/kind",
            "/status",
            "/data/claimed_by/session",
            "/data/claimed_by/until",
        ] {
            let mut other = v.clone();
            *other.pointer_mut(pointer).unwrap() = json!("other");
            assert!(!eligible(&other, "k", "p", "s", 4, now), "{pointer}");
        }
    }
    #[test]
    fn lost_reply_needs_the_exact_receipt() {
        let v = json!({"kind":"task","rev":2,"status":"in_progress",
            "data":{"next_step":"inspect","claimed_by":{"session":"ours"}}});
        assert!(confirmed_step(&v, "ours", 2, "in_progress", "inspect"));
        assert!(!confirmed_step(&v, "other", 2, "in_progress", "inspect"));
        assert!(!confirmed_step(&v, "ours", 1, "in_progress", "inspect"));
        assert!(!confirmed_step(&v, "ours", 2, "in_progress", "changed"));
        assert!(!confirmed_step(&v, "ours", 2, "blocked", "inspect"));
        let done = json!({"kind":"task","rev":3,"status":"done","data":{}});
        assert!(confirmed_step(&done, "ours", 3, "done", ""));
    }

    #[test]
    fn limited_masked_and_relative() {
        let key = ["example", "private", "value"].join("-");
        let mask = SecretMasker::new(vec![("test".into(), key.clone())]);
        let mut n = SessionNote {
            trigger: "stop",
            status: "partial",
            summary: Some("x".repeat(22000)),
            prompts: vec!["p".repeat(900); 7],
            files: vec!["src/a.rs".into(); 30],
            commands: vec![
                za_core::memory::CommandNote {
                    cmd: key.clone(),
                    failed: true
                };
                15
            ],
            task_step: None,
            taken_at: None,
        };
        let v = body(&n, &mask);
        assert!(v.to_string().len() <= 16384 && !v.to_string().contains(&key));
        assert_eq!(v["data"]["commands"].as_array().unwrap().len(), 10);
        assert_eq!(v["data"]["files"].as_array().unwrap().len(), 20);
        assert_eq!(v["data"]["prompts"].as_array().unwrap().len(), 5);
        n.summary = Some("\n".repeat(50000));
        n.prompts = vec!["🙂".repeat(501); 6];
        assert!(body(&n, &mask).to_string().len() <= 16384);
        for bad in ["../y", "/etc/x", "C:/other", "a//b", "a/../b"] {
            assert!(!safe(bad));
        }
    }
}
