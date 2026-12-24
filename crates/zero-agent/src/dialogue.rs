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
}

pub(crate) struct Context<'a> {
    pub store: &'a ProjectStore,
    pub endpoint: &'a EndpointConfig,
    pub trusted: bool,
    pub set: &'a TrustSet,
    pub recall: Option<(&'a str, &'a ZamMemory)>,
    pub masker: &'a SecretMasker,
    pub window: u32,
}

impl Context<'_> {
    fn scope(&self, project: bool) -> String {
        let ep = self.endpoint;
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
    let mut cut = limit.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push('…');
}

impl History {
    pub fn clear(&mut self) {
        self.recent.clear();
        self.operator = None;
    }

    pub fn select(&mut self, mut ids: Vec<RunId>) {
        self.operator = None;
        ids.drain(..ids.len().saturating_sub(MAX_TURNS));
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
        let mut left = (cx.window as usize / 4).min(8192);
        // last_audit проверяет хэш-цепочку до чтения ссылок.
        let trust_seq = if self.recent.is_empty() {
            0
        } else {
            store.last_audit("trust.").await?.map_or(0, |r| r.seq)
        };
        let mut used = Vec::new();
        for &prev in self.recent.iter().rev() {
            if left < 256 {
                break;
            }
            let row = context_record(store, prev, trust_seq)
                .await?
                .ok_or(CHANGED)?;
            if row.payload["scope"].as_str() != Some(&scope) {
                return Err(CHANGED);
            }
            let status = store.get_run(prev).await?.ok_or(CHANGED)?.status;
            if !matches!(status, RunStatus::Done | RunStatus::Blocked) {
                return Err(CHANGED);
            }
            let Some(snap) = snapshot(store, prev).await? else {
                eprintln!("История ограничена. Внешние или непроверенные материалы пропущены.");
                break;
            };
            if snap.trusted != cx.trusted
                || snap.setup.endpoint != cx.endpoint.id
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
            let mut answer = visible(&answer, cx.masker);
            if user.trim().is_empty() || answer.trim().is_empty() {
                break;
            }
            if user.len() + answer.len() > left {
                if !used.is_empty() {
                    break;
                }
                let question_limit = (left / 2).max(left.saturating_sub(answer.len()));
                clip(&mut user, question_limit);
                clip(&mut answer, left - user.len());
                eprintln!("Длинная предыдущая реплика сокращена.");
            }
            left -= user.len() + answer.len();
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
        used.reverse();
        store
            .append_audit(AuditNew {
                actor: run::AUDIT_ACTOR_RUNTIME.to_owned(),
                action: audit_action::TERMINAL_CONTEXT.to_owned(),
                target: id.to_string(),
                payload: json!({"scope": scope, "previous": used}),
            })
            .await?;
        self.recent = used;
        Ok(prior)
    }
}
