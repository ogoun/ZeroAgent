//! Расход модели (таблица `usage`, миграция 0002): строка на каждый вызов и суммы по run.
//!
//! Каждая строка пишется в одной транзакции с событием `model.usage` и хранит его
//! `seq`: журнал остаётся источником истины, таблица — индекс для бюджетов (CORE-113).

use jiff::Timestamp;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use za_protocol::{Actor, EventKind, NewEvent, RunId, Seq};

use crate::events::{self, corrupt, seq_sql};
use crate::runs::{ensure_run, id_sql};
use crate::{ProjectStore, StoreError};

/// Расход одного вызова модели.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRow {
    /// Идентификатор эндпоинта модели.
    pub model: String,
    /// Входные токены, включая кэшированные.
    pub input: u64,
    /// Из них прочитано из кэша.
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
    /// Время GPU, мс; `None`, если неизвестно.
    pub gpu_ms: Option<u64>,
    /// Стоимость, доллары США; `None`, если неизвестна.
    pub cost_usd: Option<f64>,
}

/// Сумма известных цен может быть нулевой даже при ненулевом числе вызовов.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsagePricing {
    pub calls: u64,
    pub unpriced: u64,
    pub known_usd: Option<f64>,
}

/// Суммы расхода run; неизвестные `gpu_ms` и `cost_usd` считаются нулём.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    /// Число вызовов модели.
    pub calls: u64,
    /// Ответы с ненулевым входом и допустимым числом кэшированных токенов.
    #[serde(default)]
    pub metered: u64,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
    pub gpu_ms: u64,
    pub cost_usd: f64,
}

impl UsageTotals {
    pub(crate) fn add(&mut self, other: &Self) {
        self.calls = self.calls.saturating_add(other.calls);
        self.metered = self.metered.saturating_add(other.metered);
        self.input = self.input.saturating_add(other.input);
        self.cached = self.cached.saturating_add(other.cached);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.gpu_ms = self.gpu_ms.saturating_add(other.gpu_ms);
        self.cost_usd += other.cost_usd;
    }
}

impl ProjectStore {
    /// Событие `model.usage` (actor `model`, payload — как передан) и строка `usage`
    /// в одной транзакции с одним `ts`. Неизвестный run — [`StoreError::UnknownRun`].
    pub async fn record_usage(
        &self,
        run: RunId,
        row: UsageRow,
        payload: Value,
    ) -> Result<Seq, StoreError> {
        let dir = self.dir();
        self.write(move |c| {
            ensure_run(c, run)?;
            let ev = NewEvent {
                run_id: run,
                parent_seq: None,
                actor: Actor::Model,
                kind: EventKind::ModelUsage,
                payload,
                tainted: false,
            };
            // Одна отметка времени на событие и строку: это один факт.
            let ts = Timestamp::now();
            let seq = events::insert_at(c, &dir, &ev, ts)?;
            c.execute(
                "INSERT INTO usage (run_id, seq, model, input, cached, output, reasoning, \
                 gpu_ms, cost_eq, ts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id_sql(run),
                    seq_sql(seq),
                    row.model,
                    count_sql(row.input)?,
                    count_sql(row.cached)?,
                    count_sql(row.output)?,
                    count_sql(row.reasoning)?,
                    row.gpu_ms.map(count_sql).transpose()?,
                    row.cost_usd,
                    ts.to_string(),
                ],
            )?;
            Ok(seq)
        })
        .await
    }

    /// Суммы расхода run; у run без вызовов (в том числе неизвестного) — нули.
    pub async fn usage_totals(&self, run: RunId) -> Result<UsageTotals, StoreError> {
        self.read(move |c| totals(c, run)).await
    }

    /// Counters for a configured model, including its share of a team run.
    pub async fn endpoint_usage(
        &self,
        run: RunId,
        children: [RunId; 2],
        model: String,
    ) -> Result<(u64, u64, u64, u64), StoreError> {
        self.read(move |c| {
            let (calls, input, output, missing) = c.query_row(
                "SELECT count(*), coalesce(sum(input),0), coalesce(sum(output),0),
                    count(*) FILTER (WHERE input=0)
             FROM usage WHERE model=?1 AND (run_id=?2 OR run_id IN
             (SELECT id FROM runs WHERE parent_id=?2 AND role='worker' AND id IN (?3,?4)))",
                params![model, id_sql(run), id_sql(children[0]), id_sql(children[1])],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            Ok((
                count_from(calls)?,
                count_from(input)?,
                count_from(output)?,
                count_from(missing)?,
            ))
        })
        .await
    }

    /// Цены по прочитанной части журнала. Во время чтения у run могут появиться
    /// новые вызовы, которые ещё не попали в отчёт о токенах.
    pub async fn pricing_through(&self, run: RunId, last: Seq) -> Result<UsagePricing, StoreError> {
        self.read(move |c| {
            let (calls, unpriced, known_usd, invalid) = c.query_row(
                "SELECT COUNT(*), COUNT(*) FILTER (WHERE cost_eq IS NULL), SUM(cost_eq),
                        COUNT(*) FILTER (WHERE cost_eq < 0 OR typeof(cost_eq) NOT IN ('real','integer','null'))
                   FROM usage WHERE run_id = ?1 AND seq <= ?2",
                params![id_sql(run), seq_sql(last)],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<f64>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )?;
            if invalid > 0 || known_usd.is_some_and(|v| !v.is_finite()) {
                return Err(corrupt("некорректная стоимость вызова"));
            }
            Ok(UsagePricing {
                calls: count_from(calls)?,
                unpriced: count_from(unpriced)?,
                known_usd,
            })
        }).await
    }

    /// Расход дочерних запросов суммируется. Время перекрывающихся проверок
    /// считается один раз, до первой границы основного агента.
    pub async fn budget_usage(
        &self,
        run: RunId,
        reviewers: [RunId; 2],
    ) -> Result<(UsageTotals, Option<(u32, u64)>, u8), StoreError> {
        self.read(move |c| {
            let mut u = totals(c, run)?;
            let mut stmt = c.prepare(
                "SELECT id, (SELECT count(*) FROM events WHERE run_id=r.id AND kind='model.request'),
                    julianday(created_at), julianday(updated_at)
                    FROM runs r WHERE parent_id=?1 AND id IN (?2,?3) AND role='worker'")?;
            let mut rows = stmt.query(params![id_sql(run), id_sql(reviewers[0]), id_sql(reviewers[1])])?;
            let mut count = 0;
            let mut calls = 0u32;
            let (mut begin, mut end) = (f64::MAX, 0.0_f64);
            while let Some(row) = rows.next()? {
                count += 1;
                calls = calls.saturating_add(row.get(1)?);
                begin = begin.min(row.get(2)?);
                end = end.max(row.get(3)?);
                let worker = if row.get::<_, Vec<u8>>(0)? == id_sql(reviewers[0]) {
                    reviewers[0]
                } else {
                    reviewers[1]
                };
                u.add(&totals(c, worker)?);
            }
            let cost = (count > 0).then_some((calls, ((end - begin) * 86_400_000.) as u64));
            Ok((u, cost, count))
        }).await
    }
}

/// Без usage от провайдера сохраняется строка с нулями. Она учитывается
/// в числе вызовов, но не подтверждает расход токенов за запрос.
pub(crate) fn totals(c: &Connection, run: RunId) -> Result<UsageTotals, StoreError> {
    let (calls, input, cached, output, reasoning, gpu_ms, cost_usd, metered) = c.query_row(
        "SELECT count(*), COALESCE(SUM(input), 0), COALESCE(SUM(cached), 0), \
         COALESCE(SUM(output), 0), COALESCE(SUM(reasoning), 0), COALESCE(SUM(gpu_ms), 0), \
         COALESCE(SUM(cost_eq), 0.0), \
         COUNT(*) FILTER (WHERE input>0 AND cached BETWEEN 0 AND input AND output>=0) \
         FROM usage WHERE run_id = ?1",
        [id_sql(run)],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, f64>(6)?,
                r.get::<_, i64>(7)?,
            ))
        },
    )?;
    Ok(UsageTotals {
        calls: count_from(calls)?,
        metered: count_from(metered)?,
        input: count_from(input)?,
        cached: count_from(cached)?,
        output: count_from(output)?,
        reasoning: count_from(reasoning)?,
        gpu_ms: count_from(gpu_ms)?,
        cost_usd,
    })
}

/// Счётчик для столбца INTEGER; больше `i64::MAX` не помещается в SQLite.
fn count_sql(v: u64) -> Result<i64, StoreError> {
    i64::try_from(v).map_err(|_| StoreError::Serde(format!("счётчик расхода {v} вне диапазона")))
}

fn count_from(v: i64) -> Result<u64, StoreError> {
    u64::try_from(v).map_err(|_| corrupt("отрицательный счётчик расхода"))
}
