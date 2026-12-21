//! Прогноз вызовов для текущего назначения. Читаем исходные события
//! в одном снимке с расходом, в том числе до завершения исполнителей.
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use za_protocol::{RunId, SCHEMA_V};

use crate::{StoreError, runs::id_sql};

#[derive(Debug, Serialize)]
pub struct Forecast {
    pub recommended: u8,
    pub selected: u8,
    pub manual: bool,
    pub expected_requests: u8,
    pub fits_steps: bool,
    pub observed_requests: u32,
    pub settled: bool,
    pub delta: Option<i64>,
}

#[derive(Deserialize)]
struct Estimate {
    recommended: u8,
    selected: u8,
    manual: bool,
    expected_requests: u8,
}

#[derive(Deserialize)]
struct Planned {
    forecast: Estimate,
    worker_steps: u8,
    decision: Option<Decision>,
    serial: Option<bool>,
    file_results: Option<u8>,
    #[serde(default)]
    audit: bool,
}

#[derive(Deserialize)]
struct Decision {
    mode: Mode,
    recommended: u8,
    selected: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Auto,
    Team,
    Pair,
    Single,
}

impl Planned {
    fn valid(&self, writing: bool) -> bool {
        let f = &self.forecast;
        if self.audit || !(1..=6).contains(&self.worker_steps) {
            return false;
        }
        if writing {
            return self.decision.is_none()
                && self.serial == Some(true)
                && self.file_results == Some(2)
                && f.manual
                && f.selected == 2
                && f.recommended == 1
                && f.expected_requests == 8;
        }
        let Some(d) = &self.decision else {
            return false;
        };
        let selected = match d.mode {
            Mode::Auto | Mode::Team => d.recommended,
            Mode::Pair => 2,
            Mode::Single => 1,
        };
        matches!(d.recommended, 1 | 2)
            && d.recommended == f.recommended
            && d.selected == selected
            && selected == f.selected
            && f.manual != matches!(d.mode, Mode::Auto | Mode::Team)
            && f.expected_requests == selected * 2
    }
}

pub(super) fn read(c: &Connection, run: RunId) -> Result<Option<Forecast>, StoreError> {
    // Последний план, включая неизвестную версию. Не откатываемся на
    // предыдущую оценку при повреждённой или ещё не завершённой новой.
    let mut stmt = c.prepare(
        "WITH swarm_forecasts AS (
            SELECT seq,kind,payload,actor,tainted,schema_v,blob_ref FROM events
            WHERE run_id=?1 AND kind IN ('work.planned','review.planned')
            ORDER BY seq DESC LIMIT 1
        )
        SELECT p.kind,p.payload,m.seq,m.payload,
            (SELECT count(*) FROM runs r JOIN events e ON e.run_id=r.id
                WHERE r.parent_id=?1 AND r.role='worker' AND e.kind='model.request'
                AND e.seq>p.seq AND (m.seq IS NULL OR e.seq<m.seq)),
            m.actor='runtime' AND m.tainted=0 AND m.schema_v=?2 AND m.blob_ref IS NULL
        FROM swarm_forecasts p LEFT JOIN events m ON m.run_id=?1 AND m.seq>p.seq
            AND m.kind=CASE p.kind WHEN 'work.planned' THEN 'work.measured' ELSE 'review.measured' END
        WHERE p.actor='runtime' AND p.tainted=0 AND p.schema_v=?2 AND p.blob_ref IS NULL LIMIT 2"
    )?;
    let mut rows = stmt.query(params![id_sql(run), SCHEMA_V])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let writing = row.get::<_, String>(0)? == "work.planned";
    let Ok(plan) = serde_json::from_str::<Planned>(&row.get::<_, String>(1)?) else {
        return Ok(None);
    };
    if !plan.valid(writing) {
        return Ok(None);
    }
    let f = plan.forecast;
    let observed_requests: u32 = row.get(4)?;
    let settled = row.get::<_, Option<i64>>(2)?.is_some();
    if settled {
        #[derive(Deserialize)]
        struct Actual {
            requests: u32,
        }
        let Ok(actual) = serde_json::from_str::<Actual>(&row.get::<_, String>(3)?) else {
            return Ok(None);
        };
        if !row.get::<_, bool>(5)? || actual.requests != observed_requests || rows.next()?.is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(Forecast {
        recommended: f.recommended,
        selected: f.selected,
        manual: f.manual,
        expected_requests: f.expected_requests,
        fits_steps: f.expected_requests <= plan.worker_steps * f.selected,
        observed_requests,
        settled,
        delta: settled.then(|| i64::from(observed_requests) - i64::from(f.expected_requests)),
    }))
}
