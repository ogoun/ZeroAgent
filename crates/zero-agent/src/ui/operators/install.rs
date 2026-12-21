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
    listen: SocketAddr,
    credentials: Login,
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
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        serde_json::json!({"error":error}).to_string(),
    )
        .into_response()
}

pub(in crate::ui) async fn submit(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    let input = Zeroizing::new(input);
    check(&app, &headers)?;
    let Request {
        id,
        name,
        listen,
        credentials,
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    drop(input);
    let panel = &app.operators;
    let _guard = panel.installing.try_lock().map_err(|_| Code::CONFLICT)?;
    let issued = app.session.with_ready(id, |_| {
        let running = panel.serving.lock().ok().is_some_and(|s| {
            s.as_ref().is_some_and(|v| {
                v.address == listen && !v.worker.is_finished() && !listen.ip().is_unspecified()
            })
        });
        let issued = if running {
            operator::issue(&panel.home, &name)
        } else {
            Err(za_operator::Error::Offline)
        };
        (issued, false)
    })?;
    let (ticket, binding) = match issued {
        Ok(v) => v,
        Err(err) => return Ok(reply(Some(err.to_string()))),
    };
    let pending = Pending {
        home: &panel.home,
        name: &name,
        binding,
    };
    let result = install(credentials, listen, &ticket, || {
        operator::installed(&panel.home, &name, &pending.binding)
    })
    .await;
    drop(ticket);
    Ok(reply(result.err().map(|e| e.to_string())))
}
