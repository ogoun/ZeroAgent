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
    relay: Option<super::super::gateway::Selection>,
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
    relay: Option<super::super::gateway::Selection>,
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
            && self.form.relay == req.relay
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

// SSH preview and login must agree on the route of the SSH socket.
// A relay node will not dial the agent's TCP address. Do not require a
// public listener, or a matching address family on its direct listener.
fn ssh_bind(listen: SocketAddr, address: SocketAddr, via: bool) -> SocketAddr {
    if !via {
        return listen;
    }
    let ip = if address.is_ipv4() {
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    } else {
        std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)
    };
    SocketAddr::new(ip, listen.port())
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
        ..
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let panel = &app.operators;
    let mut guard = panel.installing.try_lock().map_err(|_| Code::CONFLICT)?;
    *guard = None;
    if let Some(ref route) = form.relay {
        super::super::gateway::node_route(&app, route)?;
    }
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
    let (agent, fingerprint) = match za_operator::install::preview(
        address,
        ssh_bind(listen, address, form.relay.is_some()),
    )
    .await
    {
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
    let mut guard = panel
        .installing
        .clone()
        .try_lock_owned()
        .map_err(|_| Code::CONFLICT)?;
    if !guard.take().is_some_and(|p| p.matches(&req)) {
        return Err(Code::CONFLICT);
    }
    let relay = req
        .relay
        .as_ref()
        .map(|route| super::super::gateway::node_route(&app, route))
        .transpose()?;
    let via = relay.is_some();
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
            operator::setup_ticket(&panel.home, &name, relay)
        };
        (issue(), false)
    })?;
    let (ticket, binding, repair) = match issued {
        Ok(v) => v,
        Err(err) => return Ok(reply(Some(trust_error(err)))),
    };
    {
        let mut records = panel
            .attempts
            .lock()
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        records.push_front(serde_json::json!({"name":name,"relay":via,"pending":true}));
        records.truncate(12);
    }
    // A disconnected browser must not cancel an in-progress SSH install.
    let english = !headers
        .get("x-zeroagent-lang")
        .is_some_and(|lang| lang == "ru");
    let job = async move {
        let _guard = guard;
        let panel = &app.operators;
        let _pending = (!repair).then(|| Pending {
            home: &panel.home,
            name: &name,
            binding: binding.clone(),
        });
        let bind = ssh_bind(listen, credentials.address(), via);
        let result = install(credentials, bind, agent, &ticket, || {
            operator::setup_seen(&panel.home, &name, &binding, repair).is_some()
        })
        .await;
        drop(ticket);
        let body = match result {
            Ok(installed) => {
                // join itself also checks in. Only a later authenticated heartbeat
                // from this enrollment proves the Operator survived SSH disconnect.
                let running =
                    confirmed(|| operator::setup_seen(&panel.home, &name, &binding, repair)).await;
                serde_json::json!({"linux":installed.linux,"running":running,"autostart":installed.autostart})
            }
            Err(za_operator::install::Failure::Boot(issue)) if english => {
                serde_json::json!({"error":issue.english()})
            }
            Err(za_operator::install::Failure::Join) if via => {
                let message = if english {
                    "No registration through Relay. Check outbound HTTPS, DNS, certificate and WebSocket routing on the node."
                } else {
                    "Нет регистрации через Relay. Проверьте исходящий HTTPS, DNS, сертификат и маршрут WebSocket с узла."
                };
                serde_json::json!({"error":message})
            }
            Err(error) => serde_json::json!({"error":error.to_string()}),
        };
        if let Ok(mut records) = panel.attempts.lock()
            && let Some(entry) = records.front_mut()
        {
            *entry = serde_json::json!({"name":name,"relay":via,"result":body});
        }
        response(body)
    };
    tokio::spawn(job)
        .await
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)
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
