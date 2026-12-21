//! Время законченных вызовов для сравнения с подсказками памяти.
//! Один замер на пару model.usage и usage. Пропуски не заменяются нулём.
use super::{RunId, StoreError, billing::Tokens, corrupt, id_sql};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize)]
pub struct ModelTime {
    /// Число записей расхода, включая старые записи без длительности.
    pub calls: u64,
    pub measured: u64,
    pub elapsed_ms: u64,
    /// Число замеров и сумма времени до первого токена.
    pub first_tokens: u64,
    pub ttft_ms: u64,
    /// Сжатия входят в общую длительность.
    pub compact_calls: u64,
    pub compact_ms: u64,
}

impl ModelTime {
    pub(super) fn add(&mut self, other: &Self) -> Result<(), StoreError> {
        let sum = |a: u64, b| {
            a.checked_add(b)
                .ok_or_else(|| corrupt("переполнение времени вызовов модели"))
        };
        *self = Self {
            calls: sum(self.calls, other.calls)?,
            measured: sum(self.measured, other.measured)?,
            elapsed_ms: sum(self.elapsed_ms, other.elapsed_ms)?,
            first_tokens: sum(self.first_tokens, other.first_tokens)?,
            ttft_ms: sum(self.ttft_ms, other.ttft_ms)?,
            compact_calls: sum(self.compact_calls, other.compact_calls)?,
            compact_ms: sum(self.compact_ms, other.compact_ms)?,
        };
        Ok(())
    }
}

#[derive(Deserialize)]
struct Sample {
    endpoint: String,
    usage: Tokens,
    kind: Option<String>,
    duration_ms: u64,
    ttft_ms: Option<u64>,
}

pub(super) fn measure(tx: &Connection, run: RunId, calls: u64) -> Result<ModelTime, StoreError> {
    let mut total = ModelTime {
        calls,
        ..Default::default()
    };
    if calls == 0 {
        return Ok(total);
    }
    samples(tx, run, |s| {
        let compact = s.kind.is_some();
        total.add(&ModelTime {
            calls: 0,
            measured: 1,
            elapsed_ms: s.duration_ms,
            first_tokens: u64::from(s.ttft_ms.is_some()),
            ttft_ms: s.ttft_ms.unwrap_or_default(),
            compact_calls: u64::from(compact),
            compact_ms: if compact { s.duration_ms } else { 0 },
        })
    })?;
    Ok(total)
}

/// Accumulate only non-compaction calls that have both a measured delay
/// and a positive generation interval. These are endpoint metrics, not
/// guaranteed properties of any specific model hosted there today.
#[derive(Debug, Default)]
pub struct ProfileTiming {
    pub calls: u64,
    pub output: u64,
    pub duration_ms: u64,
    pub ttft_ms: u64,
}

pub fn profile_timing(
    dir: &std::path::Path,
) -> Result<std::collections::BTreeMap<String, ProfileTiming>, StoreError> {
    super::snapshot(dir, None, |tx, root, _| {
        let mut totals = std::collections::BTreeMap::<String, ProfileTiming>::new();
        samples(tx, root, |s| {
            let Some(first) = s.ttft_ms else {
                return Ok(());
            };
            let [input, cached, output, _] = s.usage.counts();
            if s.kind.is_some() || s.duration_ms <= first || output == 0 || cached > input {
                return Ok(());
            }
            let t = totals.entry(s.endpoint).or_default();
            let add = |a: u64, b| {
                a.checked_add(b)
                    .ok_or_else(|| corrupt("переполнение замеров профиля"))
            };
            t.calls = add(t.calls, 1)?;
            t.duration_ms = add(t.duration_ms, s.duration_ms)?;
            t.ttft_ms = add(t.ttft_ms, first)?;
            t.output = add(t.output, output)?;
            Ok(())
        })?;
        Ok(totals)
    })
    .map(Option::unwrap_or_default)
}

fn samples(
    tx: &Connection,
    run: RunId,
    mut visit: impl FnMut(Sample) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    // Запросы и тексты ответов не читаются. Номер события в usage не уникален
    // на уровне схемы, поэтому исключаем ВСЕ копии при повторе.
    let mut stmt = tx.prepare(
        "WITH unique_usage AS (
            SELECT seq,ts,model,input,cached,output,reasoning FROM usage
             WHERE run_id=?1 GROUP BY seq HAVING count(*)=1
         )
         SELECT u.model,u.input,u.cached,u.output,u.reasoning,e.payload
           FROM unique_usage u JOIN events e ON e.seq=u.seq AND e.ts=u.ts
          WHERE e.run_id=?1 AND e.actor='model' AND e.kind='model.usage'
            AND e.tainted=0 AND e.schema_v=?2 AND e.blob_ref IS NULL
            AND length(CAST(e.payload AS BLOB))<=65536",
    )?;
    let mut rows = stmt.query(rusqlite::params![id_sql(run), za_protocol::SCHEMA_V])?;
    while let Some(row) = rows.next()? {
        let Some(s) = row
            .get_ref(5)?
            .as_str()
            .ok()
            .and_then(|v| serde_json::from_str::<Sample>(v).ok())
        else {
            continue;
        };
        if s.endpoint.is_empty()
            || row.get_ref(0)?.as_str().ok() != Some(&s.endpoint)
            || !matches!(s.kind.as_deref(), None | Some("compact"))
            || s.ttft_ms.is_some_and(|v| v > s.duration_ms)
            || s.usage.counts().into_iter().enumerate().any(|(i, n)| {
                row.get::<_, i64>(i + 1)
                    .ok()
                    .and_then(|v| u64::try_from(v).ok())
                    != Some(n)
            })
        {
            continue;
        }
        visit(s)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_sum_is_checked() {
        let mut total = ModelTime {
            elapsed_ms: u64::MAX,
            ..Default::default()
        };
        assert!(
            total
                .add(&ModelTime {
                    measured: 1,
                    elapsed_ms: 1,
                    ..Default::default()
                })
                .is_err()
        );
        assert_eq!(total.measured, 0);
    }
}
