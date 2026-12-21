//! События журнала: запись и чтение по `seq`.
//!
//! `seq` назначает SQLite при вставке, поэтому порядок чтения определяется только
//! им, а не `ts` (часы могут идти назад).
//!
//! Payload длиннее [`BLOB_THRESHOLD`] байт канонического JSON уходит в blob
//! (ARC-032): в строке события остаётся `null` и ссылка `blob_ref`, при чтении
//! payload подставляется обратно, `blob_ref` в событии сохраняется.

use std::path::Path;

use jiff::Timestamp;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;
use za_protocol::{
    BlobHash, Event, EventId, EventKind, NewEvent, RunId, SCHEMA_V, Seq, canonical_json,
};

use crate::blobs::{self, BLOB_THRESHOLD};
use crate::{ProjectStore, StoreError};

// Один и тот же предикат для частичного индекса и его читателя.
const BOUNDARY: &str = "kind IN ('turn.input','control.requested','work.planned','work.measured')";
const RESUME: &str = "kind IN ('turn.finished','run.status','effect.intent')";
pub(crate) const CONTEXT: &str = "kind IN ('model.request','model.usage','context.alert')";
pub(crate) const IMPORTANT: &str = "kind IN ('tool.started','tool.finished','interrupt.resolved',
    'grant.added','budget.exceeded','checkpoint.created','boundary.outside','memory.write','web.request')";
pub(crate) const MEMORY: &str = "kind IN ('memory.connected','memory.unavailable','memory.tool',
    'memory.recall','memory.write','memory.snapshot_sent','memory.session_ended')";

/// Индексы совместимы с прежними читателями. На первой паузе проверяем
/// повтор control.applied и считаем вызовы после team.planned. Оба поиска
/// должны оставаться быстрыми и при отсутствии этих событий.
pub(crate) fn ensure_indexes(c: &mut Connection) -> Result<(), StoreError> {
    // Install the optional indexes together. A deferred transaction stays
    // read-only when all indexes are already present.
    let tx = c.transaction()?;
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS events_stop_acks
         ON events(run_id,seq) WHERE kind='control.ack';
         CREATE INDEX IF NOT EXISTS events_run_kind ON events(run_id,kind,seq)
         WHERE kind='control.applied' OR kind='team.planned' OR kind='model.request'
            OR kind='tool.started' OR kind='work.planned' OR kind='work.measured'
            OR kind='review.planned' OR kind='review.measured'
            OR kind='plan.updated' OR kind='swarm.revised';
         CREATE INDEX IF NOT EXISTS events_boundary ON events(run_id,seq) WHERE {BOUNDARY};
         CREATE INDEX IF NOT EXISTS events_important ON events(run_id,seq) WHERE {IMPORTANT};
         CREATE INDEX IF NOT EXISTS events_memory ON events(run_id,seq) WHERE {MEMORY};
         CREATE INDEX IF NOT EXISTS events_context ON events(run_id,seq) WHERE {CONTEXT};
         CREATE INDEX IF NOT EXISTS events_resume ON events(run_id,seq) WHERE {RESUME};"
    ))?;
    tx.commit()?;
    Ok(())
}

/// MIME-тип blob с вынесенным payload.
const PAYLOAD_MIME: &str = "application/json";

impl ProjectStore {
    /// Добавляет событие; `Ok` возвращается после COMMIT с надёжностью
    /// [`StoreOptions::durability`](crate::StoreOptions::durability): при `Normal`
    /// событие переживает падение процесса, но может пропасть при отключении питания.
    pub async fn append(&self, e: NewEvent) -> Result<Seq, StoreError> {
        let dir = self.dir();
        if e.kind == EventKind::ControlApplied
            && e.actor == za_protocol::Actor::Runtime
            && !e.tainted
            && e.payload["action"] == "correct"
            && e.payload["command"]
                .as_str()
                .is_some_and(|s| matches!(s.len(), 16 | 32))
        {
            return self
                .write_durable(move |c| {
                    let seq = insert(c, &dir, &e)?;
                    crate::control::applied_correction(c, &dir, e.run_id, &e.payload)?;
                    Ok(seq)
                })
                .await;
        }
        self.write(move |c| insert(c, &dir, &e)).await
    }

    /// Добавляет событие с фиксацией `synchronous=FULL`: `Ok` означает, что событие
    /// переживает и отключение питания. Для намерений `NonIdempotent`-эффектов.
    pub async fn append_durable(&self, e: NewEvent) -> Result<Seq, StoreError> {
        let dir = self.dir();
        self.write_durable(move |c| insert(c, &dir, &e)).await
    }

    /// Добавляет события атомарно, в одной транзакции; `seq` идут подряд по порядку.
    pub async fn append_batch(&self, e: Vec<NewEvent>) -> Result<Vec<Seq>, StoreError> {
        if e.is_empty() {
            return Ok(Vec::new());
        }
        let dir = self.dir();
        self.write(move |c| e.iter().map(|x| insert(c, &dir, x)).collect())
            .await
    }

    /// События с `seq > after` по возрастанию `seq`, не больше `limit`.
    pub async fn read_after(&self, after: Seq, limit: usize) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            query(
                c,
                &dir,
                &format!("{SELECT} WHERE seq > ?1 ORDER BY seq LIMIT ?2"),
                params![seq_sql(after), limit_sql(limit)],
            )
        })
        .await
    }

    /// Последняя запись заданного типа, включая содержимое из хранилища блоков.
    pub async fn latest_event(
        &self,
        run: RunId,
        kind: EventKind,
    ) -> Result<Option<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            Ok(query(
                c,
                &dir,
                &format!("{SELECT} WHERE run_id = ?1 AND kind = ?2 ORDER BY seq DESC LIMIT 1"),
                params![run.0.as_bytes().as_slice(), kind.as_str()],
            )?
            .pop())
        })
        .await
    }

    /// Был ли инструмент запущен в этой задаче. При восстановлении не загружаем
    /// сообщения и ответы. Вынесенные аргументы проверяем по одному.
    pub async fn has_tool_start(&self, run: RunId, name: &str) -> Result<bool, StoreError> {
        let dir = self.dir();
        let name = name.to_owned();
        self.read(move |c| {
            let mut query = c.prepare(
                "SELECT seq, blob_ref IS NULL FROM events
                 WHERE run_id=?1 AND kind='tool.started'
                   AND (blob_ref IS NOT NULL OR json_extract(payload,'$.name')=?2)
                 ORDER BY seq DESC",
            )?;
            let mut rows = query.query(params![run.0.as_bytes().as_slice(), name])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, bool>(1)?
                    || payload_at(c, &dir, seq_from(row.get(0)?)?)?
                        .is_some_and(|p| p["name"] == name)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
    }

    /// Недавние изменения файлов во всех запусках проекта, новые первыми.
    pub async fn recent_file_changes(&self, limit: usize) -> Result<Vec<Event>, StoreError> {
        self.recent_project_events(EventKind::FileChanged, limit)
            .await
    }

    /// Недавние события одного вида во всех запусках этого проекта, новые первыми.
    pub async fn recent_project_events(
        &self,
        kind: EventKind,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            query(
                c,
                &dir,
                &format!("{SELECT} WHERE kind=?1 ORDER BY seq DESC LIMIT ?2"),
                params![kind.as_str(), limit_sql(limit)],
            )
        })
        .await
    }

    /// Последние события заданного типа, новые первыми. Для проверки источников
    /// после продолжения без чтения всех сообщений и фрагментов ответа.
    pub async fn recent_by_kind(
        &self,
        run: RunId,
        kind: EventKind,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            query(
                c,
                &dir,
                &format!("{SELECT} WHERE run_id=?1 AND kind=?2 ORDER BY seq DESC LIMIT ?3"),
                params![run.0.as_bytes().as_slice(), kind.as_str(), limit_sql(limit)],
            )
        })
        .await
    }

    /// Одна выборка в порядке журнала для сопоставления запросов, расхода
    /// и изменений окна. Фрагменты потока и квитанции инструментов не читаются.
    pub async fn context_events(&self, run: RunId, limit: usize) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            let mut rows = query(
                c,
                &dir,
                &format!("{SELECT} WHERE run_id=?1 AND {CONTEXT} ORDER BY seq DESC LIMIT ?2"),
                params![run.0.as_bytes().as_slice(), limit_sql(limit)],
            )?;
            rows.reverse();
            Ok(rows)
        })
        .await
    }

    /// Причины пересмотра между двумя версиями плана. Считаем только
    /// квитанции рантайма, одинаковые команды после реплея учитываем один раз.
    pub async fn plan_inputs(
        &self,
        run: RunId,
        after: Seq,
        before: Seq,
    ) -> Result<(i64, i64), StoreError> {
        self.read(move |c| {
            Ok(c.query_row(
                "SELECT
                    count(DISTINCT CASE WHEN json_extract(payload,'$.action')='correct'
                        THEN json_extract(payload,'$.command') END),
                    count(DISTINCT CASE WHEN json_extract(payload,'$.action')='input'
                        THEN json_extract(payload,'$.seq') END)
                 FROM events WHERE run_id=?1 AND kind='control.applied' AND actor='runtime'
                    AND seq>?2 AND seq<?3 AND blob_ref IS NULL",
                params![run.0.as_bytes().as_slice(), seq_sql(after), seq_sql(before)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await
    }

    /// Последний номер события запуска или ноль, если событий ещё нет.
    pub async fn last_event_seq(&self, run: RunId) -> Result<Seq, StoreError> {
        self.read(move |c| {
            seq_from(c.query_row(
                "SELECT coalesce(max(seq),0) FROM events WHERE run_id=?1",
                [run.0.as_bytes().as_slice()],
                |row| row.get(0),
            )?)
        })
        .await
    }

    /// Вход границы модели по зафиксированной верхней границе журнала.
    /// Фильтры автора, tainted и действия остаются у потребителя. Полный
    /// журнал и его проверка читаются отдельно через `read_run`.
    pub async fn boundary_events(
        &self,
        run: RunId,
        after: Seq,
        through: Seq,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        self.step_events(run, after, through, limit, "events_boundary", BOUNDARY)
            .await
    }

    /// Шаги, причины пауз и намерения для блока состояния при продолжении.
    pub async fn resume_events(
        &self,
        run: RunId,
        after: Seq,
        through: Seq,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        self.step_events(run, after, through, limit, "events_resume", RESUME)
            .await
    }

    async fn step_events(
        &self,
        run: RunId,
        after: Seq,
        through: Seq,
        limit: usize,
        index: &'static str,
        predicate: &'static str,
    ) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            query(
                c,
                &dir,
                &format!(
                    "{SELECT} INDEXED BY {index} WHERE run_id=?1 AND seq>?2 AND seq<=?3
                     AND {predicate} ORDER BY seq LIMIT ?4"
                ),
                params![
                    run.0.as_bytes().as_slice(),
                    seq_sql(after),
                    seq_sql(through),
                    limit_sql(limit)
                ],
            )
        })
        .await
    }

    /// События run с `seq > after` по возрастанию `seq`, не больше `limit`.
    pub async fn read_run(
        &self,
        run: RunId,
        after: Seq,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            query(
                c,
                &dir,
                &format!("{SELECT} WHERE run_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3"),
                params![
                    run.0.as_bytes().as_slice(),
                    seq_sql(after),
                    limit_sql(limit)
                ],
            )
        })
        .await
    }
}

const SELECT: &str = "SELECT seq, id, run_id, parent_seq, ts, actor, kind, schema_v, \
                      payload, blob_ref, tainted FROM events";

/// Вставляет событие в открытой транзакции писателя; id и ts назначаются здесь.
/// Большой payload сначала сохраняется blob в той же транзакции.
pub(crate) fn insert(c: &Connection, dir: &Path, e: &NewEvent) -> Result<Seq, StoreError> {
    insert_at(c, dir, e, Timestamp::now())
}

/// Как [`insert`], но с отметкой времени вызывающего: так строка проекции
/// (например, `usage`) получает тот же `ts`, что и её событие.
pub(crate) fn insert_at(
    c: &Connection,
    dir: &Path,
    e: &NewEvent,
    ts: Timestamp,
) -> Result<Seq, StoreError> {
    let id = EventId::new();
    let mut payload = canonical_json(&e.payload);
    let mut blob_ref = None;
    if payload.len() > BLOB_THRESHOLD {
        blob_ref = Some(blobs::put(c, dir, payload.as_bytes(), Some(PAYLOAD_MIME))?.0);
        payload = canonical_json(&Value::Null);
    }
    c.execute(
        "INSERT INTO events (id, run_id, parent_seq, ts, actor, kind, schema_v, payload, blob_ref, tainted) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id.0.as_bytes().as_slice(),
            e.run_id.0.as_bytes().as_slice(),
            e.parent_seq.map(seq_sql),
            ts.to_string(),
            name_of(e.actor)?,
            e.kind.as_str(),
            SCHEMA_V,
            payload,
            blob_ref,
            e.tainted,
        ],
    )?;
    let seq = u64::try_from(c.last_insert_rowid()).map_err(|_| corrupt("отрицательный seq"))?;
    Ok(Seq(seq))
}

/// Строка таблицы `events` в исходном виде.
struct Row {
    seq: i64,
    id: Vec<u8>,
    run_id: Vec<u8>,
    parent_seq: Option<i64>,
    ts: String,
    actor: String,
    kind: String,
    schema_v: i64,
    payload: String,
    blob_ref: Option<String>,
    tainted: bool,
}

fn query(
    c: &Connection,
    dir: &Path,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Event>, StoreError> {
    let mut stmt = c.prepare(sql)?;
    let rows = stmt.query_map(params, |r| {
        Ok(Row {
            seq: r.get(0)?,
            id: r.get(1)?,
            run_id: r.get(2)?,
            parent_seq: r.get(3)?,
            ts: r.get(4)?,
            actor: r.get(5)?,
            kind: r.get(6)?,
            schema_v: r.get(7)?,
            payload: r.get(8)?,
            blob_ref: r.get(9)?,
            tainted: r.get(10)?,
        })
    })?;
    rows.map(|r| decode(c, dir, r?)).collect()
}

fn decode(c: &Connection, dir: &Path, r: Row) -> Result<Event, StoreError> {
    let blob_ref = r.blob_ref.map(BlobHash);
    let mut payload: Value =
        serde_json::from_str(&r.payload).map_err(|e| corrupt(&format!("payload: {e}")))?;
    // `null` со ссылкой на blob — вынесенный payload; подставляем его обратно.
    if let (Some(h), Value::Null) = (&blob_ref, &payload) {
        let data = blobs::get(c, dir, h)?
            .ok_or_else(|| corrupt(&format!("нет blob {} для payload", h.0)))?;
        payload = serde_json::from_slice(&data)
            .map_err(|e| corrupt(&format!("payload из blob {}: {e}", h.0)))?;
    }
    Ok(Event {
        seq: seq_from(r.seq)?,
        id: EventId(uuid(&r.id)?),
        run_id: RunId(uuid(&r.run_id)?),
        parent_seq: r.parent_seq.map(seq_from).transpose()?,
        ts: r
            .ts
            .parse()
            .map_err(|e| corrupt(&format!("ts `{}`: {e}", r.ts)))?,
        actor: parse_name(r.actor, "actor")?,
        kind: EventKind::parse(&r.kind),
        schema_v: u16::try_from(r.schema_v).map_err(|_| corrupt("schema_v"))?,
        payload,
        blob_ref,
        tainted: r.tainted,
    })
}

/// Payload события `seq` (вынесенный в blob подставляется); `None`, если события нет.
pub(crate) fn payload_at(
    c: &Connection,
    dir: &Path,
    seq: Seq,
) -> Result<Option<Value>, StoreError> {
    Ok(event_at(c, dir, seq)?.map(|e| e.payload))
}

pub(crate) fn event_at(c: &Connection, dir: &Path, seq: Seq) -> Result<Option<Event>, StoreError> {
    let mut found = query(
        c,
        dir,
        &format!("{SELECT} WHERE seq = ?1"),
        params![seq_sql(seq)],
    )?;
    Ok(found.pop())
}

/// Имя варианта перечисления протокола в snake_case, как в его сериализации.
pub(crate) fn name_of<T: Serialize + std::fmt::Debug>(v: T) -> Result<String, StoreError> {
    match serde_json::to_value(&v) {
        Ok(Value::String(s)) => Ok(s),
        _ => Err(StoreError::Serde(format!("{v:?} не сериализуется в имя"))),
    }
}

/// Обратное к [`name_of`]; `what` называет поле в сообщении об ошибке.
pub(crate) fn parse_name<T: DeserializeOwned>(s: String, what: &str) -> Result<T, StoreError> {
    serde_json::from_value(Value::String(s)).map_err(|e| corrupt(&format!("{what}: {e}")))
}

pub(crate) fn uuid(b: &[u8]) -> Result<Uuid, StoreError> {
    Uuid::from_slice(b).map_err(|e| corrupt(&format!("uuid: {e}")))
}

pub(crate) fn seq_from(v: i64) -> Result<Seq, StoreError> {
    u64::try_from(v)
        .map(Seq)
        .map_err(|_| corrupt("отрицательный seq"))
}

pub(crate) fn seq_sql(s: Seq) -> i64 {
    i64::try_from(s.0).unwrap_or(i64::MAX)
}

fn limit_sql(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub(crate) fn corrupt(what: &str) -> StoreError {
    StoreError::Corrupt(what.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_roll_back_on_late_collision_and_reopen_without_changes() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE events(run_id BLOB, seq INTEGER, kind TEXT);
             CREATE INDEX events_stop_acks ON events(run_id,seq) WHERE kind='control.ack';
             CREATE TABLE events_resume(x INTEGER);",
        )
        .unwrap();
        let indexes = |db: &Connection| {
            db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='index' AND tbl_name='events'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert!(ensure_indexes(&mut db).is_err());
        assert_eq!(indexes(&db), 1);
        db.execute_batch("DROP TABLE events_resume").unwrap();
        ensure_indexes(&mut db).unwrap();
        assert_eq!(indexes(&db), 7);
        db.pragma_update(None, "query_only", true).unwrap();
        ensure_indexes(&mut db).unwrap();
        assert_eq!(indexes(&db), 7);
    }
}
