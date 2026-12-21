//! Короткая история остановок. Не выдаём произвольный текст журнала за
//! подтверждение и не восстанавливаем результат из текущего статуса задачи.
use super::{StopAction, StopRequest, active_generation, top};
use crate::{
    ProjectStore, StoreError,
    runs::{current_status, id_sql},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use za_protocol::RunId;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopStatus {
    PendingSafePoint,
    Applied,
    Rejected,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StopReceipt {
    #[serde(flatten)]
    pub request: StopRequest,
    pub status: StopStatus,
}

impl ProjectStore {
    pub async fn stop_receipts(&self, run: RunId) -> Result<Vec<StopReceipt>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            let tx = c.unchecked_transaction()?;
            receipts(&tx, &dir, run)
        })
        .await
    }
}

// request_stop вставляет запрос и первую квитанцию подряд в одной транзакции.
// settle ставит окончательную квитанцию перед событием смены статуса.
// Уточнение может ждать дольше 24 записей о смене статуса. Для него
// сохраняем последнюю пару квитанций и сверяем соседнее control.applied.
// Идём по частичному индексу control.ack и проверяем соседние записи по seq.
pub(crate) fn receipts(
    c: &Connection,
    dir: &std::path::Path,
    run: RunId,
) -> Result<Vec<StopReceipt>, StoreError> {
    let mut stmt = c.prepare(
        "WITH recent AS (
            SELECT seq FROM events WHERE run_id=?1 AND kind='control.ack' AND actor='runtime'
             AND schema_v=?2 AND tainted=0 AND blob_ref IS NULL
             AND length(CAST(payload AS BLOB))<=512 AND length(json_extract(payload,'$.command'))=32 ORDER BY seq DESC LIMIT 24
         ), correction AS (
            SELECT seq FROM events WHERE run_id=?1 AND kind='control.ack' AND actor='runtime'
             AND schema_v=?2 AND tainted=0 AND blob_ref IS NULL
             AND length(CAST(payload AS BLOB))<=512 AND json_extract(payload,'$.action')='correct'
             AND length(json_extract(payload,'$.command'))=32 AND (SELECT count(*) FROM recent)=24 ORDER BY seq DESC LIMIT 2
         )
         SELECT a.payload,
            (SELECT p.payload FROM events p WHERE p.seq=a.seq-1 AND p.run_id=a.run_id
                AND p.kind='control.requested' AND p.actor='user' AND p.schema_v=?2
                AND p.tainted=0 AND p.blob_ref IS NULL AND length(CAST(p.payload AS BLOB))<=CASE
                WHEN json_extract(a.payload,'$.action')='correct' THEN 16384 ELSE 512 END),
            (SELECT s.payload FROM events s WHERE s.seq=a.seq+1 AND s.run_id=a.run_id
                AND s.kind='run.status' AND s.actor='runtime' AND s.schema_v=?2
                AND s.tainted=0 AND s.blob_ref IS NULL AND length(CAST(s.payload AS BLOB))<=512),
            (SELECT p.payload FROM events p WHERE p.seq=a.seq-1 AND p.run_id=a.run_id
                AND p.kind='control.applied' AND p.actor='runtime' AND p.schema_v=?2
                AND p.tainted=0 AND p.blob_ref IS NULL AND length(CAST(p.payload AS BLOB))<=512), a.seq
         FROM events a WHERE a.seq IN (SELECT seq FROM recent UNION SELECT seq FROM correction)
         ORDER BY a.seq DESC",
    )?;
    let rows = stmt
        .query_map(params![id_sql(run), za_protocol::SCHEMA_V], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = top::read(c, dir, run, top::Scope::Recent)?;
    let mut root = None;
    let (mut stop, mut correction) = (None, None);
    for (raw, input, transition, event, seq) in rows.into_iter().rev() {
        let Ok(receipt) = serde_json::from_str::<StopReceipt>(&raw) else {
            continue;
        };
        let request = &receipt.request;
        let current = if request.action == StopAction::Correct {
            &mut correction
        } else {
            &mut stop
        };
        if receipt.status == StopStatus::PendingSafePoint {
            *current = request
                .matches_input(input.as_deref())
                .then_some((crate::events::seq_from(seq)?, receipt));
        } else if current.as_ref().is_some_and(|(_, p)| p.request == *request) {
            *current = None;
            if request.action == StopAction::Resume && receipt.status == StopStatus::Applied {
                let top = match root {
                    Some(value) => value,
                    None => *root.insert(c.query_row(
                        "SELECT parent_id IS NULL FROM runs WHERE id=?1",
                        [id_sql(run)],
                        |r| r.get::<_, bool>(0),
                    )?),
                };
                if top && !request.matches_input(event.as_deref()) {
                    continue;
                }
            }
            if receipt.status == StopStatus::Rejected
                || applied(request, transition.as_deref(), event.as_deref())
            {
                result.push((crate::events::seq_from(seq)?, receipt));
            }
        }
    }
    for (seq, receipt) in [stop, correction].into_iter().flatten() {
        let (status, generation) = current_status(c, run)?;
        let active = if receipt.request.action == StopAction::Correct {
            !status.is_terminal() && generation >= receipt.request.generation
        } else {
            active_generation(status, generation, receipt.request.generation)
        };
        if active {
            result.push((seq, receipt));
        }
    }
    // В интерфейсе ожидающие безопасной точки команды идут последними.
    result.sort_by_key(|(seq, r)| (r.status == StopStatus::PendingSafePoint, seq.0));
    Ok(result.into_iter().map(|(_, r)| r).collect())
}

fn applied(request: &StopRequest, transition: Option<&str>, event: Option<&str>) -> bool {
    if request.action == StopAction::Correct {
        return event
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .is_some_and(|v| {
                v == serde_json::json!({"action":"correct","command":request.command})
            });
    }
    #[derive(Deserialize)]
    struct Status {
        from: za_protocol::RunStatus,
        to: za_protocol::RunStatus,
        generation: u64,
    }
    let Some(change) = transition.and_then(|s| serde_json::from_str::<Status>(s).ok()) else {
        return false;
    };
    let (to, depth) = match request.action {
        super::StopAction::Pause => (za_protocol::RunStatus::Paused, 2),
        super::StopAction::Cancel => (za_protocol::RunStatus::Cancelled, 3),
        super::StopAction::Resume
            if matches!(
                change.from,
                za_protocol::RunStatus::Paused | za_protocol::RunStatus::BlockedOnBudget
            ) =>
        {
            (za_protocol::RunStatus::Running, 1)
        }
        super::StopAction::Resume => return false,
        super::StopAction::Correct => return false,
    };
    change.to == to
        && change
            .generation
            .checked_sub(request.generation)
            .is_some_and(|n| (1..=depth).contains(&n))
}
