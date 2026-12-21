//! Root and child requests for /team. Include failed calls without usage.
use crate::StoreError;
use crate::events::{self, seq_from, seq_sql};
use crate::runs::{id_sql, runtime_event};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::Path;
use za_protocol::{EventKind, RunId, RunStatus, SCHEMA_V, Seq};

#[derive(Debug, Serialize)]
pub struct TeamForecast {
    pub selected: u8,
    pub expected_requests: u8,
    pub observed_requests: u32,
    pub delta: i64,
}

fn estimate(c: &Connection, root: RunId) -> Result<Option<(Seq, TeamForecast)>, StoreError> {
    let Some((seq, text)) = c
        .query_row(
            "SELECT seq,payload FROM events WHERE run_id=?1 AND kind='team.planned'
         AND actor='runtime' AND tainted=0 AND schema_v=?2 ORDER BY seq DESC LIMIT 1",
            params![id_sql(root), SCHEMA_V],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    #[derive(serde::Deserialize)]
    struct Plan {
        selected: u8,
        expected_requests: u8,
        parts: u8,
    }
    let Ok(Plan {
        selected,
        expected_requests,
        parts,
    }) = serde_json::from_str(&text)
    else {
        return Ok(None);
    };
    if !matches!(
        (selected, parts, expected_requests),
        (1, 1, 2) | (1, 2, 3) | (2, 2, 5)
    ) {
        return Ok(None);
    }
    let observed_requests: u32 = c.query_row(
        "SELECT count(*) FROM events WHERE kind='model.request' AND seq>?2
         AND run_id IN (SELECT id FROM runs WHERE root_id=?1)",
        params![id_sql(root), seq],
        |r| r.get(0),
    )?;
    Ok(Some((
        seq_from(seq)?,
        TeamForecast {
            selected,
            expected_requests,
            observed_requests,
            delta: i64::from(observed_requests) - i64::from(expected_requests),
        },
    )))
}

pub(super) fn read(c: &Connection, root: RunId) -> Result<Option<TeamForecast>, StoreError> {
    Ok(estimate(c, root)?.map(|(_, f)| f))
}

pub(crate) fn measure(
    c: &Connection,
    dir: &Path,
    run: RunId,
    status: RunStatus,
) -> Result<(), StoreError> {
    if let Some((seq, f)) = estimate(c, run)? {
        let payload = serde_json::json!({"plan":seq_sql(seq),"requests":f.observed_requests,
            "delta":f.delta,"status":status,"terminal":status.is_terminal()});
        let mut event = runtime_event(run, EventKind::TeamMeasured, payload);
        event.parent_seq = Some(seq);
        events::insert(c, dir, &event)?;
    }
    Ok(())
}
