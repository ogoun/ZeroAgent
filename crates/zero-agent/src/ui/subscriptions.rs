//! Local-only. Never echo proxy URLs, provider errors, sign-in links or account data.
use super::{Code, Shared, check, settings::response};
use crate::subscription::{login, setup};
use axum::{extract::State, http::HeaderMap, response::Response};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status {
        id: u64,
    },
    Save {
        id: u64,
        revision: String,
        route: String,
        proxy: String,
    },
    Login {
        id: u64,
    },
    Catalog {
        id: u64,
    },
    Add {
        id: u64,
        alias: String,
        model: String,
    },
}

pub(super) async fn handle(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let req: Request = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    drop(input);
    let id = match &req {
        Request::Status { id }
        | Request::Save { id, .. }
        | Request::Login { id }
        | Request::Catalog { id }
        | Request::Add { id, .. } => *id,
    };
    if app.session.ready_id() != Some(id) {
        return Err(Code::CONFLICT);
    }
    let result: Result<Value, &'static str> = async {
        let home = &app.home;
        match req {
            Request::Status { .. } => setup::status(home),
            Request::Save {
                revision,
                route,
                proxy,
                ..
            } => setup::save(home, &revision, &route, &proxy),
            Request::Login { .. } => {
                let _ = login(home).await.map_err(|_| "login")?;
                setup::status(home)
            }
            Request::Catalog { .. } => Ok(json!({"models":setup::catalog(home).await?})),
            Request::Add { alias, model, .. } => {
                if !setup::catalog(home).await?.contains(&model) {
                    return Err("empty");
                }
                if app.session.ready_id() != Some(id) {
                    return Err("stale");
                }
                setup::add(home, &alias, &model)
            }
        }
    }
    .await;
    Ok(response(
        result.unwrap_or_else(|error| json!({"error":error})),
    ))
}
