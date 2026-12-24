//! Ephemeral credentials and a one-use invitation for exactly one host.
use super::{Code, HeaderMap, IntoResponse, Response, Shared, State, check, header, operator};
use serde::Deserialize;
use std::{net::SocketAddr, path::Path};
use za_operator::install::{Login, install};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    name: String,
    proof: String,
    listen: SocketAddr,
    agent: SocketAddr,
    start: bool,
    credentials: Login,
    autostart: bool,
}

struct Pending<'a> {
    home: &'a Path,
    name: &'a str,
    binding: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        // Only revoke this invitation. A successful enrollment changes the
        // binding and must survive an interrupted SSH response.
        let _ = operator::change(self.home, self.name, &self.binding, |hub| {
            hub.revoke(self.name)
        });
    }
}

fn reply(error: Option<String>) -> Response {
    response(serde_json::json!({"error":error}))
}
fn response(body: serde_json::Value) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    id: u64,
    address: SocketAddr,
    listen: SocketAddr,
    start: bool,
}

pub(super) struct Approval {
    form: Preview,
    issued: std::time::Instant,
    proof: String,
    fingerprint: String,
    agent: SocketAddr,
}

impl Approval {
    fn matches(&self, req: &Request) -> bool {
        self.issued.elapsed() < std::time::Duration::from_secs(300)
            && req.autostart
            && self.form.id == req.id
            && self.form.address == req.credentials.address()
            && self.form.listen == req.listen
            && self.form.start == req.start
            && self.agent == req.agent
            && self.proof == req.proof
            && self.fingerprint == req.credentials.fingerprint()
    }
}

fn trust_error(error: za_operator::Error) -> String {
    match error {
        za_operator::Error::Untrusted => {
            "Ключ SSH узла изменился. Установка остановлена до проверки администратором."
                .to_string()
        }
        _ => error.to_string(),
    }
}

pub(in crate::ui) async fn preview(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let form @ Preview {
        id,
        address,
        listen,
        start,
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let panel = &app.operators;
    let mut guard = panel.installing.try_lock().map_err(|_| Code::CONFLICT)?;
    *guard = None;
    let ready = app.session.with_ready(id, |_| {
        let ok = panel.serving.lock().ok().is_some_and(|mut s| {
            s.check();
            match &s.active {
                Some(v) => v.address == listen && !v.worker.is_finished(),
                None => start && listen.port() != 0 && !listen.ip().is_multicast(),
            }
        });
        (ok, false)
    })?;
    if !ready {
        return Err(Code::CONFLICT);
    }
    let (agent, fingerprint) = match za_operator::install::preview(address, listen).await {
        Ok(v) => v,
        Err(e) => return Ok(reply(Some(e.to_string()))),
    };
    app.session.with_ready(id, |_| {
        let result = match operator::ssh_key(&panel.home, address, &fingerprint, false) {
            Ok(known) => {
                let proof=za_protocol::RunId::new().to_string();
                let body=serde_json::json!({"agent":agent,"fingerprint":fingerprint,"known":known,"proof":proof});
                *guard=Some(Approval{form,issued:std::time::Instant::now(),proof,fingerprint,agent});
                response(body)
            }
            Err(e) => reply(Some(trust_error(e))),
        };
        (result, false)
    })
}

pub(in crate::ui) async fn submit(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    let input = Zeroizing::new(input);
    check(&app, &headers)?;
    let req: Request = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    drop(input);
    let panel = &app.operators;
    let mut guard = panel.installing.try_lock().map_err(|_| Code::CONFLICT)?;
    if !guard.take().is_some_and(|p| p.matches(&req)) {
        return Err(Code::CONFLICT);
    }
    let Request {
        id,
        name,
        agent,
        listen,
        start,
        credentials,
        ..
    } = req;
    let issued = app.session.with_ready(id, |_| {
        let issue = || {
            let mut receiver = panel
                .serving
                .lock()
                .map_err(|_| za_operator::Error::Storage)?;
            receiver.check();
            if start && receiver.active.is_none() {
                if listen.port() == 0 {
                    return Err(za_operator::Error::Offline);
                }
                receiver.start(&panel.home, listen)?;
            }
            if receiver
                .active
                .as_ref()
                .is_none_or(|v| v.address != listen || v.worker.is_finished())
            {
                return Err(za_operator::Error::Offline);
            }
            operator::ssh_key(
                &panel.home,
                credentials.address(),
                credentials.fingerprint(),
                true,
            )?;
            operator::issue(&panel.home, &name)
        };
        (issue(), false)
    })?;
    let (ticket, binding) = match issued {
        Ok(v) => v,
        Err(err) => return Ok(reply(Some(trust_error(err)))),
    };
    let pending = Pending {
        home: &panel.home,
        name: &name,
        binding,
    };
    let result = install(credentials, listen, agent, &ticket, || {
        operator::installed_seen(&panel.home, &name, &pending.binding).is_some()
    })
    .await;
    drop(ticket);
    Ok(match result {
        Ok(installed) => {
            // join itself also checks in. Only a later authenticated heartbeat
            // from this enrollment proves the Operator survived SSH disconnect.
            let running =
                confirmed(|| operator::installed_seen(&panel.home, &name, &pending.binding)).await;
            response(
                serde_json::json!({"linux":installed.linux,"running":running,"autostart":installed.autostart}),
            )
        }
        Err(za_operator::install::Failure::Boot(issue))
            if !headers
                .get("x-zeroagent-lang")
                .is_some_and(|lang| lang == "ru") =>
        {
            reply(Some(issue.english().to_owned()))
        }
        Err(error) => reply(Some(error.to_string())),
    })
}

async fn confirmed(seen: impl Fn() -> Option<u64>) -> bool {
    let Ok(after) = operator::now() else {
        return false;
    };
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if seen().is_some_and(|at| at > after) {
            return true;
        }
    }
    false
}
