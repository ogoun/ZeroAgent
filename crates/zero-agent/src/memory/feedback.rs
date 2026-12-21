//! Оценку выдаёт пользователь после успешной работы. Список строится только по
//! локальным квитанциям. Содержимое записей и текст диалога в оценку не входят.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde_json::json;
use za_agent::{SNAPSHOT_V, Snapshot};
use za_memory::feedback::{Rating, entry_id};
use za_protocol::{Actor, Event, EventKind, RunId, RunRole, RunStatus, SCHEMA_V};
use za_store::{AuditNew, ProjectStore, StoreError};

use super::recall::prepare_port;
use super::step::same_grant;
use super::{MemoryMode, command_memory};
use crate::config::load_config;
use crate::journal::open_read_only_async;
use crate::run::{RunError, canonical_project, existing_journal, open_existing, verify_head};
use crate::trust::trust_check;

const UNAVAILABLE: RunError =
    RunError::Recall("нужен успешный запуск с /memory full и действующим доверием");
const CHANGED: RunError =
    RunError::Recall("доступ, сессия или прочитанная версия записи не подтверждены");
const USAGE: RunError =
    RunError::Recall("для оценки укажите запуск, ссылку на запись и useful или useless");
const PENDING: &str = "memory.feedback.intent";
const SENT: &str = "memory.feedback.confirmed";

fn receipt(event: &Event) -> Option<BTreeMap<String, u64>> {
    let v = &event.payload;
    if event.kind != EventKind::MemoryTool
        || event.actor != Actor::Tool
        || event.tainted
        || event.schema_v != SCHEMA_V
        || !matches!(v["tool"].as_str(), Some("memory" | "memory_read"))
        || v["op"] != "read"
        || v["write"] != false
        || v["outcome"] != "read"
        || !v["warnings"].as_array().is_some_and(Vec::is_empty)
    {
        return None;
    }
    let entries: BTreeMap<String, u64> =
        serde_json::from_value(v.get("read_revs")?.clone()).ok()?;
    (entries.len() <= 20 && entries.iter().all(|(k, r)| entry_id(k).is_some() && *r > 0))
        .then_some(entries)
}

async fn reads(store: &ProjectStore, run: RunId) -> Result<BTreeMap<String, u64>, RunError> {
    let last = store
        .recent_by_kind(run, EventKind::TurnFinished, 1)
        .await?
        .pop()
        .filter(|e| {
            e.actor == Actor::Runtime
                && !e.tainted
                && e.schema_v == SCHEMA_V
                && e.payload["outcome"] == "answer"
        })
        .ok_or(UNAVAILABLE)?;
    let mut list = BTreeMap::new();
    for event in store
        .recent_by_kind(run, EventKind::MemoryTool, 256)
        .await?
    {
        if event.seq < last.seq
            && let Some(entries) = receipt(&event)
        {
            for (reference, rev) in entries {
                list.entry(reference).or_insert(rev);
            }
        }
    }
    Ok(list)
}

fn audit(run: RunId, action: &str, reference: &str, rev: u64, rating: Rating) -> AuditNew {
    AuditNew {
        actor: "user".into(),
        action: action.into(),
        target: run.to_string(),
        payload: json!({"reference":reference,"rev":rev,"rating":rating.value()}),
    }
}

pub async fn feedback(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
    choice: Option<(&str, &str)>,
) -> Result<String, RunError> {
    if choice.is_some() && run.is_none() {
        return Err(USAGE);
    }
    let project = canonical_project(project)?;
    let dir = existing_journal(home, &project)?;
    let store = open_read_only_async(&dir).await?;
    let run = match run {
        Some(id) => id,
        None => store
            .completed_runs()
            .await?
            .first()
            .copied()
            .ok_or(UNAVAILABLE)?,
    };
    let row = store
        .get_run(run)
        .await?
        .ok_or(StoreError::UnknownRun(run))?;
    if row.role != RunRole::Top || row.parent_id.is_some() || row.status != RunStatus::Done {
        return Err(UNAVAILABLE);
    }
    let (_, raw) = store.latest_snapshot(run).await?.ok_or(UNAVAILABLE)?;
    let snap: Snapshot = serde_json::from_value(raw).map_err(|_| UNAVAILABLE)?;
    let anchor = snap.audit_head.as_ref().ok_or(UNAVAILABLE)?;
    let scope = snap.memory.recall_scope.as_deref().ok_or(UNAVAILABLE)?;
    let trust = trust_check(&store, &project).await?;
    if snap.v != SNAPSHOT_V
        || !snap.trusted
        || !trust.trusted
        || !scope.starts_with("full:")
        || snap.setup.project_dir != project
        || !same_grant(&store, &trust.set, anchor.seq).await
    {
        return Err(UNAVAILABLE);
    }
    verify_head(&store, anchor).await?;
    let candidates = reads(&store, run).await?;
    let reserved = store.audit_by(PENDING, &run.to_string()).await?;
    let confirmed = store.audit_by(SENT, &run.to_string()).await?;
    let status = |reference: &str| {
        let id = entry_id(reference)?;
        if confirmed.iter().any(|e| e.payload["effect_key"] == id) {
            Some("оценка принята")
        } else if reserved.iter().any(|e| e.payload["effect_key"] == id) {
            Some("отправка не подтверждена, повтор отключён")
        } else {
            None
        }
    };
    let Some((reference, value)) = choice else {
        let mut report = format!("Запуск {run}\n");
        if candidates.is_empty() {
            report.push_str("Нет прочитанных записей проекта для оценки.\n");
        }
        for (reference, rev) in candidates {
            let state = status(&reference).unwrap_or("можно оценить");
            let _ = writeln!(report, "{reference} · версия {rev} · {state}");
        }
        return Ok(report);
    };
    let rating = Rating::parse(value).ok_or(USAGE)?;
    let rev = *candidates
        .get(reference)
        .ok_or(RunError::Recall("запись не найдена среди прочитанных"))?;
    let key = entry_id(reference).ok_or(USAGE)?;
    if let Some(state) = status(reference) {
        return Err(RunError::Recall(state));
    }
    drop(store);
    let cfg = load_config(home).map_err(crate::models::CommandError::from)?;
    let (mem, cell) = command_memory(home, &cfg, Some(&project)).await;
    let store = open_existing(home, &project).await?;
    let (now, port) = prepare_port(MemoryMode::Full, mem, &cfg, &cell, &store, &project).await?;
    if now != scope {
        return Err(CHANGED);
    }
    let pending = port
        .prepare_feedback(run, reference, rev)
        .await
        .ok_or(CHANGED)?;
    // The full memory port owns another handle to journal.lock.
    drop(port);
    verify_head(&store, anchor).await?;
    let current = trust_check(&store, &project).await?;
    if !current.trusted
        || current.set != trust.set
        || !same_grant(&store, &current.set, anchor.seq).await
        || !matches!(load_config(home), Ok(live) if live.memory == cfg.memory)
        || store
            .get_run(run)
            .await?
            .is_none_or(|r| r.status != RunStatus::Done || r.generation != row.generation)
    {
        return Err(CHANGED);
    }
    if store
        .append_audit_once(audit(run, PENDING, reference, rev, rating), key)
        .await?
        .is_none()
    {
        return Err(RunError::Recall("оценка уже отправлялась"));
    }
    drop(store);
    if !pending.send(rating).await {
        return Err(RunError::Recall(
            "нет подтверждения от сервера, повтор отключён",
        ));
    }
    open_existing(home, &project)
        .await?
        .append_audit_once(audit(run, SENT, reference, rev, rating), key)
        .await?;
    Ok(format!("Оценка {value} принята для {reference}.\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_protocol::{EventId, Seq};

    #[test]
    fn only_a_successful_read_can_be_rated() {
        let id = "k:00000000000000000000000001";
        let mut event = Event {
            run_id: RunId::new(),
            seq: Seq(1),
            kind: EventKind::MemoryTool,
            payload: json!({"tool":"memory_read","op":"read","write":false,"outcome":"read",
                            "warnings":[],"read_revs":{(id):3}}),
            schema_v: SCHEMA_V,
            id: EventId::new(),
            ts: jiff::Timestamp::now(),
            actor: Actor::Tool,
            parent_seq: None,
            blob_ref: None,
            tainted: false,
        };
        assert_eq!(receipt(&event).unwrap()[id], 3);
        event.payload["tool"] = json!("memory");
        assert_eq!(receipt(&event).unwrap()[id], 3);
        for (field, bad) in [
            ("tool", json!("read")),
            ("write", json!(true)),
            ("op", json!("search")),
            ("outcome", json!("refused")),
            ("warnings", json!(["partial"])),
            ("read_revs", json!({(id):0})),
            ("read_revs", json!({"e:../other":1})),
            ("read_revs", json!(null)),
        ] {
            let original = std::mem::replace(&mut event.payload[field], bad);
            assert!(receipt(&event).is_none());
            event.payload[field] = original;
        }
        event.tainted = true;
        assert!(receipt(&event).is_none());
        event.tainted = false;
        event.actor = Actor::User;
        assert!(receipt(&event).is_none());
    }
}
