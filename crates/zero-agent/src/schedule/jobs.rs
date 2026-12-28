//! Заявка записывается до вызова модели. После сбоя неопределённый исход требует разбора.
use super::{Error, Job, Rule, now, timing};
use crate::interactive::{copy, message, notice};
use crate::run;
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use za_protocol::RunId;

fn absent_error() -> Error {
    Error::Invalid(copy(
        "Job missing or state changed",
        "задание отсутствует или состояние изменилось",
    ))
}

pub(super) fn init(db: &Connection) -> Result<(), Error> {
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS jobs(
            id INTEGER PRIMARY KEY,
            body TEXT NOT NULL,
            state TEXT NOT NULL,
            due INTEGER
        );
        CREATE TABLE IF NOT EXISTS chat_jobs(
            effect TEXT PRIMARY KEY NOT NULL,
            job INTEGER NOT NULL REFERENCES jobs(id)
        );
        CREATE INDEX IF NOT EXISTS chat_jobs_by_job ON chat_jobs(job);
        CREATE TABLE IF NOT EXISTS history(
            job INTEGER NOT NULL REFERENCES jobs(id),
            scheduled INTEGER NOT NULL,
            actual INTEGER NOT NULL,
            outcome TEXT NOT NULL,
            run TEXT,
            PRIMARY KEY(job,scheduled)
        );
        CREATE INDEX IF NOT EXISTS history_by_time ON history(actual);
        CREATE TABLE IF NOT EXISTS charges(
            job INTEGER NOT NULL,
            scheduled INTEGER NOT NULL,
            tokens INTEGER NOT NULL CHECK(tokens>=0),
            PRIMARY KEY(job,scheduled),
            FOREIGN KEY(job,scheduled) REFERENCES history(job,scheduled)
        );",
    )?;
    Ok(())
}

// До открытия SQLite и восстановления проверяем компоненты профиля,
// включая служебные файлы, которые SQLite может открыть самостоятельно.
pub(super) fn checked_dir(home: &Path, project: &Path) -> Result<std::path::PathBuf, Error> {
    let dir = run::journal_dir(home, project)?;
    let projects = home.join("projects");
    let check = |file: &Path, directory: bool| -> Result<(), Error> {
        let meta = match std::fs::symlink_metadata(file) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let invalid = Error::Invalid(copy(
            "Check the schedule path. Links and special files are unsupported.",
            "проверьте путь расписания. Ссылки и специальные файлы не поддерживаются",
        ));
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(invalid);
            }
        }
        if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
            return Err(invalid);
        }
        Ok(())
    };
    check(&projects, true)?;
    check(&dir, true)?;
    for file in [
        "schedule.db",
        "schedule.db-wal",
        "schedule.db-shm",
        "schedule.db-journal",
        "schedule.lock",
    ] {
        check(&dir.join(file), false)?;
    }
    Ok(dir)
}

pub(super) fn open(home: &Path, project: &Path) -> Result<Connection, Error> {
    let dir = checked_dir(home, project)?;
    std::fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("schedule.db"))?;
    init(&db)?;
    Ok(db)
}

pub(super) fn insert(db: &Connection, job: &Job, first: i64) -> Result<i64, Error> {
    db.execute(
        "INSERT INTO jobs(body,state,due) VALUES (?1,'active',?2)",
        params![serde_json::to_string(job)?, first],
    )?;
    Ok(db.last_insert_rowid())
}

pub(super) fn paused(db: &Connection, id: i64) -> Result<(Job, String), Error> {
    let raw: Option<String> = db
        .query_row(
            "SELECT body FROM jobs WHERE id=?1 AND state='paused'",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let raw = raw.ok_or(absent_error())?;
    Ok((serde_json::from_str(&raw)?, raw))
}

pub(super) fn set(db: &Connection, id: i64, state: &str) -> Result<(), Error> {
    if db.execute(
        "UPDATE jobs SET state=?1 WHERE id=?2 AND state IN ('active','paused') AND state<>?1",
        params![state, id],
    )? != 1
    {
        return Err(absent_error());
    }
    notice!("Job {id} · {state}", "Задание {id} · {state}");
    Ok(())
}

pub(super) fn resume(
    db: &Connection,
    id: i64,
    job: &Job,
    prior: &str,
    at: i64,
) -> Result<(), Error> {
    let next = job
        .rule
        .next(at, &TimeZone::get(&job.timezone)?)?
        .ok_or(Error::Invalid(copy(
            "The scheduled time has passed. Create a new job.",
            "время запуска прошло, создайте новое задание",
        )))?;
    // У наблюдения ближайшая проверка возможна сразу. Не повторяем уже
    // занятую секунду history даже при быстром resume или переводе часов.
    let watch = matches!(job.rule, Rule::Change(_) | Rule::Monitor(_));
    if db.execute(
        "UPDATE jobs SET state='active',body=?4,
            due=CASE WHEN ?5 THEN max(?1,coalesce(
                (SELECT max(scheduled)+1 FROM history WHERE job=?2),?1))
                ELSE ?1 END
         WHERE id=?2 AND state='paused' AND body=?3 AND NOT EXISTS(
            SELECT 1 FROM history WHERE job=?2 AND outcome='running')",
        params![next, id, prior, serde_json::to_string(job)?, watch],
    )? != 1
    {
        return Err(absent_error());
    }
    notice!("Resumed job {id}.", "Задание {id} возобновлено.");
    Ok(())
}

// Неизвестный результат и старые записи без метрик учитываем по полному лимиту.
fn usage(db: &Connection, id: i64, actual: i64, limit: u64) -> Result<(u32, u64), Error> {
    usage_except(db, id, actual, limit, None)
}

fn usage_except(
    db: &Connection,
    id: i64,
    actual: i64,
    limit: u64,
    exclude: Option<i64>,
) -> Result<(u32, u64), Error> {
    let mut stmt = db.prepare(
        "SELECT c.tokens FROM history h LEFT JOIN charges c USING(job,scheduled)
        WHERE h.job=?1 AND h.actual>?2 AND h.run IS NOT NULL
          AND (?3 IS NULL OR h.scheduled<>?3)",
    )?;
    let mut rows = stmt.query(params![id, actual.saturating_sub(86400), exclude])?;
    let (mut count, mut tokens) = (0u32, 0u64);
    while let Some(row) = rows.next()? {
        count = count.saturating_add(1);
        tokens = tokens.saturating_add(
            row.get::<_, Option<i64>>(0)?
                .and_then(|n| u64::try_from(n).ok())
                .unwrap_or(limit),
        );
    }
    Ok((count, tokens))
}

pub(super) fn list(db: &Connection) -> Result<(), Error> {
    let mut stmt =
        db.prepare("SELECT id,body,state,due FROM jobs WHERE state<>'removed' ORDER BY id")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let job: Job = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let state: String = row.get(2)?;
        let next = match row.get::<_, Option<i64>>(3)? {
            Some(t) if state == "active" => Timestamp::from_second(t)?
                .to_zoned(TimeZone::get(&job.timezone)?)
                .to_string(),
            _ => "—".into(),
        };
        if matches!(job.rule, Rule::Change(_)) {
            eprintln!("#{id} · {state}\n{}", job.show());
        } else {
            notice!(
                "#{id} · {state} · next run {next}\n{}",
                "#{id} · {state} · следующий запуск {next}\n{}",
                job.show()
            );
        }
        let (runs, tokens) = usage(db, id, now(), job.mandate.max_tokens)?;
        notice!(
            "Last 24 hours · {runs} runs, {tokens} tokens.",
            "За последние 24 часа учтено запусков {runs}, токенов {tokens}."
        );
        count += 1;
    }
    if count == 0 {
        notice!(
            "No scheduled jobs. Use /schedule add to create one.",
            "Нет заданий по расписанию. Создать — /schedule add."
        );
    }
    Ok(())
}

pub(super) fn history_reason(outcome: &str, scheduled: i64, actual: i64) -> &'static str {
    match outcome {
        "http-available" => copy(
            "HTTP 2xx received. Monitoring finished",
            "Получен HTTP 2xx. Наблюдение завершено",
        ),
        "http-waiting" => copy(
            "No HTTP 2xx yet. Will retry",
            "Пока нет HTTP 2xx. Проверка повторится",
        ),
        "skipped" if actual.saturating_sub(scheduled) > 7 * 86400 => copy(
            "missed by more than seven days",
            "срок пропущен более семи дней назад",
        ),
        "skipped" => copy(
            "missed by more than 59 seconds",
            "срок пропущен более чем на 59 секунд",
        ),
        "coalesced" => copy(
            "combined missed runs into the most recent one",
            "несколько сроков объединены до последнего",
        ),
        "daily-limit" => copy(
            "reached the daily run limit, job paused",
            "исчерпан лимит запусков за сутки, задание на паузе",
        ),
        "done-daily-limit" => copy(
            "finished and reached the daily run limit, job paused",
            "запуск завершён, достигнут суточный лимит запусков, задание на паузе",
        ),
        "done-token-limit" => copy(
            "finished and reached the daily token limit, job paused",
            "запуск завершён, достигнут суточный лимит токенов, задание на паузе",
        ),
        "token-limit" => copy(
            "reached the daily token limit, job paused",
            "исчерпан бюджет токенов за сутки, задание на паузе",
        ),
        "unknown" => copy(
            "process interrupted, check the result before resuming",
            "процесс прервался, проверьте результат перед возобновлением",
        ),
        "refused" => copy(
            "check trust, instructions and connection settings",
            "проверьте доверие, инструкции и настройки подключения",
        ),
        "wrong-project" => copy(
            "approved for a different directory, create a new job",
            "задание утверждено для другой папки. Создайте новое задание",
        ),
        "approval-required" => copy(
            "use /schedule resume to approve a directory for this older job",
            "нужно утвердить папку старого задания через /schedule resume",
        ),
        "needs-input" => copy("user decision required", "требуется решение пользователя"),
        "paused" => copy(
            "check the budget and model availability",
            "проверьте бюджет и доступность модели",
        ),
        _ => "",
    }
}

pub(super) fn history(db: &Connection) -> Result<(), Error> {
    let mut stmt=db.prepare("SELECT job,scheduled,actual,outcome,coalesce(run,'—'),c.tokens FROM history h LEFT JOIN charges c USING(job,scheduled) ORDER BY actual DESC,scheduled DESC LIMIT 100")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let outcome: String = row.get(3)?;
        let scheduled: i64 = row.get(1)?;
        let actual: i64 = row.get(2)?;
        let reason = history_reason(&outcome, scheduled, actual);
        let tokens = match row.get::<_, Option<i64>>(5)? {
            Some(n) => message!(" · {n} tokens", " · токенов {n}"),
            None if row.get::<_, String>(4)? != "—" => copy(
                " · full per-run limit charged",
                " · учтён полный лимит запуска",
            )
            .to_owned(),
            _ => String::new(),
        };
        eprintln!(
            "#{} · {outcome} · scheduled_at {} · actual_at {} · run {}{tokens}",
            row.get::<_, i64>(0)?,
            Timestamp::from_second(scheduled)?,
            Timestamp::from_second(actual)?,
            row.get::<_, String>(4)?
        );
        if !reason.is_empty() {
            eprintln!("  {reason}")
        }
        if matches!(
            outcome.as_str(),
            "done" | "done-daily-limit" | "done-token-limit"
        ) {
            let id = row.get::<_, i64>(0)?;
            notice!(
                "  Latest report · /schedule report {id}, new rows · /schedule changes {id}",
                "  Последний отчёт — /schedule report {id}, новые строки — /schedule changes {id}"
            );
        }
        count += 1;
    }
    if count == 0 {
        notice!("No runs yet.", "История запусков пуста.");
    }
    Ok(())
}

struct Claim {
    id: i64,
    job: Job,
    at: i64,
    run: RunId,
    remaining: u64,
    last_run: bool,
    recurring: bool,
}

// Отпечаток читается без блокировки БД. До списания сверяем и описание,
// и исходный отпечаток, и остаток срабатываний (все три входят в body).
type Observation<'a> = (&'a str, Result<String, &'static str>);

async fn observe<'a>(
    raw: &'a str,
    home: &Path,
    project: &Path,
) -> Result<Option<Observation<'a>>, Error> {
    let job: Job = serde_json::from_str(raw)?;
    let Rule::Change(change) = &job.rule else {
        return Ok(None);
    };
    if now() >= change.until {
        return Ok(None);
    }
    let status = async {
        let mut cfg = super::config(home).map_err(|_| "watch-config")?;
        job.mandate
            .apply(home, project, &mut cfg)
            .await
            .map_err(|_| "watch-refused")?;
        if job.mandate.web || job.catchup != super::Catchup::Latest {
            return Err("watch-refused");
        }
        change.digest(home, project).map_err(|_| "watch-file")
    }
    .await;
    Ok(Some((raw, status)))
}

fn claim_for(
    db: &mut Connection,
    id: i64,
    actual: i64,
    project: &str,
    observation: Option<Observation<'_>>,
    approved: Option<(&str, i64)>,
) -> Result<Option<Claim>, Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row:Option<(String,i64)>=tx.query_row("SELECT body,due FROM jobs WHERE id=?1 AND state='active' AND due<=?2 AND NOT EXISTS(SELECT 1 FROM history WHERE job=?1 AND outcome='running')",params![id,actual],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((raw, first)) = row else {
        if approved.is_some() {
            return Err(absent_error());
        }
        return Ok(None);
    };
    if approved.is_some_and(|pair| pair != (raw.as_str(), first)) {
        return Err(absent_error());
    }
    let mut job: Job = serde_json::from_str(&raw)?;
    if matches!(job.rule, super::Rule::Monitor(_)) {
        return Ok(None);
    }
    // Проверяем привязку в той же транзакции до догона, списания лимитов и выделения run.
    if job.mandate.project_id.as_deref() != Some(project) {
        let reason = if job.mandate.project_id.is_some() {
            "wrong-project"
        } else {
            "approval-required"
        };
        tx.execute(
            "INSERT INTO history(job,scheduled,actual,outcome) VALUES(?1,?2,?3,?4)",
            params![id, first, actual, reason],
        )?;
        tx.execute("UPDATE jobs SET state='paused' WHERE id=?1", [id])?;
        tx.commit()?;
        notice!(
            "Job {id} · {reason} · paused",
            "Задание {id} · {reason} · paused"
        );
        return Ok(None);
    }
    let changed = matches!(job.rule, Rule::Change(_));
    let (scheduled, next) = if let Rule::Change(change) = &mut job.rule {
        let observed = if actual >= change.until {
            Err("watch-expired")
        } else if let Some((_, result)) = observation.filter(|(s, _)| *s == raw) {
            result
        } else {
            return Ok(None);
        };
        let digest = match observed {
            Ok(digest) => digest,
            Err(reason) => {
                let state = if reason == "watch-expired" {
                    "finished"
                } else {
                    "paused"
                };
                tx.execute(
                    "INSERT INTO history(job,scheduled,actual,outcome) VALUES(?1,?2,?3,?4)",
                    params![id, actual, actual, reason],
                )?;
                tx.execute(
                    "UPDATE jobs SET state=?1,due=NULL WHERE id=?2",
                    params![state, id],
                )?;
                tx.commit()?;
                notice!(
                    "Job {id} · {reason} · {state}",
                    "Задание {id} · {reason} · {state}"
                );
                return Ok(None);
            }
        };
        if !change.observe(actual, &digest)? {
            return Ok(None);
        }
        (Some(actual), change.next(actual))
    } else {
        timing::due(
            &job.rule,
            &TimeZone::get(&job.timezone)?,
            first,
            actual,
            job.catchup,
        )?
    };
    let at = scheduled.unwrap_or(first);
    if !changed && at != first {
        tx.execute(
            "INSERT INTO history(job,scheduled,actual,outcome) VALUES(?1,?2,?3,'coalesced')",
            params![id, first, actual],
        )?;
    }
    let (used, tokens) = usage(&tx, id, actual, job.mandate.max_tokens)?;
    let remaining = job.mandate.daily_limit().saturating_sub(tokens);
    let (state, outcome, run) = if scheduled.is_none() {
        ("active", "skipped", None)
    } else if used >= job.mandate.max_runs {
        ("paused", "daily-limit", None)
    } else if remaining == 0 {
        ("paused", "token-limit", None)
    } else {
        ("active", "running", Some(RunId::new()))
    };
    let state = if next.is_none() && run.is_none() && state == "active" {
        "finished"
    } else {
        state
    };
    tx.execute(
        "INSERT INTO history(job,scheduled,actual,outcome,run) VALUES(?1,?2,?3,?4,?5)",
        params![id, at, actual, outcome, run.map(|v| v.to_string())],
    )?;
    tx.execute(
        "UPDATE jobs SET due=?1,state=?2 WHERE id=?3",
        params![next, state, id],
    )?;
    if changed && run.is_some() {
        tx.execute(
            "UPDATE jobs SET body=?1 WHERE id=?2",
            params![serde_json::to_string(&job)?, id],
        )?;
    }
    tx.commit()?;
    if run.is_none() {
        notice!(
            "Job {id} · {outcome} · {state}",
            "Задание {id} · {outcome} · {state}"
        );
    }
    let last_run = used.saturating_add(1) >= job.mandate.max_runs;
    Ok(run.map(|run| Claim {
        id,
        job,
        at,
        run,
        remaining,
        last_run,
        recurring: next.is_some(),
    }))
}

fn complete(
    db: &mut Connection,
    c: &Claim,
    outcome: &str,
    tokens: Option<u64>,
) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let outcome = if outcome == "done" && c.recurring {
        if tokens.unwrap_or(c.job.mandate.max_tokens) >= c.remaining {
            "done-token-limit"
        } else if c.last_run {
            "done-daily-limit"
        } else {
            outcome
        }
    } else {
        outcome
    };
    if tx.execute("UPDATE history SET outcome=?1 WHERE job=?2 AND scheduled=?3 AND run=?4 AND outcome='running'",params![outcome,c.id,c.at,c.run.to_string()])?!=1{return Err(absent_error())}
    if let Some(n) = tokens {
        tx.execute(
            "INSERT INTO charges(job,scheduled,tokens) VALUES(?1,?2,?3)",
            params![
                c.id,
                c.at,
                i64::try_from(n).map_err(|_| Error::Invalid(copy(
                    "Token usage exceeds the supported range",
                    "слишком большой расход токенов"
                )))?
            ],
        )?;
    }
    tx.execute("UPDATE jobs SET state=CASE WHEN ?1<>'done' THEN 'paused' WHEN due IS NULL THEN 'finished' ELSE 'active' END WHERE id=?2 AND state='active'",params![outcome,c.id])?;
    tx.commit()?;
    if outcome.starts_with("done-") {
        notice!(
            "Job {} paused. Reached the daily limit ({outcome}).",
            "Задание {} на паузе. Исчерпан суточный бюджет ({outcome}).",
            c.id
        )
    }
    Ok(())
}

// Журнал запуска и расписание находятся в разных файлах. Если между
// транзакциями произошёл сбой, восстанавливаем только подтверждённый итог.
// Блокировка schedule.lock исключает активный tick на время проверки.
fn reconcile(db: &mut Connection, dir: &Path, chat: bool) -> Result<(), Error> {
    let pending = {
        let mut stmt = db.prepare(
            "SELECT h.job,h.scheduled,h.actual,h.run,j.body,j.due IS NOT NULL
                FROM history h JOIN jobs j ON j.id=h.job WHERE h.outcome='running'
                AND (NOT ?1 OR h.job IN (SELECT job FROM chat_jobs))
                AND h.run IS NOT NULL AND NOT EXISTS(
                    SELECT 1 FROM history other WHERE other.run=h.run AND other.rowid<>h.rowid)",
        )?;
        stmt.query_map([chat], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    for (id, at, actual, raw, body, recurring) in pending {
        let (Ok(uuid), Ok(job)) = (
            uuid::Uuid::parse_str(&raw),
            serde_json::from_str::<Job>(&body),
        ) else {
            continue;
        };
        let run = RunId(uuid);
        if run.to_string() != raw {
            continue;
        }
        let Ok(Some(done)) = za_store::progress::completed_run(dir, run) else {
            continue;
        };
        let (used, tokens) = usage_except(db, id, actual, job.mandate.max_tokens, Some(at))?;
        let claim = Claim {
            id,
            at,
            run,
            recurring,
            remaining: job.mandate.daily_limit().saturating_sub(tokens),
            last_run: used.saturating_add(1) >= job.mandate.max_runs,
            job,
        };
        complete(db, &claim, "done", done.tokens)?;
        notice!(
            "Job {id} · completion confirmed in journal · run {run}",
            "Задание {id} · завершение подтверждено журналом · run {run}"
        );
    }
    Ok(())
}

fn recover(db: &mut Connection, dir: &Path) -> Result<(), Error> {
    recover_scope(db, dir, false)
}

fn recover_scope(db: &mut Connection, dir: &Path, chat: bool) -> Result<(), Error> {
    reconcile(db, dir, chat)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("UPDATE jobs SET state='paused' WHERE state='active' AND id IN (SELECT job FROM history WHERE outcome='running') AND (NOT ?1 OR id IN (SELECT job FROM chat_jobs))",[chat])?;
    let changed = tx.execute(
        "UPDATE history SET outcome='unknown' WHERE outcome='running' AND (NOT ?1 OR job IN (SELECT job FROM chat_jobs))",
        [chat],
    )?;
    tx.commit()?;
    if changed > 0 {
        notice!(
            "Stopped jobs with unknown outcomes. Check bfg schedule history.",
            "Задания с неизвестным результатом остановлены. Проверьте bfg schedule history."
        );
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub(super) enum Tick {
    Done,
    Busy,
    Stopped,
}

pub(super) async fn tick(db: &mut Connection, home: &Path, project: &Path) -> Result<Tick, Error> {
    tick_inner(db, home, project, None, false).await
}

pub(super) async fn tick_chat(
    db: &mut Connection,
    home: &Path,
    project: &Path,
) -> Result<Tick, Error> {
    tick_inner(db, home, project, None, true).await
}

/// Never hold the scheduler lock while waiting for the user. Revalidate the
/// exact job and deadline in the same transaction that reserves the run.
pub(super) async fn run_due(
    db: &mut Connection,
    home: &Path,
    project: &Path,
    id: i64,
) -> Result<(), Error> {
    let (body, due): (String, i64) = db
        .query_row(
            "SELECT body,due FROM jobs WHERE id=?1 AND state='active' AND due<=?2
         AND NOT EXISTS(SELECT 1 FROM history WHERE job=?1 AND outcome='running')",
            params![id, now()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Invalid(copy(
            "No upcoming run for this job",
            "Нет доступного срока для этого задания",
        )))?;
    let job: Job = serde_json::from_str(&body)?;
    if job.mandate.project_id.as_deref() != Some(&crate::home::project_id(project)?) {
        return Err(Error::Invalid(copy(
            "Check the job directory binding",
            "Проверьте привязку задания к папке",
        )));
    }
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    notice!(
        "Job {id} · due {}\n{}",
        "Задание {id} · срок {}\n{}",
        Timestamp::from_second(due)?,
        mask.mask(&job.show())
    );
    if super::confirm(&message!(
        "Check whether job {id} is due and run it according to its rules?",
        "Проверить срок и запустить задание {id} по его правилам?"
    ))? == Some(true)
    {
        Box::pin(tick_inner(db, home, project, Some((id, body, due)), false)).await?;
    }
    Ok(())
}

async fn tick_inner(
    db: &mut Connection,
    home: &Path,
    project: &Path,
    selected: Option<(i64, String, i64)>,
    chat: bool,
) -> Result<Tick, Error> {
    let dir = checked_dir(home, project)?;
    let path = dir.join("schedule.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            notice!(
                "Another process is checking jobs.",
                "Задания уже проверяются другим процессом."
            );
            return Ok(Tick::Busy);
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
    }
    let project_id = crate::home::project_id(project)?;
    // Recovery can rewrite other jobs. Only a full scheduler pass may do it.
    let ids = if let Some((id, raw, due)) = selected {
        vec![(id, raw, Some(due))]
    } else {
        if chat {
            recover_scope(db, &dir, true)?;
        } else {
            recover(db, &dir)?;
        }
        db.prepare("SELECT id,body FROM jobs WHERE state='active' AND due<=?1 AND (NOT ?2 OR id IN (SELECT job FROM chat_jobs)) ORDER BY due,id")?
            .query_map(params![now(),chat], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, None))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (id, raw, approved) in ids {
        if super::daemon::stopping() {
            return Ok(Tick::Stopped);
        }
        let job: Job = serde_json::from_str(&raw)?;
        if matches!(job.rule, Rule::Monitor(_)) {
            super::monitor::check(db, home, project, id, &raw, &job, approved).await?;
            continue;
        }
        // Never charge a model job or consume its slot while chat owns the journal.
        if chat
            && matches!(
                za_store::ProjectStore::open_read_only(&dir),
                Err(za_store::StoreError::Locked)
            )
        {
            continue;
        }
        let observation = observe(&raw, home, project).await?;
        let actual = now();
        let Some(c) = claim_for(
            db,
            id,
            actual,
            &project_id,
            observation,
            approved.map(|due| (raw.as_str(), due)),
        )?
        else {
            if approved.is_some() {
                notice!(
                    "Checked job {id}. Run conditions were not met.",
                    "Задание {id} проверено. Условия запуска не выполнены."
                );
            }
            continue;
        };
        notice!(
            "Job {id} · scheduled_at {} · actual_at {}",
            "Задание {id} · scheduled_at {} · actual_at {}",
            Timestamp::from_second(c.at)?,
            Timestamp::from_second(actual)?
        );
        let mut args = c.job.args(project, c.at, actual)?;
        args.budget.tokens = Some(c.remaining.min(c.job.mandate.max_tokens));
        let result = Box::pin(run::run_checked(
            home,
            args,
            None,
            Some((c.run, &c.job.mandate)),
        ))
        .await;
        let outcome = match result {
            Ok(ExitCode::SUCCESS) => "done",
            Ok(code) if code == ExitCode::from(run::EXIT_NEEDS_DECISION) => "needs-input",
            Ok(code) if code == ExitCode::from(run::EXIT_PAUSED) => "paused",
            Ok(code) if code == ExitCode::from(run::EXIT_INTERRUPTED) => "interrupted",
            Ok(_) => "failed",
            Err(e) => {
                notice!("Stopped job {id}. {e}", "Задание {id} остановлено. {e}");
                "refused"
            }
        };
        let tokens = if let Ok(store) = run::open_existing(home, project).await {
            store.verified_tokens(c.run).await.ok().flatten()
        } else {
            None
        };
        complete(db, &c, outcome, tokens)?;
        if chat {
            super::daemon::notify(message!("Job {id} · {outcome}", "Задание {id} · {outcome}"));
        }
        if let Some(n) = tokens {
            notice!(
                "Used {n} tokens this run. Remaining today · {}.",
                "Токенов за запуск {n}, остаток за сутки {}.",
                c.remaining.saturating_sub(n)
            )
        } else {
            notice!(
                "Usage unconfirmed. Charged the full per-run limit against the daily budget.",
                "Расход не подтверждён, за сутки учтён полный лимит запуска."
            )
        }
        notice!("Job {id} · {outcome}", "Задание {id} · {outcome}");
        if matches!(outcome, "paused" | "interrupted") {
            return Ok(Tick::Stopped);
        }
    }
    Ok(Tick::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Catchup, Mandate, Rule};
    fn claim(db: &mut Connection, id: i64, actual: i64) -> Result<Option<Claim>, Error> {
        claim_for(db, id, actual, "test-id", None, None)
    }
    fn sample() -> (Connection, i64) {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let job = Job {
            rule: Rule::Every(60),
            timezone: "UTC".into(),
            catchup: Catchup::Latest,
            task: "sample".into(),
            mandate: Mandate {
                peer: None,
                project_id: Some("test-id".into()),
                trust: String::new(),
                settings: String::new(),
                model: "local".into(),
                web: false,
                max_steps: 2,
                max_tokens: 1000,
                max_runs: 1,
                daily_tokens: None,
            },
        };
        let id = insert(&db, &job, 60).unwrap();
        (db, id)
    }
    #[test]
    fn manual_run_checks_deadline_body_budget_and_already_claimed_slot() {
        let (mut db, id) = sample();
        let raw = snapshot(&db, id);
        let mut check =
            |at, body: &str, due| claim_for(&mut db, id, at, "test-id", None, Some((body, due)));
        assert!(check(59, &raw, 60).is_err());
        assert!(check(60, "changed", 60).is_err());
        assert!(check(60, &raw, 59).is_err());
        let c = check(60, &raw, 60).unwrap().unwrap();
        assert_eq!(c.remaining, 1000);
        assert!(check(60, &raw, 60).is_err());
        complete(&mut db, &c, "done", Some(500)).unwrap();
        assert!(claim_for(&mut db, id, 120, "test-id", None, Some((&raw, 120))).is_err());
    }

    fn watcher() -> (Connection, i64, String) {
        let (db, id) = sample();
        let mut job: Job = serde_json::from_str(&snapshot(&db, id)).unwrap();
        job.mandate.max_runs = 5;
        job.rule = serde_json::from_value(serde_json::json!({"Change":{
            "path":"notes.txt","cooldown":90,"until":500,"left":2,"baseline":"a","ready":0
        }}))
        .unwrap();
        let raw = serde_json::to_string(&job).unwrap();
        db.execute("UPDATE jobs SET body=?1 WHERE id=?2", params![raw, id])
            .unwrap();
        (db, id, raw)
    }

    fn snapshot(db: &Connection, id: i64) -> String {
        db.query_row("SELECT body FROM jobs WHERE id=?1", [id], |r| r.get(0))
            .unwrap()
    }

    fn observe_file(
        db: &mut Connection,
        id: i64,
        at: i64,
        prior: &str,
        hash: &str,
    ) -> Option<Claim> {
        claim_for(
            db,
            id,
            at,
            "test-id",
            Some((prior, Ok(hash.to_owned()))),
            None,
        )
        .unwrap()
    }

    #[test]
    fn watch_resume_in_same_second_keeps_both_failures() {
        let (mut db, id, prior) = watcher();
        let fail = |db: &mut Connection, at| {
            claim_for(
                db,
                id,
                at,
                "test-id",
                Some((&prior, Err("watch-file"))),
                None,
            )
            .unwrap()
        };
        assert!(fail(&mut db, 80).is_none());
        let (job, raw) = paused(&db, id).unwrap();
        resume(&db, id, &job, &raw, 80).unwrap();
        assert!(fail(&mut db, 80).is_none());
        assert!(paused(&db, id).is_err());
        assert!(fail(&mut db, 81).is_none());
        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM history WHERE outcome='watch-file'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn watch_only_changes_coalesces_and_finishes_after_budget() {
        let (mut db, id, start) = watcher();
        assert!(observe_file(&mut db, id, 61, &start, "a").is_none());
        assert_eq!(usage(&db, id, 61, 1000).unwrap(), (0, 0));
        let a = observe_file(&mut db, id, 80, &start, "b").unwrap();
        assert_eq!(a.at, 80);
        assert!(a.recurring);
        complete(&mut db, &a, "done", Some(111)).unwrap();
        let second = snapshot(&db, id);
        assert_ne!(second, start);
        assert!(observe_file(&mut db, id, 120, &second, "c").is_none());
        assert!(observe_file(&mut db, id, 170, &start, "d").is_none());
        assert!(observe_file(&mut db, id, 171, &second, "b").is_none());
        let b = observe_file(&mut db, id, 172, &second, "d").unwrap();
        assert!(!b.recurring);
        complete(&mut db, &b, "done", Some(222)).unwrap();
        let final_body = snapshot(&db, id);
        assert!(observe_file(&mut db, id, 333, &final_body, "e").is_none());
        assert_eq!(usage(&db, id, 333, 1000).unwrap(), (2, 333));
        let state: String = db
            .query_row("SELECT state FROM jobs WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "finished");
    }

    #[test]
    fn watch_no_retry_after_unknown_run_and_no_charge_on_expiry_or_refusal() {
        let (mut db, id, start) = watcher();
        let a = observe_file(&mut db, id, 65, &start, "b").unwrap();
        let after = snapshot(&db, id);
        assert_ne!(start, after);
        assert!(observe_file(&mut db, id, 300, &after, "c").is_none());
        complete(&mut db, &a, "unknown", None).unwrap();
        let (job, prior) = paused(&db, id).unwrap();
        resume(&db, id, &job, &prior, 301).unwrap();
        assert!(observe_file(&mut db, id, 304, &after, "b").is_none());
        assert_eq!(usage(&db, id, 304, 1000).unwrap(), (1, 1000));
        for (t, reason, state) in [
            (500, "watch-expired", "finished"),
            (93, "watch-file", "paused"),
        ] {
            let (mut db, id, prior) = watcher();
            assert!(
                claim_for(
                    &mut db,
                    id,
                    t,
                    "test-id",
                    Some((&prior, Err("watch-file"))),
                    None
                )
                .unwrap()
                .is_none()
            );
            assert_eq!(snapshot(&db, id), prior);
            assert_eq!(usage(&db, id, t, 1000).unwrap(), (0, 0));
            let result: (String, String) = db
                .query_row(
                    "SELECT outcome,state FROM jobs JOIN history ON job=id",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(result, (reason.into(), state.into()));
        }
    }

    #[test]
    fn reports_select_only_success_and_reject_ambiguous_runs() {
        use crate::schedule::report::recent;
        let (db, id) = sample();
        let run = RunId::new().to_string();
        for (t, status, key) in [
            (1, "done", RunId::new().to_string()),
            (2, "done-token-limit", run.clone()),
            (3, "failed", RunId::new().to_string()),
            (4, "running", RunId::new().to_string()),
        ] {
            db.execute(
                "INSERT INTO history VALUES(?1,?2,?2,?3,?4)",
                params![id, t, status, key],
            )
            .unwrap();
        }
        assert_eq!(recent(&db, id, true).unwrap().len(), 2);
        assert_eq!(recent(&db, id, false).unwrap()[0].scheduled, 2);
        assert!(recent(&db, id + 1, true).unwrap().is_empty());
        db.execute(
            "INSERT INTO history VALUES(?1,5,5,'unknown',?2)",
            params![id, run],
        )
        .unwrap();
        assert!(recent(&db, id, false).is_err());
    }

    #[test]
    fn disallow_overlap_recover_without_retry() {
        let (mut db, id) = sample();
        assert!(claim(&mut db, id, 59).unwrap().is_none());
        let c = claim(&mut db, id, 120).unwrap().unwrap();
        assert_eq!(c.at, 120);
        assert!(claim(&mut db, id, 180).unwrap().is_none());
        let missing = std::env::temp_dir().join(RunId::new().to_string());
        recover(&mut db, &missing).unwrap();
        assert!(!missing.exists());
        assert!(complete(&mut db, &c, "done", None).is_err());
        assert!(claim(&mut db, id, 180).unwrap().is_none());
        assert_eq!(
            db.query_row(
                "SELECT outcome FROM history WHERE scheduled=120",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "unknown"
        );
    }
    #[test]
    fn budget_stops_and_resume_skips_pause() {
        let (mut db, id) = sample();
        let c = claim(&mut db, id, 60).unwrap().unwrap();
        complete(&mut db, &c, "done", Some(500)).unwrap();
        assert!(claim(&mut db, id, 60).unwrap().is_none());
        assert!(claim(&mut db, id, 120).unwrap().is_none());
        let (job, prior) = paused(&db, id).unwrap();
        resume(&db, id, &job, &prior, 90000).unwrap();
        assert!(claim(&mut db, id, 90059).unwrap().is_none());
        assert!(claim(&mut db, id, 90060).unwrap().is_some());
    }

    #[test]
    fn daily_tokens_count_usage_and_expire_on_the_boundary() {
        let (mut db, id) = sample();
        set(&db, id, "paused").unwrap();
        let (mut job, _) = paused(&db, id).unwrap();
        job.mandate.max_runs = 20;
        job.mandate.daily_tokens = Some(1200);
        let id = insert(&db, &job, 60).unwrap();
        let c = claim(&mut db, id, 60).unwrap().unwrap();
        assert_eq!(c.remaining, 1200);
        complete(&mut db, &c, "done", Some(800)).unwrap();
        assert!(complete(&mut db, &c, "done", Some(200)).is_err());
        let c = claim(&mut db, id, 120).unwrap().unwrap();
        assert_eq!(c.remaining, 400);
        complete(&mut db, &c, "done", Some(405)).unwrap();
        assert!(paused(&db, id).is_ok());
        assert!(claim(&mut db, id, 180).unwrap().is_none());
        assert!(paused(&db, id).is_ok());
        assert_eq!(usage(&db, id, 180, 1000).unwrap(), (2, 1205));
        assert_eq!(usage(&db, id, 86460, 1000).unwrap(), (1, 405));
        assert_eq!(usage(&db, id, 86520, 1000).unwrap(), (0, 0));
    }
}
