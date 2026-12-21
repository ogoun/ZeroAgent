use super::{
    config::{self, Settings},
    server,
};
use futures_util::{SinkExt, StreamExt};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};

type Ws = WebSocketStream<TlsStream<TcpStream>>;
struct Fixture {
    dir: PathBuf,
    file: PathBuf,
    token: String,
    digest: String,
    cert: rustls::pki_types::CertificateDer<'static>,
}

impl Fixture {
    async fn tunnel(&self, addr: SocketAddr, name: &str) -> za_peer::Tunnel {
        self.endpoint(addr)
            .verify(name)
            .await
            .unwrap()
            .authenticate(&self.token)
            .await
            .unwrap()
            .multiplex()
            .await
            .unwrap()
    }

    fn endpoint(&self, addr: SocketAddr) -> za_peer::Endpoint {
        let pem = fs::read(self.dir.join("cert.pem")).unwrap();
        za_peer::Endpoint::new(&format!("wss://localhost:{}", addr.port()), Some(&pem)).unwrap()
    }

    fn new() -> Self {
        let prefix = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/relay-tests");
        fs::create_dir_all(&prefix).unwrap();
        let (token, digest) = config::generate().unwrap();
        let dir = prefix.join(&digest[..20]);
        fs::create_dir(&dir).unwrap();
        let pair = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        fs::write(dir.join("cert.pem"), pair.cert.pem()).unwrap();
        fs::write(dir.join("key.pem"), pair.signing_key.serialize_pem()).unwrap();
        let file = dir.join("settings.toml");
        let f = Self {
            dir,
            file,
            token,
            digest,
            cert: pair.cert.der().clone(),
        };
        f.rotate(&f.digest, None);
        f
    }

    fn rotate(&self, digest: &str, next: Option<&str>) {
        let second = next
            .map(|value| format!("next_sha256='{value}'\n"))
            .unwrap_or_default();
        fs::write(&self.file,format!("listen='127.0.0.1:0'\ncertificate='cert.pem'\nprivate_key='key.pem'\ncurrent_sha256='{digest}'\n{second}")).unwrap();
    }

    async fn start(&self) -> (SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>) {
        let cfg = Settings::load(&self.file).await.unwrap();
        let listener = TcpListener::bind(cfg.listen).await.unwrap();
        (
            listener.local_addr().unwrap(),
            tokio::spawn(server::serve(listener, cfg)),
        )
    }

    async fn tls(&self, addr: SocketAddr) -> std::io::Result<TlsStream<TcpStream>> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.cert.clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let tcp = TcpStream::connect(addr).await?;
        TlsConnector::from(Arc::new(client))
            .connect("localhost".try_into().unwrap(), tcp)
            .await
    }

    async fn connect(&self, addr: SocketAddr, name: &str, token: Option<&str>) -> Result<Ws, u16> {
        let tls = self.tls(addr).await.unwrap();
        assert_eq!(
            tls.get_ref().1.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_3)
        );
        let mut req = format!("wss://localhost/v1/connect/{name}")
            .into_client_request()
            .unwrap();
        if let Some(token) = token {
            req.headers_mut()
                .insert("Authorization", format!("Bearer {token}").parse().unwrap());
        }
        match client_async(req, tls).await {
            Ok((mut ws, _)) => {
                let ready = receive(&mut ws).await;
                assert_eq!(ready["name"], name);
                assert_eq!(ready["type"], "ready");
                Ok(ws)
            }
            Err(Error::Http(reply)) => Err(reply.status().as_u16()),
            Err(Error::Protocol(error)) => panic!("WebSocket protocol: {error}"),
            Err(Error::Io(error)) => panic!("WebSocket I/O: {:?}", error.kind()),
            Err(_) => panic!("missing HTTP handshake response"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in ["settings.toml", "cert.pem", "key.pem"] {
            let _ = fs::remove_file(self.dir.join(name));
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

async fn receive(ws: &mut Ws) -> serde_json::Value {
    let msg = timeout(Duration::from_secs(5), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn names(ws: &mut Ws) -> serde_json::Value {
    ws.send(Message::Text("peers".into())).await.unwrap();
    receive(ws).await["names"].clone()
}

#[tokio::test]
async fn rotation_and_presence_survive_removal_of_the_old_token() {
    let f = Fixture::new();
    let (addr, server) = f.start().await;
    let (token, hash) = config::generate().unwrap();
    assert_eq!(f.connect(addr, "missing", None).await.err(), Some(401));
    assert_eq!(
        f.connect(addr, "wrong", Some(&token)).await.err(),
        Some(401)
    );
    let endpoint = f.endpoint(addr);
    let mut a = endpoint
        .verify("alpha")
        .await
        .unwrap()
        .authenticate(&f.token)
        .await
        .unwrap();
    assert_eq!(
        f.connect(addr, "alpha", Some(&f.token)).await.err(),
        Some(409)
    );
    assert_eq!(a.peers().await.unwrap(), ["alpha"]);
    f.rotate(&f.digest, Some(&hash));
    let mut b = f.connect(addr, "beta", Some(&token)).await.unwrap();
    assert_eq!(names(&mut b).await, serde_json::json!(["alpha", "beta"]));
    f.rotate(&hash, None);
    assert_eq!(
        f.connect(addr, "old", Some(&f.token)).await.err(),
        Some(401)
    );
    let mut c = endpoint
        .verify("gamma")
        .await
        .unwrap()
        .authenticate(&token)
        .await
        .unwrap();
    assert_eq!(a.peers().await.unwrap(), ["alpha", "beta", "gamma"]);
    b.close(None).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while c.peers().await.unwrap() != ["alpha", "gamma"] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    fs::write(&f.file, b"invalid").unwrap();
    assert_eq!(
        f.connect(addr, "badconfig", Some(&token)).await.err(),
        Some(401)
    );
    assert_eq!(a.peers().await.unwrap(), ["alpha", "gamma"]);
    server.abort();
}

#[tokio::test]
async fn another_certificate_is_rejected_and_http_does_not_work() {
    let f = Fixture::new();
    let (addr, server) = f.start().await;
    assert!(Fixture::new().tls(addr).await.is_err());
    let other = Fixture::new();
    let pem = fs::read(f.dir.join("cert.pem")).unwrap();
    let bad_name = za_peer::Endpoint::new(&format!("wss://{addr}"), Some(&pem)).unwrap();
    for endpoint in [
        other.endpoint(addr),
        bad_name,
        za_peer::Endpoint::new(&format!("wss://localhost:{}", addr.port()), None).unwrap(),
    ] {
        assert_eq!(
            endpoint.verify("alice").await.err(),
            Some(za_peer::Failure::Certificate)
        );
    }
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    tcp.write_all(b"GET /v1/peers HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut buf = [0; 512];
    let n = timeout(Duration::from_secs(4), tcp.read(&mut buf))
        .await
        .unwrap()
        .unwrap_or(0);
    assert!(!buf[..n].starts_with(b"HTTP"));
    fs::remove_file(f.dir.join("key.pem")).unwrap();
    assert!(Settings::load(&f.file).await.is_err());
    server.abort();
}

#[tokio::test]
async fn wire_capture_contains_neither_the_token_nor_the_peer_name() {
    let f = Fixture::new();
    let (addr, server) = f.start().await;
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = proxy.local_addr().unwrap();
    let capture = tokio::spawn(async move {
        let (mut client, _) = proxy.accept().await.unwrap();
        let mut upstream = TcpStream::connect(addr).await.unwrap();
        let mut data = Vec::new();
        let (mut a, mut b) = ([0; 8192], [0; 8192]);
        loop {
            tokio::select! {
                n=client.read(&mut a)=>{
                    let Ok(n @ 1..)=n else {break};
                    data.extend_from_slice(&a[..n]);
                    upstream.write_all(&a[..n]).await.unwrap();
                },
                n=upstream.read(&mut b)=>{
                    let Ok(n @ 1..)=n else {break};
                    data.extend_from_slice(&b[..n]);
                    if client.write_all(&b[..n]).await.is_err(){break}
                }
            }
        }
        data
    });
    let name = "private_session_42";
    let mut ws = f
        .endpoint(local)
        .verify(name)
        .await
        .unwrap()
        .authenticate(&f.token)
        .await
        .unwrap();
    assert_eq!(ws.peers().await.unwrap(), [name]);
    use za_peer::{Channel, PeerTransport};
    let remote = f.tunnel(addr, "remote").await;
    let mut local_session = ws.multiplex().await.unwrap();
    let mut stream = remote.sender().open(name, Channel::Rpc).await.unwrap();
    let mut received = timeout(Duration::from_secs(3), local_session.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.peer, "remote");
    let content = b"private message for the peer";
    stream.write_all(content).await.unwrap();
    let mut clear = [0; 28];
    timeout(
        Duration::from_secs(3),
        received.stream.read_exact(&mut clear),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&clear, content);
    drop(local_session);
    let bytes = timeout(Duration::from_secs(5), capture)
        .await
        .unwrap()
        .unwrap();
    assert!(bytes.len() > 500);
    for marker in [
        name,
        &f.token,
        "Authorization:",
        "/v1/connect/",
        "private message for the peer",
    ] {
        assert!(!bytes.windows(marker.len()).any(|s| s == marker.as_bytes()));
    }
    server.abort();
}

#[tokio::test]
async fn stream_opened_after_authentication_waits_for_the_target_mux() {
    use za_peer::{Channel, PeerTransport};
    let f = Fixture::new();
    let (addr, server) = f.start().await;
    let worker = f
        .endpoint(addr)
        .verify("worker")
        .await
        .unwrap()
        .authenticate(&f.token)
        .await
        .unwrap();
    let client = f.tunnel(addr, "client").await;
    let sender = client.sender();
    let pending = sender.open("worker", Channel::Control);
    tokio::pin!(pending);
    assert!(
        timeout(Duration::from_millis(150), &mut pending)
            .await
            .is_err()
    );
    let mut worker = worker.multiplex().await.unwrap();
    let mut stream = pending.await.unwrap();
    stream.write_u8(42).await.unwrap();
    let mut incoming = timeout(Duration::from_secs(3), worker.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(incoming.peer, "client");
    assert_eq!(incoming.channel, Channel::Control);
    assert_eq!(incoming.stream.read_u8().await.unwrap(), 42);
    server.abort();
}

#[tokio::test]
async fn control_passes_a_saturated_file_stream_and_offline_routes_close() {
    use za_peer::{Channel, Failure, PeerTransport};
    let f = Fixture::new();
    let (addr, server) = f.start().await;
    let (from, mut to) = tokio::join!(f.tunnel(addr, "laptop"), f.tunnel(addr, "station"));
    let sender = from.sender();
    timeout(Duration::from_secs(8), async {
        assert_eq!(
            sender.open("unknown", Channel::Events).await.err(),
            Some(Failure::Offline)
        );
        let mut files = sender.open("station", Channel::Files).await.unwrap();
        let mut input = to.accept().await.unwrap();
        assert_eq!(input.channel, Channel::Files);
        assert_eq!(input.peer, "laptop");
        let mut pending = tokio::spawn(async move {
            for _ in 0..256 {
                files.write_all(&[7; 8192]).await.unwrap();
            }
            files.shutdown().await.unwrap();
        });
        assert!(
            timeout(Duration::from_millis(300), &mut pending)
                .await
                .is_err()
        );
        timeout(Duration::from_secs(2), async {
            let mut ctl = sender.open("station", Channel::Control).await.unwrap();
            ctl.write_all(b"pause").await.unwrap();
            let mut request = to.accept().await.unwrap();
            assert_eq!(request.channel, Channel::Control);
            assert_eq!(request.peer, "laptop");
            let mut cmd = [0; 5];
            request.stream.read_exact(&mut cmd).await.unwrap();
            assert_eq!(&cmd, b"pause");
            request.stream.write_all(b"ack").await.unwrap();
            let mut reply = [0; 3];
            ctl.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"ack");
        })
        .await
        .unwrap();
        assert!(!pending.is_finished());
        let mut buf = Vec::new();
        input.stream.read_to_end(&mut buf).await.unwrap();
        assert_eq!(buf.len(), 2 * 1024 * 1024);
        assert!(buf.iter().all(|n| *n == 7));
        pending.await.unwrap();
    })
    .await
    .unwrap();
    server.abort();
}
