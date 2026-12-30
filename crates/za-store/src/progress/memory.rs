//! История взаимодействия с памятью. В отчёт идут только известные коды
//! операций, числа и идентификаторы запусков. Ни тексты записей, ни ответы
//! сервера, ни аргументы инструментов наружу не возвращаются.
use super::{RunId, Serialize, StoreError, id_sql, snapshot, uuid};
use crate::events::{CONTEXT, MEMORY};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::path::Path;

/// Последнее состояние подключения основного агента и операции всего дерева.
/// Ответ сервера без совпадений не означает отсутствие подключения.
#[derive(Debug, Default, Serialize)]
pub struct MemoryUse {
    pub level: Option<&'static str>,
    pub reason: Option<&'static str>,
    pub recalls: u64,
    pub hits: u64,
    pub searches: u64,
    pub reads: u64,
    pub refused: u64,
    pub snapshot: bool,
    pub recorded: u64,
    pub queued: u64,
    pub task_saved: bool,
    pub incomplete: bool,
}

impl MemoryUse {
    pub(super) fn statement(
        tx: &rusqlite::Connection,
    ) -> rusqlite::Result<rusqlite::Statement<'_>> {
        tx.prepare(&format!(
            "SELECT kind,CASE WHEN blob_ref IS NULL AND length(CAST(payload AS BLOB))<=16384 THEN payload END
             FROM events WHERE run_id=?1 AND {MEMORY} AND tainted=0 AND schema_v=?2
             AND ((actor COLLATE BINARY='runtime' AND kind COLLATE BINARY IN ('memory.connected','memory.unavailable','memory.recall','memory.write','memory.snapshot_sent'))
               OR (actor COLLATE BINARY='tool' AND kind COLLATE BINARY IN ('memory.tool','memory.write')))
             ORDER BY seq"))
    }

    pub(super) fn include(
        &mut self,
        stmt: &mut rusqlite::Statement<'_>,
        id: RunId,
        root: bool,
    ) -> Result<(), StoreError> {
        let mut rows = stmt.query(rusqlite::params![id_sql(id), za_protocol::SCHEMA_V])?;
        while let Some(row) = rows.next()? {
            let data = row
                .get::<_, Option<String>>(1)?
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default();
            self.event(root, &row.get::<_, String>(0)?, &data);
        }
        Ok(())
    }

    fn event(&mut self, root: bool, kind: &str, data: &Value) {
        let (op, outcome) = labels(kind, data);
        match kind {
            "memory.connected" | "memory.unavailable" if root => {
                self.level = (outcome != "unknown").then_some(outcome);
                self.reason = l0_reason(kind, data);
                self.incomplete |= self.level.is_none();
            }
            "memory.recall" => {
                self.recalls += 1;
                self.hits += u64::from(matches!(outcome, "hits" | "partial"));
                self.incomplete |= op == "unknown" || outcome == "unknown";
            }
            "memory.snapshot_sent" if root => self.snapshot = outcome == "confirmed",
            "memory.write" => match outcome {
                "written" => {
                    self.recorded += 1;
                    self.task_saved |= root && op == "work_task" && data["kind"] == "task";
                }
                "queued" => self.queued += 1,
                "refused" => self.refused += 1,
                "unknown" => self.incomplete = true,
                _ => {}
            },
            "memory.tool" => match (op, outcome) {
                ("search", "read") => self.searches += 1,
                ("read", "read") => self.reads += 1,
                (_, "refused") => self.refused += 1,
                ("unknown", _) | (_, "unknown") => self.incomplete = true,
                _ => {}
            },
            _ => {}
        }
    }
}

/// Метрики автоматических подсказок. Оценки токенов не суммируются с usage модели.
#[derive(Debug, Default, Serialize)]
pub struct RecallCost {
    pub requests: u64,
    pub measured: u64,
    pub estimated_tokens: u64,
    pub elapsed_ms: u64,
    pub errors: u64,
}

impl RecallCost {
    pub(super) fn add(&mut self, other: &Self) -> Result<(), StoreError> {
        let checked = |a: u64, b: u64| {
            a.checked_add(b)
                .ok_or_else(|| super::corrupt("переполнение счётчиков подсказок"))
        };
        self.requests = checked(self.requests, other.requests)?;
        self.measured = checked(self.measured, other.measured)?;
        self.estimated_tokens = checked(self.estimated_tokens, other.estimated_tokens)?;
        self.elapsed_ms = checked(self.elapsed_ms, other.elapsed_ms)?;
        self.errors = checked(self.errors, other.errors)?;
        Ok(())
    }

    fn event(data: &Value) -> Self {
        let mut item = Self {
            requests: 1,
            ..Self::default()
        };
        let (op, state) = labels("memory.recall", data);
        item.errors = u64::from(matches!(state, "timeout" | "unavailable"));
        if op != "unknown"
            && state != "unknown"
            && let Some(n) = data["tokens"]
                .as_u64()
                .filter(|n| u32::try_from(*n).is_ok())
            && let Some(ms) = data["ms"].as_u64()
        {
            item.measured = 1;
            item.estimated_tokens = n;
            item.elapsed_ms = ms;
        }
        item
    }
}

pub(super) fn recall_cost(tx: &rusqlite::Connection, run: RunId) -> Result<RecallCost, StoreError> {
    let mut q = tx.prepare(&format!(
        "SELECT CASE WHEN length(CAST(payload AS BLOB))<=4096 THEN payload END
         FROM events WHERE run_id=?1 AND {MEMORY} AND kind COLLATE BINARY='memory.recall'
           AND actor COLLATE BINARY='runtime' AND tainted=0 AND schema_v=?2",
    ))?;
    let mut rows = q.query(rusqlite::params![id_sql(run), za_protocol::SCHEMA_V])?;
    let mut total = RecallCost::default();
    while let Some(row) = rows.next()? {
        let data = row
            .get_ref(0)?
            .as_str()
            .ok()
            .and_then(|v| serde_json::from_str::<Value>(v).ok())
            .unwrap_or_default();
        total.add(&RecallCost::event(&data))?;
    }
    Ok(total)
}

#[derive(Debug, Serialize)]
pub struct MemoryPage {
    pub root: RunId,
    pub items: Vec<MemoryActivity>,
    pub before: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct MemoryActivity {
    pub seq: u64,
    pub agent: RunId,
    pub kind: String,
    pub operation: &'static str,
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<za_protocol::run::MemoryRefusal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub tokens: Option<u64>,
    pub ms: Option<u64>,
    pub rev: Option<u64>,
    pub warnings: u64,
}

fn known(v: &Value, options: &[&'static str]) -> &'static str {
    options
        .iter()
        .copied()
        .find(|&s| v == s)
        .unwrap_or("unknown")
}

fn confirmed(v: &Value) -> &'static str {
    match v.as_bool() {
        Some(true) => "confirmed",
        Some(false) => "not_confirmed",
        None => "unknown",
    }
}

fn l0_reason(kind: &str, data: &Value) -> Option<&'static str> {
    use za_protocol::run::memory_l0::*;
    if kind != "memory.unavailable" {
        return None;
    }
    [DISABLED, DEFERRED, UNAVAILABLE]
        .into_iter()
        .find(|&v| data["reason"] == v)
}

fn labels(kind: &str, data: &Value) -> (&'static str, &'static str) {
    match kind {
        "memory.recall" => (
            known(
                &data["event"],
                &[
                    "session_start",
                    "prompt",
                    "post_tool",
                    "recovery",
                    "brief",
                    "question_history",
                ],
            ),
            known(
                &data["state"],
                &[
                    "hits",
                    "partial",
                    "empty",
                    "capped",
                    "timeout",
                    "unavailable",
                ],
            ),
        ),
        "memory.tool" | "memory.write" => (
            known(
                &data["op"],
                &[
                    "search",
                    "read",
                    "tree",
                    "code",
                    "log",
                    "write",
                    "update_entry",
                    "work_task",
                    "claim",
                    "release",
                    "cache_put",
                    "plan_link",
                    "checkpoint",
                ],
            ),
            known(
                &data["outcome"],
                &["read", "written", "queued", "refused", "unchanged"],
            ),
        ),
        "memory.snapshot_sent" => (
            known(
                &data["trigger"],
                &[
                    "manual",
                    "pre_compact",
                    "post_compact",
                    "stop",
                    "session_end",
                    "catch_up",
                ],
            ),
            confirmed(&data["sent"]),
        ),
        "memory.session_ended" => ("end", confirmed(&data["ended"])),
        "memory.connected" => ("connection", known(&data["level"], &["L1", "L2"])),
        "context.alert" if data["kind"] == za_protocol::alert_kind::MEMORY_CLIENT_DENIED => (
            "client_denied",
            match data["native_lookup"].as_bool() {
                Some(true) => "native_available",
                Some(false) => "check_access",
                None => "unknown",
            },
        ),
        "memory.unavailable" => ("connection", "L0"),
        _ => ("unknown", "unknown"),
    }
}

/// Связь с WebUI доступна только при подтверждённом обращении этого запуска.
/// Ссылки и адреса из журнала не читаются.
pub fn memory_session(
    dir: &Path,
    run: Option<RunId>,
) -> Result<Option<(RunId, String)>, StoreError> {
    let row = snapshot(dir, run, |tx, root, _| {
        let hash: Option<String> = tx
            .query_row(
                "SELECT json_extract(c.payload,'$.session_hash') FROM events c
             WHERE c.run_id=?1 AND c.actor='runtime' AND c.kind='memory.connected'
               AND c.seq=(SELECT max(seq) FROM events
                         WHERE run_id=c.run_id AND kind='memory.connected')
               AND c.tainted=0 AND c.schema_v=?2 AND length(c.payload)<=4096
               AND length(json_extract(c.payload,'$.session_hash'))=64
               AND EXISTS(SELECT 1 FROM events e
                 WHERE e.run_id=c.run_id AND e.seq>c.seq AND e.actor='runtime'
                   AND e.kind='memory.recall' AND e.tainted=0 AND e.schema_v=c.schema_v
                   AND json_extract(e.payload,'$.state') IN ('hits','empty','partial'))
             LIMIT 1",
                rusqlite::params![id_sql(root), za_protocol::SCHEMA_V],
                |r| r.get(0),
            )
            .optional()?;
        Ok(hash.map(|hash| (root, hash)))
    })?;
    Ok(row.flatten())
}

/// Выбор исполнителя возвращает всё дерево. Номер для предыдущей
/// страницы исключается из выборки даже при параллельной записи в WAL.
pub fn memory_activity(
    dir: &Path,
    run: Option<RunId>,
    before: Option<u64>,
) -> Result<Option<MemoryPage>, StoreError> {
    snapshot(dir, run, |tx, root, _| {
        let upper = before.map_or(i64::MAX, |v| {
            crate::events::seq_sql(za_protocol::Seq(v.saturating_sub(1)))
        });
        let mut stmt = tx.prepare(&format!(
            "SELECT e.seq AS seq,e.run_id,e.kind,
                CASE WHEN length(CAST(e.payload AS BLOB))<=16384 THEN e.payload END
             FROM events e JOIN runs r ON r.id=e.run_id
             WHERE r.root_id=?1 AND e.seq<=?2 AND e.tainted=0 AND e.schema_v=?3 AND e.{MEMORY}
             AND ((e.actor COLLATE BINARY='runtime' AND e.kind COLLATE BINARY IN
                 ('memory.connected','memory.recall','memory.write','memory.snapshot_sent','memory.session_ended','memory.unavailable'))
              OR (e.actor COLLATE BINARY='tool' AND e.kind COLLATE BINARY IN ('memory.tool','memory.write')))
             UNION ALL
             SELECT e.seq,e.run_id,e.kind,e.payload
             FROM events e JOIN runs r ON r.id=e.run_id
             WHERE r.root_id=?1 AND e.seq<=?2 AND e.tainted=0 AND e.schema_v=?3 AND e.{CONTEXT}
             AND e.kind COLLATE BINARY='context.alert' AND e.actor COLLATE BINARY='runtime'
             AND e.blob_ref IS NULL
             AND CASE WHEN length(CAST(e.payload AS BLOB))<=4096 AND json_valid(e.payload)
                 THEN json_extract(e.payload,'$.kind') END=?4
             ORDER BY seq DESC LIMIT 101"))?;
        let mut rows = stmt.query(rusqlite::params![
            id_sql(root),
            upper,
            za_protocol::SCHEMA_V,
            za_protocol::alert_kind::MEMORY_CLIENT_DENIED
        ])?;
        let mut items = Vec::new();
        let mut more = false;
        while let Some(row) = rows.next()? {
            if items.len() == 100 {
                more = true;
                break;
            }
            let kind: String = row.get(2)?;
            let data: Value = row
                .get::<_, Option<String>>(3)?
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let (operation, outcome) = labels(&kind, &data);
            // A local policy refusal has no server receipt, cost or revision.
            let data = if kind == "context.alert" {
                Value::Null
            } else {
                data
            };
            items.push(MemoryActivity {
                reason: l0_reason(&kind, &data),
                refusal: if matches!(kind.as_str(), "memory.tool" | "memory.write")
                    && outcome == "refused"
                    && data["refusal"].is_string()
                {
                    serde_json::from_value(data["refusal"].clone()).ok()
                } else {
                    None
                },
                seq: crate::events::seq_from(row.get(0)?)?.0,
                agent: RunId(uuid(&row.get::<_, Vec<u8>>(1)?)?),
                kind,
                operation,
                outcome,
                tokens: data["tokens"].as_u64(),
                ms: data["ms"].as_u64(),
                rev: data["rev"].as_u64(),
                warnings: data["warnings_count"]
                    .as_u64()
                    .unwrap_or_else(|| data["warnings"].as_array().map_or(0, |w| w.len() as u64)),
            });
        }
        items.reverse();
        let before = items.first().filter(|_| more).map(|row| row.seq);
        Ok(MemoryPage {
            root,
            items,
            before,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn worker_reads_do_not_replace_root_connection_or_hide_refusals() {
        let mut m = MemoryUse::default();
        m.event(true, "memory.connected", &json!({"level":"L2"}));
        m.event(false, "memory.unavailable", &json!({"reason":"disabled"}));
        m.event(
            false,
            "memory.tool",
            &json!({"op":"read","outcome":"refused"}),
        );
        m.event(false, "memory.tool", &json!({"op":"read","outcome":"read"}));
        m.event(
            false,
            "memory.recall",
            &json!({"event":"prompt","state":"partial"}),
        );
        m.event(
            true,
            "memory.recall",
            &json!({"event":"prompt","state":"empty"}),
        );
        assert_eq!((m.level, m.reason), (Some("L2"), None));
        assert_eq!((m.reads, m.refused, m.hits, m.recalls), (1, 1, 1, 2));
        assert!(!m.incomplete);
        m.event(true, "memory.unavailable", &json!({"reason":"private"}));
        assert_eq!((m.level, m.reason), (Some("L0"), None));
        m.event(
            false,
            "memory.tool",
            &json!({"op":"private","outcome":"private"}),
        );
        assert!(m.incomplete);
        assert!(!serde_json::to_string(&m).unwrap().contains("private"));
    }

    #[test]
    fn l0_never_echoes_request_data_or_invents_a_reason_for_legacy_rows() {
        assert_eq!(l0_reason("memory.unavailable", &json!({})), None);
        assert_eq!(
            l0_reason("memory.unavailable", &json!({"reason":"arbitrary"})),
            None
        );
        assert_eq!(
            l0_reason("memory.connected", &json!({"reason":"disabled"})),
            None
        );
        assert_eq!(
            l0_reason("memory.unavailable", &json!({"reason":"deferred"})),
            Some("deferred")
        );
    }

    #[test]
    fn incomplete_or_unknown_recall_is_not_a_zero_cost_measurement() {
        let mut total = RecallCost::default();
        for data in [
            json!({"event":"brief","state":"hits","tokens":0,"ms":0}),
            json!({"event":"prompt","state":"timeout","tokens":0,"ms":103}),
            json!({"event":"prompt","state":"hits","tokens":42}),
            json!({"event":"prompt","state":"hits","tokens":-1,"ms":7}),
            json!({"event":"future","state":"hits","tokens":777,"ms":70}),
            json!({"event":"brief","state":"partial","tokens":50,"ms":7}),
            json!({"event":"brief","state":"unavailable","tokens":0,"ms":"unknown"}),
        ] {
            total.add(&RecallCost::event(&data)).unwrap();
        }
        assert_eq!((total.requests, total.measured, total.errors), (7, 3, 2));
        assert_eq!((total.estimated_tokens, total.elapsed_ms), (50, 110));
        let oversized = RecallCost {
            elapsed_ms: u64::MAX,
            ..Default::default()
        };
        assert!(total.add(&oversized).is_err());
    }
}
