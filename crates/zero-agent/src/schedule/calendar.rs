//! Просмотр дат не создаёт БД и не резервирует запуски.
use super::{Error, Job, Rule, timing};
use crate::interactive::{copy, message, notice};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::Path;

const PER_RULE: usize = 5;
const MAX_ROWS: usize = 100;

#[derive(Serialize)]
struct Slot {
    #[serde(skip)]
    at: i64,
    job: Option<i64>,
    date: String,
    status: &'static str,
}

fn slot(at: i64, tz: &TimeZone, job: Option<i64>, status: &'static str) -> Result<Slot, Error> {
    Ok(Slot {
        at,
        job,
        date: Timestamp::from_second(at)?.to_zoned(tz.clone()).to_string(),
        status,
    })
}

fn emit(slots: &[Slot], preview: bool, more: bool) {
    let heading = if preview {
        copy(
            "Preview dates without creating a job",
            "Проверка дат без создания задания",
        )
    } else {
        copy("Active jobs calendar", "Календарь активных заданий")
    };
    let note = if preview {
        copy("Job not saved.", "Задание не сохранено.")
    } else if more {
        copy(
            "Showing the first 100 dates. Up to five dates per job, without checking permissions or budget.",
            "Показаны первые 100 сроков. Расчёт до пяти сроков на задание, без проверки прав и бюджета.",
        )
    } else {
        copy(
            "Up to five dates per job, without checking permissions or budget.",
            "До пяти сроков на задание, без проверки прав и бюджета.",
        )
    };
    let data = serde_json::json!({"heading":heading,"slots":slots,"note":note});
    if !crate::ui::dialog::output("calendar", format_args!("{data}")) {
        if !preview {
            eprintln!("{heading}. {note}");
        }
        for item in slots {
            if let Some(id) = item.job {
                eprintln!("#{} · {} · {}", id, item.date, item.status);
            } else {
                eprintln!("{}", item.date);
            }
        }
    }
}

pub(super) fn preview(rule: &Rule, tz: &TimeZone, first: i64) -> Result<(), Error> {
    emit(&preview_slots(rule, tz, first)?, true, false);
    Ok(())
}

fn preview_slots(rule: &Rule, tz: &TimeZone, first: i64) -> Result<Vec<Slot>, Error> {
    let mut slots = Vec::new();
    let mut at = first;
    for i in 0..PER_RULE {
        if i > 0 {
            let Some(t) = rule.next(at, tz)? else { break };
            at = t;
        }
        slots.push(slot(at, tz, None, "")?);
    }
    Ok(slots)
}

pub(crate) fn dates(value: String, zone: String) -> serde_json::Value {
    fn dates_at(value: String, zone: String) -> Result<Vec<Slot>, Error> {
        if value.len() > 256 || zone.len() > 128 {
            return Err(Error::Invalid(copy(
                "Schedule or time zone too long",
                "Слишком длинное правило или часовой пояс",
            )));
        }
        let (at, every, cron) = super::rule_fields(value)?;
        let rule = super::parse_rule(at, every, cron).map_err(|_| {
            Error::Invalid(copy(
                "Enter an ISO date with an offset or Z",
                "Укажите дату ISO со смещением или Z",
            ))
        })?;
        let tz = TimeZone::get(if zone.is_empty() { "UTC" } else { &zone })
            .map_err(|_| Error::Invalid(copy("Unknown time zone", "Неизвестный часовой пояс")))?;
        let first = rule.next(super::now(), &tz)?.ok_or(Error::Invalid(copy(
            "The scheduled time has passed",
            "Время запуска уже прошло",
        )))?;
        preview_slots(&rule, &tz, first)
    }
    match dates_at(value, zone) {
        Ok(slots) => serde_json::json!({"dates":slots}),
        Err(Error::Invalid(reason)) => serde_json::json!({"error":reason}),
        Err(_) => {
            serde_json::json!({"error":copy("Check the schedule and date", "Проверьте правило и дату")})
        }
    }
}

fn collect(db: &Connection, now: i64) -> Result<(Vec<Slot>, bool), Error> {
    let mut query = db.prepare(
        "SELECT id,body,due FROM jobs
        WHERE state='active' AND due IS NOT NULL ORDER BY due,id",
    )?;
    let mut rows = query.query([])?;
    let mut slots = Vec::new();
    let mut more = false;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let job: Job = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let tz = TimeZone::get(&job.timezone)?;
        let mut at = row.get::<_, i64>(2)?;
        Timestamp::from_second(at)?;
        for i in 0..PER_RULE {
            let (time, status, next) = if let Rule::Change(change) = &job.rule {
                (
                    change.until,
                    copy("File watch ends", "Конец наблюдения за файлом"),
                    None,
                )
            } else if at <= now {
                let (due, next) = timing::due(&job.rule, &tz, at, now, job.catchup)?;
                match due {
                    Some(t) if t != at => (
                        t,
                        copy("Combine missed runs", "Пропущенные сроки объединятся"),
                        next,
                    ),
                    Some(t) => (t, copy("Due", "Срок наступил"), next),
                    None => (
                        at,
                        copy("Skipped by job rule", "Пропуск по правилу задания"),
                        next,
                    ),
                }
            } else {
                (
                    at,
                    copy("Scheduled", "По расписанию"),
                    if i + 1 == PER_RULE {
                        None
                    } else {
                        job.rule.next(at, &tz)?
                    },
                )
            };
            slots.push(slot(time, &tz, Some(id), status)?);
            let Some(t) = next else { break };
            at = t;
        }
        if slots.len() > MAX_ROWS {
            slots.sort_unstable_by_key(|s| (s.at, s.job));
            slots.truncate(MAX_ROWS);
            more = true;
        }
    }
    slots.sort_unstable_by_key(|s| (s.at, s.job));
    Ok((slots, more))
}

/// В сводке одного проекта передаём только первый срок из того же календаря.
/// Если расписание слишком велико, нельзя выдавать частичный результат за первый.
pub(crate) fn nearest(home: &Path, project: &Path) -> Result<Option<serde_json::Value>, Error> {
    let path = super::jobs::checked_dir(home, project)?.join("schedule.db");
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(100))?;
    let tx = db.transaction()?;
    first_slot(&tx, super::now())
}

fn first_slot(tx: &Connection, now: i64) -> Result<Option<serde_json::Value>, Error> {
    let (slots, _) = bounded_slots(tx, now)?;
    Ok(slots.first().map(|s| serde_json::json!(s)))
}

fn bounded_slots(tx: &Connection, now: i64) -> Result<(Vec<Slot>, bool), Error> {
    let over_limit: bool = tx.query_row(
        "SELECT count(*)>100 OR coalesce(sum(size),0)>1048576
         FROM (SELECT length(cast(body AS BLOB)) AS size FROM jobs
               WHERE state='active' AND due IS NOT NULL LIMIT 101)",
        [],
        |r| r.get(0),
    )?;
    if over_limit {
        return Err(Error::Invalid(copy(
            "Open the full project calendar",
            "Откройте полный календарь проекта",
        )));
    }
    collect(tx, now)
}

/// Read all three views in a single transaction without opening the scheduler
/// for writes. Task text, command arguments, file paths and run IDs stay local.
pub(crate) fn overview(home: &Path, project: &Path) -> Result<serde_json::Value, Error> {
    let path = super::jobs::checked_dir(home, project)?.join("schedule.db");
    if !path.try_exists()? {
        return Ok(serde_json::json!({"jobs":[], "history":[], "slots":[]}));
    }
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(100))?;
    let tx = db.transaction()?;
    overview_at(&tx, super::now())
}

fn overview_at(db: &Connection, now: i64) -> Result<serde_json::Value, Error> {
    use serde_json::json;
    let mut query = db.prepare(
        "SELECT id, CASE WHEN length(CAST(body AS BLOB))<=65536 THEN body END, substr(state,1,16), due
         FROM jobs WHERE state<>'removed' ORDER BY state='active' DESC, id DESC LIMIT 101",
    )?;
    let mut rows = query.query([])?;
    let mut jobs = Vec::new();
    let mut more = false;
    while let Some(row) = rows.next()? {
        if jobs.len() == MAX_ROWS {
            more = true;
            break;
        }
        let id = row.get::<_, i64>(0)?.to_string();
        let raw_state: String = row.get(2)?;
        let state = match raw_state.as_str() {
            "active" => copy("Active", "Активно"),
            "paused" => copy("Paused", "На паузе"),
            "finished" => copy("Finished", "Завершено"),
            _ => copy("Unknown", "Нет сведений"),
        };
        let Some(job) = row
            .get::<_, Option<String>>(1)?
            .and_then(|s| serde_json::from_str::<Job>(&s).ok())
        else {
            jobs.push(json!({"id":id, "state":state, "rule":copy("Description unavailable", "Описание недоступно")}));
            continue;
        };
        let rule = match &job.rule {
            Rule::At(_) => copy("Once", "Однократно").to_owned(),
            Rule::Every(n) => message!("Every {n} s", "Каждые {n} с"),
            Rule::Monitor(n) => message!(
                "Every {n} s until HTTP 2xx",
                "Каждые {n} с до ответа HTTP 2xx"
            ),
            Rule::Cron(expr)
                if expr.len() <= 100
                    && expr
                        .bytes()
                        .all(|c| c.is_ascii_digit() || b" *,-/".contains(&c)) =>
            {
                format!("Cron · {expr}")
            }
            Rule::Cron(_) => copy("Scheduled", "По расписанию").to_owned(),
            Rule::Change(_) => copy("On file change", "При изменении файла").to_owned(),
        };
        let due = row.get::<_, Option<i64>>(3)?;
        let ready = raw_state == "active" && due.is_some_and(|at| at <= now);
        let next = match (raw_state.as_str(), due, &job.rule) {
            ("active", Some(at), rule) if !matches!(rule, Rule::Change(_)) => {
                Timestamp::from_second(at)
                    .ok()
                    .zip(TimeZone::get(&job.timezone).ok())
                    .map(|(stamp, tz)| stamp.to_zoned(tz).to_string())
            }
            _ => None,
        };
        jobs.push(
            json!({"id":id, "state":state, "rule":rule, "next":next, "runs":(!matches!(job.rule,Rule::Monitor(_))).then_some(job.mandate.max_runs),
            "tokens":job.mandate.daily_limit().to_string(), "web":job.mandate.web, "ready":ready}),
        );
    }
    let mut query = db.prepare(
        "SELECT job, scheduled, actual, substr(outcome,1,32),
                CASE WHEN typeof(tokens)='integer' AND tokens>=0 THEN tokens END
         FROM history LEFT JOIN charges USING(job,scheduled)
         ORDER BY actual DESC,scheduled DESC,job DESC LIMIT 100",
    )?;
    let mut history = Vec::new();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let scheduled: i64 = row.get(1)?;
        let actual: i64 = row.get(2)?;
        let outcome: String = row.get(3)?;
        let state = match outcome.as_str() {
            "running" => copy("Running", "В работе"),
            "done" | "done-daily-limit" | "done-token-limit" => copy("Done", "Выполнено"),
            "failed" => copy("Error", "Ошибка"),
            "interrupted" => copy("Interrupted", "Прервано"),
            "paused" | "daily-limit" | "token-limit" => copy("Paused", "На паузе"),
            "skipped" => copy("Skipped", "Пропущено"),
            "coalesced" => copy("Combined", "Объединено"),
            "needs-input" => copy("Response required", "Нужен ответ"),
            "watch-expired" => copy("Watch ended", "Наблюдение завершено"),
            "watch-file" => copy("File unavailable", "Файл недоступен"),
            "watch-config" => copy("Check settings", "Проверьте настройки"),
            "http-available" => copy("Available", "Доступен"),
            "http-waiting" => copy("Waiting", "Ожидание"),
            "watch-refused" | "refused" | "wrong-project" | "approval-required" => {
                copy("Run declined", "Запуск отклонён")
            }
            _ => copy("Unknown", "Нет сведений"),
        };
        history.push(
            json!({"id":row.get::<_, i64>(0)?.to_string(), "state":state,
            "reason":super::jobs::history_reason(&outcome, scheduled, actual),
            "tokens":row.get::<_,Option<i64>>(4)?.map(|n|n.to_string()),
            "at":Timestamp::from_second(actual)?.to_string(),
            "scheduled":Timestamp::from_second(scheduled)?.to_string()}),
        );
    }
    let (slots, truncated) = bounded_slots(db, now).map_or((None, false), |(slots, more)| {
        let rows = slots
            .into_iter()
            .map(|s| {
                json!({"id":s.job.map(|n|n.to_string()),
                "status":s.status, "date":s.date})
            })
            .collect::<Vec<_>>();
        (Some(rows), more)
    });
    Ok(json!({"jobs":jobs, "more":more, "slots":slots, "truncated":truncated, "history":history}))
}

pub(super) fn show(path: &Path, now: i64) -> Result<(), Error> {
    if path.try_exists()? {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let (slots, more) = collect(&db, now)?;
        if !slots.is_empty() {
            emit(&slots, false, more);
            return Ok(());
        }
    }
    notice!(
        "No upcoming runs for active jobs.",
        "Нет ближайших сроков у активных заданий."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Catchup, Mandate, jobs};

    fn setup() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE jobs(id INTEGER PRIMARY KEY,body TEXT,state TEXT,due INTEGER)",
        )
        .unwrap();
        db
    }

    fn job(catchup: Catchup, rule: Rule) -> Job {
        Job {
            rule,
            catchup,
            timezone: "UTC".into(),
            task: "hidden".into(),
            mandate: Mandate {
                peer: None,
                project_id: Some("example".into()),
                trust: String::new(),
                settings: String::new(),
                model: "local".into(),
                web: false,
                max_steps: 1,
                max_tokens: 100,
                max_runs: 2,
                daily_tokens: None,
            },
        }
    }

    #[test]
    fn overview_keeps_exact_ids_and_only_known_charges() {
        let db = setup();
        jobs::insert(&db, &job(Catchup::Latest, Rule::Every(60)), 331).unwrap();
        db.execute_batch("UPDATE jobs SET id=9007199254740993;
            CREATE TABLE history(job INTEGER,scheduled INTEGER,actual INTEGER,outcome TEXT,run TEXT);
            CREATE TABLE charges(job INTEGER,scheduled INTEGER,tokens INTEGER);
            INSERT INTO history VALUES(1,1,1,'done','hidden-run'),(1,2,2,'done',NULL),
                (1,3,3,'done',NULL),(1,4,4,'hidden-state',NULL),(1,5,5,'done',NULL);
            INSERT INTO charges VALUES(1,1,0),(1,2,-1),(1,3,'hidden-charge'),(1,5,76);").unwrap();
        let view = crate::ui::dialog::with_language(true, || overview_at(&db, 1)).unwrap();
        assert_eq!(view["jobs"][0]["id"], "9007199254740993");
        assert_eq!(view["slots"][0]["id"], "9007199254740993");
        assert!(!view.to_string().contains("hidden"));
        let history = &view["history"];
        assert_eq!(history[0]["tokens"], "76");
        for i in 1..4 {
            assert!(history[i]["tokens"].is_null());
        }
        assert_eq!(history[4]["tokens"], "0");
        db.execute("UPDATE jobs SET body='malformed'", []).unwrap();
        let view = crate::ui::dialog::with_language(true, || overview_at(&db, 1)).unwrap();
        assert!(view["slots"].is_null());
        assert_eq!(view["history"], *history);
        assert_eq!(view["jobs"][0]["rule"], "Описание недоступно");
    }

    #[test]
    fn scheduled_slots_use_same_rules_without_claiming_work() {
        let db = setup();
        for mode in [Catchup::Latest, Catchup::All, Catchup::Skip] {
            jobs::insert(&db, &job(mode, Rule::Every(120)), 10).unwrap();
        }
        jobs::insert(&db, &job(Catchup::Latest, Rule::At(331)), 331).unwrap();
        let before = db.total_changes();
        let (slots, more) = crate::ui::dialog::with_language(true, || collect(&db, 330)).unwrap();
        let (english, _) = crate::ui::dialog::with_language(false, || collect(&db, 330)).unwrap();
        assert_eq!(
            english.iter().find(|s| s.job == Some(2)).unwrap().status,
            "Due"
        );
        assert!(
            slots
                .iter()
                .zip(&english)
                .all(|(a, b)| (a.at, a.job) == (b.at, b.job))
        );
        assert_eq!(db.total_changes(), before);
        assert!(!more);
        assert_eq!(slots.len(), 16);
        assert!(slots.windows(2).all(|s| s[0].at <= s[1].at));
        let first = |id| slots.iter().find(|s| s.job == Some(id)).unwrap();
        assert_eq!(first(1).at, 250);
        assert_eq!(first(1).status, "Пропущенные сроки объединятся");
        assert_eq!(first(2).at, 10);
        assert_eq!(first(2).status, "Срок наступил");
        assert_eq!(first(3).status, "Пропуск по правилу задания");
        assert_eq!(first(4).at, 331);
        assert_eq!(slots.iter().filter(|s| s.job == Some(4)).count(), 1);
    }

    #[test]
    fn project_deadline_is_bounded_and_excludes_job_content() {
        let db = setup();
        assert!(first_slot(&db, 1).unwrap().is_none());
        let example = job(Catchup::Latest, Rule::At(331));
        for _ in 0..100 {
            jobs::insert(&db, &example, 331).unwrap();
        }
        let slot = first_slot(&db, 1).unwrap().unwrap();
        assert_eq!(slot["job"], 1);
        assert!(!slot.to_string().contains("hidden"));
        let id = jobs::insert(&db, &example, 331).unwrap();
        assert!(matches!(first_slot(&db, 1), Err(Error::Invalid(_))));
        db.execute("UPDATE jobs SET state='paused' WHERE id=?1", [id])
            .unwrap();
        assert_eq!(first_slot(&db, 1).unwrap(), Some(slot));
        db.execute("UPDATE jobs SET body=zeroblob(1048577) WHERE id=1", [])
            .unwrap();
        assert!(matches!(first_slot(&db, 1), Err(Error::Invalid(_))));
    }

    #[test]
    fn truncate_by_instant_after_catchup_across_jobs() {
        let db = setup();
        for _ in 0..24 {
            jobs::insert(&db, &job(Catchup::Latest, Rule::Every(60)), 1).unwrap();
        }
        let later_id = jobs::insert(&db, &job(Catchup::All, Rule::Every(60)), 2).unwrap();
        let (slots, more) = collect(&db, 5000).unwrap();
        assert!(more);
        assert_eq!(slots.len(), MAX_ROWS);
        assert_eq!(slots[0].job, Some(later_id));
        assert_eq!(slots[0].at, 2);
    }
}
