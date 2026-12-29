//! Короткий согласованный снимок работающего дерева. Без блокировки писателя,
//! миграций, чтения артефактов и выдачи свободного текста из журнала.
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use za_protocol::{RunId, RunRole, RunStatus};

use crate::events::{corrupt, parse_name, uuid};
use crate::runs::id_sql;
use crate::{StoreError, UsageTotals, usage};

mod access;
mod billing;
pub use access::{AccessPage, access_page};
mod details;
mod work_files;
pub use details::{TaskDetails, task_details};
pub use work_files::{FileCheck, FileStatus};
mod important;
use billing::verified_tokens;
pub use important::{Important, important};
mod forecast;
pub use forecast::Forecast;
pub(crate) mod team;
pub use team::TeamForecast;
mod live;
pub use live::{InputEstimate, LiveAgent, LiveTree};
mod memory;
pub use memory::{
    MemoryActivity, MemoryPage, MemoryUse, RecallCost, memory_activity, memory_session,
};
mod timing;
pub use timing::{ModelTime, ProfileTiming, profile_timing};

#[derive(Debug, Serialize)]
pub struct Progress {
    pub root: RunId,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<crate::StopReceipt>,
    pub agents: Vec<Agent>,
    pub totals: Counters,
    pub recent: Vec<Activity>,
}

#[derive(Debug, Serialize)]
pub struct Agent {
    pub id: RunId,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<crate::StopReceipt>,
    pub parent: Option<RunId>,
    pub role: RunRole,
    pub status: RunStatus,
    pub last_event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<InputEstimate>,
    pub plan: Option<PlanCounts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forecast: Option<Forecast>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamForecast>,
    pub pending_messages: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueCounts>,
    pub counters: Counters,
}

/// Сводка по владельцу. Просроченная аренда не считается работающей.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct QueueCounts {
    pub draft: i64,
    pub ready: i64,
    pub running: i64,
    pub expired: i64,
    pub done: i64,
}

fn queue(c: &Connection, owner: RunId, now: i64) -> Result<Option<QueueCounts>, StoreError> {
    let counts = c.query_row(
        "SELECT count(*) FILTER(WHERE state='draft'),
                count(*) FILTER(WHERE state='ready'),
                count(*) FILTER(WHERE state='running' AND lease_expires>?2),
                count(*) FILTER(WHERE state='running' AND (lease_expires<=?2 OR lease_expires IS NULL)),
                count(*) FILTER(WHERE state='done')
           FROM work_items WHERE owner=?1", params![id_sql(owner),now],
        |r| Ok(QueueCounts {
            draft:r.get(0)?, ready:r.get(1)?, running:r.get(2)?, expired:r.get(3)?, done:r.get(4)?,
        })
    )?;
    Ok((counts != QueueCounts::default()).then_some(counts))
}

#[derive(Debug, Serialize)]
pub struct PlanCounts {
    pub completed: u32,
    pub total: u32,
}

#[derive(Debug, Serialize)]
pub struct ReviewSummary {
    /// Goal audits always use one reader and do not invoke the planner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended: Option<u8>,
    pub selected: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<ReviewCounts>,
    pub requests: Option<u32>,
    pub elapsed_ms: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct ReviewCounts {
    pub reports: u8,
    pub reports_with_matches: u8,
    pub cited: usize,
    pub matched: usize,
}

#[derive(Debug, Serialize)]
pub struct WorkSummary {
    pub first: u8,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileCheck>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub file_conflict: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub missing_read: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub version_conflict: bool,
    pub map_checked: bool,
    pub completed: Option<u8>,
    pub requests: Option<u32>,
    pub elapsed_ms: Option<u64>,
}

fn work(c: &Connection, id: RunId) -> Result<Option<WorkSummary>, StoreError> {
    let result = c
        .query_row(
            "WITH p AS (SELECT seq,payload FROM events WHERE run_id=?1 AND kind='work.planned'
                        AND actor='runtime' AND schema_v=1 AND tainted=0
                        AND json_valid(payload) ORDER BY seq DESC LIMIT 1),
              m AS (SELECT seq,payload FROM events WHERE run_id=?1 AND kind='work.measured'
                        AND actor='runtime' AND schema_v=1 AND tainted=0
                        AND json_valid(payload) ORDER BY seq DESC LIMIT 1)
         SELECT json_extract(p.payload,'$.first'), json_extract(p.payload,'$.links') IS NOT NULL,
                json_extract(m.payload,'$.completed'), json_extract(m.payload,'$.requests'),
                json_extract(m.payload,'$.elapsed_ms'),
                coalesce(json_extract(m.payload,'$.version_conflict')=1,0),
                coalesce(json_extract(m.payload,'$.file_conflict')=1,0),
                coalesce(json_extract(m.payload,'$.interrupted')=1,0),
                coalesce(json_extract(m.payload,'$.missing_read')=1,0),p.seq,m.seq,p.payload
                FROM p LEFT JOIN m ON m.seq>p.seq",
            [id_sql(id)],
            |r| {
                Ok((
                    r.get::<_, i64>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, String>(11)?,
                    WorkSummary {
                        files: Vec::new(),
                        version_conflict: r.get(5)?,
                        file_conflict: r.get(6)?,
                        interrupted: r.get(7)?,
                        missing_read: r.get(8)?,
                        first: r.get(0)?,
                        map_checked: r.get(1)?,
                        completed: r.get(2)?,
                        requests: r.get(3)?,
                        elapsed_ms: r
                            .get::<_, Option<i64>>(4)?
                            .and_then(|n| u64::try_from(n).ok()),
                    },
                ))
            },
        )
        .optional()?;
    let Some((planned, measured, raw, mut summary)) = result else {
        return Ok(None);
    };
    summary.files = work_files::files(c, id, planned, measured, &raw, &summary)?;
    Ok(Some(summary))
}

fn review_counts(
    c: &Connection,
    id: RunId,
    after: i64,
    selected: u8,
) -> Result<Option<ReviewCounts>, StoreError> {
    if !matches!(selected, 1 | 2) {
        return Ok(None);
    }
    // Учитываем только подтверждённые доставки. Отчёт и содержимое файлов не читаем.
    let mut stmt = c.prepare(
        "SELECT a.payload, b.from_run, b.seq FROM events a
         JOIN bus_delivery d ON d.seq=a.parent_seq AND d.recipient=a.run_id AND d.ack_seq=a.seq
         JOIN bus_messages b ON b.seq=d.seq AND b.to_run=a.run_id AND b.kind='finding'
         JOIN runs r ON r.id=b.from_run AND r.parent_id=a.run_id AND r.role='worker'
         WHERE a.run_id=?1 AND a.seq>?2 AND b.seq>?2 AND a.seq>b.seq
           AND a.kind='bus.accepted' AND a.actor='peer' AND a.tainted=1 AND a.schema_v=?3
           AND b.topic IS NULL AND b.tainted=1 ORDER BY a.seq LIMIT 3",
    )?;
    let mut rows = stmt.query(params![id_sql(id), after, za_protocol::SCHEMA_V])?;
    let mut totals = ReviewCounts::default();
    let mut previous = None;
    while let Some(row) = rows.next()? {
        let sender: Vec<u8> = row.get(1)?;
        if totals.reports >= selected || previous.as_ref() == Some(&sender) {
            return Ok(None);
        }
        previous = Some(sender);
        #[derive(serde::Deserialize)]
        struct Accepted {
            message: i64,
            review: crate::bus::ReviewEvidence,
        }
        let Ok(Accepted { message, review }) = serde_json::from_str(&row.get::<_, String>(0)?)
        else {
            return Ok(None);
        };
        if message != row.get::<_, i64>(2)? || !review.valid() {
            return Ok(None);
        }
        totals.reports += 1;
        totals.reports_with_matches += u8::from(review.matched > 0);
        totals.cited += review.cited;
        totals.matched += review.matched;
    }
    Ok((totals.reports > 0).then_some(totals))
}

fn review(c: &Connection, id: RunId, has_bus: bool) -> Result<Option<ReviewSummary>, StoreError> {
    // В выдачу попадают только числовые поля, в том числе у старых журналов.
    let result = c.query_row(
        "WITH p AS (SELECT seq,payload FROM events WHERE run_id=?1 AND kind='review.planned'
                        AND json_valid(payload) ORDER BY seq DESC LIMIT 1),
              m AS (SELECT seq,payload FROM events WHERE run_id=?1 AND kind='review.measured'
                        AND json_valid(payload) ORDER BY seq DESC LIMIT 1)
         SELECT json_extract(p.payload,'$.decision.recommended'), json_extract(p.payload,'$.decision.selected'),
                json_extract(m.payload,'$.requests'), json_extract(m.payload,'$.elapsed_ms'),
                json_type(p.payload,'$.audit') IS 'true', p.seq
           FROM p LEFT JOIN m ON m.seq > p.seq",
        [id_sql(id)],
        |r| {
            let audit = r.get::<_, bool>(4)?;
            Ok((r.get::<_, i64>(5)?, ReviewSummary {
                recommended: if audit { None } else { Some(r.get(0)?) },
                selected: if audit { 1 } else { r.get(1)? },
                evidence: None,
                requests: r.get(2)?,
                elapsed_ms: r.get::<_, Option<i64>>(3)?.and_then(|n| u64::try_from(n).ok()),
            }))
        },
    ).optional()?;
    let Some((after, mut summary)) = result else {
        return Ok(None);
    };
    if has_bus && summary.recommended.is_some() {
        summary.evidence = review_counts(c, id, after, summary.selected)?;
    }
    Ok(Some(summary))
}

fn plan(c: &Connection, id: RunId) -> Result<Option<PlanCounts>, StoreError> {
    let counts = c
        .query_row(
            "SELECT CASE WHEN json_valid(payload) THEN json_extract(payload,'$.completed') END,
        CASE WHEN json_valid(payload) THEN json_array_length(payload,'$.items') END
        FROM events WHERE run_id=?1 AND kind='plan.updated' ORDER BY seq DESC LIMIT 1",
            [id_sql(id)],
            |r| Ok((r.get::<_, Option<u32>>(0)?, r.get::<_, Option<u32>>(1)?)),
        )
        .optional()?;
    Ok(match counts {
        Some((Some(completed), Some(total))) if completed <= total => {
            Some(PlanCounts { completed, total })
        }
        _ => None,
    })
}

#[derive(Debug, Default, Serialize)]
pub struct Counters {
    pub requests: u64,
    pub tools_started: u64,
    pub unpriced_calls: u64,
    pub usage: UsageTotals,
}

impl Counters {
    fn add(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.tools_started = self.tools_started.saturating_add(other.tools_started);
        self.unpriced_calls = self.unpriced_calls.saturating_add(other.unpriced_calls);
        self.usage.add(&other.usage);
    }
}

#[derive(Debug, Serialize)]
pub struct Activity {
    pub seq: u64,
    pub agent: RunId,
    pub ts: String,
    pub kind: String,
    pub detail: Option<String>,
}

fn timestamp(value: String) -> Result<String, StoreError> {
    Ok(value
        .parse::<jiff::Timestamp>()
        .map_err(|_| corrupt("ts"))?
        .to_string())
}

fn counters(c: &Connection, id: RunId) -> Result<Counters, StoreError> {
    let (requests, tools_started, unpriced_calls) = c.query_row(
        "SELECT (SELECT count(*) FROM events WHERE run_id=?1 AND kind='model.request'),
                (SELECT count(*) FROM events WHERE run_id=?1 AND kind='tool.started'),
                (SELECT count(*) FROM usage WHERE run_id=?1 AND cost_eq IS NULL)",
        [id_sql(id)],
        |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, i64>(2)? as u64,
            ))
        },
    )?;
    Ok(Counters {
        requests,
        tools_started,
        unpriced_calls,
        usage: usage::totals(c, id)?,
    })
}

fn public_tool(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "local_analyze"
            | "plan_update"
            | "report_progress"
            | "memory"
            | "search"
            | "bash"
            | "memory_tree"
            | "memory_code"
            | "memory_write"
            | "memory_cache_put"
            | "ask_user"
            | "edit"
            | "write"
            | "shell"
            | "glob"
            | "grep"
            | "memory_search"
            | "memory_read"
            | "memory_log"
            | "memory_update_entry"
            | "web_search"
            | "web_fetch"
            | "finish"
    )
}

// Ограничение для каждого индекса (run_id, seq) позволяет смотреть и старые
// деревья без обхода событий других задач. В памяти только два хвоста по limit.
fn tail(
    c: &Connection,
    id: RunId,
    limit: u16,
    recent: &mut Vec<Activity>,
) -> Result<(), StoreError> {
    let mut stmt = c.prepare(
        "SELECT seq,ts,kind,
          CASE WHEN json_valid(payload) THEN
            CASE kind WHEN 'memory.tool' THEN json_extract(payload,'$.outcome')
                      WHEN 'agent.heartbeat' THEN json_extract(payload,'$.state')
                      WHEN 'run.status' THEN json_extract(payload,'$.to')
                      WHEN 'tool.started' THEN json_extract(payload,'$.name') END
          END
         FROM events WHERE run_id=?1 AND kind IN
         ('run.created','run.status','model.request','model.usage','tool.started','tool.finished',
          'bus.sent','bus.accepted','work.changed','work.planned','work.measured','plan.updated','review.planned','review.measured','progress.reported','agent.heartbeat','file.changed','memory.unavailable','memory.tool','memory.snapshot_sent',
          'memory.connected','memory.write','memory.recall','memory.session_ended',
          'interrupt.opened','interrupt.resolved','context.compacted','budget.exceeded','loop.detected')
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let mut rows = stmt.query(params![id_sql(id), limit])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(2)?;
        let detail = row
            .get_ref(3)?
            .as_str()
            .ok()
            .filter(|v| {
                matches!(
                    (kind.as_str(), *v),
                    (
                        "memory.tool",
                        "queued" | "written" | "read" | "refused" | "unchanged"
                    ) | (
                        "agent.heartbeat",
                        "generating"
                            | "queued"
                            | "waiting_resource"
                            | "cooldown"
                            | "granted"
                            | "failed"
                    ) | (
                        "run.status",
                        "queued"
                            | "running"
                            | "pausing"
                            | "paused"
                            | "cancelling"
                            | "blocked_on_budget"
                            | "done"
                            | "partial"
                            | "blocked"
                            | "failed"
                            | "cancelled"
                    )
                ) || (kind == "tool.started" && public_tool(v))
            })
            .map(str::to_owned);
        recent.push(Activity {
            seq: crate::events::seq_from(row.get(0)?)?.0,
            agent: id,
            ts: timestamp(row.get(1)?)?,
            kind,
            detail,
        });
    }
    recent.sort_unstable_by_key(|e| std::cmp::Reverse(e.seq));
    recent.truncate(usize::from(limit));
    Ok(())
}

/// Одна транзакция на каждый запрос. Никаких миграций и удержания открытого
/// дескриптора между запросами. В том числе для отдельной команды расходов.
fn read_only<T>(
    dir: &Path,
    query: impl FnOnce(&Connection, u32) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    if rusqlite::version_number() < crate::MIN_SQLITE_VERSION {
        return Err(StoreError::SqliteTooOld(rusqlite::version().to_owned()));
    }
    let mut conn = crate::backup::open_report(dir, crate::BUSY_TIMEOUT)?;
    let tx = conn.transaction()?;
    let found: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let supported = crate::migrate::latest();
    if found > supported && !crate::migrate::next_reports(&tx, found)? {
        return Err(StoreError::SchemaTooNew { found, supported });
    }
    query(&tx, found)
}

/// Успешный запуск с подтверждённым завершением. Неизвестный расход
/// обрабатывается отдельно от неподтверждённого результата.
pub struct CompletedRun {
    pub tokens: Option<u64>,
}

/// Восстановление планировщика допускает только известную схему и
/// согласованные строку запуска и последнее событие смены статуса.
pub fn completed_run(dir: &Path, run: RunId) -> Result<Option<CompletedRun>, StoreError> {
    read_only(dir, |tx, version| {
        if version != crate::migrate::latest() {
            return Ok(None);
        }
        let matched: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN events e ON e.run_id=r.id
              WHERE r.id=?1 AND r.root_id=r.id AND r.parent_id IS NULL AND r.role='top'
              AND r.status='done' AND r.generation>0
              AND e.seq=(SELECT max(seq) FROM events WHERE run_id=r.id AND kind='run.status')
              AND e.actor='runtime' AND e.tainted=0 AND e.schema_v=?2
              AND json_extract(e.payload,'$.to')=r.status
              AND json_type(e.payload,'$.generation')='integer'
              AND json_extract(e.payload,'$.generation')=r.generation
              AND NOT EXISTS(SELECT 1 FROM runs child WHERE child.root_id=r.id AND child.id<>r.id))",
            params![id_sql(run),za_protocol::SCHEMA_V], |r| r.get(0))?;
        if !matched {
            return Ok(None);
        }
        let tokens = verified_tokens(tx, run)?;
        Ok(Some(CompletedRun { tokens }))
    })
}

impl crate::ProjectStore {
    /// Одинаковая проверка расхода при завершении и восстановлении после сбоя.
    pub async fn verified_tokens(&self, run: RunId) -> Result<Option<u64>, StoreError> {
        self.read(move |c| {
            let tx = c.unchecked_transaction()?;
            verified_tokens(&tx, run)
        })
        .await
    }
}

/// One project-wide page. The cursor is an exclusive sequence bound, so
/// concurrent appends cannot displace rows on an older page.
pub struct Page {
    pub items: Vec<Activity>,
    pub before: Option<u64>,
}

/// Read only event headers, including while a worker holds the writer lock.
/// Unknown names may contain arbitrary user content and are never displayed.
pub fn page(dir: &Path, before: Option<u64>) -> Result<Page, StoreError> {
    headers(dir, before, 100)
}

/// One consistent snapshot for the virtualized browser list. No payloads,
/// even for unknown events. Gaps in seq are legal, so count actual rows.
pub fn timeline(dir: &Path) -> Result<Page, StoreError> {
    headers(dir, None, 100_000)
}

fn headers(dir: &Path, before: Option<u64>, limit: u32) -> Result<Page, StoreError> {
    use za_protocol::EventKind;
    read_only(dir, |tx, _| {
        let upper = before.map_or(i64::MAX, |v| {
            crate::events::seq_sql(za_protocol::Seq(v.saturating_sub(1)))
        });
        let mut stmt = tx.prepare(
            "SELECT seq,run_id,ts,kind FROM events WHERE seq<=?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![upper, i64::from(limit) + 1])?;
        let mut items = Vec::with_capacity(100);
        let mut more = false;
        while let Some(row) = rows.next()? {
            if items.len() == limit as usize {
                more = true;
                break;
            }
            let kind: String = row.get(3)?;
            items.push(Activity {
                seq: crate::events::seq_from(row.get(0)?)?.0,
                agent: RunId(uuid(&row.get::<_, Vec<u8>>(1)?)?),
                ts: timestamp(row.get(2)?)?,
                kind: match EventKind::parse(&kind) {
                    EventKind::Unknown(_) => "unknown".into(),
                    _ => kind,
                },
                detail: None,
            });
        }
        items.reverse();
        let before = items.first().filter(|_| more).map(|row| row.seq);
        Ok(Page { items, before })
    })
}

fn snapshot<T>(
    dir: &Path,
    run: Option<RunId>,
    report: impl FnOnce(&Connection, RunId, u32) -> Result<T, StoreError>,
) -> Result<Option<T>, StoreError> {
    read_only(dir, |tx, found| {
        let root: Vec<u8> = if let Some(id) = run {
            tx.query_row("SELECT root_id FROM runs WHERE id=?1", [id_sql(id)], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(StoreError::UnknownRun(id))?
        } else {
            let Some(root) = tx
                .query_row(
                    "SELECT r.root_id FROM events e JOIN runs r ON r.id=e.run_id
                 ORDER BY e.seq DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?
            else {
                return Ok(None);
            };
            root
        };
        let root = RunId(uuid(&root)?);
        report(tx, root, found).map(Some)
    })
}

/// Корневая задача указанного запуска или последнего события проекта.
pub fn task_root(dir: &Path, run: Option<RunId>) -> Result<Option<RunId>, StoreError> {
    snapshot(dir, run, |_, root, _| Ok(root))
}

/// Состояние последнего дерева и открытый запрос именно этого запуска.
pub struct ProjectStatus {
    pub root: RunId,
    pub latest: RunStatus,
    pub attention: Option<&'static str>,
}

/// Список проектов не читает содержимое вопросов, ответов или снимков.
pub fn project_status(dir: &Path) -> Result<Option<ProjectStatus>, StoreError> {
    snapshot(dir, None, |tx, root, _| {
        let value = tx.query_row("SELECT status FROM runs WHERE id=?1", [id_sql(root)], |r| {
            r.get(0)
        })?;
        let latest = parse_name(value, "status")?;
        // Historical pauses stay in /resume, but cannot speak for the current conversation.
        let attention = tx
            .query_row(
                "SELECT i.kind FROM runs r JOIN interrupts i ON i.run_id=r.id
             WHERE r.id=?2 AND r.parent_id IS NULL AND r.role='top'
               AND r.status='paused' AND i.status=?1
               AND i.kind IN ('input','approval','trust','unknown_outcome')
               AND EXISTS(SELECT 1 FROM snapshots WHERE run_id=r.id)
             ORDER BY i.rowid LIMIT 1",
                params![crate::INTERRUPT_OPEN, id_sql(root)],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let attention = match attention.as_deref() {
            Some("input") => Some("input"),
            Some("approval") => Some("approval"),
            Some("trust") => Some("trust"),
            Some("unknown_outcome") => Some("unknown_outcome"),
            _ => None,
        };
        Ok(ProjectStatus {
            root,
            latest,
            attention,
        })
    })
}

/// Последнее состояние корня для списка проектов.
pub fn last_status(dir: &Path) -> Result<Option<RunStatus>, StoreError> {
    project_status(dir).map(|p| p.map(|s| s.latest))
}

/// Без явного запуска выбирается последнее активное дерево. Фильтр агента
/// сужает только ленту. Суммы и родственные связи всегда по всему дереву.
pub fn read(
    dir: &Path,
    run: Option<RunId>,
    agent: Option<RunId>,
    limit: u16,
) -> Result<Option<Progress>, StoreError> {
    report(dir, run, agent, Some(limit.clamp(1, 100)))
}

/// Сводка без ленты событий, квитанций и текста изменений плана.
/// Общий расход включает всех исполнителей, в том числе за пределами списка.
pub fn overview(dir: &Path, run: Option<RunId>) -> Result<Option<Progress>, StoreError> {
    report(dir, run, None, None)
}

fn report(
    dir: &Path,
    run: Option<RunId>,
    agent: Option<RunId>,
    tail_limit: Option<u16>,
) -> Result<Option<Progress>, StoreError> {
    snapshot(dir, run.or(agent), |tx, root, found| {
        let now = jiff::Timestamp::now().as_millisecond();
        let mut report = Progress {
            root,
            stops: if tail_limit.is_some() {
                crate::control::receipts(tx, dir, root)?
            } else {
                Vec::new()
            },
            agents: Vec::new(),
            totals: Counters::default(),
            recent: Vec::new(),
        };
        let mut stmt = tx.prepare(
        "SELECT id,parent_id,role,status,(SELECT ts FROM events WHERE run_id=r.id ORDER BY seq DESC LIMIT 1)
         FROM runs r WHERE root_id=?1 ORDER BY parent_id IS NOT NULL, rowid")?;
        let mut rows = stmt.query([id_sql(root)])?;
        while let Some(r) = rows.next()? {
            let id = RunId(uuid(&r.get::<_, Vec<u8>>(0)?)?);
            let parent = r
                .get::<_, Option<Vec<u8>>>(1)?
                .map(|b| uuid(&b).map(RunId))
                .transpose()?;
            let counters = counters(tx, id)?;
            report.totals.add(&counters);
            // One extra row signals truncation to the UI.
            if tail_limit.is_none() && report.agents.len() > 100 {
                continue;
            }
            let review = review(tx, id, found >= 5)?;
            let work = work(tx, id)?;
            let forecast = if review.is_some() || work.is_some() {
                forecast::read(tx, id)?
            } else {
                None
            };
            report.agents.push(Agent {
                id,
                stops: if tail_limit.is_some() && parent.is_some() {
                    crate::control::receipts(tx, dir, id)?
                } else {
                    Vec::new()
                },
                parent,
                role: parse_name(r.get(2)?, "role")?,
                status: parse_name(r.get(3)?, "status")?,
                last_event: r.get::<_, Option<String>>(4)?.map(timestamp).transpose()?,
                context: live::last_request(tx, id, &Default::default())?.1,
                plan: plan(tx, id)?,
                revision: if tail_limit.is_some() && parent.is_none() {
                    crate::control::revision::label(tx, id)?
                } else {
                    None
                },
                review,
                work,
                forecast,
                team: if parent.is_none() {
                    team::read(tx, id)?
                } else {
                    None
                },
                queue: if found >= 5 {
                    queue(tx, id, now)?
                } else {
                    None
                },
                pending_messages: if found >= 5 {
                    tx.query_row(
                        "SELECT count(*) FROM bus_delivery WHERE recipient=?1 AND ack_seq IS NULL",
                        [id_sql(id)],
                        |row| row.get(0),
                    )?
                } else {
                    0
                },
                counters,
            });
            if let Some(limit) = tail_limit.filter(|_| agent.is_none_or(|a| a == id)) {
                tail(tx, id, limit, &mut report.recent)?;
            }
        }
        if let Some(a) = agent
            && !report.agents.iter().any(|entry| entry.id == a)
        {
            return Err(StoreError::UnknownRun(a));
        }
        report.recent.reverse();
        Ok(report)
    })
}

#[derive(Debug, Serialize)]
pub struct CostReport {
    pub root: RunId,
    pub last_seq: u64,
    pub agents: Vec<AgentCost>,
    pub totals: Cost,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<TaskActivity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall: Option<RecallCost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_time: Option<ModelTime>,
}

/// Observed activity, not an estimate of correctness or avoided work.
#[derive(Debug, Default, Serialize)]
pub struct TaskActivity {
    pub tools: u64,
    pub questions: u64,
    pub retries: u64,
    pub errors: u64,
}

fn activity(tx: &Connection, root: RunId, tools: u64) -> Result<TaskActivity, StoreError> {
    Ok(tx.query_row(
        "SELECT count(*) FILTER (WHERE kind='tool.started' AND actor='runtime'
                    AND json_extract(payload,'$.name')='ask_user'),
                count(*) FILTER (WHERE kind='model.request' AND actor='runtime'
                    AND json_type(payload,'$.turn_attempt')='integer'
                    AND json_extract(payload,'$.turn_attempt')>0),
                count(*) FILTER (WHERE kind='tool.finished' AND actor='tool'
                    AND json_type(payload,'$.is_error')='true')
         FROM events WHERE run_id IN (SELECT id FROM runs WHERE root_id=?1)
           AND kind IN ('tool.started','model.request','tool.finished')
           AND schema_v=1 AND json_valid(payload)",
        [id_sql(root)],
        |r| {
            Ok(TaskActivity {
                tools,
                questions: r.get::<_, i64>(0)? as u64,
                retries: r.get::<_, i64>(1)? as u64,
                errors: r.get::<_, i64>(2)? as u64,
            })
        },
    )?)
}

#[derive(Debug, Serialize)]
pub struct AgentCost {
    pub id: RunId,
    pub role: RunRole,
    pub cost: Cost,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall: Option<RecallCost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_time: Option<ModelTime>,
}

/// Частичная цена и неизвестная цена различаются даже при нулевом тарифе.
#[derive(Debug, Serialize)]
pub struct Cost {
    pub requests: u64,
    pub metered: u64,
    pub input: u64,
    pub cached: u64,
    pub fresh: u64,
    pub output: u64,
    pub unpriced: u64,
    pub known_usd: Option<f64>,
}

impl Cost {
    fn checked(c: &Counters) -> Result<Self, StoreError> {
        let u = &c.usage;
        if !u.cost_usd.is_finite() || u.cost_usd < 0.0 || u.cached > u.input {
            return Err(corrupt("некорректные данные расхода"));
        }
        Ok(Self {
            requests: c.requests,
            metered: u.metered,
            input: u.input,
            cached: u.cached,
            fresh: u.input - u.cached,
            output: u.output,
            unpriced: c.unpriced_calls,
            known_usd: (u.calls > c.unpriced_calls).then_some(u.cost_usd),
        })
    }
}

/// Только счётчики. Не читаем payload событий, названия моделей и описания работ.
pub fn cost(dir: &Path, run: Option<RunId>) -> Result<Option<CostReport>, StoreError> {
    cost_snapshot(dir, run, false)
}

/// Дополнительные метрики подсказок в той же транзакции, что и расход модели.
pub fn cost_with_memory(dir: &Path, run: Option<RunId>) -> Result<Option<CostReport>, StoreError> {
    cost_snapshot(dir, run, true)
}

fn cost_snapshot(
    dir: &Path,
    run: Option<RunId>,
    memory: bool,
) -> Result<Option<CostReport>, StoreError> {
    snapshot(dir, run, |tx, root, _| cost_in(tx, root, memory))
}

fn cost_in(tx: &Connection, root: RunId, memory: bool) -> Result<CostReport, StoreError> {
    let mut totals = Counters::default();
    let mut recall = memory.then(RecallCost::default);
    let mut model_time = memory.then(ModelTime::default);
    let mut agents = Vec::new();
    let mut last_seq = 0;
    let mut stmt = tx.prepare(
        "SELECT id,role,(SELECT COALESCE(MAX(seq),0) FROM events WHERE run_id=r.id)
             FROM runs r WHERE root_id=?1 ORDER BY parent_id IS NOT NULL, rowid",
    )?;
    let mut rows = stmt.query([id_sql(root)])?;
    while let Some(row) = rows.next()? {
        let id = RunId(uuid(&row.get::<_, Vec<u8>>(0)?)?);
        let role = parse_name(row.get(1)?, "role").map_err(|_| corrupt("неизвестная роль"))?;
        last_seq = last_seq.max(crate::events::seq_from(row.get(2)?)?.0);
        let counts = counters(tx, id)?;
        totals.add(&counts);
        let agent_recall = if let Some(total) = &mut recall {
            let part = memory::recall_cost(tx, id)?;
            total.add(&part)?;
            Some(part)
        } else {
            None
        };
        let agent_time = if let Some(total) = &mut model_time {
            let part = timing::measure(tx, id, counts.usage.calls)?;
            total.add(&part)?;
            Some(part)
        } else {
            None
        };
        agents.push(AgentCost {
            id,
            role,
            cost: Cost::checked(&counts)?,
            recall: agent_recall,
            model_time: agent_time,
        });
    }
    Ok(CostReport {
        root,
        activity: memory
            .then(|| activity(tx, root, totals.tools_started))
            .transpose()?,
        last_seq,
        agents,
        totals: Cost::checked(&totals)?,
        recall,
        model_time,
    })
}
