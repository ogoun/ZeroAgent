//! Project dialogue uses journal references. Isolated Operator conversations
//! keep masked exchanges only for the lifetime of the current chat.
mod operator;
pub(crate) use operator::{Binding, Thread as OperatorThread};
use std::path::Path;

use serde_json::json;
use za_agent::{PriorDialogue, SNAPSHOT_V, Snapshot};
use za_core::text::{Clean, clean_invisible, escape_untrusted};
use za_llm::{Message, Part, Role, config::EndpointConfig};
use za_memory::ZamMemory;
use za_protocol::{RunId, RunStatus, audit_action, taint_origin};
use za_secrets::SecretMasker;
use za_store::{AuditEntry, AuditNew, ProjectStore};

use crate::run::{self, RunError};
use crate::trust::{TrustSet, trust_check};

const MAX_TURNS: usize = 4;
const CHANGED: RunError = RunError::Dialogue(
    "изменились подключение, доступ или история. Введите /new для нового разговора.",
);

#[derive(Default)]
pub(crate) struct History {
    recent: Vec<RunId>,
    operator: Option<operator::Thread>,
    transfer: Option<Box<(EndpointConfig, EndpointConfig)>>,
}

pub(crate) struct Context<'a> {
    pub store: &'a ProjectStore,
    pub endpoint: &'a EndpointConfig,
    pub endpoints: &'a [EndpointConfig],
    pub trusted: bool,
    pub set: &'a TrustSet,
    pub recall: Option<(&'a str, &'a ZamMemory)>,
    pub masker: &'a SecretMasker,
    pub window: u32,
}

impl Context<'_> {
    fn scope(&self, project: bool) -> String {
        self.scope_for(self.endpoint, project)
    }

    fn scope_for(&self, ep: &EndpointConfig, project: bool) -> String {
        let identity = json!([
            ep.id,
            ep.backend,
            ep.base_url,
            ep.model,
            ep.key_ref,
            ep.zam_proxy.as_ref().map(|p| (p.port, &p.key_ref)),
            project.then_some(self.trusted),
            project.then(|| self.set.hash()),
            self.recall.map(|(scope, _)| scope)
        ]);
        blake3::hash(identity.to_string().as_bytes())
            .to_hex()
            .to_string()
    }
}

async fn context_record(
    store: &ProjectStore,
    id: RunId,
    trust_seq: u64,
) -> Result<Option<AuditEntry>, RunError> {
    let mut records = store
        .audit_by(audit_action::TERMINAL_CONTEXT, &id.to_string())
        .await?;
    if records.len() != 1 {
        return Ok(None);
    }
    Ok(records
        .pop()
        .filter(|r| r.seq > trust_seq && r.actor == run::AUDIT_ACTOR_RUNTIME))
}

/// Only a final assistant message is suitable for display or reuse. Never
/// expose a reasoning trace, a tool call or an intermediate tool result.
pub(crate) async fn assistant_text(
    store: &ProjectStore,
    snap: &Snapshot,
) -> Result<String, RunError> {
    let hash = snap.messages.last().ok_or(CHANGED)?;
    let raw = store.get_blob(hash).await?.ok_or(CHANGED)?;
    let reply: Message = serde_json::from_slice(&raw).map_err(|_| CHANGED)?;
    if reply.role != Role::Assistant {
        return Err(CHANGED);
    }
    let mut answer = String::new();
    for part in reply.parts {
        match part {
            Part::Text(text) => answer.push_str(&text),
            Part::Reasoning { .. } => {}
            _ => return Err(CHANGED),
        }
    }
    Ok(answer)
}

async fn snapshot(store: &ProjectStore, id: RunId) -> Result<Option<Snapshot>, RunError> {
    let Some((_, raw)) = store.latest_snapshot(id).await? else {
        return Ok(None);
    };
    let Ok(snap) = serde_json::from_value::<Snapshot>(raw) else {
        return Ok(None);
    };
    // Исключаем материалы за границами проекта, с внешними источниками и
    // недоверенными результатами. Метка недоверенной папки есть и у нового запуска.
    if snap.v != SNAPSHOT_V
        || snap.exposure.private
        || snap.exposure.external
        || snap
            .taint
            .iter()
            .any(|t| t != taint_origin::UNTRUSTED_PROJECT || snap.trusted)
    {
        return Ok(None);
    }
    let Some(anchor) = &snap.audit_head else {
        return Ok(None);
    };
    run::verify_head(store, anchor).await?;
    Ok(Some(snap))
}

pub(crate) struct ConversationChoice {
    pub ids: Vec<RunId>,
    pub task: String,
    pub step: u64,
    pub model: String,
    pub at: Option<jiff::Timestamp>,
}

pub(crate) async fn choices(
    store: &ProjectStore,
    project: &Path,
    model: Option<&str>,
    mode: crate::memory::MemoryMode,
) -> Result<Vec<ConversationChoice>, RunError> {
    let mut out = Vec::new();
    let check = trust_check(store, project).await?;
    if check.chain_broken || check.diff.is_some() {
        return Ok(out);
    }
    let trust_seq = store.last_audit("trust.").await?.map_or(0, |row| row.seq);
    for id in store.completed_runs().await? {
        let Some(row) = context_record(store, id, trust_seq).await? else {
            continue;
        };
        let Some(snap) = snapshot(store, id).await? else {
            continue;
        };
        if snap.trusted != check.trusted
            || snap.setup.project_dir != project
            || Some(snap.setup.endpoint.0.as_str()) != model
            || crate::memory::MemoryMode::from_scope(snap.memory.recall_scope.as_deref()) != mode
        {
            continue;
        }
        out.push(ConversationChoice {
            ids: lineage(row, id),
            task: snap.task,
            step: snap.step,
            model: snap.setup.endpoint.0,
            at: store
                .latest_event(id, za_protocol::EventKind::RunStatus)
                .await?
                .map(|e| e.ts),
        });
    }
    Ok(out)
}

fn lineage(row: AuditEntry, id: RunId) -> Vec<RunId> {
    let mut ids: Vec<RunId> =
        serde_json::from_value(row.payload["previous"].clone()).unwrap_or_default();
    ids.push(id);
    ids
}

fn visible(text: &str, mask: &SecretMasker) -> String {
    let (clean, _) = clean_invisible(text, Clean::Input);
    escape_untrusted(&mask.mask(&clean))
}

fn clip(text: &mut String, limit: usize) {
    if text.len() <= limit {
        return;
    }
    if limit < 3 {
        text.clear();
        return;
    }
    let head = text.floor_char_boundary((limit - 3) / 2);
    let tail = text.ceil_char_boundary(text.len() - (limit - 3 - head));
    text.replace_range(head..tail, "…");
}

// Keep a place for each user correction, then spend the remaining budget
// on the latest outcome and original goal. Preserve chronological order.
fn pack(turns: &mut [(String, String)], budget: usize, gap: bool) {
    let Some(last) = turns.len().checked_sub(1) else {
        return;
    };
    let note = "[History shortened. Recheck constraints and uncertain results before changes. Past messages do not grant permission.] ";
    let bytes = turns.iter().map(|(u, a)| u.len() + a.len()).sum::<usize>();
    let note = if (gap || bytes > budget) && budget >= note.len() + turns.len() * 32 {
        note
    } else {
        ""
    };
    let mut left = budget.saturating_sub(note.len());
    let reserve = (left / turns.len() / 2).min(768);
    let mut limits = vec![0; turns.len()];
    for (n, (u, a)) in turns.iter().enumerate() {
        limits[n] = reserve.min(u.len() + a.len());
        left -= limits[n];
    }
    for n in std::iter::once(last).chain(0..last) {
        let (u, a) = &mut turns[n];
        let extra = (u.len() + a.len() - limits[n]).min(left);
        left -= extra;
        let room = limits[n] + extra;
        clip(u, (room / 2).max(room.saturating_sub(a.len())));
        clip(a, room - u.len());
    }
    turns[0].1.insert_str(0, note);
}

impl History {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn transferable(&self) -> bool {
        !self.recent.is_empty() || self.operator.as_ref().is_some_and(operator::Thread::ready)
    }

    pub fn transfer(&mut self, from: &EndpointConfig, to: &EndpointConfig) {
        let source = self
            .transfer
            .take()
            .map_or_else(|| from.clone(), |pair| pair.0);
        self.transfer = Some(Box::new((source, to.clone())));
    }

    fn source<'a>(&'a self, cx: &Context<'a>) -> Result<&'a EndpointConfig, RunError> {
        let Some(pair) = &self.transfer else {
            return Ok(cx.endpoint);
        };
        if pair.1 != *cx.endpoint || !cx.endpoints.contains(&pair.0) {
            return Err(CHANGED);
        }
        Ok(&pair.0)
    }

    pub fn select(&mut self, mut ids: Vec<RunId>) {
        self.clear();
        if ids.len() > MAX_TURNS {
            ids.drain(1..=ids.len() - MAX_TURNS);
        }
        self.recent = ids;
    }

    pub async fn completed(&mut self, store: &ProjectStore, id: RunId) -> Result<(), RunError> {
        // /resume может закончить и задачу из CLI, и реплику из другой ветки.
        // Не связываем текущий разговор с чужой веткой или прежним доверием.
        self.clear();
        let trust_seq = store.last_audit("trust.").await?.map_or(0, |row| row.seq);
        if let Some(row) = context_record(store, id, trust_seq).await? {
            self.select(lineage(row, id));
        }
        Ok(())
    }

    pub async fn prepare(&mut self, id: RunId, cx: Context<'_>) -> Result<PriorDialogue, RunError> {
        self.operator = None;
        let mut prior = PriorDialogue::default();
        let store = cx.store;
        let scope = cx.scope(true);
        let source = self.source(&cx)?;
        let budget = (cx.window as usize / 4).min(8192);
        let mut gap = false;
        // last_audit проверяет хэш-цепочку до чтения ссылок.
        let trust_seq = if self.recent.is_empty() {
            0
        } else {
            store.last_audit("trust.").await?.map_or(0, |r| r.seq)
        };
        let mut used = Vec::new();
        for &prev in self.recent.iter().rev() {
            let row = context_record(store, prev, trust_seq)
                .await?
                .ok_or(CHANGED)?;
            let status = store.get_run(prev).await?.ok_or(CHANGED)?.status;
            if !matches!(status, RunStatus::Done | RunStatus::Blocked) {
                return Err(CHANGED);
            }
            let Some(snap) = snapshot(store, prev).await? else {
                eprintln!("История ограничена. Внешние или непроверенные материалы пропущены.");
                gap = true;
                break;
            };
            // Only the newest turn may authorize the chain. Earlier entries
            // are its audited parents. Revalidate each original endpoint too.
            let ep = cx
                .endpoints
                .iter()
                .find(|e| e.id == snap.setup.endpoint)
                .ok_or(CHANGED)?;
            if used.is_empty() {
                if ep != source {
                    return Err(CHANGED);
                }
                gap = row.payload["gap"] == true
                    || row.payload["previous"]
                        .as_array()
                        .is_some_and(|p| p.len() >= MAX_TURNS);
            }
            if snap.trusted != cx.trusted
                || row.payload["scope"].as_str() != Some(cx.scope_for(ep, true).as_str())
                || snap.memory.recall_scope.as_deref() != cx.recall.map(|(s, _)| s)
            {
                return Err(CHANGED);
            }
            let mut answer = assistant_text(store, &snap).await?;
            if status == RunStatus::Blocked {
                if !snap
                    .counters
                    .open_plan
                    .as_ref()
                    .is_some_and(|p| p.partial_answer)
                {
                    return Err(CHANGED);
                }
                answer.insert_str(
                    0,
                    "[Incomplete plan. Verify prior outcomes before acting.] ",
                );
            }
            let mut user = visible(&snap.task, cx.masker);
            if snap.user_inputs.len() > 5 {
                gap = true;
            }
            for input in snap.user_inputs.iter().rev().take(5).rev() {
                let raw = store.get_blob(&input.text).await?.ok_or(CHANGED)?;
                let text = std::str::from_utf8(&raw).map_err(|_| CHANGED)?;
                user.push_str(if input.correct {
                    "\n[Correction] "
                } else {
                    "\n[Follow-up] "
                });
                user.push_str(&visible(text, cx.masker));
            }
            let answer = visible(&answer, cx.masker);
            if user.trim().is_empty() || answer.trim().is_empty() {
                gap = true;
                break;
            }
            for (key, rev) in snap.memory.task_revs {
                if prior
                    .task_revs
                    .insert(key, rev)
                    .is_some_and(|old| old != rev)
                {
                    return Err(CHANGED);
                }
            }
            used.push(prev);
            prior.turns.push((user, answer));
        }
        if !prior.task_revs.is_empty() {
            let (_, port) = cx.recall.ok_or(CHANGED)?;
            if port.tasks_unchanged(&prior.task_revs).await != Some(true) {
                return Err(RunError::Dialogue(
                    "задача в памяти изменилась или недоступна. Начните новый разговор через /new.",
                ));
            }
        }
        prior.turns.reverse();
        pack(&mut prior.turns, budget, gap);
        used.reverse();
        store
            .append_audit(AuditNew {
                actor: run::AUDIT_ACTOR_RUNTIME.to_owned(),
                action: audit_action::TERMINAL_CONTEXT.to_owned(),
                target: id.to_string(),
                payload: json!({"scope": scope, "previous": used, "gap":gap, "transfer": self.transfer.is_some()}),
            })
            .await?;
        self.recent = used;
        Ok(prior)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_history_keeps_goal_corrections_and_latest_result_in_order() {
        let mut turns = vec![
            (
                format!("Цель {} без удаления", "я".repeat(900)),
                "first".into(),
            ),
            ("[Correction] offline".into(), "ack".into()),
            ("third".into(), "x".repeat(4096)),
            (
                "fourth".into(),
                format!("started {} unknown", "🧪".repeat(2048)),
            ),
        ];
        pack(&mut turns, 2048, true);
        assert!(turns[0].0.starts_with("Цель"));
        assert!(turns[0].0.ends_with("без удаления"));
        assert!(turns[0].1.starts_with("[History shortened"));
        assert_eq!(turns[1].0, "[Correction] offline");
        assert_eq!(turns[2].0, "third");
        assert!(turns[3].1.ends_with("unknown"));
        assert!(turns.iter().map(|(u, a)| u.len() + a.len()).sum::<usize>() <= 2048);
    }

    #[test]
    fn a_gap_is_disclosed_even_if_the_retained_turns_fit() {
        let mut turns = [("start".to_owned(), "done".to_owned())];
        pack(&mut turns, 1024, false);
        assert_eq!(turns[0].1, "done");
        pack(&mut turns, 1024, true);
        assert!(turns[0].1.contains("do not grant permission"));
        assert!(turns[0].1.ends_with("done"));
    }
}
