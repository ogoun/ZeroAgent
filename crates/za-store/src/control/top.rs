//! У верхнего запуска до следующей границы могут накопиться несколько
//! поправок. Окончательная квитанция ссылается на свою первую по parent_seq.
use super::{StopAction, StopReceipt, StopRequest, StopStatus, ack, pending};
use crate::{
    ProjectStore, StoreError, events,
    runs::{current_status, id_sql, runtime_event},
};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{collections::HashSet, path::Path};
use za_protocol::{Actor, EventKind, RunId, RunStatus, SCHEMA_V, Seq};

fn valid_note(note: &str) -> bool {
    !note.trim().is_empty() && note.len() <= 32768 && !note.contains('\0')
}

impl ProjectStore {
    /// D36. Сигнал прерывания можно отправить только после этого COMMIT.
    pub async fn request_top_correction(
        &self,
        run: RunId,
        note: String,
        interrupt: bool,
    ) -> Result<(Seq, StopRequest), StoreError> {
        if !valid_note(&note) {
            return Err(StoreError::Bus("некорректная поправка"));
        }
        let dir = self.dir();
        self.write_durable(move |c| {
            let (status, generation) = current_status(c, run)?;
            if status != RunStatus::Running
                || !c.query_row(
                    "SELECT role='top' AND parent_id IS NULL AND root_id=id FROM runs WHERE id=?1",
                    [id_sql(run)],
                    |r| r.get::<_, bool>(0),
                )?
                || pending(c, run, status, generation)?.is_some()
            {
                return Err(StoreError::Bus("основная задача не принимает поправки"));
            }
            // D36: первые 16 hex blake3(run ‖ Uuid::now_v7()).
            let mut h = blake3::Hasher::new();
            h.update(run.0.as_bytes());
            h.update(uuid::Uuid::now_v7().as_bytes());
            let request = StopRequest {
                generation,
                action: StopAction::Correct,
                command: h.finalize().to_hex()[..16].to_owned(),
            };
            let mut input = runtime_event(run, EventKind::ControlRequested, json!(request));
            input.actor = Actor::User;
            input.payload["note"] = json!(note);
            input.payload["mode"] = json!(if interrupt { "interrupt" } else { "queue" });
            let seq = events::insert(c, &dir, &input)?;
            ack(c, &dir, run, &request, "pending_safe_point")?;
            if interrupt {
                crate::bus::withdraw_pending(c, &dir, run)?;
            }
            Ok((seq, request))
        })
        .await
    }

    pub async fn pending_top_corrections(
        &self,
        run: RunId,
    ) -> Result<Vec<(String, Seq)>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            let tx = c.unchecked_transaction()?;
            let (status, generation) = current_status(&tx, run)?;
            if status.is_terminal() {
                return Ok(Vec::new());
            }
            Ok(read(&tx, &dir, run, Scope::Pending(None, generation))?
                .into_iter()
                .map(|(seq, r)| (r.request.command, Seq(seq.0 - 1)))
                .collect())
        })
        .await
    }

    /// Отдельный диапазон для подключённого клиента. Предел краткой истории
    /// не должен скрыть подтверждение первой из большой пачки команд.
    pub async fn correction_receipts(
        &self,
        run: RunId,
        first: Seq,
    ) -> Result<Vec<StopReceipt>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            let tx = c.unchecked_transaction()?;
            Ok(read(&tx, &dir, run, Scope::Since(first))?
                .into_iter()
                .map(|(_, r)| r)
                .collect())
        })
        .await
    }
}

pub(super) enum Scope<'a> {
    Recent,
    Since(Seq),
    Pending(Option<&'a str>, u64),
}

fn verified(
    c: &Connection,
    dir: &Path,
    run: RunId,
    seq: Seq,
    receipt: &StopReceipt,
) -> Result<bool, StoreError> {
    let request = &receipt.request;
    if request.action != StopAction::Correct
        || request.command.len() != 16
        || !request
            .command
            .bytes()
            .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
    {
        return Ok(false);
    }
    let event = |seq: Seq, actor, kind| -> Result<_, StoreError> {
        Ok(events::event_at(c, dir, seq)?.filter(|e| {
            e.run_id == run
                && e.kind == kind
                && e.actor == actor
                && e.schema_v == SCHEMA_V
                && !e.tainted
        }))
    };
    let Some(row) = event(seq, Actor::Runtime, EventKind::ControlAck)? else {
        return Ok(false);
    };
    let start = if receipt.status == StopStatus::PendingSafePoint {
        if row.parent_seq.is_some() {
            return Ok(false);
        }
        seq
    } else {
        let Some(parent) = row.parent_seq.filter(|p| p.0 < seq.0) else {
            return Ok(false);
        };
        let Some(first) = event(parent, Actor::Runtime, EventKind::ControlAck)? else {
            return Ok(false);
        };
        let mut expected = json!(request);
        expected["status"] = json!("pending_safe_point");
        if first.parent_seq.is_some() || first.blob_ref.is_some() || first.payload != expected {
            return Ok(false);
        }
        if receipt.status == StopStatus::Applied
            && !event(Seq(seq.0 - 1), Actor::Runtime, EventKind::ControlApplied)?
                .is_some_and(|e| e.payload == json!({"action":"correct","command":request.command}))
        {
            return Ok(false);
        }
        parent
    };
    if start.0 <= 1 {
        return Ok(false);
    }
    let Some(input) = event(Seq(start.0 - 1), Actor::User, EventKind::ControlRequested)? else {
        return Ok(false);
    };
    let p = &input.payload;
    Ok(p["command"] == request.command
        && p["action"] == "correct"
        && p["generation"] == request.generation
        && matches!(p["mode"].as_str(), Some("queue" | "interrupt"))
        && p["note"].as_str().is_some_and(valid_note))
}

// Идём от свежих к старым по индексу control.ack. Для завершённой команды
// достаточно проверить её последнюю запись и связанную пару по seq.
pub(super) fn read(
    c: &Connection,
    dir: &Path,
    run: RunId,
    scope: Scope<'_>,
) -> Result<Vec<(Seq, StopReceipt)>, StoreError> {
    let (first, command, limit) = match scope {
        Scope::Recent => (0, None, 24),
        Scope::Since(first) => (events::seq_sql(first), None, -1),
        Scope::Pending(command, _) => (0, command, if command.is_some() { 1 } else { -1 }),
    };
    let mut stmt=c.prepare(
        "SELECT seq,payload FROM events WHERE run_id=?1 AND kind='control.ack' AND seq>?2
        AND actor='runtime' AND tainted=0 AND blob_ref IS NULL AND schema_v=?5
        AND length(CAST(payload AS BLOB))<=512 AND json_valid(payload)
        AND json_extract(payload,'$.action')='correct' AND length(json_extract(payload,'$.command'))=16
        AND (?3 IS NULL OR json_extract(payload,'$.command')=?3)
        ORDER BY seq DESC LIMIT ?4")?;
    let mut rows = stmt.query(params![id_sql(run), first, command, limit, SCHEMA_V])?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut current = None;
    while let Some(row) = rows.next()? {
        let seq = events::seq_from(row.get(0)?)?;
        let Ok(receipt) = serde_json::from_str::<StopReceipt>(&row.get::<_, String>(1)?) else {
            continue;
        };
        if !seen.insert(receipt.request.command.clone()) {
            continue;
        }
        let waiting = receipt.status == StopStatus::PendingSafePoint;
        if let Scope::Pending(_, generation) = scope {
            if !waiting || receipt.request.generation > generation {
                continue;
            }
        } else if waiting {
            if current.is_none() {
                current = Some(current_status(c, run)?);
            }
            if current.is_some_and(|(s, g)| s.is_terminal() || g < receipt.request.generation) {
                continue;
            }
        }
        if verified(c, dir, run, seq, &receipt)? {
            out.push((seq, receipt));
        }
    }
    out.reverse();
    Ok(out)
}

pub(super) fn finish(
    c: &Connection,
    dir: &Path,
    run: RunId,
    generation: u64,
    command: Option<&str>,
) -> Result<(), StoreError> {
    for (seq, receipt) in read(c, dir, run, Scope::Pending(command, generation))? {
        let mut payload = json!(receipt.request);
        payload["status"] = json!(if command.is_some() {
            "applied"
        } else {
            "rejected"
        });
        let mut row = runtime_event(run, EventKind::ControlAck, payload);
        row.parent_seq = Some(seq);
        events::insert(c, dir, &row)?;
        if command.is_some() {
            super::revision::record(c, dir, run, &receipt.request)?;
        }
    }
    Ok(())
}
