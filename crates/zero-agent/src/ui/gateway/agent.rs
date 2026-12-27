use super::*;
use registry::Target;
use std::sync::Weak;
use tokio::{net::TcpStream, sync::watch};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tower_service::Service;

pub(super) async fn run(app: Weak<App>, target: Target, mut stop: watch::Receiver<()>) {
    let mut delay = 1;
    loop {
        let at = Instant::now();
        tokio::select! {
            _=stop.changed()=>return,
            _=connect(&app,&target)=>()
        }
        let Some(app) = app.upgrade() else { return };
        app.relay.status(&target.id, false);
        drop(app);
        if at.elapsed() > HEARTBEAT {
            delay = 1
        }
        tokio::select! {
            _=stop.changed()=>return,
            _=tokio::time::sleep(Duration::from_secs(delay))=>()
        }
        delay = (2 * delay).min(30);
    }
}
pub(super) trait Stream:
    tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send
{
}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Stream for T {}
pub(super) async fn open(
    target: &Target,
) -> io::Result<tokio_tungstenite::WebSocketStream<Box<dyn Stream>>> {
    let endpoint = target.endpoint();
    let url = origin(&endpoint).ok_or_else(err)?;
    let secure = url.scheme() == "https";
    let host = url.host_str().ok_or_else(err)?.trim_matches(['[', ']']);
    tokio::time::timeout(HEARTBEAT, async {
        let tcp = TcpStream::connect((host, url.port_or_known_default().ok_or_else(err)?)).await?;
        tcp.set_nodelay(true)?;
        let stream: Box<dyn Stream> = if secure {
            let (roots, name) = if let Some(channel) = &target.channel {
                (channel.roots()?, channel::NAME)
            } else {
                let mut roots = rustls::RootCertStore::empty();
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                (roots, host)
            };
            let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|_| err())?
            .with_root_certificates(roots)
            .with_no_client_auth();
            let name =
                rustls::pki_types::ServerName::try_from(name.to_string()).map_err(|_| err())?;
            Box::new(
                tokio_rustls::TlsConnector::from(Arc::new(cfg))
                    .connect(name, tcp)
                    .await?,
            )
        } else {
            Box::new(tcp)
        };
        let mut req = format!("{}/_bfg/connect", endpoint.replacen("http", "ws", 1))
            .into_client_request()
            .map_err(|_| err())?;
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", target.key)
                .parse()
                .map_err(|_| err())?,
        );
        req.headers_mut()
            .insert("x-bfg-agent", target.alias.parse().map_err(|_| err())?);
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(LIMIT + 16384));
        tokio_tungstenite::client_async_with_config(req, stream, Some(config))
            .await
            .map(|p| p.0)
            .map_err(|_| err())
    })
    .await
    .map_err(|_| err())?
}
async fn connect(app: &Weak<App>, target: &Target) -> io::Result<()> {
    let mut ws = open(target).await?;
    let active = app.upgrade().ok_or_else(err)?;
    active.relay.status(&target.id, true);
    let router = super::super::routes(active.clone());
    let (tx, mut rx) = mpsc::channel::<Bytes>(32);
    let mut jobs = tokio::task::JoinSet::new();
    let mut cancel = HashMap::<u64, tokio::task::AbortHandle>::new();
    let mut tick = tokio::time::interval(HEARTBEAT);
    let mut last = Instant::now();
    loop {
        let out = tokio::select! {
            _=tick.tick()=>{
                if last.elapsed()>HEARTBEAT*3{break}
                Message::Ping(Bytes::new())
            }
            Some(result)=jobs.join_next()=>{
                if let Ok(id)=result{cancel.remove(&id);}
                continue
            }
            Some(data)=rx.recv()=>Message::Binary(data),
            msg=ws.next()=>{
                last=Instant::now();
                match msg{
                    Some(Ok(Message::Ping(data)))=>Message::Pong(data),
                    Some(Ok(Message::Pong(_)))=>continue,
                    Some(Ok(Message::Binary(data)))=>{
                        let (frame,body)=Frame::unpack(data).ok_or_else(err)?;
                        match frame{
                            Frame::Certificate(cert)=>active.relay.certificate(&target.id,cert),
                            Frame::Cancel(id)=>if let Some(h)=cancel.remove(&id){h.abort()},
                            Frame::Request{id,..}=>{
                                if cancel.len()>=MAX_IN_FLIGHT||cancel.contains_key(&id){break}
                                let tx=tx.clone();
                                let target=target.clone();
                                let app=active.clone();
                                let router=router.clone();
                                let handle=jobs.spawn(async move{
                                    let result=process(&app,&target,router,frame,body).await.unwrap_or_else(IntoResponse::into_response);
                                    forward(result,id,tx).await;
                                    id
                                });
                                cancel.insert(id,handle);
                            },
                            _=>break
                        }
                        continue
                    }
                    _=>break
                }
            }
        };
        tokio::time::timeout(HEARTBEAT, ws.send(out))
            .await
            .map_err(|_| err())?
            .map_err(|_| err())?;
    }
    Ok(())
}
async fn forward(res: Response, id: u64, tx: mpsc::Sender<Bytes>) {
    let headers = select_headers(
        res.headers(),
        &[
            "content-type",
            "x-operators",
            "content-disposition",
            "x-bfg-version",
            "x-bfg-cycle",
            "set-cookie",
        ],
    );
    if tx
        .send(
            Frame::Response {
                id,
                status: res.status().as_u16(),
                headers,
            }
            .pack(&[]),
        )
        .await
        .is_err()
    {
        return;
    }
    let mut body = res.into_body().into_data_stream();
    while let Some(data) = body.next().await {
        let Ok(data) = data else { break };
        for chunk in data.chunks(64 * 1024) {
            if tx.send(Frame::Data(id).pack(chunk)).await.is_err() {
                return;
            }
        }
    }
    let _ = tx.send(Frame::End(id).pack(&[])).await;
}

async fn process(
    app: &Shared,
    target: &Target,
    mut router: axum::Router,
    frame: Frame,
    body: Bytes,
) -> Result<Response, Code> {
    let Frame::Request {
        path,
        post,
        cookie,
        challenge,
        headers,
        ..
    } = frame
    else {
        return Err(Code::BAD_REQUEST);
    };
    if post && path == "/code" {
        return registry::invite(app, target);
    }
    if post && path == "/login" {
        return registry::login(app, target, &challenge, &body);
    }
    if !path.starts_with('/')
        || path.contains("//")
        || path.contains("..")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_.-".contains(&c))
    {
        return Err(Code::BAD_REQUEST);
    }
    // Never mint local credentials or manage other devices from a remote tab.
    if matches!(
        path.as_str(),
        "/api/relay" | "/api/upgrade" | "/api/reopen" | "/api/pair" | "/metrics" | "/api/terminals"
    ) || path.starts_with("/api/terminals/")
    {
        return Err(Code::FORBIDDEN);
    }
    let (local, proof) = registry::access(app, target, &cookie)?;
    if !post && path == "/" {
        let page = include_str!("../assets/index.html")
            .replace("=\"/", "=\"./")
            .replacen(
                "<html ",
                &format!(
                    "<html data-relay=\"{proof}\" data-bfg=\"{}\" data-version=\"{}\" ",
                    target.id,
                    env!("CARGO_PKG_VERSION")
                ),
                1,
            );
        return Ok(axum::response::Html(page).into_response());
    }
    if path.starts_with("/api/")
        && !headers
            .iter()
            .any(|(k, v)| k == "x-zeroagent" && same(v, &proof))
    {
        return Err(Code::UNAUTHORIZED);
    }
    let mut req = Request::builder()
        .method(if post { "POST" } else { "GET" })
        .uri(path)
        .header("host", &app.host)
        .header("origin", &app.origin)
        .header("cookie", local);
    for (name, value) in headers {
        if matches!(
            name.as_str(),
            "x-zeroagent" | "last-event-id" | "x-zeroagent-lang" | "content-type"
        ) {
            req = req.header(name, value)
        }
    }
    let request = req.body(Body::from(body)).map_err(|_| Code::BAD_REQUEST)?;
    Ok(router.call(request).await.expect("infallible UI router"))
}
