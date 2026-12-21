//! SWM-063…065. Остановка верхнего запуска и управление исполнителем. Источник состояния —
//! последняя квитанция рантайма. Смена статуса и окончательная квитанция
//! фиксируются вместе, в том числе при восстановлении после сбоя.
use crate::{
    ProjectStore, StoreError, events,
    runs::{current_status, id_sql, runtime_event},
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use za_protocol::{Actor, EventKind, RunId, RunStatus};

mod remote;
mod report;
pub(crate) mod revision;
mod top;
pub(crate) use report::receipts;
pub use report::{StopReceipt, StopStatus};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StopAction {
    Pause,
    Cancel,
    /// Продолжение исполнителя или явная команда /resume для основной задачи.
    Resume,
    /// Уточнение задания сохраняет права и не меняет статус запуска.
    Correct,
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub struct StopRequest {
    pub action: StopAction,
    pub command: String,
    pub generation: u64,
}

impl StopRequest {
    fn matches_input(&self, raw: Option<&str>) -> bool {
        if self.action == StopAction::Correct {
            #[derive(Deserialize)]
            struct Body {
                note: String,
                mode: String,
            }
            let Some(body) = raw.and_then(|s| serde_json::from_str::<Body>(s).ok()) else {
                return false;
            };
            if !valid_note(&body.note) || !matches!(body.mode.as_str(), "queue" | "interrupt") {
                return false;
            }
        }
        self.command.len() == 32
            && self
                .command
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && raw
                .and_then(|s| serde_json::from_str::<Self>(s).ok())
                .as_ref()
                == Some(self)
    }
}

fn valid_note(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 2048 && !text.contains('\0')
}

pub(crate) fn pending_for_run(
    c: &Connection,
    run: RunId,
) -> Result<Option<StopRequest>, StoreError> {
    let (status, generation) = current_status(c, run)?;
    pending(c, run, status, generation)
}

fn pending(
    c: &Connection,
    run: RunId,
    status: RunStatus,
    generation: u64,
) -> Result<Option<StopRequest>, StoreError> {
    pending_command(c, run, status, generation, false)
}

fn pending_command(
    c: &Connection,
    run: RunId,
    status: RunStatus,
    generation: u64,
    correction: bool,
) -> Result<Option<StopRequest>, StoreError> {
    if !matches!(
        status,
        RunStatus::Running | RunStatus::Pausing | RunStatus::Cancelling | RunStatus::Paused
    ) {
        return Ok(None);
    }
    let row: Option<(String, Option<String>)> = c
        .query_row(
            "SELECT a.payload,
               (SELECT p.payload FROM events p WHERE p.seq=a.seq-1 AND p.run_id=a.run_id
                AND p.kind='control.requested' AND p.actor='user' AND p.schema_v=?2
                AND p.tainted=0 AND p.blob_ref IS NULL AND length(CAST(p.payload AS BLOB))<=CASE WHEN ?3 THEN 16384 ELSE 512 END)
             FROM events a WHERE a.run_id=?1 AND a.kind='control.ack'
             AND a.actor='runtime' AND a.tainted=0 AND a.blob_ref IS NULL AND a.schema_v=?2
             AND CASE WHEN ?3 THEN json_extract(a.payload,'$.action')='correct' AND length(json_extract(a.payload,'$.command'))=32
                ELSE json_extract(a.payload,'$.action') IN ('pause','cancel','resume') END
             ORDER BY a.seq DESC LIMIT 1",
            rusqlite::params![id_sql(run), za_protocol::SCHEMA_V,correction],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((row, input)) = row else {
        return Ok(None);
    };
    let data: serde_json::Value =
        serde_json::from_str(&row).map_err(|_| events::corrupt("control.ack"))?;
    if data["status"] != "pending_safe_point" {
        return Ok(None);
    }
    let request: StopRequest =
        serde_json::from_value(data).map_err(|_| events::corrupt("control.ack"))?;
    let active = if correction {
        request.generation <= generation
    } else {
        active_generation(status, generation, request.generation)
    };
    if !active {
        return Ok(None);
    }
    if !request.matches_input(input.as_deref()) {
        return Err(events::corrupt("control.requested"));
    }
    Ok(Some(request))
}

fn active_generation(status: RunStatus, generation: u64, requested: u64) -> bool {
    let depth = match status {
        RunStatus::Running | RunStatus::Paused => 0,
        RunStatus::Pausing => 1,
        RunStatus::Cancelling => 2,
        _ => return false,
    };
    generation
        .checked_sub(requested)
        .is_some_and(|delta| delta <= depth)
}

pub(crate) fn can_dispatch(c: &Connection, run: RunId) -> Result<bool, StoreError> {
    let (status, generation) = current_status(c, run)?;
    Ok(matches!(status, RunStatus::Queued | RunStatus::Running)
        && pending(c, run, status, generation)?.is_none())
}

pub(crate) fn cancel_pending(c: &Connection, run: RunId) -> Result<bool, StoreError> {
    let (status, generation) = current_status(c, run)?;
    Ok(pending(c, run, status, generation)?.is_some_and(|r| r.action == StopAction::Cancel))
}

fn ack(
    c: &Connection,
    dir: &Path,
    run: RunId,
    request: &StopRequest,
    status: &str,
) -> Result<(), StoreError> {
    let mut payload = json!(request);
    payload["status"] = json!(status);
    // Keep the receipt next to its proof (control/report.rs): immediately
    // before run.status for cancel, immediately after control.applied for correct.
    if status == "applied" && request.action == StopAction::Cancel {
        revision::record(c, dir, run, request)?;
    }
    events::insert(c, dir, &runtime_event(run, EventKind::ControlAck, payload))?;
    if status == "applied" && request.action == StopAction::Correct {
        revision::record(c, dir, run, request)?;
    }
    Ok(())
}

/// Для корня безопасная точка наступает до запуска цикла. Все четыре
/// события и run.status записываются одним изменением с проверкой поколения.
pub(crate) fn resume_top(
    c: &Connection,
    dir: &Path,
    run: RunId,
    from: RunStatus,
    generation: u64,
) -> Result<(), StoreError> {
    if !matches!(from, RunStatus::Paused | RunStatus::BlockedOnBudget)
        || !c.query_row(
            "SELECT role='top' AND parent_id IS NULL AND root_id=id FROM runs WHERE id=?1",
            [id_sql(run)],
            |r| r.get::<_, bool>(0),
        )?
        || pending(c, run, from, generation)?.is_some()
    {
        return Err(StoreError::Bus("нет приостановленной основной задачи"));
    }
    let request = StopRequest {
        generation,
        action: StopAction::Resume,
        command: uuid::Uuid::now_v7().simple().to_string(),
    };
    let mut input = runtime_event(run, EventKind::ControlRequested, json!(request));
    input.actor = Actor::User;
    events::insert(c, dir, &input)?;
    ack(c, dir, run, &request, "pending_safe_point")?;
    events::insert(
        c,
        dir,
        &runtime_event(run, EventKind::ControlApplied, json!(request)),
    )?;
    ack(c, dir, run, &request, "applied")
}

pub(crate) fn applied_correction(
    c: &Connection,
    dir: &Path,
    run: RunId,
    payload: &serde_json::Value,
) -> Result<(), StoreError> {
    let (status, generation) = current_status(c, run)?;
    if let Some(command) = payload["command"].as_str().filter(|s| s.len() == 16) {
        if status == RunStatus::Running && payload == &json!({"action":"correct","command":command})
        {
            top::finish(c, dir, run, generation, Some(command))?;
        }
        return Ok(());
    }
    if let Some(request) = pending_command(c, run, status, generation, true)?
        && payload == &json!({"action":"correct","command":request.command})
    {
        ack(c, dir, run, &request, "applied")?;
    }
    Ok(())
}

pub(crate) fn settle(
    c: &Connection,
    dir: &Path,
    run: RunId,
    from: RunStatus,
    to: RunStatus,
    generation: u64,
) -> Result<(), StoreError> {
    if to == RunStatus::Pausing {
        return Ok(());
    }
    // Уточнение переживает командную паузу. При завершении оно не должно
    // выглядеть применённым только из-за того, что исполнитель закончил ход.
    if to.is_terminal() {
        top::finish(c, dir, run, generation, None)?;
        if let Some(request) = pending_command(c, run, from, generation, true)? {
            ack(c, dir, run, &request, "rejected")?;
        }
    }
    if let Some(request) = pending(c, run, from, generation)? {
        if to == RunStatus::Cancelling && request.action == StopAction::Cancel {
            return Ok(());
        }
        let applied = matches!(
            (request.action, to),
            (StopAction::Pause, RunStatus::Paused)
                | (StopAction::Cancel, RunStatus::Cancelled)
                | (StopAction::Resume, RunStatus::Running)
        );
        ack(
            c,
            dir,
            run,
            &request,
            if applied { "applied" } else { "rejected" },
        )?;
    }
    Ok(())
}

// A local interactive command addresses the current top run. The caller of a
// versioned command, a peer or a worker always supplies the expected generation.
enum StopTarget {
    InteractivePause,
    Active,
    Top(u64),
    Worker {
        root: RunId,
        generation: u64,
    },
    Peer {
        origin: remote::Origin,
        generation: u64,
    },
}

impl ProjectStore {
    /// Явная команда могла сохраниться ещё до перехода в paused.
    /// Показываем её при выборе запуска даже после аварийного выхода.
    pub async fn pending_stops(&self) -> Result<Vec<(RunId, StopAction)>, StoreError> {
        self.read(move |c| {
            let mut query = c.prepare(
                "SELECT id FROM runs WHERE parent_id IS NULL AND role='top'
                 AND status IN ('running','pausing','cancelling') AND EXISTS
                 (SELECT 1 FROM events WHERE run_id=runs.id AND kind='control.ack')
                 ORDER BY updated_at DESC,id DESC",
            )?;
            let mut found = Vec::new();
            for id in query.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
                let run = RunId(events::uuid(&id?)?);
                let (status, generation) = current_status(c, run)?;
                if let Some(request) = pending(c, run, status, generation)? {
                    found.push((run, request.action));
                    if found.len() == 10 {
                        break;
                    }
                }
            }
            Ok(found)
        })
        .await
    }

    /// Только контроллер пользователя вызывает этот метод. Повтор, пока
    /// рантайм ищет безопасную точку, возвращает прежний идентификатор.
    pub async fn request_stop(
        &self,
        run: RunId,
        generation: u64,
        action: StopAction,
    ) -> Result<StopRequest, StoreError> {
        if matches!(action, StopAction::Resume | StopAction::Correct) {
            return Err(StoreError::Bus("используйте команду ввода или /resume"));
        }
        self.record_stop(run, action, StopTarget::Top(generation), None)
            .await
    }

    /// Pause the foreground run from a local UI or terminal. The request and
    /// pending receipt commit together before signalling the loop (SWM-063).
    /// A pause is reversible and uses the journal's configured durability
    /// (CORE-005). NORMAL survives process termination. A power failure can
    /// lose the latest transactions. FULL still synchronizes every commit.
    pub async fn request_interactive_pause(&self, run: RunId) -> Result<StopRequest, StoreError> {
        self.record_stop(run, StopAction::Pause, StopTarget::InteractivePause, None)
            .await
    }

    /// Pause or cancel the locally controlled top run. Select its generation
    /// inside the durable write transaction so busy history readers cannot
    /// delay the command. Versioned callers must use `request_stop`.
    pub async fn request_active_stop(
        &self,
        run: RunId,
        action: StopAction,
    ) -> Result<StopRequest, StoreError> {
        if !matches!(action, StopAction::Pause | StopAction::Cancel) {
            return Err(StoreError::Bus("используйте команду ввода или /resume"));
        }
        self.record_stop(run, action, StopTarget::Active, None)
            .await
    }

    /// Контроллер пользователя передаёт активный корень независимо от адреса из UI.
    pub async fn request_worker_control(
        &self,
        root: RunId,
        worker: RunId,
        generation: u64,
        action: StopAction,
    ) -> Result<StopRequest, StoreError> {
        if action == StopAction::Correct {
            return Err(StoreError::Bus("нужен текст уточнения"));
        }
        self.record_stop(
            worker,
            action,
            StopTarget::Worker { root, generation },
            None,
        )
        .await
    }

    pub async fn request_worker_correction(
        &self,
        root: RunId,
        worker: RunId,
        generation: u64,
        note: String,
        interrupt: bool,
    ) -> Result<StopRequest, StoreError> {
        if !valid_note(&note) {
            return Err(StoreError::Bus("нужно уточнение до 2048 байт"));
        }
        self.record_stop(
            worker,
            StopAction::Correct,
            StopTarget::Worker { root, generation },
            Some((note, interrupt)),
        )
        .await
    }

    async fn record_stop(
        &self,
        run: RunId,
        action: StopAction,
        target: StopTarget,
        correction: Option<(String, bool)>,
    ) -> Result<StopRequest, StoreError> {
        let dir = self.dir();
        // Only a reversible local pause may use the journal default. Remote
        // commands, lease expiry, workers and cancellation retain FULL.
        let local_pause = matches!(target, StopTarget::InteractivePause)
            && action == StopAction::Pause
            && correction.is_none();
        let save = move |c: &Connection| {
            // A replayed peer command must keep its original receipt even
            // when the run has since advanced to another generation.
            if let StopTarget::Peer { origin, generation } = &target
                && let Some(previous) = origin.lookup(c, run, *generation, action)?
            {
                return Ok(previous);
            }
            let (status, current) = current_status(c, run)?;
            let (generation, root, remote) = match target {
                StopTarget::Active | StopTarget::InteractivePause => (current, None, None),
                StopTarget::Top(g) => (g, None, None),
                StopTarget::Worker { root, generation } => (generation, Some(root), None),
                StopTarget::Peer { origin, generation } => (generation, None, Some(origin)),
            };
            if current != generation {
                return Err(StoreError::StaleGeneration { current });
            }
            if let Some(parent) = root {
                let allowed = match action {
                    StopAction::Pause => status == RunStatus::Running,
                    StopAction::Resume | StopAction::Correct => {
                        (action == StopAction::Correct && status == RunStatus::Running)
                            || (status == RunStatus::Paused
                                && receipts(c, &dir, run)?
                                    .iter()
                                    .rev()
                                    .find(|r| r.request.action != StopAction::Correct)
                                    .is_some_and(|r| {
                                        r.status == StopStatus::Applied
                                            && r.request.action == StopAction::Pause
                                            && generation.checked_sub(r.request.generation)
                                                == Some(2)
                                    }))
                    }
                    StopAction::Cancel => matches!(
                        status,
                        RunStatus::Running | RunStatus::Pausing | RunStatus::Paused
                    ),
                };
                if !allowed
                    || !c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM runs w JOIN runs p ON p.id=w.parent_id
                     WHERE w.id=?1 AND w.role='worker' AND w.root_id=p.id
                     AND p.id=?2 AND p.role='top' AND p.parent_id IS NULL
                     AND p.root_id=p.id AND p.status='running' AND w.project_id=p.project_id)",
                        rusqlite::params![id_sql(run), id_sql(parent)],
                        |r| r.get::<_, bool>(0),
                    )?
                    || pending(c, parent, RunStatus::Running, current_status(c, parent)?.1)?
                        .is_some()
                {
                    return Err(StoreError::Bus("нет активного исполнителя в этой задаче"));
                }
            } else if !matches!(status, RunStatus::Running | RunStatus::Pausing)
                || !c.query_row(
                    "SELECT role='top' AND parent_id IS NULL FROM runs WHERE id=?1",
                    [id_sql(run)],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(StoreError::Bus("нет активного верхнего запуска"));
            }
            if let Some(prior) = pending(c, run, status, current)? {
                if correction.is_some() {
                    return Err(StoreError::Bus("уже есть команда смены статуса"));
                }
                if prior.action == action {
                    if let Some(origin) = remote {
                        origin.save(c, run, generation, &prior)?;
                    }
                    return Ok(prior);
                }
                if prior.action == StopAction::Cancel {
                    return Err(StoreError::Bus("отмена уже запрошена"));
                }
                ack(c, &dir, run, &prior, "rejected")?;
            }
            let request = StopRequest {
                generation,
                action,
                command: uuid::Uuid::now_v7().simple().to_string(),
            };
            let mut input = runtime_event(run, EventKind::ControlRequested, json!(request));
            if let Some((note, interrupt)) = correction {
                if pending_command(c, run, status, current, true)?.is_some() {
                    return Err(StoreError::Bus(
                        "исполнитель ещё не принял предыдущее уточнение",
                    ));
                }
                input.payload["note"] = json!(note);
                input.payload["mode"] = json!(if interrupt { "interrupt" } else { "queue" });
            }
            input.actor = Actor::User;
            events::insert(c, &dir, &input)?;
            ack(c, &dir, run, &request, "pending_safe_point")?;
            if action == StopAction::Cancel {
                if let Some(parent) = root {
                    crate::bus::withdraw_assignments(c, &dir, parent, Some(run))?;
                } else {
                    crate::bus::withdraw_pending(c, &dir, run)?;
                }
            }
            if let Some(origin) = remote {
                origin.save(c, run, generation, &request)?;
            }
            Ok(request)
        };
        if local_pause {
            let start = tracing::enabled!(tracing::Level::DEBUG).then(std::time::Instant::now);
            let result = self
                .submit(save, crate::writer::Commit::InteractivePause)
                .await;
            if let Some(start) = start {
                tracing::debug!(za_pause_store_us = start.elapsed().as_micros() as u64);
            }
            result
        } else {
            self.write_durable(save).await
        }
    }

    pub async fn pending_stop(&self, run: RunId) -> Result<Option<StopRequest>, StoreError> {
        self.read(move |c| pending_for_run(c, run)).await
    }
}
