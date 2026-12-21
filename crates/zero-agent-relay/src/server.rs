//! TLS-only WebSocket endpoint. A connection owns its name until it is dropped.
use crate::config::{self, Settings};
use axum::{
    Extension, Router,
    extract::{
        Path, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{
    collections::BTreeMap,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::timeout,
};

const WINDOW: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(8);
const MESSAGE_LIMIT: usize = 16 * 1024;

#[derive(Default)]
struct Attempts(BTreeMap<IpAddr, (Instant, u16, u16)>);

impl Attempts {
    fn allow(&mut self, ip: IpAddr, at: Instant) -> bool {
        if self.0.len() >= 4096 && !self.0.contains_key(&ip) {
            self.0
                .retain(|_, (start, _, _)| at.duration_since(*start) < WINDOW);
            if self.0.len() >= 4096 {
                return false;
            }
        }
        let entry = self.0.entry(ip).or_insert((at, 0, 0));
        if at.duration_since(entry.0) >= WINDOW {
            *entry = (at, 0, 0)
        }
        if entry.1 >= 5 || entry.2 >= 120 {
            return false;
        }
        entry.2 += 1;
        true
    }

    fn fail(&mut self, ip: IpAddr) {
        if let Some(entry) = self.0.get_mut(&ip) {
            entry.1 = entry.1.saturating_add(1);
        }
    }
}

type Route = watch::Receiver<Option<za_peer::Sender>>;

// A peer's name is reserved during authentication, before its mux is ready.
// Wait only for this registration. A replacement with the same name must
// never receive a stream opened for the previous connection.
async fn ready_route(target: Option<Route>) -> Option<za_peer::Sender> {
    let mut target = target?;
    timeout(Duration::from_secs(2), target.wait_for(Option::is_some))
        .await
        .ok()?
        .ok()?
        .clone()
}

struct Network {
    file: PathBuf,
    peers: Mutex<BTreeMap<String, Route>>,
    attempts: Mutex<Attempts>,
}

#[derive(Clone)]
struct Socket {
    network: Arc<Network>,
    ip: IpAddr,
    _permit: Arc<OwnedSemaphorePermit>,
}

impl Socket {
    async fn authenticate(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        if headers.contains_key(header::ORIGIN) {
            return Err(StatusCode::FORBIDDEN);
        }
        if !self
            .network
            .attempts
            .lock()
            .unwrap()
            .allow(self.ip, Instant::now())
        {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let token = values
            .next()
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
        if let Some(token) = token
            && values.next().is_none()
            && config::authorized(&self.network.file, token).await
        {
            return Ok(());
        }
        self.network.attempts.lock().unwrap().fail(self.ip);
        Err(StatusCode::UNAUTHORIZED)
    }

    fn names(&self) -> String {
        let peers = self.network.peers.lock().unwrap();
        serde_json::json!({"type":"peers","names":peers.keys().collect::<Vec<_>>()}).to_string()
    }
}

struct Presence {
    socket: Socket,
    name: String,
    route: watch::Sender<Option<za_peer::Sender>>,
}

impl Drop for Presence {
    fn drop(&mut self) {
        self.socket.network.peers.lock().unwrap().remove(&self.name);
        eprintln!("peer disconnected");
    }
}

async fn connect(
    Extension(socket): Extension<Socket>,
    Path(name): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    socket.authenticate(&headers).await?;
    if !za_peer::valid_name(&name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (route, receiver) = watch::channel(None);
    {
        let mut names = socket.network.peers.lock().unwrap();
        if names.contains_key(&name) {
            return Err(StatusCode::CONFLICT);
        }
        names.insert(name.clone(), receiver);
    }
    let presence = Presence {
        socket,
        name,
        route,
    };
    Ok(ws
        .max_message_size(MESSAGE_LIMIT)
        .max_frame_size(MESSAGE_LIMIT)
        .on_upgrade(move |ws| session(ws, presence)))
}

async fn status(
    Extension(socket): Extension<Socket>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    socket.authenticate(&headers).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        socket.names(),
    )
        .into_response())
}

async fn send(ws: &mut WebSocket, msg: Message) -> bool {
    matches!(timeout(DEADLINE, ws.send(msg)).await, Ok(Ok(())))
}

async fn session(mut ws: WebSocket, presence: Presence) {
    eprintln!("peer connected");
    let welcome = serde_json::json!({"type":"ready","name":presence.name}).to_string();
    if !send(&mut ws, Message::Text(welcome.into())).await {
        return;
    }
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let mut waiting = false;
    let mut messages = 0;
    loop {
        tokio::select! {
            _=tick.tick()=>{
                if waiting || !send(&mut ws, Message::Ping(Default::default())).await {return}
                waiting=true;
                messages=0;
            }
            msg=ws.recv()=>{
                messages+=1;
                if messages>128 {return}
                match msg {
                    Some(Ok(Message::Pong(_)))=>waiting=false,
                    Some(Ok(Message::Ping(_)))=>{},
                    Some(Ok(Message::Text(s))) if s.as_str()=="mux"=>{
                        multiplex(ws,presence).await;
                        return;
                    }
                    Some(Ok(Message::Text(s))) if s.as_str()=="peers"=>{
                        if !send(&mut ws, Message::Text(presence.socket.names().into())).await {return}
                    }
                    _=>return,
                }
            }
        }
    }
}

async fn multiplex(mut ws: WebSocket, presence: Presence) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use za_peer::{Channel, PeerTransport, Tunnel};
    let (mut mux, mut wire) = Tunnel::pair(true);
    let network = &presence.socket.network;
    if !send(&mut ws, Message::text(r#"{"type":"mux"}"#)).await {
        return;
    }
    presence.route.send_replace(Some(mux.sender()));
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let mut waiting = false;
    let mut buffer = [0; 8192];
    let mut routes = tokio::task::JoinSet::new();
    let data = Arc::new(Semaphore::new(12));
    let mut frames = 0usize;
    let mut bytes = 0usize;
    loop {
        tokio::select! {
            _=tick.tick()=>{
                if waiting || !send(&mut ws,Message::Ping(Default::default())).await{return}
                waiting=true;
                frames=0;
                bytes=0;
            }
            _=routes.join_next(), if !routes.is_empty()=>{}
            incoming=mux.accept()=>{
                let Ok(mut incoming)=incoming else{return};
                if routes.len()>=24 || incoming.peer==presence.name{continue;}
                let permit=if incoming.channel==Channel::Control{None}else{
                    let Ok(permit)=data.clone().try_acquire_owned() else{continue};
                    Some(permit)
                };
                let target=network.peers.lock().unwrap().get(&incoming.peer).cloned();
                let source=presence.name.clone();
                routes.spawn(async move{
                    let _permit=permit;
                    let stream=&mut incoming.stream;
                    if let Some(target)=ready_route(target).await &&
                        let Ok(mut outbound)=target.open(&source,incoming.channel).await {
                        if stream.write_u8(1).await.is_ok(){
                            let _=tokio::io::copy_bidirectional(stream,&mut outbound).await;
                        }
                    }else{
                        let _=stream.write_u8(0).await;
                        let _=stream.shutdown().await;
                    }
                });
            }
            n=wire.read(&mut buffer)=>{
                let Ok(n @ 1..)=n else{return};
                if !send(&mut ws,Message::binary(buffer[..n].to_vec())).await{return;}
            }
            msg=ws.recv()=>{
                frames+=1;
                if frames>65536{return;}
                match msg{
                    Some(Ok(Message::Pong(_)))=>waiting=false,
                    Some(Ok(Message::Ping(_)))=>{},
                    Some(Ok(Message::Binary(data)))=>{
                        bytes+=data.len();
                        if bytes>256*1024*1024 ||
                          !matches!(timeout(DEADLINE,wire.write_all(&data)).await, Ok(Ok(()))){return;}
                    }
                    _=>return,
                }
            }
        }
    }
}

pub async fn serve(listener: TcpListener, settings: Settings) -> std::io::Result<()> {
    let network = Arc::new(Network {
        file: settings.file,
        peers: Mutex::default(),
        attempts: Mutex::default(),
    });
    let limit = Arc::new(Semaphore::new(settings.max_connections));
    let api = Router::new()
        .route("/v1/connect/{name}", get(connect))
        .route("/v1/peers", get(status));
    loop {
        let (tcp, addr) = listener.accept().await?;
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let tls = settings.tls.clone();
        let extension = Socket {
            network: network.clone(),
            ip: addr.ip(),
            _permit: Arc::new(permit),
        };
        let api = api.clone().layer(Extension(extension));
        tokio::spawn(async move {
            let Ok(Ok(stream)) = timeout(DEADLINE, tls.accept(tcp)).await else {
                return;
            };
            let mut http = hyper::server::conn::http1::Builder::new();
            // Disabling HTTP/1 keep-alive here replaces Connection: upgrade on a 101.
            http.max_buf_size(16384)
                .timer(TokioTimer::new())
                .header_read_timeout(DEADLINE);
            let connection = http
                .serve_connection(TokioIo::new(stream), TowerToHyperService::new(api))
                .with_upgrades();
            let _ = timeout(DEADLINE + DEADLINE, connection).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn pending_route_closes_with_its_registration() {
        let (route, rx) = watch::channel(None);
        drop(route);
        assert!(ready_route(Some(rx)).await.is_none());
        assert!(ready_route(None).await.is_none());
    }

    #[test]
    fn authentication_is_limited_per_ip_and_recovers() {
        let mut attempts = Attempts::default();
        let a = IpAddr::from([127, 0, 0, 1]);
        let at = Instant::now();
        for _ in 0..5 {
            assert!(attempts.allow(a, at));
            attempts.fail(a);
        }
        assert!(!attempts.allow(a, at));
        assert!(attempts.allow(IpAddr::from([127, 0, 0, 2]), at));
        assert!(attempts.allow(a, at + WINDOW));
    }
}
