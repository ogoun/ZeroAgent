//! Проверка списания фоновой задачи по событиям и по проекции usage.
//! При любом пропуске планировщик оставляет в резерве полный лимит запуска.
use rusqlite::Connection;
use serde::Deserialize;
use za_protocol::{RunId, SCHEMA_V};

use crate::StoreError;
use crate::runs::id_sql;

#[derive(Deserialize, PartialEq, Eq)]
struct Invocation {
    endpoint: String,
    turn: u64,
    effect_key: String,
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Report {
    #[serde(flatten)]
    invocation: Invocation,
    usage: Tokens,
}

#[derive(Deserialize)]
pub(super) struct Tokens {
    input: u64,
    cached: u64,
    output: u64,
    reasoning: u64,
}

impl Tokens {
    pub(super) fn counts(&self) -> [u64; 4] {
        [self.input, self.cached, self.output, self.reasoning]
    }
}

pub(super) fn verified_tokens(tx: &Connection, run: RunId) -> Result<Option<u64>, StoreError> {
    // Два упорядоченных курсора в одной транзакции. Любая лишняя строка,
    // в том числе повтор с тем же seq, делает итог неподтверждённым.
    let mut ev = tx.prepare(
        "SELECT seq,ts,actor,kind,payload,tainted,schema_v,blob_ref IS NOT NULL
           FROM events WHERE run_id=?1 AND kind IN ('model.request','model.usage') ORDER BY seq",
    )?;
    let mut projection = tx.prepare(
        "SELECT seq,ts,model,input,cached,output,reasoning FROM usage WHERE run_id=?1 ORDER BY seq",
    )?;
    let mut events = ev.query([id_sql(run)])?;
    let mut costs = projection.query([id_sql(run)])?;
    let mut pending = None;
    let mut total = 0u64;
    while let Some(row) = events.next()? {
        if row.get::<_, i64>(5)? != 0
            || row.get::<_, i64>(6)? != i64::from(SCHEMA_V)
            || row.get::<_, bool>(7)?
        {
            return Ok(None);
        }
        let actor = row.get::<_, String>(2)?;
        let payload = row.get::<_, String>(4)?;
        if row.get::<_, String>(3)? == "model.request" {
            let Ok(key) = serde_json::from_str::<Invocation>(&payload) else {
                return Ok(None);
            };
            if actor != "runtime"
                || pending.is_some()
                || key.endpoint.is_empty()
                || key.effect_key.is_empty()
                || !matches!(key.kind.as_deref(), None | Some("compact"))
            {
                return Ok(None);
            }
            pending = Some(key);
            continue;
        }
        let (Ok(report), Some(key), Some(cost)) = (
            serde_json::from_str::<Report>(&payload),
            pending.take(),
            costs.next()?,
        ) else {
            return Ok(None);
        };
        let tokens = report.usage;
        if actor != "model"
            || report.invocation != key
            || tokens.input == 0
            || tokens.cached > tokens.input
            || cost.get::<_, i64>(0)? != row.get::<_, i64>(0)?
            || cost.get::<_, String>(1)? != row.get::<_, String>(1)?
            || cost.get::<_, String>(2)? != key.endpoint
            || tokens.counts().into_iter().enumerate().any(|(i, n)| {
                cost.get::<_, i64>(3 + i)
                    .ok()
                    .and_then(|v| u64::try_from(v).ok())
                    != Some(n)
            })
        {
            return Ok(None);
        }
        let Some(next) = total
            .checked_add(tokens.input)
            .and_then(|v| v.checked_add(tokens.output))
        else {
            return Ok(None);
        };
        total = next;
    }
    Ok(
        (pending.is_none() && costs.next()?.is_none() && total > 0 && total <= i64::MAX as u64)
            .then_some(total),
    )
}
