//! Локальный сервер bfg ui. Управление требует обмена одноразовой пары.
pub(crate) mod activity;
pub(crate) mod components;
mod rooms;
pub(crate) use rooms::open_project;
mod devices;
pub(crate) mod dialog;
mod distribution;
mod instances;
pub use instances::list;
pub(crate) mod gateway;
mod upgrade;
pub use dialog::in_language;
pub mod human;
pub(crate) mod important;
pub(crate) mod labels;
mod markdown;
mod memory;
mod metrics;
mod operators;
mod otlp;
pub(crate) mod profile;
pub mod reflect;
mod replay;
mod resources;
pub(crate) mod results;
mod settings;
mod subscriptions;
mod templates;
mod terminal;
mod workspace;

use crate::schedule::daemon::Service;
use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode as Code, header},
    middleware::{self, Next},
    response::{IntoResponse, Response, Sse, sse::KeepAlive},
    routing::{get, post},
};
use serde::Deserialize;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' blob:; media-src blob:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'";
const TTL: Duration = Duration::from_secs(300);

fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| {
        io::Error::other(crate::interactive::copy(
            "no source of random bytes",
            "нет источника случайных чисел",
        ))
    })?;
    Ok(bytes)
}

fn token() -> io::Result<String> {
    Ok(blake3::Hash::from_bytes(random()?).to_hex().to_string())
}

enum Credential<'a> {
    Invitation(&'a str),
    Tab,
    Reopen,
}

struct Auth {
    viewers: tokio::sync::watch::Sender<()>,
    launch: Option<String>,
    created: Instant,
    cookie: String,
    proof: String,
    instance: String,
    reopen: String,
    failures: FailureWindow,
}

#[derive(Default)]
struct FailureWindow {
    since: Option<Instant>,
    count: u8,
}

impl FailureWindow {
    fn limited(&mut self) -> bool {
        if self
            .since
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            self.since = Some(Instant::now());
            self.count = 0;
        }
        self.count >= 6
    }

    fn reject(&mut self) -> Code {
        if self.limited() {
            return Code::TOO_MANY_REQUESTS;
        }
        self.count += 1;
        Code::UNAUTHORIZED
    }
}

impl Auth {
    fn new(port: u16) -> io::Result<Self> {
        let n = u32::from_le_bytes(random()?[..4].try_into().expect("4 bytes"));
        Ok(Self {
            viewers: tokio::sync::watch::Sender::new(()),
            launch: Some(format!("{}.{:08}", token()?, n % 100_000_000)),
            cookie: format!("za_{port}={}", token()?),
            proof: token()?,
            instance: token()?,
            reopen: token()?,
            created: Instant::now(),
            failures: FailureWindow::default(),
        })
    }

    fn authenticate(
        &mut self,
        headers: &HeaderMap,
        credential: Credential<'_>,
    ) -> Result<(), Code> {
        let (header, expected) = match credential {
            Credential::Invitation(raw) => {
                if self.failures.limited() {
                    return Err(Code::TOO_MANY_REQUESTS);
                }
                if self.created.elapsed() < TTL
                    && self.launch.as_deref().is_some_and(|v| same(v, raw))
                {
                    self.launch = None;
                    return Ok(());
                }
                return Err(self.failures.reject());
            }
            Credential::Tab => ("x-zeroagent", &self.proof),
            Credential::Reopen => ("x-zeroagent-reopen", &self.reopen),
        };
        if self.launch.is_none()
            && single(headers, header).is_some_and(|v| same(v, expected))
            && single(headers, "cookie")
                .is_some_and(|v| v.split(';').any(|kv| same(kv.trim(), &self.cookie)))
        {
            return Ok(());
        }
        Err(self.failures.reject())
    }

    fn signed_in(&self) -> Response {
        let cookie = format!(
            "{}; Path=/api; SameSite=Strict; HttpOnly; Max-Age=604800",
            self.cookie
        );
        let mut response = ([(header::SET_COOKIE, cookie)], self.proof.clone()).into_response();
        let handle = format!("{}.{}", self.instance, self.reopen);
        response
            .headers_mut()
            .insert("x-zeroagent-reopen", handle.parse().expect("hex"));
        response
    }
}

fn same(a: &str, b: &str) -> bool {
    blake3::hash(a.as_bytes()) == blake3::hash(b.as_bytes())
}

type Shared = Arc<App>;
struct App {
    session: dialog::Session,
    common: Arc<Common>,
    rooms: rooms::Rooms,
    parent: Option<std::sync::Weak<App>>,
}
impl std::ops::Deref for App {
    type Target = Common;
    fn deref(&self) -> &Common {
        &self.common
    }
}
struct Common {
    home: PathBuf,
    host: String,
    origin: String,
    auth: Mutex<devices::Devices>,
    relay: gateway::Manager,
    metrics: Option<metrics::Key>,
    network: crate::relay::browser::Network,
    terminal: Mutex<Option<terminal::Ticket>>,
    operators: operators::Panel,
    updates: upgrade::Updates,
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    let value = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(value)
}

async fn boundary(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let valid_host = single(headers, "host") == Some(app.host.as_str())
        && req.uri().authority().is_none_or(|a| a.as_str() == app.host);
    let valid_origin = if req.method().is_safe() && !headers.contains_key("origin") {
        true
    } else {
        single(headers, "origin") == Some(app.origin.as_str())
    };
    let main_page = valid_host && valid_origin && req.uri().path() == "/" && req.method() == "GET";
    let _operation = if req.uri().path() != "/api/upgrade" {
        let Ok(guard) = app.updates.gate.try_read() else {
            return Code::SERVICE_UNAVAILABLE.into_response();
        };
        Some(guard)
    } else {
        None
    };
    let mut response = if !valid_host || !valid_origin {
        Code::FORBIDDEN.into_response()
    } else {
        next.run(req).await
    };
    if main_page
        && app
            .updates
            .started
            .load(std::sync::atomic::Ordering::Acquire)
        && let Ok(value) = HeaderValue::from_str(&app.updates.cycle)
    {
        response.headers_mut().insert("x-bfg-cycle", value);
        response.headers_mut().insert(
            "x-bfg-version",
            HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
        );
    }
    for (name, value) in [
        ("content-security-policy", CSP),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        (
            "permissions-policy",
            if main_page {
                "camera=(), microphone=(self), geolocation=(), on-device-speech-recognition=(self)"
            } else {
                "camera=(), microphone=(), geolocation=(), on-device-speech-recognition=()"
            },
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn pair(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    app.auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .pair(&headers, &input)
}

// Only a browser that already redeemed the invitation has both the HttpOnly
// cookie and the separate, origin-bound handle. Never accept either alone.
async fn reopen(State(app): State<Shared>, headers: HeaderMap) -> Result<Response, Code> {
    let mut devices = app.auth.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let auth = devices.authorize(&headers, Credential::Reopen)?;
    // Tabs of the paired profile share a device proof. Rotating it here would
    // invalidate a sibling tab between reconnects or during a room switch.
    Ok(auth.signed_in())
}

async fn index(State(app): State<Shared>) -> Result<axum::response::Html<String>, Code> {
    let devices = app.auth.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let auth = &devices.owner;
    let page = include_str!("ui/assets/index.html");
    // A public identifier prevents reusing browser state after a port is recycled.
    let instance = if auth.launch.is_none() {
        format!(" data-bfg=\"{}\"", auth.instance)
    } else {
        String::new()
    };
    let page = page.replacen(
        "<html ",
        &format!(
            "<html{instance} data-version=\"{}\" ",
            env!("CARGO_PKG_VERSION")
        ),
        1,
    );
    Ok(axum::response::Html(page))
}

fn check(app: &App, headers: &HeaderMap) -> Result<(), Code> {
    app.auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .authorize(headers, Credential::Tab)
        .map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    name: String,
    text: Option<String>,
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Upload {
    Single(Attachment),
    Many(Vec<Attachment>),
}

impl Upload {
    fn parse(self) -> Option<za_agent::TextAttachment> {
        let files = match self {
            Self::Single(f) => vec![f],
            Self::Many(fs) => fs,
        };
        if files.is_empty() || files.len() > za_llm::vision::MAX_IMAGES {
            return None;
        }
        let items = files
            .into_iter()
            .map(|f| match (f.text, f.image) {
                (Some(text), None) => za_agent::TextAttachment::new(f.name, text),
                (None, Some(url)) => za_agent::TextAttachment::picture(f.name, &url),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        za_agent::TextAttachment::join(items)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: u64,
    delivery: Option<uuid::Uuid>,
    kind: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    composer: bool,
    attachment: Option<Upload>,
    worker: Option<dialog::WorkerTarget>,
}

async fn act(State(app): State<Shared>, request: Request) -> Result<Code, Code> {
    check(&app, request.headers())?;
    app.session.set_language(request.headers());
    let input = axum::body::to_bytes(request.into_body(), 12 * 1024 * 1024)
        .await
        .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
    let Action {
        id,
        delivery,
        kind,
        text,
        composer,
        attachment,
        worker,
    } = serde_json::from_slice(&input).map_err(|_| Code::BAD_REQUEST)?;
    if delivery.is_some()
        && !matches!(
            kind.as_str(),
            "queue" | "interrupt" | "correct" | "correct_now"
        )
    {
        return Err(Code::BAD_REQUEST);
    }
    if worker.is_some()
        != matches!(
            kind.as_str(),
            "cancel_worker"
                | "pause_worker"
                | "resume_worker"
                | "correct_worker"
                | "correct_worker_now"
        )
    {
        return Err(Code::BAD_REQUEST);
    }
    let attachment = if let Some(file) = attachment {
        let task = text.trim();
        if kind != "reply" || task.is_empty() || task.starts_with(['/', '@']) {
            return Err(Code::BAD_REQUEST);
        }
        Some(Box::new(
            tokio::task::spawn_blocking(move || file.parse())
                .await
                .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                .ok_or(Code::BAD_REQUEST)?,
        ))
    } else {
        None
    };
    let ok = match kind.as_str() {
        "reply"
            if matches!(text.split_whitespace().next(), Some("/exit" | "/quit"))
                && app.session.ready_id() == Some(id)
                && !app.rooms.idle() =>
        {
            app.session.emit("note",if app.session.is_russian(){
                "Другие проекты работают или ждут ответа. Перед выходом проверьте «Все проекты»."
            }else{
                "Other projects are running or waiting for you. Check All projects before exiting."
            }.to_owned());
            return Err(Code::CONFLICT);
        }
        "dismiss" if text.is_empty() && worker.is_none() => app.session.dismiss(id),
        "reply" if !text.contains('\0') && text.len() <= 32768 => {
            app.session.accept(id, text, attachment, composer)
        }
        "task_mode" if !composer && text.len() <= 32 => {
            let (from, to) = text.split_once(' ').ok_or(Code::BAD_REQUEST)?;
            let parse = |s: &str| {
                serde_json::from_value::<za_protocol::RunMode>(s.into())
                    .ok()
                    .filter(|m| m.is_task_mode())
                    .ok_or(Code::BAD_REQUEST)
            };
            let mode = dialog::Steering::TaskMode(parse(from)?, parse(to)?);
            app.session.input(id, mode, String::new()).await
        }
        "pause" | "cancel" | "cancel_worker" | "pause_worker" | "resume_worker"
            if text.is_empty() =>
        {
            let action = match kind.as_str() {
                "pause" | "pause_worker" => za_store::StopAction::Pause,
                "resume_worker" => za_store::StopAction::Resume,
                _ => za_store::StopAction::Cancel,
            };
            app.session.control(id, action, worker, None).await
        }
        "correct_worker" | "correct_worker_now"
            if !text.contains('\0') && !text.trim().is_empty() && text.len() <= 2048 =>
        {
            let mode = if kind == "correct_worker_now" {
                za_agent::InputMode::Interrupt
            } else {
                za_agent::InputMode::Queue
            };
            app.session
                .control(
                    id,
                    za_store::StopAction::Correct,
                    worker,
                    Some((text, mode)),
                )
                .await
        }
        _ if !text.contains('\0') && !text.trim().is_empty() && text.len() <= 32768 => {
            use dialog::Steering::{Correction, Message};
            use za_agent::InputMode::{Interrupt, Queue};
            let mode = match kind.as_str() {
                "queue" => Message(Queue),
                "interrupt" => Message(Interrupt),
                "correct" => Correction(Queue),
                "correct_now" => Correction(Interrupt),
                _ => return Err(Code::BAD_REQUEST),
            };
            if let Some(key) = delivery {
                app.session
                    .deliver(id, mode, text, key, blake3::hash(&input))
                    .await
            } else {
                app.session.input(id, mode, text).await
            }
        }
        _ => return Err(Code::BAD_REQUEST),
    };
    if ok {
        Ok(Code::ACCEPTED)
    } else {
        Err(Code::CONFLICT)
    }
}

async fn tree(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let id = serde_json::from_str::<u64>(&input).map_err(|_| Code::BAD_REQUEST)?;
    let data = app.session.tree(id).await?;
    let body = serde_json::to_vec(&data).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

async fn timeline(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let id = serde_json::from_str::<u64>(&input).map_err(|_| Code::BAD_REQUEST)?;
    let body = app.session.timeline(id).await?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

async fn events(State(app): State<Shared>, headers: HeaderMap) -> Result<Response, Code> {
    use futures_util::StreamExt;
    let mut viewer = app
        .auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .authorize(&headers, Credential::Tab)?
        .viewers
        .subscribe();
    let after = if headers.contains_key("last-event-id") {
        single(&headers, "last-event-id")
            .and_then(|v| v.parse().ok())
            .filter(|&n| app.session.valid_cursor(n))
            .ok_or(Code::BAD_REQUEST)?
    } else {
        0
    };
    let ru = headers.get("x-zeroagent-lang").is_some_and(|v| v == "ru");
    let mut response = Sse::new(app.session.stream(after, ru).take_until(async move {
        let _ = viewer.changed().await;
    }))
    .keep_alive(KeepAlive::default().interval(Duration::from_secs(1)))
    .into_response();
    if app.relay.configured() {
        response
            .headers_mut()
            .insert("x-relay", HeaderValue::from_static("1"));
    }
    if app.operators.configured() {
        response
            .headers_mut()
            .insert("x-operators", HeaderValue::from_static("1"));
    }
    Ok(response)
}

fn asset(kind: &'static str, data: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], Body::from(data)).into_response()
}

async fn daemon_status(State(app): State<Shared>, headers: HeaderMap) -> Result<Response, Code> {
    check(&app, &headers)?;
    let status = app
        .session
        .scheduler
        .as_ref()
        .ok_or(Code::NOT_FOUND)?
        .status();
    let body = serde_json::to_vec(&status).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

async fn peers(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let request = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let data = if matches!(request, crate::relay::browser::Action::Connect {}) {
        let _guard = app
            .session
            .memory
            .probe
            .try_lock()
            .map_err(|_| Code::CONFLICT)?;
        dialog::with_memory_profile(&app.session, app.network.request(request)).await
    } else {
        app.network.request(request).await
    };
    let body = serde_json::to_vec(&data).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

// Both language variants use the same explicit allowlist. No filesystem reads.
macro_rules! script_routes {
    ($router:expr, $($name:literal),+ $(,)?) => {{
        const JS: &str = "text/javascript; charset=utf-8";
        $router
        $(
            .route(concat!("/", $name), get(|| async { asset(JS, include_str!(concat!("ui/assets/", $name))) }))
            .route(concat!("/ru/", $name), get(|| async { asset(JS, include_str!(concat!("ui/assets/ru/", $name))) }))
        )+
    }};
}

fn routes(app: Shared) -> Router {
    use axum::routing::any;
    inner_routes(app.clone())
        .route(
            "/api/rooms",
            post(rooms::handle)
                .layer(DefaultBodyLimit::max(512))
                .with_state(app.clone()),
        )
        .route(
            "/api/project/{room}/{method}",
            any(rooms::dispatch).with_state(app.clone()),
        )
        .layer(middleware::from_fn_with_state(app.clone(), boundary))
}

fn inner_routes(app: Shared) -> Router {
    let mut router = script_routes!(
        Router::new(),
        "access.js",
        "projectNav.js",
        "training.js",
        "newProject.js",
        "upgrade.js",
        "answerChoices.js",
        "taskMode.js",
        "delivery.js",
        "agenda.js",
        "agentImport.js",
        "reportReview.js",
        "app.js",
        "results.js",
        "artifact.js",
        "attachment.js",
        "uploads.js",
        "auditView.js",
        "commands.js",
        "contextView.js",
        "csv.js",
        "dictation.js",
        "devices.js",
        "relaySetup.js",
        "sessionLink.js",
        "reference.js",
        "Tree.js",
        "viewMode.js",
        "evidence.js",
        "feedCard.js",
        "fileChecks.js",
        "fileCompare.js",
        "fileEditor.js",
        "fileExcerpt.js",
        "fileFind.js",
        "fileHistory.js",
        "fileMigrations.js",
        "fileNotes.js",
        "fileRecords.js",
        "fileReplay.js",
        "fileStudies.js",
        "fileText.js",
        "finder.js",
        "knowledge.js",
        "markdown.js",
        "memory.js",
        "projectMemory.js",
        "memoryHistory.js",
        "models.js",
        "subscriptions.js",
        "operatorAlerts.js",
        "operatorInstall.js",
        "operatorRoute.js",
        "operatorNodes.js",
        "operatorDirectory.js",
        "operatorTasks.js",
        "operatorFleet.js",
        "operators.js",
        "peers.js",
        "policyView.js",
        "progressView.js",
        "projects.js",
        "resources.js",
        "settings.js",
        "skills.js",
        "taskDetails.js",
        "templates.js",
        "timeline.js",
        "utilities.js",
        "utilityRecipe.js",
        "wiki.js",
        "workspace.js",
    );
    if app.session.scheduler.is_some() {
        router = router.route("/api/daemon", get(daemon_status));
    }
    if app.metrics.is_some() {
        router = router.route("/metrics", get(metrics::scrape));
    }
    router
        .route(
            "/api/markdown",
            post(markdown::render).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route(
            "/markdown.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/markdown.css"),
                )
            }),
        )
        .route("/highlight.css", get(markdown::highlight))
        .route(
            "/login.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/login.css"),
                )
            }),
        )
        .route(
            "/composer.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/composer.css"),
                )
            }),
        )
        .route(
            "/attachment.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/attachment.css"),
                )
            }),
        )
        .route(
            "/dictation.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/dictation.css"),
                )
            }),
        )
        .route(
            "/pdf.js",
            get(|| async {
                asset(
                    "text/javascript; charset=utf-8",
                    include_str!("ui/assets/pdf.js"),
                )
            }),
        )
        .route(
            "/pdf.worker.js",
            get(|| async {
                asset(
                    "text/javascript; charset=utf-8",
                    include_str!("ui/assets/pdf.worker.js"),
                )
            }),
        )
        .route(
            "/pdf-license.txt",
            get(|| async {
                asset(
                    "text/plain; charset=utf-8",
                    include_str!("ui/assets/pdf-license.txt"),
                )
            }),
        )
        .route(
            "/results.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/results.css"),
                )
            }),
        )
        .route(
            "/artifact.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/artifact.css"),
                )
            }),
        )
        .route(
            "/wiki.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/wiki.css"),
                )
            }),
        )
        .route(
            "/utilities.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/utilities.css"),
                )
            }),
        )
        .route(
            "/fileFind.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/fileFind.css"),
                )
            }),
        )
        .route(
            "/workspace.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/workspace.css"),
                )
            }),
        )
        .route(
            "/api/file-edit",
            post(workspace::editor::save).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/workspace",
            post(workspace::show).layer(DefaultBodyLimit::max(16384)),
        )
        .route(
            "/api/templates",
            post(templates::show).layer(DefaultBodyLimit::max(16384)),
        )
        .route(
            "/templates.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/templates.css"),
                )
            }),
        )
        .route(
            "/threads.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/threads.css"),
                )
            }),
        )
        .route(
            "/training.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/training.css"),
                )
            }),
        )
        .route(
            "/newProject.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/newProject.css"),
                )
            }),
        )
        .route(
            "/projects.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/projects.css"),
                )
            }),
        )
        .route(
            "/knowledge.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/knowledge.css"),
                )
            }),
        )
        .route(
            "/feedCard.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/feedCard.css"),
                )
            }),
        )
        .route(
            "/palette.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/palette.css"),
                )
            }),
        )
        .route(
            "/contextView.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/contextView.css"),
                )
            }),
        )
        .route(
            "/evidence.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/evidence.css"),
                )
            }),
        )
        .route(
            "/progressView.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/progressView.css"),
                )
            }),
        )
        .route(
            "/resources.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/resources.css"),
                )
            }),
        )
        .route(
            "/answer.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/answer.css"),
                )
            }),
        )
        .route(
            "/plan.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/plan.css"),
                )
            }),
        )
        .route(
            "/agenda.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/agenda.css"),
                )
            }),
        )
        .route(
            "/skills.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/skills.css"),
                )
            }),
        )
        .route(
            "/taskDetails.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/taskDetails.css"),
                )
            }),
        )
        .route(
            "/api/operator-alerts",
            post(operators::warnings).layer(DefaultBodyLimit::max(32)),
        )
        .route(
            "/api/operator-preview",
            post(operators::install::preview).layer(DefaultBodyLimit::max(512)),
        )
        .route(
            "/api/operator-install",
            post(operators::install::submit).layer(DefaultBodyLimit::max(24576)),
        )
        .route(
            "/api/operators",
            post(operators::settings).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
        )
        .route(
            "/operators.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    concat!(
                        include_str!("ui/assets/operators.css"),
                        "\n",
                        include_str!("ui/assets/directory.css")
                    ),
                )
            }),
        )
        .route(
            "/settings.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/settings.css"),
                )
            }),
        )
        .route(
            "/api/subscriptions",
            post(subscriptions::handle).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/settings",
            post(settings::show).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/memory.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/memory.css"),
                )
            }),
        )
        .route(
            "/projectMemory.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/projectMemory.css"),
                )
            }),
        )
        .route(
            "/memoryHistory.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/memoryHistory.css"),
                )
            }),
        )
        .route(
            "/api/report",
            post(memory::report).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/agent-import",
            post(memory::agent_import).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/api/memory",
            post(memory::settings).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/", get(index))
        .route(
            "/start.js",
            get(|| async {
                asset(
                    "text/javascript; charset=utf-8",
                    include_str!("ui/assets/start.js"),
                )
            }),
        )
        .route(
            "/appearance.js",
            get(|| async {
                asset(
                    "text/javascript; charset=utf-8",
                    include_str!("ui/assets/appearance.js"),
                )
            }),
        )
        .route(
            "/appearance.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/appearance.css"),
                )
            }),
        )
        .route(
            "/relay.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/relay.css"),
                )
            }),
        )
        .route(
            "/phone.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    concat!(
                        include_str!("ui/assets/layout.css"),
                        "\n",
                        include_str!("ui/assets/phone.css")
                    ),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async { asset("text/css; charset=utf-8", include_str!("ui/assets/app.css")) }),
        )
        .route(
            "/licenses.txt",
            get(|| async {
                asset(
                    "text/plain; charset=utf-8",
                    concat!(
                        include_str!("ui/assets/licenses.txt"),
                        "\n",
                        include_str!("ui/markdown-notices.txt"),
                        "\n",
                        include_str!("ui/search-notices.txt")
                    ),
                )
            }),
        )
        .route(
            "/tree.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/tree.css"),
                )
            }),
        )
        .route(
            "/timeline.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/timeline.css"),
                )
            }),
        )
        .route(
            "/api/timeline",
            post(timeline).layer(DefaultBodyLimit::max(32)),
        )
        .route(
            "/peers.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("ui/assets/peers.css"),
                )
            }),
        )
        .route("/api/peers", post(peers).layer(DefaultBodyLimit::max(4096)))
        .route("/api/pair", post(pair).layer(DefaultBodyLimit::max(160)))
        .route("/api/reopen", post(reopen))
        .route(
            "/api/relay",
            post(gateway::manage).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/api/terminals",
            post(terminal::issue).layer(DefaultBodyLimit::max(512)),
        )
        .route("/api/terminals/{id}", get(terminal::open))
        .route(
            "/api/upgrade",
            post(upgrade::handle).layer(DefaultBodyLimit::max(5 * 1024 * 1024)),
        )
        .route("/api/act", post(act))
        .route("/api/tree", post(tree).layer(DefaultBodyLimit::max(32)))
        .route("/api/events", get(events))
        .with_state(app)
}

#[derive(clap::Args, Debug, Default)]
pub struct Telemetry {
    #[arg(long, hide = true)]
    ui_handoff: bool,
    /// Открыть локальные счётчики Prometheus с отдельным ключом ZA_HOME/metrics.token.
    #[arg(long)]
    metrics: bool,
    /// Отправлять сводные метрики по OTLP/HTTP JSON на 127.0.0.1:PORT/v1/metrics.
    #[arg(long, value_name = "PORT")]
    otlp_port: Option<std::num::NonZeroU16>,
}

pub async fn serve(home: PathBuf, port: u16, telemetry: Telemetry) -> io::Result<()> {
    serve_with(home, port, None, telemetry).await
}

pub async fn daemon(
    home: PathBuf,
    projects: Vec<PathBuf>,
    headless: bool,
    port: u16,
    telemetry: Telemetry,
) -> io::Result<()> {
    let service = Service::new(projects)?;
    if !headless {
        return serve_with(home, port, Some(service), telemetry).await;
    }
    let _operators = crate::operator::listener::startup(&home);
    let task = service.start(home)?;
    tokio::select! {
        ()=shutdown()=>{},
        ()=finished(&task)=>{},
    };
    service.stop();
    task.join().map_err(|_| {
        io::Error::other(crate::interactive::copy(
            "scheduler interrupted",
            "планировщик прерван",
        ))
    })
}

async fn finished(thread: &std::thread::JoinHandle<()>) {
    while !thread.is_finished() {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        return tokio::select! {
            ()=crate::run::ctrl_c()=>{},
            _=term.recv()=>{},
        };
    }
    crate::run::ctrl_c().await
}

async fn serve_with(
    home: PathBuf,
    port: u16,
    service: Option<Service>,
    telemetry: Telemetry,
) -> io::Result<()> {
    let snapshot = telemetry
        .ui_handoff
        .then(upgrade::Snapshot::read)
        .transpose()?;
    let port = snapshot.as_ref().map_or(port, |s| s.port);
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let exporter = telemetry.otlp_port.map(otlp::Exporter::new).transpose()?;
    let metrics = telemetry
        .metrics
        .then(|| metrics::Key::open(&home))
        .transpose()?;
    let addr = listener.local_addr()?;
    let operators = operators::Panel::new(home.clone());
    let mut session = dialog::Session::new(home.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut others = Vec::new();
    let (auth, cycle, draft) = if let Some(saved) = snapshot {
        if saved.listening && !operators.listening() {
            return Err(io::Error::other("Operator listener did not restart"));
        }
        let auth = saved.devices()?;
        session.install(saved.restart);
        others = saved.rooms;
        (auth, saved.cycle, Some(saved.draft))
    } else {
        let auth = Auth::new(addr.port())?;
        let (link, pin) = auth
            .launch
            .as_deref()
            .and_then(|v| v.split_once('.'))
            .expect("new launch pair");
        let (label, help) = if dialog::russian() {
            (
                "Код входа",
                "Откройте ссылку и введите код в течение 5 минут. Остановить сервер — Ctrl+C.",
            )
        } else {
            (
                "Sign-in code",
                "Open the link and enter the code within 5 minutes. Press Ctrl+C to stop the server.",
            )
        };

        println!("http://{addr}/#{link}\n{label}  {pin}\n{help}");
        io::stdout().flush()?;

        (
            devices::Devices {
                anonymous: FailureWindow::default(),
                owner: auth,
                clients: Default::default(),
            },
            token()?,
            None,
        )
    };
    session.scheduler = service.clone();
    session.metrics_enabled = metrics.is_some() || exporter.is_some();
    let app = Arc::new(App {
        parent: None,
        rooms: Default::default(),
        session: session.clone(),
        common: Arc::new(Common {
            home: home.clone(),
            host: addr.to_string(),
            origin: format!("http://{addr}"),
            auth: Mutex::new(auth),
            relay: gateway::Manager::new(&home)?,
            updates: upgrade::Updates::new(tx, cycle, draft),
            metrics,
            network: crate::relay::browser::Network::new(home.clone()),
            terminal: Mutex::new(None),
            operators,
        }),
    });
    let _instance = instances::publish(&home, addr.port(), app.relay.configured())
        .map_err(|e| tracing::warn!("bfg ui --list: {e}"));
    gateway::start(&app);
    let worker = session.start(home.clone(), Arc::downgrade(&app), None)?;
    for (key, saved) in others {
        app.rooms.restore(&app, key, saved)?;
    }
    if telemetry.ui_handoff {
        while !session.idle() {
            if worker.is_finished() {
                return Err(io::Error::other("conversation did not restart"));
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    let task = match service.as_ref().map(|s| s.start(home)).transpose() {
        Ok(task) => task,
        Err(e) => {
            session.stop();
            let _ = worker.join();
            return Err(e);
        }
    };
    let mut restart = None;
    app.updates
        .started
        .store(true, std::sync::atomic::Ordering::Release);
    let result = tokio::select! {
        biased;
        Some(launch)=rx.recv()=>{
            restart=Some(launch);
            if let Ok(devices)=app.auth.lock(){
                devices.owner.viewers.send_replace(());
                for auth in devices.clients.values(){auth.viewers.send_replace(());}
            }
            app.operators.stop_listener();
            tokio::time::sleep(Duration::from_millis(250)).await;
            Ok(())
        },
        result=axum::serve(listener,routes(app.clone()))=>result,
        ()=async {
            if let Some(exporter) = &exporter {exporter.run(&session).await}
        }, if exporter.is_some()=>unreachable!(),
        ()=shutdown()=>Ok(()),
        ()=async{
            if let Some(thread) = &task {finished(thread).await}
        }, if task.is_some()=> {
            tokio::time::sleep(Duration::from_millis(800)).await;
            Ok(())
        },
        ()=async{
            finished(&worker).await;
            tokio::time::sleep(Duration::from_millis(800)).await;
        }=>Ok(()),
    };
    session.stop();
    app.rooms.stop();
    let scheduled = task.map(|thread| thread.join()).transpose();
    worker.join().map_err(|_| {
        io::Error::other(crate::interactive::copy(
            "session interrupted",
            "диалог прерван",
        ))
    })?;
    scheduled.map_err(|_| {
        io::Error::other(crate::interactive::copy(
            "scheduler interrupted",
            "планировщик прерван",
        ))
    })?;
    if let Some(launch) = restart.or_else(|| rx.try_recv().ok()) {
        drop(app);
        return launch.run().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopening_needs_the_browser_cookie_and_a_separate_handle_after_pairing() {
        let mut a = Auth::new(1).unwrap();
        let mut h = HeaderMap::new();
        h.insert("cookie", a.cookie.parse().unwrap());
        h.insert("x-zeroagent-reopen", a.reopen.parse().unwrap());
        assert_eq!(
            a.authenticate(&h, Credential::Reopen),
            Err(Code::UNAUTHORIZED)
        );
        let ticket = a.launch.clone().unwrap();
        a.authenticate(&h, Credential::Invitation(&ticket)).unwrap();
        a.created -= TTL;
        assert!(a.authenticate(&h, Credential::Reopen).is_ok());
        assert_eq!(a.authenticate(&h, Credential::Tab), Err(Code::UNAUTHORIZED));
        let mut other = Auth::new(1).unwrap();
        let ticket = other.launch.clone().unwrap();
        other
            .authenticate(&h, Credential::Invitation(&ticket))
            .unwrap();
        assert_eq!(
            other.authenticate(&h, Credential::Reopen),
            Err(Code::UNAUTHORIZED)
        );
        h.remove("cookie");
        assert_eq!(
            a.authenticate(&h, Credential::Reopen),
            Err(Code::UNAUTHORIZED)
        );
        h.insert("cookie", a.cookie.parse().unwrap());
        h.remove("x-zeroagent-reopen");
        assert_eq!(
            a.authenticate(&h, Credential::Reopen),
            Err(Code::UNAUTHORIZED)
        );
    }

    #[test]
    fn one_pair_then_require_both_factors_and_throttle() {
        let mut a = Auth::new(1).unwrap();
        let launch = a.launch.clone().unwrap();
        let mut h = HeaderMap::new();
        assert_eq!(a.authenticate(&h, Credential::Tab), Err(Code::UNAUTHORIZED));
        assert!(a.authenticate(&h, Credential::Invitation(&launch)).is_ok());
        assert_eq!(
            a.authenticate(&h, Credential::Invitation(&launch)),
            Err(Code::UNAUTHORIZED)
        );
        h.insert("cookie", a.cookie.parse().unwrap());
        for _ in 0..4 {
            assert_eq!(a.authenticate(&h, Credential::Tab), Err(Code::UNAUTHORIZED));
        }
        assert_eq!(
            a.authenticate(&h, Credential::Tab),
            Err(Code::TOO_MANY_REQUESTS)
        );
        h.insert("x-zeroagent", a.proof.parse().unwrap());
        assert!(a.authenticate(&h, Credential::Tab).is_ok());
        h.remove("cookie");
        assert!(a.authenticate(&h, Credential::Tab).is_err());
    }
}
