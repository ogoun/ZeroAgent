//! Local, stateless display. Receives only text already visible to the paired browser.
use super::{Code, Shared, asset, check};
use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use tokio::sync::Semaphore;

static RENDERS: Semaphore = Semaphore::const_new(2);

pub(super) async fn render(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let source = serde_json::from_str::<String>(&input).map_err(|_| Code::BAD_REQUEST)?;
    if source.len() > 256 * 1024 {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let permit = RENDERS.try_acquire().map_err(|_| Code::TOO_MANY_REQUESTS)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let html = zero_markdown::chat::render_html(&source);
        if html.len() > 2 * 1024 * 1024 {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
        Ok((
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({"html":html}).to_string(),
        )
            .into_response())
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
}

pub(super) async fn highlight() -> Response {
    asset(
        "text/css; charset=utf-8",
        zero_markdown::highlight::highlight_css(),
    )
}
