//! Зависимости и области планировщика. Все проверки и смена состояния —
//! одна транзакция с арендой. Путь задаётся относительно корня проекта.
use super::{DENIED, Kind, STALE};
use crate::{
    StoreError,
    events::{self, seq_sql},
    runs::id_sql,
};
use rusqlite::{Connection, params};
use std::path::Path;
use za_protocol::{Actor, EventKind, NewEvent, RunId, Seq};

#[derive(Clone, Default)]
pub struct Constraints {
    pub deps: Vec<Seq>,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
}

impl Constraints {
    pub(super) fn validate(&mut self, mask: &dyn Fn(&str) -> String) -> Result<(), StoreError> {
        if self.deps.len() > 32 || self.reads.len() + self.writes.len() > 64 {
            return Err(DENIED);
        }
        let mut paths = std::collections::BTreeSet::new();
        for path in self.writes.iter_mut().chain(&mut self.reads) {
            if path.len() > 512
                || mask(path) != *path
                || path.contains([':', '~', '*', '?'])
                || path.chars().any(char::is_control)
            {
                return Err(DENIED);
            }
            *path = path.replace('\\', "/").to_lowercase();
            if path
                .split('/')
                .any(|p| p.is_empty() || p.ends_with(['.', ' ']))
                || mask(path) != *path
                || !paths.insert(path.clone())
            {
                return Err(DENIED);
            }
        }
        self.deps.sort_unstable();
        self.deps.dedup();
        Ok(())
    }

    pub(super) fn configure(
        &self,
        c: &Connection,
        run: RunId,
        id: Seq,
        version: u32,
    ) -> Result<usize, StoreError> {
        let item = seq_sql(id);
        if c.execute(
            "UPDATE work_items SET version=version+1
                WHERE id=?1 AND owner=?2 AND state='draft' AND version=?3",
            params![item, id_sql(run), version],
        )? != 1
        {
            return Err(STALE);
        }
        c.execute("DELETE FROM work_deps WHERE item=?1", [item])?;
        c.execute("DELETE FROM work_scope WHERE item=?1", [item])?;
        for dep in &self.deps {
            let inserted = c.execute(
                "WITH RECURSIVE ancestors(id) AS (
                    SELECT ?2 UNION SELECT d.prerequisite FROM work_deps d JOIN ancestors a ON d.item=a.id
                 )
                 INSERT INTO work_deps(item,prerequisite)
                 SELECT ?1,?2 WHERE EXISTS(SELECT 1 FROM work_items WHERE id=?2 AND owner=?3)
                 AND NOT EXISTS(SELECT 1 FROM ancestors WHERE id=?1)",
                params![item, seq_sql(*dep),id_sql(run)])?;
            if inserted != 1 {
                return Err(DENIED);
            }
        }
        for (paths, writable) in [(&self.writes, true), (&self.reads, false)] {
            for path in paths {
                c.execute(
                    "INSERT INTO work_scope VALUES(?1,?2,?3)",
                    params![item, path, writable],
                )?;
            }
        }
        Ok(1)
    }
}

// Сопоставление по компонентам, без LIKE. Область src не перекрывает src2.
// Активный писатель в любом дереве того же журнала исключает второго писателя.
const OVERLAP: &str = "SELECT DISTINCT w.lease_owner FROM work_scope a
    JOIN work_scope b ON b.item!=a.item
    JOIN work_items w ON w.id=b.item
    JOIN runs r ON r.id=w.lease_owner
    WHERE a.item=?1 AND a.writable=1 AND w.state='running' AND w.lease_expires>?2
    AND (a.path=b.path OR instr(a.path,b.path||'/')=1 OR instr(b.path,a.path||'/')=1)";

pub(super) fn check_scope(c: &Connection, id: Seq, now: i64) -> Result<(), StoreError> {
    let sql = format!("SELECT EXISTS({OVERLAP} AND b.writable=1)");
    if c.query_row(&sql, params![seq_sql(id), now], |r| r.get::<_, bool>(0))? {
        return Err(StoreError::Bus("область записи занята"));
    }
    Ok(())
}

/// Публикуем только номер завершённой работы. Получатели — активные читатели
/// её области в том же дереве. Повтор finish отсекается по аренде до публикации.
pub(super) fn change_notice(
    c: &Connection,
    dir: &Path,
    sender: RunId,
    root: RunId,
    id: Seq,
    now: i64,
) -> Result<(), StoreError> {
    let sql = format!("{OVERLAP} AND b.writable=0 AND r.root_id=?3 AND w.lease_owner!=?4");
    let targets = c
        .prepare(&sql)?
        .query_map(
            params![seq_sql(id), now, id_sql(root), id_sql(sender)],
            |r| r.get::<_, Vec<u8>>(0),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    if targets.is_empty() {
        return Ok(());
    }
    let seq = events::insert(
        c,
        dir,
        &NewEvent {
            run_id: sender,
            parent_seq: Some(id),
            actor: Actor::Runtime,
            kind: EventKind::BusSent,
            payload: serde_json::json!({"kind":Kind::ChangeNotice,"recipients":targets.len(),"work":id}),
            tainted: true,
        },
    )?;
    c.execute("INSERT INTO bus_messages(seq,swarm_id,from_run,topic,kind,payload,tainted,created_at,idempotency_key)
        VALUES(?1,?2,?3,?4,'change_notice',?5,1,?6,?7)", params![
        seq_sql(seq),id_sql(root),id_sql(sender),format!("work.{}",id.0),
        serde_json::json!({"completed":id}).to_string(),now,format!("runtime:done:{}",id.0)])?;
    for recipient in targets {
        c.execute(
            "INSERT INTO bus_delivery(seq,recipient) VALUES(?1,?2)",
            params![seq_sql(seq), recipient],
        )?;
    }
    Ok(())
}
