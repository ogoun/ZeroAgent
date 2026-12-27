//! Команды `inspect` и `stats` (R1-B2 D52, D53; CTX-018, OPS-002, OPS-003).
//!
//! `inspect` показывает запрос хода, восстановленный по журналу (`za_agent::inspect`):
//! таблицу блоков с байтами, оценкой токенов и хэшем, оценку запроса, расход провайдера и
//! предсказание следующего хода; `--raw` — точное тело запроса провайдеру
//! (`ModelPort::render_request` запущенного по конфигурации `Gateway`), без ключей.
//! `stats` — метрики run по журналу (`za_agent::run_metrics`).
//!
//! Обе команды только читают журнал: наличие `journal.db` проверяется до открытия (иначе
//! `ProjectStore::open` создал бы пустой журнал), открытие — с повтором на `Locked`.
//! Коды выхода: 0 — готово; 1 — ошибка (нет журнала, run или хода, запрос не
//! восстанавливается, тело провайдеру не построено).

mod memory;
mod outputs;
mod reports;
use crate::interactive::copy;
pub(crate) use memory::{describe as describe_memory, l0_label, memory_page};
pub use memory::{memory_activity, memory_session};
pub(crate) use outputs::resolve_media;
pub(crate) mod plan;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use za_agent::{InspectError, Inspection, RunMetrics, inspect, run_metrics};
use za_llm::{ModelCall, ModelPort, RequestMeta};
use za_protocol::{Priority, RunId};
use za_store::{ProjectStore, StoreError};

use crate::config::load_config;
use crate::models::{CommandError, PROBE_WAIT, start_gateway, wait_endpoint};
use crate::run::{EXIT_DONE, EXIT_ERROR, RunError, open_existing};

/// A bounded list of journal headers for terminal and browser.
pub(crate) async fn journal_page(
    home: &Path,
    project: &Path,
    before: Option<u64>,
) -> Result<String, InspectCmdError> {
    const EMPTY: &str = "В этом диапазоне нет событий.";
    let project = crate::run::canonical_project(project)?;
    let dir = match crate::run::existing_journal(home, &project) {
        Ok(d) => d,
        Err(RunError::NoJournal(_)) => return Ok(EMPTY.into()),
        Err(e) => return Err(e.into()),
    };
    let result = tokio::task::spawn_blocking(move || za_store::progress::page(&dir, before))
        .await
        .map_err(|_| StoreError::Closed)??;
    let (Some(first), Some(last)) = (result.items.first(), result.items.last()) else {
        return Ok(EMPTY.into());
    };
    let mut out = format!("Журнал проекта · события {}–{}\n", first.seq, last.seq);
    for row in result.items {
        let _ = writeln!(out, "#{}  {}  {}  {}", row.seq, row.ts, row.kind, row.agent);
    }
    if let Some(cursor) = result.before {
        let _ = write!(out, "Предыдущая страница  /journal {cursor}");
    }
    Ok(out)
}

/// Сводка без запуска модели и без доступа к описаниям действий.
pub async fn cost(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
    expect_seq: Option<u64>,
    json: bool,
    memory: bool,
) -> Result<String, InspectCmdError> {
    let project = crate::run::canonical_project(project)?;
    let snapshot = match crate::run::existing_journal(home, &project) {
        Ok(dir) => tokio::task::spawn_blocking(move || {
            if memory {
                za_store::progress::cost_with_memory(&dir, run)
            } else {
                za_store::progress::cost(&dir, run)
            }
        })
        .await
        .map_err(|_| StoreError::Closed)??,
        Err(RunError::NoJournal(_)) if run.is_none() => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(seq) = expect_seq
        && (run.is_none() || snapshot.as_ref().map(|r| r.last_seq) != Some(seq))
    {
        return Err(InspectCmdError::StaleCost);
    }
    if json {
        return Ok(format!("{}\n", serde_json::to_string_pretty(&snapshot)?));
    }
    let Some(report) = snapshot else {
        return Ok("В журнале ещё нет задач.\n".into());
    };
    let mut out = format!(
        "Расходы дерева {} · событие #{}\n",
        report.root, report.last_seq
    );
    for a in report.agents {
        let role = match a.role {
            za_protocol::RunRole::Top => "Основной агент",
            za_protocol::RunRole::Orchestrator => "Координатор",
            za_protocol::RunRole::Worker => "Исполнитель",
        };
        let _ = writeln!(out, "{role} {}", a.id);
        cost_line(&mut out, &a.cost);
        model_time_line(&mut out, a.model_time.as_ref());
        recall_line(&mut out, a.recall.as_ref());
    }
    out.push_str("Итого\n");
    cost_line(&mut out, &report.totals);
    model_time_line(&mut out, report.model_time.as_ref());
    recall_line(&mut out, report.recall.as_ref());
    if memory {
        out.push_str(
            "Оценка подсказок учитывается отдельно. Не прибавляйте её к расходу модели.\n\
             Время вызовов суммируется. Одновременные вызовы могут перекрываться.\n",
        );
    }
    Ok(out)
}

fn model_time_line(out: &mut String, detail: Option<&za_store::progress::ModelTime>) {
    let Some(c) = detail else { return };
    if c.measured == 0 {
        let _ = writeln!(
            out,
            "  Время модели · нет замеров · записей расхода {}",
            c.calls
        );
        return;
    }
    let _ = write!(
        out,
        "  Время модели · измерено {} из {} · сумма {} мс",
        c.measured, c.calls, c.elapsed_ms
    );
    if let Some(average) = c.ttft_ms.checked_div(c.first_tokens) {
        let _ = write!(
            out,
            " · до первого токена в среднем {} мс ({} замеров)",
            average, c.first_tokens
        );
    }
    if c.compact_calls > 0 {
        let _ = write!(out, " · из общей суммы на сжатие {} мс", c.compact_ms);
    }
    out.push('\n');
}

fn recall_line(out: &mut String, detail: Option<&za_store::progress::RecallCost>) {
    let Some(c) = detail else { return };
    if c.requests == 0 {
        out.push_str("  Подсказки памяти · нет записей в журнале\n");
    } else {
        let _ = writeln!(
            out,
            "  Подсказки памяти · измерено {} из {} · оценка {} ток. · сумма времени {} мс · ошибок {}",
            c.measured, c.requests, c.estimated_tokens, c.elapsed_ms, c.errors
        );
    }
}

fn cost_line(out: &mut String, c: &za_store::progress::Cost) {
    let _ = writeln!(
        out,
        "  Запросов {} · с учётом расхода {} · вход {} (новых {}, кэш {}) · выход {}",
        c.requests, c.metered, c.input, c.fresh, c.cached, c.output
    );
    if let Some(price) = c.known_usd {
        let _ = writeln!(out, "  По известным ценам ${price:.6}");
    }
    if c.unpriced > 0 {
        let _ = writeln!(out, "  Вызовов без цены {}", c.unpriced);
    }
}

/// Снимок для CLI и интерактивного режима. Не открывает шлюз модели.
pub async fn progress(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
    agent: Option<RunId>,
    limit: u16,
    json: bool,
) -> Result<String, InspectCmdError> {
    let dir = crate::run::existing_journal(home, &crate::run::canonical_project(project)?)?;
    let report =
        tokio::task::spawn_blocking(move || za_store::progress::read(&dir, run, agent, limit))
            .await
            .map_err(|_| StoreError::Closed)??;
    if json {
        return Ok(format!("{}\n", serde_json::to_string_pretty(&report)?));
    }
    let Some(report) = report else {
        return Ok("В журнале ещё нет задач.\n".into());
    };
    let mut out = format!("Дерево {}\n", report.root);
    for stop in report.stops {
        let action = match stop.request.action {
            za_store::StopAction::Pause => "Пауза",
            za_store::StopAction::Resume => "Продолжение",
            za_store::StopAction::Correct => "Уточнение",
            za_store::StopAction::Cancel => "Отмена",
        };
        let status = match stop.status {
            za_store::StopStatus::PendingSafePoint => {
                "Запрос сохранён, ожидается безопасная остановка"
            }
            za_store::StopStatus::Applied => "Команда выполнена",
            za_store::StopStatus::Rejected => "Команда отклонена",
        };
        let _ = writeln!(out, "  {action} · {status} · {}", stop.request.command);
    }
    for a in report.agents {
        let parent = a.parent.map(|p| format!(" ← {p}")).unwrap_or_default();
        let last = a.last_event.as_deref().unwrap_or("—");
        let _ = writeln!(
            out,
            "  {}{parent}  {:?} {:?}  {last}  запросов {}, инструментов {}",
            a.id, a.role, a.status, a.counters.requests, a.counters.tools_started
        );
        for stop in &a.stops {
            let action = match stop.request.action {
                za_store::StopAction::Pause => "Пауза",
                za_store::StopAction::Cancel => "Отмена",
                za_store::StopAction::Resume => "Продолжение",
                za_store::StopAction::Correct => "Уточнение",
            };
            let label = match stop.status {
                za_store::StopStatus::PendingSafePoint => "Запрос сохранён",
                za_store::StopStatus::Applied => "Команда выполнена",
                za_store::StopStatus::Rejected => "Команда отклонена",
            };
            let _ = writeln!(
                out,
                "    {action} исполнителя · {label} · {}",
                stop.request.command
            );
        }
        if let Some(ctx) = a.context {
            let _ = writeln!(
                out,
                "    Оценка входа последнего запроса ≈ {} из {} токенов",
                ctx.estimate, ctx.window
            );
        }
        if a.pending_messages != 0 {
            let _ = writeln!(out, "    Ожидают доставки сообщений {}", a.pending_messages);
        }
        if let Some(q) = a.queue {
            let _ = writeln!(
                out,
                "    Очередь · выполнено {} · в работе {} · готовы {} · черновики {} · истекла аренда {}",
                q.done, q.running, q.ready, q.draft, q.expired
            );
        }
        if let Some(ref w) = a.work {
            let map = if w.map_checked {
                "проверена"
            } else {
                "без проверки"
            };
            let _ = writeln!(
                out,
                "    Последовательная правка · первым файл №{} · карта {map}",
                w.first
            );
            if w.version_conflict {
                let _ = writeln!(
                    out,
                    "    Работа остановлена. Версия задачи изменилась или недоступна для сверки."
                );
            }
            if w.file_conflict {
                let _ = writeln!(
                    out,
                    "    Файл изменился или недоступен. Проверьте результат перед продолжением."
                );
            }
            if w.missing_read {
                let _ = writeln!(
                    out,
                    "    Результат не принят. В журнале нет чтения итоговой версии файла. Проверьте содержимое файла."
                );
            }
            if w.interrupted {
                let _ = writeln!(
                    out,
                    "    Работа прервана. Принятые результаты сохранены в журнале."
                );
            }
            for file in &w.files {
                use za_store::progress::FileStatus;
                let label = match file.status {
                    FileStatus::Accepted if file.changed == Some(true) => {
                        "изменён, итоговая версия прочитана"
                    }
                    FileStatus::Accepted => "без изменений, итоговая версия прочитана",
                    FileStatus::MissingRead => "нет чтения итоговой версии",
                    FileStatus::Unconfirmed => "нет подтверждения в журнале",
                    FileStatus::Conflict => "сверка версии не пройдена",
                    FileStatus::Interrupted => "работа прервана",
                    FileStatus::Pending => "ожидается результат",
                    FileStatus::NotStarted => "не начат",
                };
                let link = file
                    .read_receipt
                    .map(|seq| format!(" · чтение #{}", seq.0))
                    .unwrap_or_default();
                let _ = writeln!(out, "    Файл №{} · {label}{link}", file.number);
            }
            if let (Some(k), Some(n), Some(ms)) = (w.completed, w.requests, w.elapsed_ms) {
                let _ = writeln!(
                    out,
                    "    Завершено заданий {k} из 2 · запросов {n} · {ms} мс"
                );
            }
        }
        if let Some(r) = a.review {
            if let Some(recommended) = r.recommended {
                let _ = writeln!(
                    out,
                    "    Проверяющих по оценке {recommended} · выбрано {}",
                    r.selected
                );
            } else {
                let _ = writeln!(out, "    Независимая проверка цели · один проверяющий");
            }
            if let (Some(n), Some(ms)) = (r.requests, r.elapsed_ms) {
                let _ = writeln!(out, "    Проверка · запросов {n} · {ms} мс");
            }
            if let Some(e) = r.evidence {
                let _ = writeln!(
                    out,
                    "    Отчётов с совпадениями {} из {} · дословных цитат {} из {}",
                    e.reports_with_matches, e.reports, e.matched, e.cited
                );
            }
        }
        if let Some(t) = a.team {
            let route = if t.selected == 1 {
                "основной агент"
            } else {
                "два проверяющих и основной агент"
            };
            let _ = writeln!(
                out,
                "    Группа · {route} · прогноз запросов {} · факт {} · отклонение {:+}",
                t.expected_requests, t.observed_requests, t.delta
            );
        }
        if let Some(f) = a.forecast {
            if a.work.is_some() {
                let _ = writeln!(
                    out,
                    "    По оценке достаточно одного исполнителя · выбрано два по запросу"
                );
            }
            let phase = if f.settled { "факт" } else { "пока" };
            let _ = write!(
                out,
                "    Прогноз запросов исполнителей {} · {phase} {}",
                f.expected_requests, f.observed_requests
            );
            if let Some(delta) = f.delta {
                let _ = write!(out, " · отклонение {delta:+}");
            }
            if !f.fits_steps {
                out.push_str(" · прогноз превышает выделенные шаги");
            }
            out.push('\n');
        }
        if let Some(revision) = a.revision {
            let _ = writeln!(out, "    {revision}");
        }
        if let Some(p) = a.plan {
            let _ = writeln!(
                out,
                "    План · завершено шагов {} из {}",
                p.completed, p.total
            );
        }
    }
    let counts = report.totals;
    let usage = counts.usage;
    let _ = writeln!(
        out,
        "Запросов {} · с учётом расхода {} · токены вход {} (кэш {}), выход {} · инструментов {}",
        counts.requests,
        usage.metered,
        usage.input,
        usage.cached,
        usage.output,
        counts.tools_started
    );
    if usage.calls > counts.unpriced_calls {
        let _ = writeln!(out, "По известным ценам ${:.6}", usage.cost_usd);
    }
    if counts.unpriced_calls > 0 {
        let _ = writeln!(out, "Вызовов без цены {}", counts.unpriced_calls);
    }
    for e in report.recent {
        let detail = e.detail.map(|d| format!(" {d}")).unwrap_or_default();
        let _ = writeln!(
            out,
            "  #{}  {}  {}  {}{detail}",
            e.seq, e.ts, e.agent, e.kind
        );
    }
    Ok(out)
}

/// Символов хэша блока в таблице.
const HASH_CHARS: usize = 12;

/// Аргументы `inspect`.
#[derive(Debug, Clone)]
pub struct InspectArgs {
    pub project: PathBuf,
    pub run: RunId,
    /// Номер хода; `None` — последний.
    pub turn: Option<u32>,
    /// Тело запроса провайдеру вместо таблицы.
    pub raw: bool,
    pub json: bool,
}

/// Ошибка команд `inspect` и `stats`.
#[derive(Debug, thiserror::Error)]
pub enum InspectCmdError {
    #[error("Нет подтверждённой ссылки для этого запуска и текущего сервера памяти.")]
    NoSessionLink,
    #[error("журнал выбранного дерева изменился, обновите отчёт о расходах")]
    StaleCost,
    #[error(transparent)]
    Run(#[from] RunError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Inspect(#[from] InspectError),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("отчёт в JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Журнал проекта и проверка, что run в нём есть.
async fn open_run(
    home: &Path,
    project: &Path,
    run: RunId,
) -> Result<ProjectStore, InspectCmdError> {
    let store = open_existing(home, project).await?;
    if store.get_run(run).await?.is_none() {
        return Err(StoreError::UnknownRun(run).into());
    }
    Ok(store)
}

pub(crate) enum Summary {
    Context,
    Metrics,
    Network,
    Evidence,
}

/// Сводка и разделы для браузера и команды /evidence. Не содержит вывода команд.
#[derive(serde::Serialize)]
pub(crate) struct Evidence {
    reason: String,
    review: String,
    plan: String,
    activity: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    media: Vec<outputs::Media>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim: Option<outputs::Claim>,
}

impl Evidence {
    fn terminal(self, run: RunId) -> String {
        format!(
            "{} {run}\n{}{}{}{}",
            copy("Evidence · run", "Проверки · запуск"),
            self.reason,
            self.review,
            self.plan,
            self.activity
        )
    }

    pub(crate) fn bounded(mut self) -> Self {
        for part in [
            &mut self.reason,
            &mut self.review,
            &mut self.plan,
            &mut self.activity,
        ] {
            if let Some((i, _)) = part.char_indices().nth(32_768) {
                part.truncate(i);
                part.push_str("\n… Полный отчёт доступен через /evidence");
            }
        }
        self
    }
}

pub(crate) async fn evidence(store: &ProjectStore, run: RunId) -> Result<Evidence, StoreError> {
    use za_protocol::EventKind;
    let mut text = String::new();
    let turn = store.latest_event(run, EventKind::TurnStarted).await?;
    let mut review_ok = !turn
        .as_ref()
        .is_some_and(|e| e.payload["plan"]["protected"]["audit"] == true);
    if let Some(p) = turn.as_ref().map(|t| &t.payload["plan"]["protected"])
        && let (Some(n), Some(hash)) = (p["count"].as_u64(), p["blake3"].as_str())
    {
        if let Some(initial) = p["initial_blake3"].as_str() {
            let _ = writeln!(
                text,
                "Файлы для правки · {n} · исходный BLAKE3 {initial} · по квитанциям BLAKE3 {hash}"
            );
        } else {
            let _ = writeln!(text, "Защищённые файлы · {n} · исходный BLAKE3 {hash}");
        }
        if p["audit"] == true {
            let result = store.latest_event(run, EventKind::ReviewMeasured).await?;
            let verdict = match result
                .as_ref()
                .filter(|event| {
                    event.actor == za_protocol::Actor::Runtime
                        && !event.tainted
                        && turn.as_ref().is_some_and(|start| start.seq < event.seq)
                })
                .map(|event| &event.payload)
            {
                Some(r)
                    if r["audit"] == true
                        && r["blake3"] == hash
                        && r["passed"] == true
                        && r["intact"] == true
                        && r["confirmed"] == true
                        && r["interrupted"] == false =>
                {
                    "подтверждено"
                }
                Some(r) if r["intact"] == false => "снимок изменён",
                Some(_) => "не подтверждено",
                None => "нет заключения",
            };
            review_ok = verdict == "подтверждено"
                && result
                    .as_ref()
                    .is_some_and(|e| e.schema_v == za_protocol::SCHEMA_V);
            let _ = writeln!(text, "Независимая проверка · {verdict}");
        }
    }
    if let Some(row) = store
        .recent_by_kind(run, EventKind::MemoryTool, 100)
        .await?
        .into_iter()
        .find(|row| {
            row.actor == za_protocol::Actor::Tool
                && !row.tainted
                && crate::phases::rejected(&row.payload)
        })
    {
        let _ = writeln!(text, "#{} · {}", row.seq.0, crate::phases::REJECTED);
    }
    let review = std::mem::take(&mut text);
    let plans = store.recent_by_kind(run, EventKind::PlanUpdated, 2).await?;
    if let Some(plan) = plans.first() {
        let items = plan.payload["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let current = items
            .iter()
            .map(|item| item["step"].as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(|steps| za_agent::quality::plan_sha256(&steps));
        let _ = writeln!(
            text,
            "{} #{} · {}/{}",
            copy("Plan · version", "План · версия"),
            plan.seq.0,
            plan.payload["completed"],
            items.len()
        );
        if let Some(hash) = &current {
            let _ = writeln!(
                text,
                "{} · SHA-256 {hash}",
                copy("Plan steps", "Состав плана")
            );
        }
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        for line in plan::changes(store, &plans, &mask).await? {
            let _ = writeln!(text, "  {line}");
        }
        let mut phases = Vec::new();
        if let Some(turn) = turn.as_ref()
            && turn.payload["goal"] == true
            && let Some(expected) = turn.payload["plan"]["sha256"].as_str()
        {
            let source = if turn.payload["plan"]["approved"] == true {
                "Утверждённый план"
            } else {
                "Исходный план"
            };
            if current.as_deref() == Some(expected) {
                let _ = writeln!(text, "{source} совпадает.");
                if turn.payload["plan"]["approved"] == true {
                    phases = crate::phases::headings(items);
                }
            } else {
                let _ = writeln!(text, "{source} отличается · SHA-256 {expected}");
            }
        }
        for (index, item) in items.iter().enumerate() {
            if let Some((_, heading)) = phases.iter().find(|(i, _)| *i == index) {
                let _ = writeln!(text, "{}", mask.mask(heading));
            }
            let status = match item["status"].as_str() {
                Some("completed") => copy("completed", "выполнено"),
                Some("in_progress") => copy("in progress", "в работе"),
                _ => copy("pending", "ожидает"),
            };
            let _ = writeln!(
                text,
                "  {status} · {}",
                item["step"].as_str().unwrap_or("?")
            );
        }
    } else {
        text.push_str(copy("No plan recorded.\n", "План не записан.\n"));
    }
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    let reports = store
        .recent_by_kind(run, EventKind::ProgressReported, 5)
        .await?;
    let status = store.latest_event(run, EventKind::RunStatus).await?;
    let mut reason = reports::render(&mut text, &reports, status.as_ref(), &mask);
    if reason.is_empty()
        && status.as_ref().is_some_and(|s| {
            s.actor == za_protocol::Actor::Runtime && !s.tainted && s.payload["to"] == "blocked"
        })
    {
        let _ = writeln!(
            reason,
            "{} · {}",
            copy("Task stopped", "Задача остановлена"),
            crate::run::blocked_reason(store, run).await
        );
    }
    let plan = std::mem::take(&mut text);
    let starts = store
        .recent_by_kind(run, EventKind::ToolStarted, 100)
        .await?;
    let ends = store
        .recent_by_kind(run, EventKind::ToolFinished, 100)
        .await?;
    let changes = store
        .recent_by_kind(run, EventKind::FileChanged, 50)
        .await?;
    let mut rows = Vec::new();
    for event in starts.iter().filter(|e| {
        e.actor == za_protocol::Actor::Runtime
            && !e.tainted
            && matches!(e.payload["name"].as_str(), Some("bash" | "operator_task"))
    }) {
        let p = &event.payload;
        let end = ends.iter().find(|e| {
            e.actor == za_protocol::Actor::Tool
                && e.seq > event.seq
                && p["effect_key"].is_string()
                && e.payload["effect_key"] == p["effect_key"]
        });
        if p["name"] == "operator_task" {
            let receipt = end.filter(|e| {
                e.payload["name"] == "operator_task" && e.payload["call_id"] == p["call_id"]
            });
            let mut line = crate::ui::activity::operator_evidence(
                &mask,
                &p["arguments"],
                receipt.map(|e| &e.payload),
            );
            if let Some(r) = receipt {
                let _ = write!(line, " · #{}", r.seq.0);
            }
            rows.push((event.seq.0, za_core::text::escape_untrusted(&line)));
            continue;
        }
        let label = match end.map(|e| &e.payload) {
            Some(r) if r["command_ok"] == true && r["is_error"] == false => "код 0".to_owned(),
            Some(r) if r["command_ok"] == false || r["is_error"] == true => r["exit_code"]
                .as_i64()
                .map_or_else(|| "ошибка".to_owned(), |c| format!("ошибка · код {c}")),
            _ => "нет подтверждения".to_owned(),
        };
        let cmd = p["arguments"]["cmd"]
            .as_str()
            .unwrap_or("?")
            .chars()
            .take(1024)
            .collect::<String>();
        let mut line = format!("{label} · {cmd}");
        if let Some(files) = end.and_then(|e| e.payload["artifacts"].as_array()) {
            if files.is_empty() {
                line.push_str("\n  Выходные файлы не подтверждены.");
            }
            for (index, item) in files.iter().enumerate() {
                if let (Some(bytes), Some(hash)) = (item["bytes"].as_u64(), item["blake3"].as_str())
                {
                    let _ = write!(
                        line,
                        "\n  Файл №{} · {bytes} байт · BLAKE3 {hash}",
                        index + 1
                    );
                }
            }
        }
        rows.push((event.seq.0, line));
    }
    for event in changes {
        let p = event.payload;
        rows.push((
            event.seq.0,
            format!(
                "изменён файл {} · BLAKE3 {}",
                p["path"].as_str().unwrap_or("?"),
                p["blake3"].as_str().unwrap_or("?")
            ),
        ));
    }
    rows.sort_unstable_by_key(|r| r.0);
    if rows.is_empty() {
        text.push_str(copy("No shell or Operator calls among the last 100 tool calls. No local file changes recorded.\n","Среди последних 100 вызовов команд и изменений не найдено.\n"));
    }
    for (seq, row) in rows {
        let _ = writeln!(text, "#{seq} · {}", row.replace(['\n', '\r'], " "));
    }
    let clean = |s: &str| {
        mask.mask(s)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect()
    };
    let verified = if turn.as_ref().is_some_and(|t| t.payload["goal"] == true) {
        outputs::collect(store, run, &starts, &ends).await
    } else {
        None
    };
    let claim = match (verified.as_ref(), turn.as_ref(), plans.first()) {
        (Some(check), Some(turn), Some(plan)) => check.claim(store, turn, plan, review_ok).await,
        _ => None,
    };
    Ok(Evidence {
        reason: clean(&reason),
        review: clean(&review),
        plan: clean(&plan),
        activity: clean(&text),
        media: verified.map(|check| check.media).unwrap_or_default(),
        claim,
    })
}

/// Последний запуск или выбранный пользователем. Тело запроса в диалог не попадает.
pub(crate) async fn summary(
    home: &Path,
    project: &Path,
    selected: Option<RunId>,
    report: Summary,
) -> Result<String, InspectCmdError> {
    let run = if let Some(run) = selected {
        run
    } else {
        let dir = match crate::run::existing_journal(home, project) {
            Ok(dir) => dir,
            Err(RunError::NoJournal(_)) => return Ok("В журнале ещё нет задач.".into()),
            Err(e) => return Err(e.into()),
        };
        let snapshot = tokio::task::spawn_blocking(move || za_store::progress::cost(&dir, None))
            .await
            .map_err(|_| StoreError::Closed)??;
        let Some(snapshot) = snapshot else {
            return Ok("В журнале ещё нет задач.".into());
        };
        snapshot.root
    };
    let store = open_run(home, project, run).await?;
    if matches!(report, Summary::Evidence) {
        Ok(evidence(&store, run).await?.terminal(run))
    } else if matches!(report, Summary::Network) {
        let rows = store
            .recent_by_kind(run, za_protocol::EventKind::WebRequest, 101)
            .await?;
        if rows.is_empty() {
            return Ok(format!("Запуск {run} · веб-запросов нет."));
        }
        let mut text = format!("Веб-запросы · запуск {run}\n");
        if rows.len() > 100 {
            text.push_str("Показаны последние 100 запросов.\n")
        }
        for event in rows.iter().take(100).rev() {
            let p = &event.payload;
            let name = p["tool"].as_str().unwrap_or("web");
            let ms = p["ms"].as_u64().unwrap_or(0);
            let mark = if p["readable"] == true {
                " · текст получен"
            } else {
                ""
            };
            let line = crate::web::request_line(p);
            let line = line.strip_prefix("bfg: веб: ").unwrap_or(&line);
            let _ = writeln!(text, "{} · {name} · {ms} мс{mark}\n{line}", event.ts);
        }
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        Ok(mask
            .mask(&text)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect())
    } else if matches!(report, Summary::Metrics) {
        Ok(render_metrics(run, &run_metrics(&store, run).await?))
    } else {
        Ok(match inspect(&store, run, None).await? {
            Some(i) => render_inspection(run, &i),
            None => format!("У запуска {run} ещё нет ходов."),
        })
    }
}

/// `bfg inspect`.
pub async fn cmd_inspect(home: &Path, args: InspectArgs) -> Result<ExitCode, InspectCmdError> {
    let store = open_run(home, &args.project, args.run).await?;
    let Some(i) = inspect(&store, args.run, args.turn).await? else {
        match args.turn {
            Some(n) => eprintln!("bfg: у run {} нет хода {n}", args.run),
            None => eprintln!("bfg: у run {} ещё нет ходов", args.run),
        }
        return Ok(ExitCode::from(EXIT_ERROR));
    };
    if args.raw {
        return raw_body(home, args.run, &i).await;
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&i)?);
    } else {
        print!("{}", render_inspection(args.run, &i));
    }
    Ok(ExitCode::from(EXIT_DONE))
}

/// `inspect --raw`: тело запроса провайдеру тем же кодом `Gateway`, что и в `run`.
async fn raw_body(home: &Path, run: RunId, i: &Inspection) -> Result<ExitCode, InspectCmdError> {
    let cfg = load_config(home).map_err(CommandError::from)?;
    // Тело запроса ключа не требует: ключи не раскрываются (D143).
    let token = crate::config::memory_token_from_env();
    let secrets = std::sync::Arc::new(crate::secret::StoreSecrets::unrevealed(
        &cfg,
        token.as_ref(),
    ));
    let started = start_gateway(home, &cfg, false, secrets).await?;
    let gateway = started.gateway;
    // Тело строится по фактам зонда: идущий зонд дожидается.
    let _ = wait_endpoint(&gateway, &i.endpoint, PROBE_WAIT).await;
    let call = ModelCall {
        endpoint: i.endpoint.clone(),
        meta: RequestMeta {
            run_id: run,
            priority: Priority::Top,
            session: None,
            max_wait: None,
        },
        request: i.request.clone(),
    };
    match gateway.render_request(&call) {
        Some(body) => {
            println!("{body}");
            Ok(ExitCode::from(EXIT_DONE))
        }
        None => {
            eprintln!(
                "bfg: тело запроса к модели {} не построено: модель не настроена или ещё ни разу не зондирована",
                i.endpoint
            );
            Ok(ExitCode::from(EXIT_ERROR))
        }
    }
}

/// `bfg stats`.
pub async fn cmd_stats(
    home: &Path,
    project: &Path,
    run: RunId,
    json: bool,
) -> Result<ExitCode, InspectCmdError> {
    let store = open_run(home, project, run).await?;
    let m = run_metrics(&store, run).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&m)?);
    } else {
        print!("{}", render_metrics(run, &m));
    }
    Ok(ExitCode::from(EXIT_DONE))
}

/// Таблица блоков запроса хода.
pub fn render_inspection(run: RunId, i: &Inspection) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "run {run}, ход {}, модель {}, окно {} токенов",
        i.turn, i.endpoint, i.n_ctx
    );
    let _ = writeln!(out, "{:<14} {:>9} {:>8}  хэш", "блок", "байт", "токенов");
    for b in &i.blocks {
        let hash = b
            .hash
            .as_deref()
            .map_or("-", |h| h.get(..HASH_CHARS).unwrap_or(h));
        let _ = writeln!(out, "{:<14} {:>9} {:>8}  {hash}", b.name, b.bytes, b.tokens);
    }
    let input = i.input.map_or_else(|| "нет".to_owned(), |n| n.to_string());
    let _ = writeln!(
        out,
        "оценка запроса {} токенов, расход провайдера {input}, следующий ход около {}",
        i.estimate, i.next_turn
    );
    out
}

/// Метрики run текстом.
pub fn render_metrics(run: RunId, m: &RunMetrics) -> String {
    let mut out = String::new();
    let ms = |v: Option<u64>| v.map_or_else(|| "нет".to_owned(), |n| format!("{n} мс"));
    let _ = writeln!(out, "run {run}: ходов {}, шагов {}", m.turns, m.steps);
    let _ = writeln!(
        out,
        "токены: вход {} (из кэша {}, {:.1} %), выход {}",
        m.input,
        m.cached,
        m.cache_share * 100.0,
        m.output
    );
    let cache = &m.cache_by_phase;
    if cache.initial.requests > 0 || cache.steady.requests > 0 {
        let share = cache.non_compact_share.map_or_else(
            || "нет полной оценки".to_owned(),
            |v| format!("{:.1} %", v * 100.0),
        );
        let _ = writeln!(out, "кэш всех запросов кроме сжатия: {share}");
        if cache.initial.requests + cache.steady.requests > 1
            && cache.non_compact_share.is_some_and(|v| v < 0.9)
        {
            let _ = writeln!(
                out,
                "Доля кэша ниже 90 %. В расчёт входят первый запрос и перезапуски контекста."
            );
            if let Some(limit) = cache.single_slot_ceiling {
                let _ = writeln!(
                    out,
                    "Если между ходами доступен только предыдущий запрос с ответом, верхняя оценка доли кэша — {:.1} % даже при полностью прогретом старте.",
                    limit * 100.0
                );
            }
        }
        if let Some(peak) = &cache.peak_fresh {
            let phase = if peak.initial {
                "начало или перезапуск"
            } else {
                "обычный ход"
            };
            let _ = writeln!(
                out,
                "Больше всего новых токенов на ходу {} ({phase}) — {} из {} входных.",
                peak.turn, peak.fresh, peak.input
            );
            if let Some(d) = &peak.diff {
                let change = if d.prefix_changed {
                    "изменился"
                } else {
                    "совпадает"
                };
                let _ = writeln!(
                    out,
                    "  Префикс инструкций и инструментов {change}. С начала совпало {} из {} прежних сообщений, сейчас {}.",
                    d.shared, d.previous_messages, d.current_messages
                );
            }
        }
    }
    for (label, phase) in [
        ("обычные ходы", &cache.steady),
        ("первый запрос и перезапуски контекста", &cache.initial),
        ("сжатие", &cache.compact),
    ] {
        if phase.requests == 0 {
            continue;
        }
        let share = phase.share.map_or_else(
            || "нет полной оценки".to_owned(),
            |v| format!("{:.1} %", v * 100.0),
        );
        let _ = writeln!(
            out,
            "  {label} · замеров {} из {} · из кэша {} из {} · {share}",
            phase.measured, phase.requests, phase.cached, phase.input
        );
    }
    if cache.unmatched_usage > 0 {
        let _ = writeln!(
            out,
            "  Замеров без соответствующего запроса {}",
            cache.unmatched_usage
        );
    }
    let _ = writeln!(
        out,
        "время до первого токена: p50 {}, p95 {}",
        ms(m.ttft_p50_ms),
        ms(m.ttft_p95_ms)
    );
    let tps = m
        .output_tps
        .map_or_else(|| "нет".to_owned(), |v| format!("{v:.1} токенов/с"));
    let _ = writeln!(out, "скорость вывода: {tps}");
    let errors = if m.errors.is_empty() {
        "нет".to_owned()
    } else {
        m.errors
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(out, "ошибки модели: {errors}");
    let _ = writeln!(
        out,
        "ремонт вызовов: {}, компакций: {}",
        m.repairs, m.compactions
    );
    let pricing = &m.pricing;
    match (pricing.total_usd, pricing.usage.known_usd) {
        (Some(value), _) => {
            let _ = writeln!(out, "стоимость: ${value:.6}");
        }
        (None, known) => {
            let _ = writeln!(out, "полная стоимость неизвестна");
            if let Some(value) = known {
                let _ = writeln!(out, "  По известным ценам ${value:.6}");
            }
            let _ = writeln!(
                out,
                "  Запросов {}, записей расхода {}, из них без цены {}",
                pricing.requests, pricing.usage.calls, pricing.usage.unpriced
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_agent::BlockCost;
    use za_llm::{ChatRequest, EndpointId};

    #[test]
    fn inspection_table() {
        let i = Inspection {
            turn: 2,
            endpoint: EndpointId("local".into()),
            blocks: vec![
                BlockCost {
                    name: "tools",
                    bytes: 400,
                    tokens: 100,
                    hash: Some("0123456789abcdef".into()),
                },
                BlockCost {
                    name: "dialog",
                    bytes: 8,
                    tokens: 6,
                    hash: None,
                },
            ],
            estimate: 106,
            input: None,
            n_ctx: 8192,
            next_turn: 120,
            request: ChatRequest::default(),
        };
        let run = RunId::new();
        let t = render_inspection(run, &i);
        assert!(t.starts_with(&format!("run {run}, ход 2, модель local, окно 8192")));
        assert!(
            t.contains("tools                400      100  0123456789ab\n"),
            "{t}"
        );
        assert!(t.contains("dialog                 8        6  -\n"), "{t}");
        assert!(
            t.ends_with("расход провайдера нет, следующий ход около 120\n"),
            "{t}"
        );
    }

    #[test]
    fn metrics_text() {
        let m = RunMetrics {
            turns: 2,
            steps: 3,
            input: 220,
            cached: 180,
            cache_share: 180.0 / 220.0,
            cache_by_phase: Default::default(),
            output: 30,
            ttft_p50_ms: Some(200),
            ttft_p95_ms: None,
            output_tps: Some(75.0),
            errors: [("server".to_owned(), 1)].into_iter().collect(),
            repairs: 1,
            compactions: 0,
            cost_usd: 0.5,
            pricing: za_agent::Pricing {
                requests: 3,
                usage: za_store::UsagePricing {
                    calls: 3,
                    unpriced: 0,
                    known_usd: Some(0.5),
                },
                total_usd: Some(0.5),
            },
        };
        let t = render_metrics(RunId::new(), &m);
        assert!(t.contains("ходов 2, шагов 3"), "{t}");
        assert!(t.contains("из кэша 180, 81.8 %"), "{t}");
        assert!(t.contains("p50 200 мс, p95 нет"), "{t}");
        assert!(t.contains("ошибки модели: server 1"), "{t}");
        assert!(t.contains("стоимость: $0.5000"), "{t}");
        let mut partial = m;
        partial.pricing.total_usd = None;
        partial.pricing.usage.unpriced = 1;
        let t = render_metrics(RunId::new(), &partial);
        assert!(t.contains("полная стоимость неизвестна"), "{t}");
        assert!(t.contains("По известным ценам $0.500000"), "{t}");
        assert!(t.contains("из них без цены 1"), "{t}");
        assert!(!t.contains("стоимость: $"), "{t}");
    }
}
