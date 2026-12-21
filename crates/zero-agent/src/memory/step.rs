//! Пилот передачи завершённого хода. Не реконструируем ответ из дельт и не выгружаем
//! первый запрос модели целиком: в нём есть окружение, инструкции и служебные подсказки.

use std::path::Path;
use std::sync::Arc;

use za_agent::{Conversation, Next, SNAPSHOT_V, Snapshot};
use za_llm::{Part, Role, Usage};
use za_memory::gateway::{JournalStep, StepOutcome};
use za_memory::{DirectQueue, GatewayParts, Link, TokioClock, WriteGateway, process_mask};
use za_protocol::{Event, EventKind, RunId, RunRole, RunStatus, SCHEMA_V, Seq, audit_action};
use za_store::{ProjectStore, StoreError};

use super::{
    AREA_FILE, JournalAccess, Memory, NoMemory, ProjectAccess, checked_binding, memory_runtime,
    project_access,
};
use crate::config::{load_config, memory_token_from_env};
use crate::journal::open_read_only_async;
use crate::run::{RunError, canonical_project, existing_journal, verify_head};
use crate::trust::{TrustSet, trust_check};

/// Новое trust.granted после старта не даёт разрешения на передачу старого run.
/// В частности, проект мог переключиться на другое решение и получить доверие заново.
pub(super) async fn same_grant(store: &ProjectStore, set: &TrustSet, anchor: u64) -> bool {
    matches!(store.last_audit("trust.").await, Ok(Some(last))
        if last.seq <= anchor && last.action == audit_action::TRUST_GRANTED
           && serde_json::from_value::<TrustSet>(last.payload.clone()).ok().as_ref() == Some(set))
}

fn journal_step<'a>(
    events: &'a [Event],
    prompt: &'a str,
    answer: &'a str,
) -> Option<JournalStep<'a>> {
    if events.iter().any(|e| e.tainted || e.schema_v != SCHEMA_V) {
        return None;
    }
    let mut significant = events.iter().filter(|e| {
        matches!(
            e.kind,
            EventKind::ModelRequest
                | EventKind::ModelUsage
                | EventKind::TurnFinished
                | EventKind::ToolStarted
                | EventKind::ToolFinished
                | EventKind::TurnInput
                | EventKind::SecretRevealed
        )
    });
    let (request, usage, finish) = (
        significant.next()?,
        significant.next()?,
        significant.next()?,
    );
    let key = request.payload["effect_key"].as_str()?;
    if significant.next().is_some()
        || request.kind != EventKind::ModelRequest
        || usage.kind != EventKind::ModelUsage
        || finish.kind != EventKind::TurnFinished
        || request.payload["turn"] != 1
        || request.payload["turn_attempt"] != 0
        || key.is_empty()
        || key != usage.payload["effect_key"].as_str()?
        || usage.payload["finish"] != "stop"
        || finish.payload["outcome"] != "answer"
        || finish.payload["calls"] != 0
        || finish.payload["turn"] != 1
    {
        return None;
    }
    let counts: Usage = serde_json::from_value(usage.payload["usage"].clone()).ok()?;
    // В журнале нет времени жизни записи в кэш. Нельзя приписывать её одной из двух категорий ZAM.
    if counts.cache_write != 0 || counts.cached > counts.input {
        return None;
    }
    Some(JournalStep {
        request,
        prompt,
        answer,
        duration_ms: usage.payload["duration_ms"].as_u64()?,
        input: counts.input,
        cached: counts.cached,
        output: counts.output,
        reasoning: counts.reasoning,
    })
}

/// Явная команда оператора. Только чтение журнала, без resume, доступа к Vault и вызовов модели.
pub async fn send_step(home: &Path, project: &Path, run: RunId) -> Result<StepOutcome, RunError> {
    let project = canonical_project(project)?;
    let (bound, set) = checked_binding(home, &project, JournalAccess::ReadOnly, Some(run)).await?;
    let Some(set) = set else {
        return Ok(StepOutcome::Unbound);
    };
    if !bound
        .binding
        .solution
        .as_deref()
        .is_some_and(za_memory::scope::is_guid)
        || (set.files.contains_key(AREA_FILE) && bound.binding.area.is_none())
    {
        return Ok(StepOutcome::Unbound);
    }
    match project_access(&project, &set)? {
        ProjectAccess::Unbound => return Ok(StepOutcome::Unbound),
        ProjectAccess::Disabled => return Ok(StepOutcome::Disabled),
        ProjectAccess::Enabled => {}
    }
    let dir = existing_journal(home, &project)?;
    let store = open_read_only_async(&dir).await?;
    let row = store
        .get_run(run)
        .await?
        .ok_or(StoreError::UnknownRun(run))?;
    if row.role != RunRole::Top
        || row.parent_id.is_some()
        || row.status != RunStatus::Done
        || row.generation != 2
    {
        return Ok(StepOutcome::Ineligible);
    }
    let Some((_, raw)) = store.latest_snapshot(run).await? else {
        return Ok(StepOutcome::Ineligible);
    };
    let Ok(snap) = serde_json::from_value::<Snapshot>(raw) else {
        return Ok(StepOutcome::Ineligible);
    };
    let Some(anchor) = snap.audit_head.as_ref() else {
        return Ok(StepOutcome::Unbound);
    };
    verify_head(&store, anchor).await?;
    if !snap.trusted
        || snap.setup.project_id != bound.binding.project_id
        || snap.setup.project_dir != project
        || !same_grant(&store, &set, anchor.seq).await
    {
        return Ok(StepOutcome::Unbound);
    }
    if snap.v != SNAPSHOT_V
        || snap.turn != 1
        || snap.step != 1
        || snap.next != Next::Boundary
        || snap.messages.len() != 2
        || !snap.user_inputs.is_empty()
        || !snap.taint.is_empty()
    {
        return Ok(StepOutcome::Ineligible);
    }
    let Ok(history) = Conversation::load(&store, &snap.messages).await else {
        return Ok(StepOutcome::Ineligible);
    };
    let [user, reply] = history.messages() else {
        return Ok(StepOutcome::Ineligible);
    };
    if user.role != Role::User || reply.role != Role::Assistant {
        return Ok(StepOutcome::Ineligible);
    }
    let mut answer = String::new();
    for part in &reply.parts {
        match part {
            Part::Text(text) => answer.push_str(text),
            Part::Reasoning { .. } => {}
            _ => return Ok(StepOutcome::Ineligible),
        }
    }
    // Дополнительная строка отличает полный журнал от усечённого.
    const MAX_EVENTS: usize = 1024;
    let events = store.read_run(run, Seq(0), MAX_EVENTS + 1).await?;
    // Даже чтение держит journal.lock. Пока ждём сеть, оператор может отозвать доверие.
    drop(store);
    if events.len() > MAX_EVENTS {
        return Ok(StepOutcome::Ineligible);
    }
    let Some(step) = journal_step(&events, &snap.task, &answer) else {
        return Ok(StepOutcome::Ineligible);
    };
    let cfg = load_config(home).map_err(crate::models::CommandError::from)?;
    let token = memory_token_from_env();
    let masker = Arc::new(process_mask(token.as_ref()));
    let solution = bound.vault();
    let rt = match memory_runtime(&cfg, bound.binding, solution, token, &masker).await {
        Memory::Off(NoMemory::Client(_)) => return Ok(StepOutcome::Unavailable),
        Memory::Off(_) => return Ok(StepOutcome::Disabled),
        Memory::On(rt) => rt,
    };
    let link = Arc::new(Link::new(rt.client, &rt.discovery, Arc::new(TokioClock)));
    let gateway = WriteGateway::new(GatewayParts {
        queue: Arc::new(DirectQueue::new(link.clone())),
        link,
        binding: rt.binding,
        masker,
        store: None,
    });
    let authorized = async || {
        let Ok(store) = open_read_only_async(&dir).await else {
            return false;
        };
        matches!(trust_check(&store, &project).await, Ok(check) if check.trusted && check.set == set)
            && verify_head(&store, anchor).await.is_ok()
            && same_grant(&store, &set, anchor.seq).await
            && matches!(load_config(home), Ok(current) if current.memory == cfg.memory)
    };
    Ok(gateway.send_step(step, authorized).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use za_protocol::{Actor, EventId};

    fn turn() -> [Event; 3] {
        let run_id = RunId::new();
        let event = |seq, kind, payload| Event {
            run_id,
            seq: Seq(seq),
            kind,
            payload,
            schema_v: SCHEMA_V,
            id: EventId::new(),
            ts: jiff::Timestamp::now(),
            actor: Actor::Runtime,
            parent_seq: None,
            blob_ref: None,
            tainted: false,
        };
        [
            event(
                1,
                EventKind::ModelRequest,
                json!({"turn":1,"turn_attempt":0,"effect_key":"first"}),
            ),
            event(
                2,
                EventKind::ModelUsage,
                json!({"effect_key":"first","finish":"stop",
                "usage":Usage::default(), "duration_ms":42}),
            ),
            event(
                3,
                EventKind::TurnFinished,
                json!({"outcome":"answer","calls":0,"turn":1}),
            ),
        ]
    }

    #[test]
    fn only_a_complete_untainted_exchange_is_eligible() {
        let mut events = turn();
        let eligible = |slice: &[Event]| journal_step(slice, "task", "reply").is_some();
        assert!(eligible(&events));
        assert!(!eligible(&events[..2]));
        assert!(!eligible(&[events.as_slice(), events.as_slice()].concat()));
        events[1].tainted = true;
        assert!(!eligible(&events));
        events[1].tainted = false;
        events[1].payload["effect_key"] = json!("other");
        assert!(!eligible(&events));
    }

    #[test]
    fn reject_ambiguous_cache_usage() {
        for field in ["cache_write", "cached"] {
            let mut events = turn();
            events[1].payload["usage"][field] = json!(1);
            assert!(journal_step(&events, "task", "reply").is_none());
        }
    }
}
