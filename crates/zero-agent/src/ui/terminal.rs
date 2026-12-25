//! Same-origin socket, one use only. The session proof stays in the paired tab.
use super::{
    Code, Credential, Duration, HeaderMap, Instant, IntoResponse, Response, Shared, State, header,
    same, single, token,
};
use crate::relay::browser::{Action, Query};
use axum::extract::{
    Path, WebSocketUpgrade,
    ws::{Message, WebSocket},
};
use serde::Deserialize;
use tokio::time::timeout;

pub(super) fn idle() -> bool {
    SOCKETS.available_permits() == 2
}
static SOCKETS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    session: String,
    peer: String,
    project: String,
}

pub(super) struct Ticket {
    target: Target,
    id: String,
    secret: String,
    created: Instant,
    device: tokio::sync::watch::Receiver<()>,
}

pub(super) async fn issue(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    let device = app
        .auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .authorize(&headers, Credential::Tab)?
        .viewers
        .subscribe();
    let target: Target = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    if ![&target.session, &target.peer, &target.project]
        .into_iter()
        .all(|s| za_peer::valid_name(s))
    {
        return Err(Code::BAD_REQUEST);
    }
    let id = uuid::Uuid::now_v7().to_string();
    let secret = token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let data = serde_json::json!({"id":id,"secret":secret}).to_string();
    *app.terminal
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)? = Some(Ticket {
        target,
        id,
        secret,
        created: Instant::now(),
        device,
    });
    Ok(([(header::CONTENT_TYPE, "application/json")], data).into_response())
}

pub(super) async fn open(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Code> {
    if single(&headers, "origin") != Some(app.origin.as_str()) {
        return Err(Code::FORBIDDEN);
    }
    let viewer = app
        .auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .by_cookie(&headers)
        .ok_or(Code::UNAUTHORIZED)?
        .viewers
        .subscribe();
    let permit = SOCKETS.try_acquire().map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let mut ticket = app
        .terminal
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .take_if(|t| {
            t.created.elapsed() < Duration::from_secs(15)
                && same(&t.id, &id)
                && viewer.same_channel(&t.device)
        })
        .ok_or(Code::UNAUTHORIZED)?;
    Ok(ws
        .max_message_size(1024)
        .max_frame_size(1024)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            let Ok(Some(Ok(Message::Text(secret)))) =
                timeout(Duration::from_secs(5), socket.recv()).await
            else {
                return;
            };
            if same(&ticket.secret, &secret) {
                tokio::select! {
                    biased;
                    _ = ticket.device.changed() => (),
                    _ = serve(&app, &mut socket, ticket.target) => (),
                }
            }
        }))
}

async fn serve(app: &Shared, socket: &mut WebSocket, target: Target) {
    let mut cwd = String::new();
    let mut line = "help".to_owned();
    for _ in 0..256 {
        let result = app
            .network
            .request(Action::Query {
                session: target.session.clone(),
                peer: target.peer.clone(),
                query: Query::Terminal {
                    project: target.project.clone(),
                    cwd: cwd.clone(),
                    line,
                },
            })
            .await;
        if let Some(dir) = result["cwd"].as_str() {
            cwd = dir.to_owned();
        }
        let frame = Message::Text(result.to_string().into());
        if !matches!(
            timeout(Duration::from_secs(5), socket.send(frame)).await,
            Ok(Ok(()))
        ) {
            break;
        }
        match timeout(Duration::from_secs(90), socket.recv()).await {
            Ok(Some(Ok(Message::Text(text)))) if text.trim() != "exit" => line = text.to_string(),
            _ => break,
        }
    }
}
