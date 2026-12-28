//! Durable, project-scoped schedules created explicitly in an interactive chat.
use super::{
    Catchup, Error, Job, Mandate, Rule, config, fingerprint, jobs, monitor, now, parse_rule,
};
use crate::{run::RunError, ui::components::Runtime};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use za_core::{
    Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry, ToolSchema,
    ToolSpec,
};
use za_protocol::{EffectClass, RunRole, Tier};
use za_store::ProjectStore;

pub(crate) const NAME: &str = "schedule_task";
const CHANGED: Error = Error::Invalid(
    "Project, trust or settings changed. Inspect the schedule and permissions again.",
);
const ABSENT: Error =
    Error::Invalid("No matching chat job in this state. Check zeroagent schedules.");
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    WatchHttp {
        url: String,
        every_seconds: i64,
    },
    Create {
        task: String,
        every_seconds: Option<i64>,
        at: Option<String>,
        cron: Option<String>,
        timezone: Option<String>,
    },
    Pause {
        id: i64,
    },
    Resume {
        id: i64,
    },
    Cancel {
        id: i64,
    },
}

#[derive(Clone)]
struct Scheduler {
    spec: ToolSpec,
    home: PathBuf,
    store: ProjectStore,
    project: String,
    trust: String,
    models: Vec<za_llm::EndpointId>,
    web: bool,
}

pub(crate) fn register(
    tools: &mut ToolRegistry,
    home: &Path,
    store: &ProjectStore,
    rt: &Runtime,
    web: bool,
) {
    let schema=ToolSchema{name:NAME.into(),
        description:"Schedule a requested future/repeated check now, never just promise it. watch_http polls a public URL until first HTTP 2xx, no model (10 min = 600 s). create runs a local read-only model task with exactly one of every_seconds, at or cron. List via zeroagent topic schedules. Pause/resume/cancel chat jobs by id. Runs while bfg is open here or serving this project via daemon. No secrets.".into(),
        parameters:json!({"type":"object","properties":{
            "action":{"type":"string","enum":["watch_http","create","pause","resume","cancel"]},
            "url":{"type":"string","description":"Public HTTP(S) URL without credentials, query or fragment"},
            "every_seconds":{"type":"integer","minimum":60},
            "task":{"type":"string","description":"Single-line read-only task for create"},
            "at":{"type":"string","description":"ISO 8601 with offset"},
            "cron":{"type":"string","description":"Five fields, minute first"},
            "timezone":{"type":"string","description":"IANA name, default UTC"},
            "id":{"type":"integer","minimum":1}
        },"required":["action"],"additionalProperties":false})};
    let spec = ToolSpec {
        schema,
        class: EffectClass::NonIdempotent,
        kind: ToolKind::Remote,
        approval: Approval::Mode,
        risk: RiskClass::Network,
        roles: vec![RunRole::Top],
        min_tier: Tier::Small,
        timeout: Duration::from_secs(12),
        output_limit: Some(2048),
        tainted: false,
    };
    let models = rt.helper.iter().chain(rt.primary.iter()).cloned().collect();
    tools
        .register(Arc::new(Scheduler {
            spec,
            home: home.to_owned(),
            store: store.clone(),
            project: rt.project.clone(),
            trust: rt.trust.clone(),
            models,
            web,
        }))
        .expect("unique built-in tool");
}

fn summary(db: &Connection, id: i64) -> Result<Value, Error> {
    let chat = db.table_exists(None, "chat_jobs")?
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_jobs WHERE job=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )?;
    let (body,state,due,last,checked):(String,String,Option<i64>,Option<String>,Option<i64>)=db.query_row(
        "SELECT body,state,due,h.outcome,h.actual
        FROM jobs j LEFT JOIN history h ON h.job=j.id AND h.scheduled=(SELECT MAX(scheduled) FROM history WHERE job=j.id)
        WHERE j.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    let job: Job = serde_json::from_str(&body)?;
    let rule = match job.rule {
        Rule::Monitor(n) => json!({"watch_http":"until HTTP 2xx","every_seconds":n}),
        Rule::Every(n) => json!({"every_seconds":n}),
        Rule::At(n) => json!({"at":Timestamp::from_second(n)?.to_string()}),
        Rule::Cron(ref expr) => json!({"cron":expr}),
        Rule::Change(_) => json!({"on_change":true}),
    };
    let time = |t: Option<i64>| {
        t.and_then(|s| Timestamp::from_second(s).ok())
            .map(|s| s.to_string())
    };
    Ok(
        json!({"id":id,"state":state,"next":if state=="active"{time(due)}else{None},
        "rule":rule,"timezone":job.timezone,"last":last,"checked":time(checked),"chat":chat,
        "max_runs_per_day":(!matches!(job.rule,Rule::Monitor(_))).then_some(job.mandate.max_runs)}),
    )
}

pub(crate) fn list(
    home: &Path,
    project: &Path,
    offset: usize,
    page: usize,
) -> Result<Value, Error> {
    let path = jobs::checked_dir(home, project)?.join("schedule.db");
    if !path.try_exists()? {
        return Ok(json!({"rows":[],"next_offset":null}));
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.unchecked_transaction()?;
    let ids = tx
        .prepare("SELECT id FROM jobs WHERE state<>'removed' ORDER BY id DESC LIMIT ?1 OFFSET ?2")?
        .query_map(
            params![(page + 1) as i64, i64::try_from(offset).unwrap_or(i64::MAX)],
            |r| r.get::<_, i64>(0),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let rows = ids
        .iter()
        .take(page)
        .map(|id| summary(&tx, *id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"rows":rows,"next_offset":(ids.len()>page).then_some(offset.saturating_add(page))}))
}

fn save(db: &Connection, job: &Job, effect: &str, at: i64) -> Result<i64, Error> {
    let next = job
        .rule
        .next(at, &TimeZone::get(&job.timezone)?)?
        .ok_or(Error::Invalid("Scheduled time passed"))?;
    let first = if matches!(job.rule, Rule::Monitor(_)) {
        at
    } else {
        next
    };
    let existing=db.query_row("SELECT id FROM jobs WHERE state='active' AND body=?1 AND id IN (SELECT job FROM chat_jobs) LIMIT 1",
        [serde_json::to_string(job)?],|r|r.get(0)).optional()?;
    let id = match existing {
        Some(id) => id,
        None => jobs::insert(db, job, first)?,
    };
    db.execute(
        "INSERT INTO chat_jobs(effect,job) VALUES(?1,?2)",
        params![effect, id],
    )?;
    Ok(id)
}

impl Scheduler {
    fn apply(&self, cx: ToolCx, request: Request) -> Result<Value, Error> {
        let cfg = config(&self.home).map_err(RunError::from)?;
        let settings = fingerprint(&self.home, &cfg)?;
        let mut db = jobs::open(&self.home, &cx.project_dir)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let effect = &cx.effect_key.0;
        if let Some(id) = tx
            .query_row("SELECT job FROM chat_jobs WHERE effect=?1", [effect], |r| {
                r.get(0)
            })
            .optional()?
        {
            return summary(&tx, id);
        }
        let id = match request {
            Request::Pause { id } | Request::Cancel { id } | Request::Resume { id } => {
                if !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM chat_jobs WHERE job=?1)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(ABSENT);
                }
                if matches!(request, Request::Resume { .. }) {
                    let (job, prior) = jobs::paused(&tx, id)?;
                    if job.mandate.trust != self.trust
                        || job.mandate.project_id.as_ref() != Some(&self.project)
                        || job.mandate.settings != settings
                        || (job.mandate.web && !self.web)
                    {
                        return Err(CHANGED);
                    }
                    jobs::resume(&tx, id, &job, &prior, now())?;
                } else {
                    let state = if matches!(request, Request::Pause { .. }) {
                        "paused"
                    } else {
                        "removed"
                    };
                    jobs::set(&tx, id, state)?;
                }
                tx.execute(
                    "INSERT INTO chat_jobs(effect,job) VALUES(?1,?2)",
                    params![effect, id],
                )?;
                id
            }
            req => {
                let (rule, timezone, task, model, web) = match req {
                    Request::WatchHttp { url, every_seconds } => {
                        if !self.web {
                            return Err(Error::Invalid(
                                "Web access disabled by project or profile",
                            ));
                        }
                        let target = monitor::target(&url, &cfg)?;
                        (
                            Rule::Monitor(every_seconds),
                            "UTC".into(),
                            target.to_string(),
                            "HTTP".into(),
                            true,
                        )
                    }
                    Request::Create {
                        task,
                        every_seconds,
                        cron,
                        at,
                        timezone,
                    } => {
                        let model = cfg
                            .models
                            .as_ref()
                            .and_then(|pool| {
                                self.models.iter().find_map(|id| {
                                    pool.endpoints.iter().find(|e| {
                                        &e.id == id
                                            && e.pool() == za_llm::PoolKind::Local
                                            && e.key_ref.is_none()
                                            && e.zam_proxy.is_none()
                                    })
                                })
                            })
                            .ok_or(Error::Invalid(
                                "Select a local model or helper without a key for model schedules",
                            ))?;
                        (
                            parse_rule(at, every_seconds, cron)?,
                            timezone.unwrap_or_else(|| "UTC".into()),
                            task,
                            model.id.0.clone(),
                            false,
                        )
                    }
                    _ => return Err(ABSENT),
                };
                let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref())
                    .current();
                if task.trim().is_empty()
                    || task.len() > 16384
                    || task.chars().any(char::is_control)
                    || mask.mask(&task).as_ref() != task
                {
                    return Err(Error::Invalid(
                        "Provide one line up to 16 KiB, without secrets",
                    ));
                }
                // Leave headroom at the edge of the rolling day. A job that reaches
                // its last permitted run pauses instead of waiting for midnight.
                let max_runs = match rule {
                    Rule::Every(n) if n >= 60 => (86400 / n) as u32 + 3,
                    Rule::Cron(_) => 1443,
                    _ => 1,
                };
                let mandate = Mandate {
                    peer: None,
                    project_id: Some(self.project.clone()),
                    trust: self.trust.clone(),
                    settings,
                    model,
                    web,
                    max_steps: 12,
                    max_tokens: 32768,
                    max_runs,
                    daily_tokens: None,
                };
                let job = Job {
                    rule,
                    timezone,
                    task,
                    mandate,
                    catchup: Catchup::Latest,
                };
                save(&tx, &job, effect, now())?
            }
        };
        let row = summary(&tx, id)?;
        tx.commit()?;
        Ok(row)
    }
}

impl Tool for Scheduler {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let scheduler = self.clone();
        Box::pin(async move {
            let Ok(req) = serde_json::from_value::<Request>(args) else {
                return ToolOutput::error(
                    "Check action and required fields. Do not mix schedule operations.",
                );
            };
            let trust = crate::trust::trust_check(&scheduler.store, &cx.project_dir).await;
            if !trust.is_ok_and(|t| t.trusted && t.set.hash() == scheduler.trust)
                || crate::home::project_id(&cx.project_dir).ok().as_ref()
                    != Some(&scheduler.project)
            {
                return ToolOutput::error(CHANGED.to_string());
            }
            match tokio::task::spawn_blocking(move || scheduler.apply(cx, req)).await {
                Ok(Ok(row)) => ToolOutput {
                    content: row.to_string(),
                    ..Default::default()
                },
                Ok(Err(Error::Invalid(reason))) => ToolOutput::error(reason),
                Ok(Err(Error::Time(_))) => ToolOutput::error("Invalid time, timezone or interval"),
                _ => ToolOutput::error(
                    "Schedule write not confirmed. Inspect zeroagent schedules before retrying.",
                ),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch() -> Job {
        Job {
            rule: Rule::Monitor(600),
            timezone: "UTC".into(),
            catchup: Catchup::Latest,
            task: "https://site.test/health".into(),
            mandate: Mandate {
                peer: None,
                project_id: Some("test-id".into()),
                trust: String::new(),
                settings: String::new(),
                model: "HTTP".into(),
                web: true,
                max_steps: 1,
                max_tokens: 1,
                max_runs: 1,
                daily_tokens: None,
            },
        }
    }
    #[test]
    fn watch_is_deduplicated_until_success_and_cancel_wins_over_in_flight_check() {
        let mut db = Connection::open_in_memory().unwrap();
        jobs::init(&db).unwrap();
        let job = watch();
        let raw = serde_json::to_string(&job).unwrap();
        let id = save(&db, &job, "a", 600).unwrap();
        assert_eq!(id, save(&db, &job, "b", 607).unwrap());
        for i in 1..=150 {
            let t = 600 * i;
            monitor::record(&mut db, id, &raw, t, t, Some(t + 600), Some(i == 150)).unwrap();
        }
        let row = summary(&db, id).unwrap();
        assert_eq!(row["state"], "finished");
        assert_eq!(row["last"], "http-available");
        assert_eq!(
            row["checked"],
            Timestamp::from_second(90000).unwrap().to_string()
        );
        assert!(row["next"].is_null());
        let later = save(&db, &job, "c", 91000).unwrap();
        assert_ne!(id, later);
        jobs::set(&db, later, "removed").unwrap();
        monitor::record(&mut db, later, &raw, 91000, 91000, None, Some(true)).unwrap();
        assert_eq!(summary(&db, later).unwrap()["state"], "removed");
        let third = save(&db, &job, "d", 92000).unwrap();
        monitor::record(&mut db, third, &raw, 92000, 92000, None, None).unwrap();
        assert_eq!(summary(&db, third).unwrap()["state"], "paused");
    }
    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn live_chat_watch_checks_trust_and_runs_while_chat_owns_the_journal() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let port = addr.port();
        let root = std::env::temp_dir().join(format!("chat-watch-{}", za_protocol::RunId::new()));
        std::fs::create_dir(&root).unwrap();
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&project).unwrap();
        std::fs::write(
            home.join("config.toml"),
            format!("[web]\nenabled=true\nrobots=false\nports=[{port}]\n"),
        )
        .unwrap();
        let project = crate::run::canonical_project(&project).unwrap();
        let cfg = config(&home).unwrap();
        let grant = crate::trust::current_set(&project).await.unwrap();
        let store =
            za_store::ProjectStore::open(&crate::run::journal_dir(&home, &project).unwrap())
                .unwrap();
        crate::trust::grant_set(&store, &project, &grant)
            .await
            .unwrap();
        let mut job = watch();
        job.task = format!("http://site.test:{port}/health");
        job.mandate.project_id = Some(crate::home::project_id(&project).unwrap());
        job.mandate.trust = grant.hash();
        job.mandate.settings = fingerprint(&home, &cfg).unwrap();
        let mut db = jobs::open(&home, &project).unwrap();
        let id = save(&db, &job, "watch-1", now()).unwrap();
        let fixture = tokio::spawn(async move {
            let (mut client, _) = server.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(client.read_u8().await.unwrap());
            }
            assert!(request.starts_with(b"GET /health HTTP/"));
            client
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await
                .unwrap();
        });
        monitor::FIXTURE
            .scope(addr, jobs::tick_chat(&mut db, &home, &project))
            .await
            .unwrap();
        assert_eq!(summary(&db, id).unwrap()["last"], "http-available");
        fixture.await.unwrap();
        let other = save(&db, &job, "watch-2", now()).unwrap();
        std::fs::write(project.join("AGENTS.md"), "Trust changed").unwrap();
        monitor::FIXTURE
            .scope(addr, jobs::tick_chat(&mut db, &home, &project))
            .await
            .unwrap();
        assert_eq!(summary(&db, other).unwrap()["last"], "watch-config");
        drop(db);
        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_schedules_remain_readable_without_a_migration() {
        let db = Connection::open_in_memory().unwrap();
        jobs::init(&db).unwrap();
        db.execute_batch("DROP TABLE chat_jobs").unwrap();
        let mut job = watch();
        job.rule = Rule::Every(600);
        let id = jobs::insert(&db, &job, 600).unwrap();
        assert_eq!(summary(&db, id).unwrap()["chat"], false);
    }
}
