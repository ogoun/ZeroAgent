//! HTTP availability watches have no model, prompt, response body or token budget in storage.
use super::{Error, Job, config, daemon, fingerprint, now};
use crate::{
    config::AgentConfig,
    interactive::message,
    run::{self, RunError},
    trust,
};
use jiff::tz::TimeZone;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{path::Path, time::Duration};
use url::Url;
use za_web::WebGateway;

pub(super) fn target(input: &str, cfg: &AgentConfig) -> Result<Url, Error> {
    let invalid = Error::Invalid(
        "Use a public HTTP(S) URL on an enabled port without credentials, query or fragment",
    );
    if !cfg.web.enabled
        || input.contains(['?', '#', '\\'])
        || input.chars().any(char::is_whitespace)
    {
        return Err(invalid);
    }
    let url = za_web::parse_url(input)
        .map_err(|_| Error::Invalid("Invalid or restricted HTTP(S) URL"))?;
    if !url
        .port_or_known_default()
        .is_some_and(|p| cfg.web.ports.contains(&p))
    {
        return Err(invalid);
    }
    Ok(url)
}

async fn authorized(home: &Path, project: &Path, job: &Job) -> Result<(WebGateway, Url), Error> {
    let cfg = config(home).map_err(RunError::from)?;
    let dir = run::existing_journal(home, project)?;
    let m = &job.mandate;
    let url = target(&job.task, &cfg)?;
    let trust = trust::current_set(project).await?;
    let granted = za_store::ProjectStore::trust_snapshot(&dir)
        .map_err(RunError::from)?
        .filter(|e| e.action == za_protocol::audit_action::TRUST_GRANTED)
        .and_then(|e| serde_json::from_value::<trust::TrustSet>(e.payload).ok());
    if !m.web
        || m.project_id.as_ref() != Some(&crate::home::project_id(project)?)
        || trust.hash() != m.trust
        || granted.as_ref() != Some(&trust)
        || fingerprint(home, &cfg)? != m.settings
    {
        return Err(Error::Invalid("Schedule permissions changed"));
    }
    let mut web = crate::web::web_config(&cfg.web);
    web.search_endpoint = None;
    let gateway =
        WebGateway::new(web).map_err(|_| Error::Invalid("Web configuration unavailable"))?;
    #[cfg(all(test, feature = "test-hooks"))]
    let gateway = if let Ok(addr) = FIXTURE.try_with(|a| *a) {
        gateway.with_test_resolve(vec![("site.test".into(), addr)])
    } else {
        gateway
    };
    Ok((gateway, url))
}

async fn available(gateway: &WebGateway, url: &Url) -> bool {
    gateway
        .get(url, tokio::time::Instant::now() + Duration::from_secs(10))
        .await
        .result
        .is_ok_and(|body| (200..300).contains(&body.status))
}

pub(super) async fn check(
    db: &mut Connection,
    home: &Path,
    project: &Path,
    id: i64,
    body: &str,
    job: &Job,
    approved: Option<i64>,
) -> Result<(), Error> {
    let Some(slot) = db
        .query_row(
            "SELECT due FROM jobs WHERE id=?1 AND body=?2 AND state='active' AND due<=?3",
            params![id, body, now()],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    if approved.is_some_and(|a| a != slot) {
        return Err(Error::Invalid("Schedule changed"));
    }
    let actual = now();
    let next = job.rule.next(actual, &TimeZone::UTC)?;
    let success = match authorized(home, project, job).await {
        Ok((gateway, url)) => Some(available(&gateway, &url).await),
        Err(Error::Run(RunError::Store(za_store::StoreError::Busy(_)))) => return Ok(()),
        Err(_) => None,
    };
    record(db, id, body, slot, actual, next, success)
}

// The scheduler lock spans the GET. Do not keep a SQLite write lock across
// network I/O. A concurrent pause or cancellation must win over the response.
pub(super) fn record(
    db: &mut Connection,
    id: i64,
    body: &str,
    slot: i64,
    actual: i64,
    next: Option<i64>,
    success: Option<bool>,
) -> Result<(), Error> {
    let (state, outcome, due) = match success {
        Some(true) => ("finished", "http-available", None),
        Some(false) => ("active", "http-waiting", next),
        None => ("paused", "watch-config", None),
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE jobs SET state=?1,due=?2 WHERE id=?3 AND state='active' AND body=?4 AND due=?5",
        params![state, due, id, body, slot],
    )? != 1
    {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO history(job,scheduled,actual,outcome) VALUES(?1,?2,?3,?4)",
        params![id, slot, actual, outcome],
    )?;
    tx.commit()?;
    match success {
        Some(true) => daemon::notify(message!(
            "Job {id} · resource available (HTTP 2xx). Monitoring finished.",
            "Задание {id} · ресурс доступен (HTTP 2xx). Проверки завершены."
        )),
        None => daemon::notify(message!(
            "Job {id} paused. Check trust and web settings.",
            "Задание {id} на паузе. Проверьте доверие и настройки веба."
        )),
        Some(false) => {}
    }
    Ok(())
}

#[cfg(all(test, feature = "test-hooks"))]
tokio::task_local! { pub(super) static FIXTURE: std::net::SocketAddr; }

#[cfg(all(test, feature = "test-hooks"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn get_polls_until_a_real_success_without_exposing_the_body() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let fixture = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            for status in ["503 Service Unavailable", "204 No Content"] {
                let (mut client, _) = server.accept().await.unwrap();
                let mut request = vec![];
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(client.read_u8().await.unwrap());
                }
                assert!(request.starts_with(b"GET /health HTTP/"));
                client
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let gateway = WebGateway::new(za_web::WebConfig {
            ports: vec![addr.port()],
            robots: false,
            host_interval: Duration::ZERO,
            ..Default::default()
        })
        .unwrap()
        .with_test_resolve(vec![("site.test".into(), addr)]);
        let url = Url::parse(&format!("http://site.test:{}/health", addr.port())).unwrap();
        assert!(!available(&gateway, &url).await);
        assert!(available(&gateway, &url).await);
        fixture.await.unwrap();
    }
}
