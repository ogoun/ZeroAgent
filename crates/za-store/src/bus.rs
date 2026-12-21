//! Адресные сообщения SWM-020…025. Внутреннее пробуждение не содержит данных.
//! Получатели и подтверждения живут в SQLite и переживают завершение процесса.
use crate::{
    ProjectStore, StoreError,
    events::{self, name_of, parse_name, seq_from, seq_sql, uuid},
    runs::id_sql,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use za_protocol::{Actor, EffectKey, EventKind, NewEvent, RunId, RunRole, RunStatus, Seq};

const RATE: i64 = 32;
const MAX_BYTES: usize = 8192;
const DENIED: StoreError = StoreError::Bus("недопустимый адресат или состояние");
const BAD_KEY: StoreError = StoreError::Bus("конфликт ключа сообщения");
const STALE: StoreError = StoreError::Bus("устаревшая версия или аренда задачи");

mod constraints;
mod read_batch;
pub use read_batch::READ_BATCH;
mod revision;
pub use constraints::Constraints;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[serde(rename = "work_item.created")]
    WorkItem,
    Finding,
    ChangeNotice,
    Question,
    Artifact,
    Status,
}

#[derive(Debug, Clone)]
pub enum Address {
    Run(RunId),
    Topic(String),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub seq: Seq,
    pub sender: RunId,
    pub topic: Option<String>,
    pub kind: Kind,
    pub body: String,
    pub tainted: bool,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Message")
            .field("seq", &self.seq)
            .field("sender", &self.sender)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    Draft,
    Ready,
    Running,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Work {
    pub id: Seq,
    pub state: WorkState,
    pub version: u32,
    pub lease_epoch: u32,
    pub worker: Option<RunId>,
    pub expires_ms: Option<i64>,
}

/// Квитанция координатора. Состояние, версия и эпоха входят в то же
/// событие work.changed. Текст ответа исполнителя сюда не попадает.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileResult {
    pub path: String,
    pub before: String,
    pub after: String,
    /// Квитанция чтения конечной версии. В прежних журналах ссылки нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_receipt: Option<Seq>,
}

impl FileResult {
    pub(crate) fn matches(
        &self,
        c: &Connection,
        item: i64,
        child: RunId,
    ) -> Result<bool, StoreError> {
        let valid = |s: &str| blake3::Hash::from_hex(s).is_ok();
        if !valid(&self.before) || !valid(&self.after) {
            return Ok(false);
        }
        if let Some(seq) = self.read_receipt
            && !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects f
                 JOIN events e ON e.seq=f.receipt_seq AND e.run_id=f.run_id
                 JOIN events i ON i.seq=f.intent_seq AND i.run_id=f.run_id
                 WHERE f.run_id=?1 AND e.seq=?2 AND i.seq>?3 AND i.seq<e.seq
                 AND e.kind='effect.receipt' AND i.kind='effect.intent'
                 AND e.actor='runtime' AND i.actor='runtime' AND e.tainted=0 AND i.tainted=0
                 AND e.schema_v=1 AND i.schema_v=1
                 AND json_extract(i.payload,'$.name')='read'
                 AND f.class='read_only' AND json_extract(i.payload,'$.class')=f.class
                 AND json_type(i.payload,'$.args')='object'
                 AND ((f.blob_ref IS NULL AND json_type(e.payload,'$.result_blob') IS NULL
                       AND json_type(e.payload,'$.result')='object'
                       AND json_extract(e.payload,'$.result.outcome')='ok'
                       AND json_type(e.payload,'$.result.value.is_error')='false'
                       AND length(json_extract(e.payload,'$.result.value.read_stamp.target'))=64
                       AND length(json_extract(e.payload,'$.result.value.read_stamp.basis'))=64)
                   OR (f.blob_ref IS NOT NULL AND json_type(e.payload,'$.result') IS NULL
                       AND json_extract(e.payload,'$.result_blob')=f.blob_ref))
                 AND json_extract(i.payload,'$.key')=f.effect_key
                 AND json_extract(e.payload,'$.key')=f.effect_key)",
                params![id_sql(child), seq_sql(seq), item],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        Ok(c.query_row(
            "SELECT count(*)=1 AND max(path)=?2 FROM work_scope WHERE item=?1 AND writable=1",
            params![item, self.path.to_lowercase()],
            |r| r.get(0),
        )?)
    }
}

enum Action {
    Configure {
        version: u32,
        constraints: Constraints,
    },
    Approve {
        version: u32,
    },
    Assign {
        version: u32,
        worker: RunId,
    },
    Heartbeat {
        epoch: u32,
    },
    Finish {
        epoch: u32,
    },
}

fn work(c: &Connection, id: Seq, run: RunId) -> Result<Work, StoreError> {
    let mut stmt = c.prepare(
        "SELECT state,version,lease_epoch,lease_owner,lease_expires FROM work_items
        WHERE id=?1 AND (owner=?2 OR lease_owner=?2)",
    )?;
    let mut rows = stmt.query(params![seq_sql(id), id_sql(run)])?;
    let r = rows.next()?.ok_or(DENIED)?;
    Ok(Work {
        id,
        state: parse_name(r.get(0)?, "work.state")?,
        version: r.get(1)?,
        lease_epoch: r.get(2)?,
        worker: r
            .get::<_, Option<Vec<u8>>>(3)?
            .map(|p| uuid(&p).map(RunId))
            .transpose()?,
        expires_ms: r.get(4)?,
    })
}

#[derive(Clone)]
pub struct Mailbox {
    store: ProjectStore,
    run: RunId,
    mask: Arc<dyn Fn(&str) -> String + Send + Sync>,
}

impl ProjectStore {
    /// Отправителя и маску задаёт рантайм. В аргументах модели их нет.
    pub fn mailbox(
        &self,
        run: RunId,
        mask: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Mailbox {
        Mailbox {
            store: self.clone(),
            run,
            mask: Arc::new(mask),
        }
    }
}

fn topic_ok(topic: &str) -> bool {
    (1..=64).contains(&topic.len())
        && topic
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

struct Member {
    root: RunId,
    role: RunRole,
    parent: Option<RunId>,
    status: RunStatus,
}

fn member(c: &Connection, id: RunId) -> Result<Member, StoreError> {
    let (root, parent, role, status): (Vec<u8>, Option<Vec<u8>>, String, String) = c
        .query_row(
            "SELECT a.root_id,a.parent_id,a.role,a.status FROM runs a JOIN runs r ON r.id=a.root_id
         AND a.project_id=r.project_id WHERE a.id=?1",
            [id_sql(id)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(DENIED)?;
    let status = parse_name::<RunStatus>(status, "status")?;
    if status.is_terminal() {
        return Err(DENIED);
    }
    Ok(Member {
        status,
        root: RunId(uuid(&root)?),
        role: parse_name(role, "role")?,
        parent: parent.map(|p| uuid(&p).map(RunId)).transpose()?,
    })
}

fn recipients(
    c: &Connection,
    sender: RunId,
    root: RunId,
    to: Option<RunId>,
    topic: Option<&str>,
    kind: Kind,
) -> Result<Vec<RunId>, StoreError> {
    if let Some(id) = to {
        let receiver = member(c, id)?;
        if sender == id
            || root != receiver.root
            || (kind == Kind::WorkItem && receiver.role == RunRole::Worker)
        {
            return Err(DENIED);
        }
        return Ok(vec![id]);
    }
    if kind == Kind::WorkItem {
        return Err(DENIED);
    }
    let mut stmt = c.prepare(
        "SELECT b.recipient,r.status FROM bus_subscriptions b JOIN runs r ON r.id=b.recipient
        WHERE b.swarm_id=?1 AND b.topic=?2 AND b.recipient!=?3 ORDER BY b.recipient",
    )?;
    let mut rows = stmt.query(params![id_sql(root), topic, id_sql(sender)])?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next()? {
        if !parse_name::<RunStatus>(row.get(1)?, "status")?.is_terminal() {
            ids.push(RunId(uuid(&row.get::<_, Vec<u8>>(0)?)?));
            if ids.len() > 32 {
                return Err(StoreError::Bus("слишком много получателей"));
            }
        }
    }
    if ids.is_empty() {
        return Err(DENIED);
    }
    Ok(ids)
}

enum Unfinished {
    Retry,
    RequireApproval,
}

/// Отзываем разрешения в транзакции команды владельца. До пробуждения
/// исполнителей ни старый heartbeat, ни запоздалый результат уже не пройдут.
pub(crate) fn withdraw_pending(
    c: &Connection,
    dir: &std::path::Path,
    run: RunId,
) -> Result<(), StoreError> {
    withdraw_assignments(c, dir, run, None)
}

pub(crate) fn withdraw_assignments(
    c: &Connection,
    dir: &std::path::Path,
    run: RunId,
    worker: Option<RunId>,
) -> Result<(), StoreError> {
    let mut ids = c.prepare(
        "SELECT id FROM work_items WHERE owner=?1 AND state IN ('running','ready')
         AND (?2 IS NULL OR (state='running' AND lease_owner=?2)) ORDER BY id",
    )?;
    let items = ids
        .query_map(params![id_sql(run), worker.map(id_sql)], |r| {
            r.get::<_, i64>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for item in items {
        let id = seq_from(item)?;
        c.execute(
            "UPDATE work_items SET state='draft',version=version+1,lease_owner=NULL,lease_expires=NULL WHERE id=?1",
            [item],
        )?;
        events::insert(
            c,
            dir,
            &NewEvent {
                run_id: run,
                parent_seq: Some(id),
                actor: Actor::Runtime,
                kind: EventKind::WorkChanged,
                payload: json!(work(c, id, run)?),
                tainted: false,
            },
        )?;
    }
    Ok(())
}

impl ProjectStore {
    /// Ввод пользователя и отзыв назначений при срочной правке фиксируются
    /// одним COMMIT. Запись произвольного события в журнал прав не меняет.
    pub async fn record_input(&self, input: NewEvent) -> Result<Seq, StoreError> {
        if input.actor != Actor::User
            || input.tainted
            || !match input.kind {
                EventKind::TurnInput => input.payload["text"].is_string(),
                EventKind::ControlRequested => {
                    input.payload["action"] == "correct"
                        && input.payload["note"].is_string()
                        && input.payload["command"].is_string()
                }
                _ => false,
            }
        {
            return Err(DENIED);
        }
        let dir = self.dir();
        self.write_durable(move |c| {
            let seq = events::insert(c, &dir, &input)?;
            if input.payload["mode"] == "interrupt" {
                withdraw_pending(c, &dir, input.run_id)?;
            }
            Ok(seq)
        })
        .await
    }
}

impl Mailbox {
    /// После остановки непосредственного потомка снимаем его оставшиеся
    /// аренды. Только подтверждённый результат действующей аренды завершает
    /// задачу. При штатном восстановлении работа возвращается в ready.
    pub async fn retire_worker(
        &self,
        child: RunId,
        completed: Option<(Seq, u32)>,
    ) -> Result<bool, StoreError> {
        self.retire(child, completed, None, Unfinished::Retry).await
    }

    /// После отмены или срочной смены задания действующие назначения
    /// остановленного исполнителя требуют нового одобрения владельца.
    pub async fn withdraw_worker(&self, child: RunId) -> Result<(), StoreError> {
        self.retire(child, None, None, Unfinished::RequireApproval)
            .await
            .map(|_| ())
    }

    /// Устаревший ответ не снимает новую аренду. Отказ проверки файла
    /// обрабатывается координатором как обычное завершение без результата.
    pub async fn accept_file(
        &self,
        child: RunId,
        lease: Work,
        result: FileResult,
    ) -> Result<bool, StoreError> {
        if lease.worker != Some(child)
            || lease.state != WorkState::Running
            || (self.mask)(&result.path) != result.path
        {
            return Err(DENIED);
        }
        self.retire(
            child,
            Some((lease.id, lease.lease_epoch)),
            Some((lease.version, result)),
            Unfinished::Retry,
        )
        .await
    }

    async fn retire(
        &self,
        child: RunId,
        completed: Option<(Seq, u32)>,
        file: Option<(u32, FileResult)>,
        unfinished: Unfinished,
    ) -> Result<bool, StoreError> {
        let run = self.run;
        let dir = self.store.dir();
        let done = self.store.write_durable(move |c| {
            let actor = member(c, run)?;
            let status = c.query_row(
                "SELECT status FROM runs WHERE id=?1 AND parent_id=?2 AND role='worker' AND root_id=?3",
                params![id_sql(child), id_sql(run), id_sql(actor.root)],
                |r| r.get::<_, String>(0),
            ).optional()?.ok_or(DENIED)?;
            let status = parse_name::<RunStatus>(status, "status")?;
            if !status.is_terminal() || actor.role == RunRole::Worker {
                return Err(DENIED);
            }
            let now = jiff::Timestamp::now().as_millisecond();
            let items = c.prepare(
                "SELECT id FROM work_items WHERE owner=?1 AND lease_owner=?2 AND state='running' ORDER BY id"
            )?.query_map(params![id_sql(run), id_sql(child)], |r| r.get::<_,i64>(0))?
                .collect::<Result<Vec<_>,_>>()?;
            let mut done = false;
            for item in items {
                let id = seq_from(item)?;
                let current = work(c, id, run)?;
                let expected = completed == Some((id, current.lease_epoch));
                if let Some((version, result)) = &file {
                    if !expected || current.version != *version {
                        continue;
                    }
                    if !result.matches(c,item,child)? {
                        return Err(DENIED);
                    }
                }
                let accepted = expected && status == RunStatus::Done
                    && current.expires_ms.is_some_and(|t| t > now);
                if accepted {
                    c.execute("UPDATE work_items SET state='done',version=version+1,lease_expires=NULL WHERE id=?1", [item])?;
                    constraints::change_notice(c, &dir, child, actor.root, id, now)?;
                    done = true;
                } else {
                    let state = match unfinished {
                        Unfinished::Retry => "ready",
                        Unfinished::RequireApproval => "draft",
                    };
                    c.execute("UPDATE work_items SET state=?2,version=version+1,lease_owner=NULL,lease_expires=NULL WHERE id=?1", params![item,state])?;
                }
                let mut payload = json!(work(c, id, run)?);
                if accepted && let Some((_,result)) = &file {
                    payload["result"] = json!(result);
                }
                events::insert(c,&dir,&NewEvent{
                    run_id:run,parent_seq:Some(id),actor:Actor::Runtime,kind:EventKind::WorkChanged,
                    payload,tainted:false
                })?;
            }
            Ok(done)
        }).await?;
        if done {
            self.store.inner.wake.send_replace(());
        }
        Ok(done)
    }

    pub async fn work_item(&self, id: Seq) -> Result<Work, StoreError> {
        let run = self.run;
        self.store.read(move |c| work(c, id, run)).await
    }

    /// При восстановлении снова проверяем назначение и принадлежность квитанции.
    pub async fn confirms_file(
        &self,
        expected: Work,
        result: FileResult,
    ) -> Result<bool, StoreError> {
        let run = self.run;
        self.store
            .read(move |c| {
                let Some(child) = expected.worker else {
                    return Ok(false);
                };
                let current = work(c, expected.id, run)?;
                if current != expected || current.state != WorkState::Done {
                    return Ok(false);
                }
                result.matches(c, seq_sql(expected.id), child)
            })
            .await
    }

    /// Условия задаёт владелец, пока предложение остаётся черновиком.
    pub async fn configure(
        &self,
        id: Seq,
        version: u32,
        mut constraints: Constraints,
    ) -> Result<Work, StoreError> {
        constraints.validate(&*self.mask)?;
        self.transition(
            id,
            Action::Configure {
                version,
                constraints,
            },
        )
        .await
    }

    /// Явное решение владельца очереди. Никакое сообщение его не заменяет.
    pub async fn approve(&self, id: Seq, version: u32) -> Result<Work, StoreError> {
        self.transition(id, Action::Approve { version }).await
    }

    /// Назначение планировщиком. Исполнитель должен быть прямым потомком владельца.
    pub async fn assign(&self, id: Seq, version: u32, worker: RunId) -> Result<Work, StoreError> {
        self.transition(id, Action::Assign { version, worker })
            .await
    }

    pub async fn heartbeat(&self, id: Seq, epoch: u32) -> Result<Work, StoreError> {
        self.transition(id, Action::Heartbeat { epoch }).await
    }

    pub async fn finish(&self, id: Seq, epoch: u32) -> Result<Work, StoreError> {
        self.transition(id, Action::Finish { epoch }).await
    }

    /// Выбор и захват в одной транзакции. Только утверждённые задания
    /// с явной областью чтения. Номер связывает задание с планом владельца.
    /// Права на чтение файлов по-прежнему проверяет исполнитель.
    pub async fn claim_next_read(&self, worker: RunId) -> Result<Option<Work>, StoreError> {
        let run = self.run;
        let dir = self.store.dir();
        self.store
            .write_durable(move |c| Self::claim_one(c, &dir, run, worker))
            .await
    }

    fn claim_one(
        c: &Connection,
        dir: &std::path::Path,
        run: RunId,
        worker: RunId,
    ) -> Result<Option<Work>, StoreError> {
        let owner = member(c, run)?;
        let child = member(c, worker)?;
        if owner.role == RunRole::Worker
            || child.role != RunRole::Worker
            || child.parent != Some(run)
            || child.root != owner.root
        {
            return Err(DENIED);
        }
        for agent in [run, worker, owner.root] {
            if !crate::control::can_dispatch(c, agent)? {
                return Err(DENIED);
            }
        }
        let now = jiff::Timestamp::now().as_millisecond();
        let next: Option<(i64, u32)> = c
            .query_row(
                "SELECT w.id,w.version FROM work_items w
             WHERE w.owner=?1 AND (w.state='ready' OR (w.state='running' AND w.lease_expires<=?2))
             AND EXISTS(SELECT 1 FROM work_scope s WHERE s.item=w.id AND s.writable=0)
             AND NOT EXISTS(SELECT 1 FROM work_scope s WHERE s.item=w.id AND s.writable=1)
             AND NOT EXISTS(SELECT 1 FROM work_deps d JOIN work_items p ON p.id=d.prerequisite
                            WHERE d.item=w.id AND p.state!='done')
             AND NOT EXISTS(SELECT 1 FROM work_items a WHERE a.lease_owner=?3
                            AND a.state='running' AND a.lease_expires>?2)
             ORDER BY w.id LIMIT 1",
                params![id_sql(run), now, id_sql(worker)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        next.map(|(id, version)| {
            Self::apply_work(
                c,
                dir,
                run,
                seq_from(id)?,
                Action::Assign { version, worker },
                now,
            )
        })
        .transpose()
    }

    async fn transition(&self, id: Seq, action: Action) -> Result<Work, StoreError> {
        let run = self.run;
        let dir = self.store.dir();
        let notify = matches!(action, Action::Finish { .. });
        let result = self
            .store
            .write_durable(move |c| {
                Self::apply_work(
                    c,
                    &dir,
                    run,
                    id,
                    action,
                    jiff::Timestamp::now().as_millisecond(),
                )
            })
            .await?;
        if notify {
            self.store.inner.wake.send_replace(());
        }
        Ok(result)
    }

    fn apply_work(
        c: &Connection,
        dir: &std::path::Path,
        run: RunId,
        id: Seq,
        action: Action,
        now: i64,
    ) -> Result<Work, StoreError> {
        let actor = member(c, run)?;
        if actor.status == RunStatus::Cancelling
            || (matches!(action, Action::Approve { .. } | Action::Assign { .. })
                && crate::control::cancel_pending(c, actor.root)?)
        {
            return Err(DENIED);
        }
        let expiry = now + 60_000;
        let changed=match action {
            Action::Configure{version, ref constraints} if actor.role!=RunRole::Worker =>
                constraints.configure(c, run, id, version)?,
            Action::Approve{version} if actor.role!=RunRole::Worker =>c.execute(
                "UPDATE work_items SET state='ready',version=version+1
                 WHERE id=?1 AND owner=?2 AND version=?3 AND state='draft'
                   AND NOT EXISTS(SELECT 1 FROM work_deps d JOIN work_items w ON d.prerequisite=w.id
                                   WHERE d.item=?1 AND w.state!='done')",
                params![seq_sql(id),id_sql(run),version])?,
            Action::Assign{version,worker} if actor.role!=RunRole::Worker =>{
                let target=member(c,worker)?;
                if target.role!=RunRole::Worker || target.parent!=Some(run) || target.root!=actor.root
                    || crate::control::cancel_pending(c, worker)? {return Err(DENIED);}
                constraints::check_scope(c,id,now)?;
                c.execute("UPDATE work_items SET state='running',version=version+1,
                     lease_owner=?4,lease_epoch=lease_epoch+1,lease_expires=?5
                     WHERE id=?1 AND owner=?2 AND version=?3 AND
                     (state='ready' OR (state='running' AND lease_expires<=?6))
                     AND NOT EXISTS(SELECT 1 FROM work_items WHERE lease_owner=?4 AND state='running' AND lease_expires>?6)",
                     params![seq_sql(id),id_sql(run),version,id_sql(worker),expiry,now])?
            }
            Action::Heartbeat{epoch}=>c.execute("UPDATE work_items SET lease_expires=?5
                 WHERE id=?1 AND lease_owner=?2 AND lease_epoch=?3 AND state='running' AND lease_expires>?4",
                params![seq_sql(id),id_sql(run),epoch,now,expiry])?,
            Action::Finish{epoch}=>c.execute("UPDATE work_items SET state='done',version=version+1,lease_expires=NULL
                 WHERE id=?1 AND lease_owner=?2 AND lease_epoch=?3 AND state='running' AND lease_expires>?4",
                params![seq_sql(id),id_sql(run),epoch,now])?,
            _=>return Err(DENIED),
        };
        if changed != 1 {
            return Err(STALE);
        }
        let current = work(c, id, run)?;
        if matches!(action, Action::Finish { .. }) {
            constraints::change_notice(c, dir, run, actor.root, id, now)?;
        }
        if !matches!(action, Action::Heartbeat { .. }) {
            events::insert(
                c,
                dir,
                &NewEvent {
                    run_id: run,
                    parent_seq: Some(id),
                    actor: Actor::Runtime,
                    kind: EventKind::WorkChanged,
                    payload: json!(current),
                    tainted: false,
                },
            )?;
        }
        Ok(current)
    }

    /// Изменение подписки действует только на будущие публикации.
    pub async fn subscribe(&self, topic: String, enabled: bool) -> Result<(), StoreError> {
        if !topic_ok(&topic) || (self.mask)(&topic) != topic {
            return Err(DENIED);
        }
        let run = self.run;
        self.store
            .write_durable(move |c| {
                let root = member(c, run)?.root;
                let sql = if enabled {
                    "INSERT INTO bus_subscriptions VALUES(?1,?2,?3) ON CONFLICT DO NOTHING"
                } else {
                    "DELETE FROM bus_subscriptions WHERE swarm_id=?1 AND topic=?2 AND recipient=?3"
                };
                c.execute(sql, params![id_sql(root), topic, id_sql(run)])?;
                Ok(())
            })
            .await
    }

    /// Возврат после COMMIT. Повтор ключа с другим содержимым запрещён.
    pub async fn send(
        &self,
        key: EffectKey,
        address: Address,
        kind: Kind,
        text: &str,
    ) -> Result<Seq, StoreError> {
        let outgoing = self.prepare_send(key, address, kind, text)?;
        let dir = self.store.dir();
        let seq = self
            .store
            .write_durable(move |c| Self::publish(c, &dir, outgoing))
            .await?;
        self.store.inner.wake.send_replace(());
        Ok(seq)
    }

    fn prepare_send(
        &self,
        key: EffectKey,
        address: Address,
        kind: Kind,
        text: &str,
    ) -> Result<Outgoing, StoreError> {
        if text.trim().is_empty() || text.len() > MAX_BYTES {
            return Err(StoreError::Bus("ожидается от 1 до 8192 байт"));
        }
        let body = (self.mask)(text);
        if body.trim().is_empty()
            || body.len() > MAX_BYTES
            || key.0.is_empty()
            || key.0.len() > 128
            || key.0.starts_with("runtime:")
            || (self.mask)(&key.0) != key.0
        {
            return Err(BAD_KEY);
        }
        let (to, topic) = match address {
            Address::Run(id) => (Some(id), None),
            Address::Topic(t) if topic_ok(&t) && (self.mask)(&t) == t => (None, Some(t)),
            _ => return Err(DENIED),
        };
        Ok(Outgoing {
            sender: self.run,
            key,
            to,
            topic,
            kind,
            body,
        })
    }

    fn publish(
        c: &Connection,
        dir: &std::path::Path,
        outgoing: Outgoing,
    ) -> Result<Seq, StoreError> {
        let Outgoing {
            sender,
            key,
            to,
            topic,
            kind,
            body,
        } = outgoing;
        let name = name_of(kind)?;
        let duplicate = c
            .query_row(
                "SELECT seq,(to_run IS ?3 AND topic IS ?4 AND kind=?5 AND payload=?6)
            FROM bus_messages WHERE from_run=?1 AND idempotency_key=?2",
                params![id_sql(sender), key.0, to.map(id_sql), topic, name, body],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((seq, equal)) = duplicate {
            return if equal { seq_from(seq) } else { Err(BAD_KEY) };
        }
        let root = member(c, sender)?.root;
        let targets = recipients(c, sender, root, to, topic.as_deref(), kind)?;
        let now = jiff::Timestamp::now().as_millisecond();
        let count: i64 = c.query_row(
            "SELECT count(*) FROM bus_messages WHERE from_run=?1 AND created_at>?2",
            params![id_sql(sender), now - 60_000],
            |r| r.get(0),
        )?;
        if count >= RATE {
            return Err(StoreError::Bus("лимит сообщений за минуту"));
        }
        let seq = events::insert(
            c,
            dir,
            &NewEvent {
                run_id: sender,
                parent_seq: None,
                actor: Actor::Runtime,
                kind: EventKind::BusSent,
                payload: json!({"kind":kind,"recipients":targets.len()}),
                tainted: true,
            },
        )?;
        c.execute("INSERT INTO bus_messages(seq,swarm_id,from_run,to_run,topic,kind,payload,tainted,created_at,idempotency_key)
                   VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8,?9)",
                   params![seq_sql(seq),id_sql(root),id_sql(sender),to.map(id_sql),topic,name,body,now,key.0])?;
        for id in targets {
            c.execute(
                "INSERT INTO bus_delivery(seq,recipient) VALUES(?1,?2)",
                params![seq_sql(seq), id_sql(id)],
            )?;
            if kind == Kind::WorkItem {
                c.execute(
                    "INSERT INTO work_items(id,owner,state) VALUES(?1,?2,'draft')",
                    params![seq_sql(seq), id_sql(id)],
                )?;
            }
        }
        Ok(seq)
    }

    /// На границе шага. Повтор до ack возвращает исходный seq.
    pub async fn inbox(&self, limit: u16) -> Result<Vec<Message>, StoreError> {
        self.store.peer_inbox(self.run, limit).await
    }

    pub async fn ack(&self, id: Seq) -> Result<Seq, StoreError> {
        self.store.accept_peer(self.run, id).await
    }
}

impl ProjectStore {
    /// Чтение почты не требует полномочий отправителя.
    pub async fn peer_inbox(&self, run: RunId, limit: u16) -> Result<Vec<Message>, StoreError> {
        self.read(move |c| {
            let mut stmt = c.prepare(
                "SELECT b.seq,b.from_run,b.topic,b.kind,b.payload FROM bus_delivery d
                JOIN bus_messages b ON b.seq=d.seq WHERE d.recipient=?1 AND d.ack_seq IS NULL
                ORDER BY d.seq LIMIT ?2",
            )?;
            let mut rows = stmt.query(params![id_sql(run), limit.clamp(1, 32)])?;
            let mut messages = Vec::new();
            while let Some(r) = rows.next()? {
                messages.push(Message {
                    seq: seq_from(r.get(0)?)?,
                    sender: RunId(uuid(&r.get::<_, Vec<u8>>(1)?)?),
                    topic: r.get(2)?,
                    kind: parse_name(r.get(3)?, "kind")?,
                    body: r.get(4)?,
                    tainted: true,
                });
            }
            Ok(messages)
        })
        .await
    }
}

impl Mailbox {
    /// Подписка до запроса исключает окно потери пробуждения. Повтор чтения
    /// покрывает отмену отправителя после записи в SQLite, до send_replace.
    pub async fn wait_events(&self, wait: Duration) -> Result<Vec<Message>, StoreError> {
        let mut wake = self.store.inner.wake.subscribe();
        let start = tokio::time::Instant::now();
        loop {
            let pending = self.inbox(32).await?;
            let left = wait.saturating_sub(start.elapsed());
            if !pending.is_empty() || left.is_zero() {
                return Ok(pending);
            }
            let _ = tokio::time::timeout(left.min(Duration::from_secs(2)), wake.changed()).await;
        }
    }
}

/// Счётчики проверенных координатором цитат. Текст отчёта остаётся в границе.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ReviewEvidence {
    pub cited: usize,
    pub matched: usize,
}

impl ReviewEvidence {
    pub(crate) fn valid(self) -> bool {
        self.cited <= 8 && self.matched <= self.cited
    }
}

impl ProjectStore {
    /// Подтверждение и событие получателя фиксируются вместе.
    pub async fn accept_peer(&self, run: RunId, id: Seq) -> Result<Seq, StoreError> {
        self.acknowledge(run, id, None).await
    }

    /// Только адресное сообщение дочернего проверяющего. При повторе
    /// подтверждения сохраняются счётчики из первого события.
    pub async fn accept_review(
        &self,
        run: RunId,
        id: Seq,
        evidence: ReviewEvidence,
    ) -> Result<Seq, StoreError> {
        if !evidence.valid() {
            return Err(DENIED);
        }
        self.acknowledge(run, id, Some(evidence)).await
    }

    async fn acknowledge(
        &self,
        run: RunId,
        id: Seq,
        evidence: Option<ReviewEvidence>,
    ) -> Result<Seq, StoreError> {
        let dir = self.dir();
        self.write_durable(move |c| Self::accept_one(c, &dir, run, id, evidence))
            .await
    }

    fn accept_one(
        c: &Connection,
        dir: &std::path::Path,
        run: RunId,
        id: Seq,
        evidence: Option<ReviewEvidence>,
    ) -> Result<Seq, StoreError> {
        let ack: Option<i64> = c
            .query_row(
                "SELECT ack_seq FROM bus_delivery WHERE recipient=?1 AND seq=?2",
                params![id_sql(run), seq_sql(id)],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(DENIED)?;
        if let Some(seq) = ack {
            return seq_from(seq);
        }
        let mut payload = json!({"message":id});
        if let Some(counts) = evidence {
            let ok: bool = c.query_row(
                "SELECT EXISTS(
                SELECT 1 FROM bus_messages b JOIN runs r ON r.id=b.from_run
                WHERE b.seq=?1 AND b.to_run=?2 AND b.topic IS NULL AND b.kind='finding'
                  AND b.tainted=1 AND r.parent_id=?2 AND r.role='worker')",
                params![seq_sql(id), id_sql(run)],
                |r| r.get(0),
            )?;
            if !ok {
                return Err(DENIED);
            }
            payload["review"] = json!(counts);
        }
        let seq = events::insert(
            c,
            dir,
            &NewEvent {
                run_id: run,
                parent_seq: Some(id),
                actor: Actor::Peer,
                kind: EventKind::BusAccepted,
                payload,
                tainted: true,
            },
        )?;
        c.execute(
            "UPDATE bus_delivery SET ack_seq=?3 WHERE recipient=?1 AND seq=?2 AND ack_seq IS NULL",
            params![id_sql(run), seq_sql(id), seq_sql(seq)],
        )?;
        Ok(seq)
    }
}

struct Outgoing {
    sender: RunId,
    key: EffectKey,
    to: Option<RunId>,
    topic: Option<String>,
    kind: Kind,
    body: String,
}
