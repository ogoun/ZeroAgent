//! Короткий срез работающего дерева для UI. Только типизированные поля,
//! без текста сообщений, путей и аргументов вызовов.
use super::{Activity, PlanCounts, plan, tail};
use crate::{
    ProjectStore, StoreError, UsageTotals,
    events::{parse_name, uuid},
    runs::id_sql,
    usage,
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use za_protocol::{RunId, RunRole, RunStatus};

const LIMIT: u16 = 32;

#[derive(Debug, Serialize)]
pub struct LiveTree {
    pub root: RunId,
    pub agents: Vec<LiveAgent>,
    pub more: bool,
}

#[derive(Debug, Serialize)]
pub struct LiveAgent {
    pub id: RunId,
    #[serde(default)]
    pub can_correct: bool,
    pub generation: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<crate::StopReceipt>,
    pub parent: Option<RunId>,
    pub role: RunRole,
    pub status: RunStatus,
    pub usage: UsageTotals,
    pub plan: Option<PlanCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub last: Option<Activity>,
    pub model: Option<String>,
    pub tool: Option<String>,
    pub context: Option<InputEstimate>,
    /// Давность любого события, включая фрагменты потока. Это не время GPU.
    pub quiet_ms: Option<u64>,
    pub priced: i64,
    pub gpu_measured: i64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct InputEstimate {
    pub estimate: u32,
    pub window: u32,
}

/// Только последняя попытка, даже если у неё нет замера. Модель берём
/// из разрешённого списка текущего шлюза, не из свободного текста журнала.
pub(super) fn last_request(
    c: &Connection,
    id: RunId,
    labels: &BTreeMap<String, String>,
) -> Result<(Option<String>, Option<InputEstimate>), StoreError> {
    let result = c.query_row(
        "WITH latest AS (
            SELECT payload, actor, schema_v, tainted FROM events
            WHERE run_id=?1 AND kind='model.request' ORDER BY seq DESC LIMIT 1
         ) SELECT json_extract(payload,'$.endpoint'),
             CASE WHEN json_type(payload,'$.context')='object' THEN json_extract(payload,'$.context') END
             FROM latest WHERE actor='runtime' AND schema_v=?2 AND tainted=0 AND json_valid(payload)",
        rusqlite::params![id_sql(id), za_protocol::SCHEMA_V],
        |r| {
            let label = r.get_ref(0)?.as_str().ok().and_then(|id| labels.get(id)).cloned();
            let context = r.get_ref(1)?.as_str().ok()
                .and_then(|text| serde_json::from_str::<InputEstimate>(text).ok())
                .filter(|m| m.window != 0 && m.estimate != 0);
            Ok((label, context))
        },
    ).optional()?;
    Ok(result.unwrap_or_default())
}

// Инструменты в одном агенте исполняются последовательно. События
// памяти или записи файла во время вызова не означают его завершение.
fn active_tool(c: &Connection, id: RunId, status: RunStatus) -> Result<Option<String>, StoreError> {
    if status != RunStatus::Running {
        return Ok(None);
    }
    let name = c.query_row(
        "WITH latest AS (
            SELECT kind, payload, actor, schema_v, tainted FROM events
            WHERE run_id=?1 AND kind IN ('tool.started','tool.finished','turn.started','model.request','run.status')
            ORDER BY seq DESC LIMIT 1
         ) SELECT json_extract(payload,'$.name') FROM latest WHERE kind='tool.started'
             AND actor='runtime' AND schema_v=?2 AND tainted=0 AND json_valid(payload)",
        rusqlite::params![id_sql(id), za_protocol::SCHEMA_V],
        |r| Ok(r.get_ref(0)?.as_str().ok().filter(|v| super::public_tool(v)).map(str::to_owned)),
    ).optional()?;
    Ok(name.flatten())
}

fn quiet_ms(c: &Connection, id: RunId, now: jiff::Timestamp) -> Result<Option<u64>, StoreError> {
    let ts = c
        .query_row(
            "SELECT ts FROM events WHERE run_id=?1 ORDER BY seq DESC LIMIT 1",
            [id_sql(id)],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    Ok(ts
        .and_then(|ts| ts.parse::<jiff::Timestamp>().ok())
        .and_then(|then| u64::try_from(now.as_millisecond() - then.as_millisecond()).ok()))
}

impl ProjectStore {
    pub async fn live_tree(&self, root: RunId) -> Result<LiveTree, StoreError> {
        self.live_tree_named(root, BTreeMap::new()).await
    }

    pub async fn live_tree_named(
        &self,
        root: RunId,
        labels: BTreeMap<String, String>,
    ) -> Result<LiveTree, StoreError> {
        let dir = self.dir();
        self.read(move |c| {
            let tx = c.unchecked_transaction()?;
            let mut query = tx.prepare(
                "SELECT id,parent_id,role,status,generation FROM runs WHERE root_id=?1
                 ORDER BY parent_id IS NOT NULL,rowid LIMIT ?2",
            )?;
            let mut rows = query.query(rusqlite::params![id_sql(root), LIMIT + 1])?;
            let mut agents = Vec::new();
            let now = jiff::Timestamp::now();
            let mut more = false;
            while let Some(row) = rows.next()? {
                if agents.len() == usize::from(LIMIT) {
                    more = true;
                    break;
                }
                let id = RunId(uuid(&row.get::<_, Vec<u8>>(0)?)?);
                let parent = row
                    .get::<_, Option<Vec<u8>>>(1)?
                    .map(|b| uuid(&b).map(RunId))
                    .transpose()?;
                let mut events = Vec::new();
                tail(&tx, id, 1, &mut events)?;
                let (model, context) = last_request(&tx, id, &labels)?;
                let (priced, gpu_measured) = tx.query_row(
                    "SELECT count(cost_eq), count(gpu_ms) FROM usage WHERE run_id=?1",
                    [id_sql(id)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let status = parse_name(row.get(3)?, "status")?;
                agents.push(LiveAgent {
                    id,
                    can_correct: false,
                    generation: crate::runs::generation_from(row.get(4)?)?,
                    stops: crate::control::receipts(&tx, &dir, id)?,
                    parent,
                    role: parse_name(row.get(2)?, "role")?,
                    status,
                    model,
                    tool: active_tool(&tx, id, status)?,
                    context,
                    priced,
                    gpu_measured,
                    quiet_ms: if matches!(
                        status,
                        RunStatus::Running | RunStatus::Pausing | RunStatus::Cancelling
                    ) {
                        quiet_ms(&tx, id, now)?
                    } else {
                        None
                    },
                    usage: usage::totals(&tx, id)?,
                    plan: plan(&tx, id)?,
                    revision: if parent.is_none() {
                        crate::control::revision::label(&tx, id)?
                    } else {
                        None
                    },
                    last: events.pop(),
                });
            }
            if !agents
                .first()
                .is_some_and(|a| a.id == root && a.parent.is_none())
            {
                return Err(StoreError::UnknownRun(root));
            }
            Ok(LiveTree { root, agents, more })
        })
        .await
    }
}
