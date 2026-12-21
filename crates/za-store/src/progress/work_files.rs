//! Квитанции последовательной правки. Показываем номера файлов в порядке
//! задания. В сводку не входят имена, хэши, текст чтений или отчёты модели.
use super::{Connection, OptionalExtension, RunId, StoreError, WorkSummary, id_sql, params};
use crate::bus::FileResult;
use serde::{Deserialize, Serialize};
use za_protocol::Seq;

#[derive(Debug, Serialize)]
pub struct FileCheck {
    pub number: u8,
    pub status: FileStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_receipt: Option<Seq>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Accepted,
    MissingRead,
    Unconfirmed,
    Conflict,
    Interrupted,
    Pending,
    NotStarted,
}

#[derive(Deserialize)]
struct Plan {
    members: [RunId; 2],
    items: [Item; 2],
    file_results: u8,
    serial: bool,
}

#[derive(Deserialize)]
struct Item {
    step: String,
}

fn accepted(
    c: &Connection,
    run: RunId,
    planned: i64,
    measured: Option<i64>,
    worker: RunId,
    path: &str,
) -> Result<Option<(bool, Seq)>, StoreError> {
    let candidate = c
        .query_row(
            "SELECT e.seq,w.id,json_extract(e.payload,'$.result')
         FROM events e JOIN work_items w ON w.id=e.parent_seq
         JOIN runs r ON r.id=w.lease_owner AND r.parent_id=w.owner
         WHERE e.run_id=?1 AND e.kind='work.changed' AND e.seq>?2 AND e.seq<?3
         AND e.actor='runtime' AND e.schema_v=1 AND e.tainted=0
         AND w.id>?2 AND w.id<e.seq AND w.owner=?1 AND w.state='done'
         AND r.id=?4 AND r.role='worker' AND r.status='done'
         AND json_valid(e.payload) AND json_extract(e.payload,'$.state')='done'
         AND json_extract(e.payload,'$.id')=w.id AND json_extract(e.payload,'$.worker')=?5
         AND json_extract(e.payload,'$.version')=w.version
         AND json_extract(e.payload,'$.lease_epoch')=w.lease_epoch
         AND json_type(e.payload,'$.result')='object'
         ORDER BY e.seq DESC LIMIT 1",
            params![
                id_sql(run),
                planned,
                measured.unwrap_or(i64::MAX),
                id_sql(worker),
                worker.to_string()
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((seq, item, json)) = candidate
        && let Ok(result) = serde_json::from_str::<FileResult>(&json)
        && result.path == path
        && let Some(receipt) = result.read_receipt
        && receipt.0 < seq as u64
        && result.matches(c, item, worker)?
    {
        return Ok(Some((result.before != result.after, receipt)));
    }
    Ok(None)
}

pub(super) fn files(
    c: &Connection,
    run: RunId,
    planned: i64,
    measured: Option<i64>,
    raw: &str,
    work: &WorkSummary,
) -> Result<Vec<FileCheck>, StoreError> {
    let Ok(plan) = serde_json::from_str::<Plan>(raw) else {
        return Ok(Vec::new());
    };
    if !plan.serial
        || plan.file_results != 2
        || !matches!(work.first, 1 | 2)
        || plan.members[0] == plan.members[1]
        || plan.items[0].step == plan.items[1].step
    {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    let mut blocked = false;
    for (i, worker) in plan.members.into_iter().enumerate() {
        let mut file = FileCheck {
            number: if i == 0 { work.first } else { 3 - work.first },
            changed: None,
            read_receipt: None,
            status: FileStatus::Pending,
        };
        let expects = work.completed.is_some_and(|count| i < usize::from(count));
        if (measured.is_none() || expects)
            && let Some((changed, seq)) =
                accepted(c, run, planned, measured, worker, &plan.items[i].step)?
        {
            file.status = FileStatus::Accepted;
            file.changed = Some(changed);
            file.read_receipt = Some(seq);
        } else if expects {
            file.status = FileStatus::Unconfirmed;
        } else if blocked {
            file.status = FileStatus::NotStarted;
        } else if measured.is_some() {
            blocked = true;
            file.status = if work.missing_read {
                FileStatus::MissingRead
            } else if work.file_conflict || work.version_conflict {
                FileStatus::Conflict
            } else if work.interrupted {
                FileStatus::Interrupted
            } else {
                FileStatus::Unconfirmed
            };
        }
        files.push(file);
    }
    files.sort_by_key(|f| f.number);
    Ok(files)
}
