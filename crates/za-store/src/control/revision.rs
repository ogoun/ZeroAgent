//! Version direct assignments in the transaction that acknowledges a user
//! command. Instruction text stays in control.requested on the addressed run.
use super::{StopAction, StopRequest};
use crate::{
    StoreError, events,
    runs::{id_sql, runtime_event},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use za_protocol::{EventKind, RunId, RunStatus, Seq};

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Change {
    Kept,
    Corrected,
    Withdrawn,
}

#[derive(Serialize, Deserialize)]
struct Item {
    run: RunId,
    status: Option<RunStatus>,
    // Reference the last instruction even when a sibling is corrected.
    instruction: Option<String>,
    withdrawn: bool,
    change: Change,
}

#[derive(Serialize, Deserialize)]
struct Revision {
    base: Seq,
    version: u64,
    reason: StopAction,
    command: String,
    target: RunId,
    items: Vec<Item>,
}

fn latest(c: &Connection, root: RunId) -> Result<Option<(Seq, Revision)>, StoreError> {
    let row = c
        .query_row(
            "SELECT seq,payload FROM events WHERE run_id=?1 AND kind='swarm.revised'
         AND actor='runtime' AND tainted=0 AND schema_v=?2 ORDER BY seq DESC LIMIT 1",
            params![id_sql(root), za_protocol::SCHEMA_V],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    row.map(|(seq, payload)| {
        let rev: Revision =
            serde_json::from_str(&payload).map_err(|_| events::corrupt("swarm.revised"))?;
        Ok((events::seq_from(seq)?, rev))
    })
    .transpose()
}

pub(crate) fn label(c: &Connection, root: RunId) -> Result<Option<String>, StoreError> {
    let Some((_, rev)) = latest(c, root)? else {
        return Ok(None);
    };
    let reason = match rev.reason {
        StopAction::Correct => "уточнение",
        StopAction::Cancel => "отмена",
        _ => return Ok(None),
    };
    let mut parts = vec![format!("План группы v{} · {reason}", rev.version)];
    for (i, item) in rev.items.iter().enumerate() {
        let action = match item.change {
            Change::Corrected => "уточнено",
            Change::Withdrawn => "снято",
            Change::Kept if item.withdrawn => "снято ранее",
            Change::Kept if item.status == Some(RunStatus::Done) => "завершено",
            Change::Kept => "без изменений",
        };
        parts.push(format!("№{} {action}", i + 1));
    }
    Ok(Some(parts.join(" · ")))
}

pub(super) fn record(
    c: &Connection,
    dir: &Path,
    target: RunId,
    request: &StopRequest,
) -> Result<(), StoreError> {
    let id: Vec<u8> = c.query_row(
        "SELECT root_id FROM runs WHERE id=?1",
        [id_sql(target)],
        |r| r.get(0),
    )?;
    let root = RunId(events::uuid(&id)?);
    // Two index seeks also bound cancellation time on a long run without
    // a roster. A single IN (...) ORDER BY seq scans the entire run backwards.
    let Some((base, serial, roster)) = c
        .query_row(
            "SELECT seq,kind='work.planned',json_extract(payload,'$.members') FROM events
             WHERE seq IN (
                SELECT max(seq) FROM events WHERE run_id=?1 AND kind='work.planned'
                  AND actor='runtime' AND tainted=0 AND schema_v=?2 AND json_valid(payload)
                UNION ALL
                SELECT max(seq) FROM events WHERE run_id=?1 AND kind='review.planned'
                  AND actor='runtime' AND tainted=0 AND schema_v=?2 AND json_valid(payload)
             ) ORDER BY seq DESC LIMIT 1",
            params![id_sql(root), za_protocol::SCHEMA_V],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    // Old journals and the independent final audit do not have a roster.
    let Some(roster) = roster else { return Ok(()) };
    let base = events::seq_from(base)?;
    let members: Vec<RunId> =
        serde_json::from_str(&roster).map_err(|_| events::corrupt("members"))?;
    if !(1..=2).contains(&members.len())
        || members.contains(&root)
        || (members.len() == 2 && members[0] == members[1])
        || (target != root && !members.contains(&target))
    {
        return Ok(());
    }
    // A follow-up to the main conversation after the pair has finished
    // must not change its historical plan.
    if target==root && !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM events a WHERE a.run_id=?1 AND a.kind='control.requested'
         AND a.actor='user' AND a.seq>?2 AND json_valid(a.payload) AND json_extract(a.payload,'$.command')=?3
         AND NOT EXISTS(SELECT 1 FROM events b WHERE b.run_id=?1 AND b.kind IN ('review.measured','work.measured')
           AND b.seq>?2 AND b.seq<a.seq))",
        params![id_sql(root),events::seq_sql(base),request.command], |r|r.get::<_,bool>(0)
    )? {return Ok(())}
    let mut revision = Revision {
        base,
        version: 2,
        reason: request.action,
        command: request.command.clone(),
        target,
        items: Vec::new(),
    };
    let prior = latest(c, root)?.filter(|(_, r)| r.base == base);
    let mut parent = base;
    if let Some((seq, prev)) = &prior {
        parent = *seq;
        revision.version = prev
            .version
            .checked_add(1)
            .ok_or_else(|| events::corrupt("plan version"))?;
    }
    for run in members {
        let state = c
            .query_row(
                "SELECT status FROM runs WHERE id=?1 AND parent_id=?2 AND root_id=?2",
                params![id_sql(run), id_sql(root)],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        let status: Option<RunStatus> =
            state.map(|s| events::parse_name(s, "status")).transpose()?;
        let old = prior
            .as_ref()
            .and_then(|(_, rev)| rev.items.iter().find(|i| i.run == run));
        let already = old.is_some_and(|i| i.withdrawn);
        let mut instruction = old.and_then(|i| i.instruction.clone());
        let remove = match request.action {
            // The serial writer never starts a successor if the first
            // assignment was cancelled before acceptance.
            StopAction::Cancel => {
                run == target
                    || ((target == root || serial)
                        && status.is_none_or(|s| !s.is_terminal() || s == RunStatus::Cancelled))
            }
            StopAction::Correct if target == root => {
                status.is_none()
                    || matches!(status, Some(RunStatus::Cancelled | RunStatus::Cancelling))
            }
            _ => false,
        };
        let change = if already {
            Change::Kept
        } else if remove {
            Change::Withdrawn
        } else if run == target && request.action == StopAction::Correct {
            instruction = Some(request.command.clone());
            Change::Corrected
        } else {
            Change::Kept
        };
        revision.items.push(Item {
            run,
            status,
            instruction,
            withdrawn: already || remove,
            change,
        });
    }
    let mut event = runtime_event(root, EventKind::SwarmRevised, serde_json::json!(revision));
    event.parent_seq = Some(parent);
    events::insert(c, dir, &event)?;
    Ok(())
}
