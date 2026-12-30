use super::*;
use axum::{
    Router,
    extract::{
        WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    middleware::{self, Next},
    response::Html,
    routing::get,
};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::net::TcpListener;

#[cfg(test)]
mod operator_tests;
mod operators;
#[cfg(test)]
mod tests;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub listen: SocketAddr,
    pub origin: String,
    pub key: String,
    #[serde(default)]
    pub cert: Option<String>,
    #[serde(default)]
    pub private_key: Option<String>,
    #[serde(default)]
    pub behind_proxy: bool,
    #[serde(default)]
    pub auto_tls: bool,
    #[serde(default)]
    pub channel: Option<channel::Identity>,
}
impl Config {
    pub fn validate(&self) -> io::Result<()> {
        if !valid_key(&self.key) || self.listen.port() == 0 {
            return Err(err());
        }
        if self.channel.is_some() || self.auto_tls {
            if self.channel.is_none() || self.cert.is_some() || self.private_key.is_some() {
                return Err(err());
            }
            return match (self.behind_proxy, self.auto_tls) {
                (true, false) if self.origin.is_empty() => Ok(()),
                (false, true) => listener::identifier(&self.origin).map(|_| ()),
                _ => Err(err()),
            };
        }
        // Existing fixed-origin HTTP proxies, manual TLS and local test configs.
        let url = origin(&self.origin).ok_or_else(err)?;
        match (
            &self.cert,
            &self.private_key,
            self.behind_proxy,
            url.scheme(),
        ) {
            (Some(_), Some(_), false, "https") | (None, None, true, "https") => Ok(()),
            (None, None, false, "http") if self.listen.ip().is_loopback() => Ok(()),
            _ => Err(err()),
        }
    }
}
type Hub = Arc<Server>;
struct Server {
    cfg: Config,
    certificate: tokio::sync::watch::Sender<Certificate>,
    agents: Mutex<HashMap<String, Arc<Link>>>,
    inflight: tokio::sync::Semaphore,
}
struct Link {
    operators: bool,
    joins: Mutex<HashMap<String, tokio::sync::oneshot::Sender<WebSocket>>>,
    send: mpsc::Sender<Bytes>,
    waiting: Mutex<HashMap<u64, mpsc::Sender<(Frame, Bytes)>>>,
    next: AtomicU64,
}
struct Pending(Arc<Link>, u64);
impl Drop for Pending {
    fn drop(&mut self) {
        if self.0.waiting.lock().unwrap().remove(&self.1).is_some() {
            let _ = self.0.send.try_send(Frame::Cancel(self.1).pack(&[]));
        }
    }
}
struct Presence(Hub, String, Arc<Link>);
impl Drop for Presence {
    fn drop(&mut self) {
        self.0.agents.lock().unwrap().remove(&self.1);
        self.2.waiting.lock().unwrap().clear();
        self.2.joins.lock().unwrap().clear();
    }
}
async fn attach(
    State(hub): State<Hub>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, Code> {
    let alias = single(&headers, "x-bfg-agent")
        .filter(|s| valid_name(s))
        .ok_or(Code::BAD_REQUEST)?;
    if headers.contains_key("origin")
        || !single(&headers, "authorization")
            .is_some_and(|v| same(v, &format!("Bearer {}", hub.cfg.key)))
    {
        return Err(Code::FORBIDDEN);
    }
    let (send, recv) = mpsc::channel(16);
    let link = Arc::new(Link {
        operators: single(&headers, "x-bfg-operator") == Some("1"),
        joins: Mutex::default(),
        send,
        waiting: Mutex::default(),
        next: AtomicU64::new(1),
    });
    let mut agents = hub.agents.lock().unwrap();
    if agents.contains_key(alias) {
        return Err(Code::CONFLICT);
    }
    agents.insert(alias.into(), link.clone());
    drop(agents);
    let presence = Presence(hub, alias.into(), link);
    let mut res = ws
        .max_message_size(256 * 1024)
        .on_upgrade(move |socket| bridge(socket, presence, recv));
    res.headers_mut()
        .insert("x-bfg-operator", axum::http::HeaderValue::from_static("1"));
    Ok(res)
}
async fn bridge(mut ws: WebSocket, session: Presence, mut rx: mpsc::Receiver<Bytes>) {
    let mut cert = session.0.certificate.subscribe();
    cert.mark_changed();
    let mut tick = tokio::time::interval(HEARTBEAT);
    let mut last = Instant::now();
    loop {
        let msg = tokio::select! {
            Ok(())=cert.changed(), if session.0.cfg.auto_tls => {
                Message::Binary(Frame::Certificate(*cert.borrow_and_update()).pack(&[]))
            }
            _=tick.tick()=>{
                if last.elapsed()>HEARTBEAT*3{break}
                Message::Ping(Bytes::new())
            },
            Some(out)=rx.recv()=>Message::Binary(out),
            incoming=ws.recv()=>{
                last=Instant::now();
                match incoming{
                    Some(Ok(Message::Binary(raw)))=>{
                        let Some((frame,bytes))=Frame::unpack(raw) else {break};
                        let (id,tx)={
                            let mut waiting=session.2.waiting.lock().unwrap();
                            match frame {
                                Frame::Data(i)|Frame::Response{id:i,..}=>(i,waiting.get(&i).cloned()),
                                Frame::End(i)=>(i,waiting.remove(&i)),
                                _=>break,
                            }
                        };
                        let Some(tx)=tx else {continue};
                        // A large response can temporarily outrun a phone.
                        // Preserve ordering including End, never hold the map
                        // lock across an await and bound a stalled stream.
                        if matches!(tokio::time::timeout(Duration::from_secs(2),tx.send((frame,bytes))).await,Ok(Ok(()))){
                            continue
                        }
                        session.2.waiting.lock().unwrap().remove(&id);
                        Message::Binary(Frame::Cancel(id).pack(&[]))
                    }
                    Some(Ok(Message::Ping(data)))=>Message::Pong(data),
                    Some(Ok(Message::Pong(_)))=>continue,
                    _=>break,
                }
            }
        };
        if !matches!(
            tokio::time::timeout(HEARTBEAT, ws.send(msg)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}
fn cookie(headers: &HeaderMap, alias: &str, pin: bool, secure: bool) -> String {
    let key = cookie_name(alias, pin, secure);
    single(headers, "cookie")
        .unwrap_or_default()
        .split(';')
        .filter_map(|s| s.trim().split_once('='))
        .find(|(k, v)| *k == key && valid_key(v))
        .map(|(_, v)| v.to_owned())
        .unwrap_or_default()
}
async fn portal(State(hub): State<Hub>, req: Request) -> Result<Response, Code> {
    let _permit = hub
        .inflight
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let post = req.method() == "POST";
    if !post && req.method() != "GET" {
        return Err(Code::METHOD_NOT_ALLOWED);
    }
    let secure = hub.cfg.behind_proxy || hub.cfg.origin.starts_with("https:");
    let path = req.uri().path();
    if !post {
        match path {
            "/" => return Ok(Html(include_str!("portal.html")).into_response()),
            "/portal.js" => {
                return Ok((
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("portal.js"),
                )
                    .into_response());
            }
            "/portal.css" => {
                return Ok(
                    ([("content-type", "text/css")], include_str!("portal.css")).into_response()
                );
            }
            "/agents" => {
                let mut names: Vec<_> = hub.agents.lock().unwrap().keys().cloned().collect();
                names.sort();
                let list:Vec<_>=names.iter().map(|name|json!({"name":name,"known":!cookie(req.headers(),name,false,secure).is_empty()})).collect();
                return Ok(super::super::settings::response(json!(list)));
            }
            _ => {}
        }
    }
    let (alias, path) = path
        .strip_prefix("/a/")
        .and_then(|s| s.split_once('/'))
        .ok_or(Code::NOT_FOUND)?;
    let link = hub
        .agents
        .lock()
        .unwrap()
        .get(alias)
        .cloned()
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let access = cookie(req.headers(), alias, false, secure);
    let pairing = post && matches!(path, "code" | "login");
    if !post && path.is_empty() && access.is_empty() {
        return Ok(axum::response::Redirect::to("/").into_response());
    }
    if access.is_empty() && !pairing {
        return Err(Code::UNAUTHORIZED);
    }
    let landing = !post && path.is_empty();
    let name = alias.to_owned();
    let id = link.next.fetch_add(1, Ordering::Relaxed);
    let frame = Frame::Request {
        id,
        path: format!("/{path}"),
        post,
        cookie: access,
        challenge: cookie(req.headers(), alias, true, secure),
        headers: select_headers(
            req.headers(),
            &[
                "x-zeroagent",
                "x-zeroagent-lang",
                "last-event-id",
                "content-type",
            ],
        ),
    };
    // Reject oversized metadata here so one request cannot tear down the shared link.
    let mut packet = frame.pack(&[]).to_vec();
    if packet.len() > 16384 {
        return Err(Code::REQUEST_HEADER_FIELDS_TOO_LARGE);
    }
    let body = tokio::time::timeout(
        Duration::from_secs(30),
        axum::body::to_bytes(req.into_body(), if pairing { 512 } else { LIMIT }),
    )
    .await
    .map_err(|_| Code::REQUEST_TIMEOUT)?
    .map_err(|_| Code::PAYLOAD_TOO_LARGE)?;
    let (tx, mut rx) = mpsc::channel(64);
    {
        let mut waiting = link.waiting.lock().unwrap();
        if waiting.len() >= MAX_IN_FLIGHT {
            return Err(Code::TOO_MANY_REQUESTS);
        }
        waiting.insert(id, tx);
    }
    let guard = Pending(link.clone(), id);
    packet.extend_from_slice(&body);
    link.send
        .try_send(packet.into())
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let Some((
        Frame::Response {
            status, headers, ..
        },
        _,
    )) = tokio::time::timeout(Duration::from_secs(360), rx.recv())
        .await
        .map_err(|_| Code::GATEWAY_TIMEOUT)?
    else {
        return Err(Code::BAD_GATEWAY);
    };
    if landing && status == 401 {
        let mut res = axum::response::Redirect::to("/").into_response();
        let expired = format!(
            "{}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict{}",
            cookie_name(&name, false, secure),
            if secure { "; Secure" } else { "" }
        );
        res.headers_mut().insert(
            "set-cookie",
            expired.parse().map_err(|_| Code::BAD_GATEWAY)?,
        );
        return Ok(res);
    }
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        if matches!(
            name.as_str(),
            "content-type"
                | "x-operators"
                | "content-disposition"
                | "x-bfg-version"
                | "x-bfg-cycle"
        ) || (name == "set-cookie" && pairing)
        {
            builder = builder.header(name, value)
        }
    }
    let stream = futures_util::stream::unfold(Some((rx, guard)), |state| async move {
        let (mut rx, guard) = state?;
        match rx.recv().await {
            Some((Frame::Data(_), data)) => Some((Ok(data), Some((rx, guard)))),
            Some((Frame::End(_), _)) => None,
            _ => Some((Err(io::Error::other("Relay interrupted")), None)),
        }
    });
    builder
        .body(Body::from_stream(stream))
        .map_err(|_| Code::BAD_GATEWAY)
}
fn allowed(cfg: &Config, request: &Request) -> bool {
    let h = request.headers();
    let Some(host) = single(h, "host") else {
        return false;
    };
    if request
        .uri()
        .authority()
        .is_some_and(|a| a.as_str() != host)
    {
        return false;
    }
    let external;
    let expected = if cfg.behind_proxy && cfg.origin.is_empty() {
        // Traefik owns the host allowlist. Check the origin on this request only.
        // Never learn a route or change the agent endpoint from request headers.
        // Traefik reports a TLS WebSocket as wss. Only the Operator endpoint
        // accepts that scheme. Axum verifies the upgrade before authentication.
        let secure = match single(h, "x-forwarded-proto") {
            Some("https") => true,
            Some("wss") => {
                request.method() == axum::http::Method::GET
                    && request.uri().path() == OPERATOR_PATH
                    && single(h, "upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
            }
            _ => false,
        };
        if !secure
            || (h.contains_key("x-forwarded-host") && single(h, "x-forwarded-host") != Some(host))
            || host.contains(',')
        {
            return false;
        }
        external = format!("https://{host}");
        if origin(&external).is_none() {
            return false;
        }
        external.as_str()
    } else {
        if cfg.origin.split_once("://").map(|(_, h)| h) != Some(host) {
            return false;
        }
        cfg.origin.as_str()
    };
    (request.method().is_safe() && !h.contains_key("origin"))
        || single(h, "origin") == Some(expected)
}
async fn boundary(State(hub): State<Hub>, request: Request, next: Next) -> Response {
    if !allowed(&hub.cfg, &request) {
        return Code::FORBIDDEN.into_response();
    }
    let mut res = next.run(request).await;
    for (key, value) in [
        ("content-security-policy", super::super::CSP),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("x-accel-buffering", "no"),
    ] {
        res.headers_mut()
            .insert(key, axum::http::HeaderValue::from_static(value));
    }
    res
}

const OPERATOR_PATH: &str = "/_bfg/operator";

pub(crate) async fn serve(path: &Path) -> io::Result<()> {
    let cfg: Config = serde_json::from_slice(&std::fs::read(path)?).map_err(|_| err())?;
    cfg.validate()?;
    let tcp = TcpListener::bind(cfg.listen).await?;
    serve_bound(path, tcp, cfg).await
}
async fn serve_bound(path: &Path, tcp: TcpListener, cfg: Config) -> io::Result<()> {
    let hub = Arc::new(Server {
        cfg,
        certificate: tokio::sync::watch::channel(Certificate::Pending).0,
        agents: Mutex::default(),
        inflight: tokio::sync::Semaphore::new(MAX_IN_FLIGHT),
    });
    let control = Router::new()
        .route("/_bfg/connect", get(attach))
        .route("/_bfg/return", get(operators::accept));
    let browser = if hub.cfg.channel.is_none() {
        control.clone()
    } else {
        Router::new()
    };
    let browser = browser
        .route(OPERATOR_PATH, get(operators::node))
        .fallback(portal)
        .layer(middleware::from_fn_with_state(hub.clone(), boundary))
        .with_state(hub.clone());
    listener::run(
        tcp,
        &hub.cfg,
        path,
        browser,
        control.with_state(hub.clone()),
        &hub.certificate,
    )
    .await
}
