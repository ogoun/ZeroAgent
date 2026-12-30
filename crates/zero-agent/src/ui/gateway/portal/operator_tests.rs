//! Exercise the real control channel, rendezvous, registry and worker mTLS.
//! Loopback stands in for the HTTP hop *after* a TLS-terminating proxy.
use super::*;
use crate::operator;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message as Msg, client::IntoClientRequest},
};
use za_operator::Operator;

async fn upgrade(
    addr: SocketAddr,
    alias: &str,
    credential: &str,
    proto: &'static str,
) -> Result<WebSocketStream<TcpStream>, u16> {
    let mut req = "ws://relay.example.org/_bfg/operator"
        .into_client_request()
        .unwrap();
    let headers = req.headers_mut();
    headers.insert("x-forwarded-proto", proto.parse().unwrap());
    headers.insert("x-forwarded-host", "relay.example.org".parse().unwrap());
    headers.insert("x-bfg-agent", alias.parse().unwrap());
    headers.insert(
        "authorization",
        format!("Bearer {credential}").parse().unwrap(),
    );
    match client_async(req, TcpStream::connect(addr).await.unwrap()).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(_) => panic!("missing HTTP response"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_pairs_resumes_repairs_and_revokes_without_a_direct_listener() {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let (identity, channel) = channel::provision(addr, addr).unwrap();
    let key = token().unwrap();
    let cfg = Config {
        origin: String::new(),
        listen: addr,
        key: key.clone(),
        cert: None,
        private_key: None,
        behind_proxy: true,
        auto_tls: false,
        channel: Some(identity),
    };
    let target = registry::Target {
        id: token().unwrap(),
        alias: "studio".into(),
        key: key.clone(),
        channel: Some(channel),
        url: String::new(),
        ssh: None,
    };
    let home = std::env::temp_dir().join(format!("relay-node-{}", za_protocol::RunId::new()));
    std::fs::create_dir(&home).unwrap();
    let checks = async {
        let (mut control, ready) = agent::open(&target).await.unwrap();
        assert!(ready);
        let nonce = token().unwrap();
        let credential = format!("{}.{}", nonce, pass(&key, &target.alias, &nonce));
        assert!(matches!(
            upgrade(addr, "other", &credential, "wss").await,
            Err(403)
        ));
        assert!(matches!(
            upgrade(addr, "studio", &key, "wss").await,
            Err(403)
        ));
        for insecure in ["ws", "http", "wss, https"] {
            assert!(matches!(
                upgrade(addr, "studio", &credential, insecure).await,
                Err(403)
            ));
        }
        let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = ingress.local_addr().unwrap();
        let (invite, binding) = operator::issue(&home, "outside").unwrap();
        let host = Arc::new(operator::Host::open(&home).unwrap());
        let proxy = async {
            let mut active = tokio::task::JoinSet::new();
            // Traefik sets wss on an upgrade. Other proxies preserve https.
            let mut schemes = ["wss", "https"].into_iter().cycle();
            loop {
                tokio::select! {
                    msg=control.next()=>match msg.unwrap().unwrap(){
                        Msg::Ping(p)=>control.send(Msg::Pong(p)).await.unwrap(),
                        Msg::Binary(bytes)=>{
                            let (Frame::Operator(id),body)=Frame::unpack(bytes).unwrap() else {continue};
                            assert!(body.is_empty());
                            let (target,host)=(target.clone(),host.clone());
                            active.spawn(async move{agent::relay_session(&target,&id,host).await;});
                        }
                        _=>{}
                    },
                    incoming=ingress.accept()=>{
                        let (mut tcp,_)=incoming.unwrap();
                        let auth=credential.clone();
                        let scheme=schemes.next().unwrap();
                        active.spawn(async move {
                            let ws=upgrade(addr,"studio",&auth,scheme).await.unwrap();
                            let (pipe,mut inside)=tokio::io::duplex(128*1024);
                            // Drain buffered TLS records even when the last frame
                            // and close arrive in the same scheduler turn.
                            let _ = tokio::join!(
                                za_operator::bridge(ws,pipe),
                                tokio::io::copy_bidirectional(&mut tcp,&mut inside)
                            );
                        });
                    },
                    Some(res)=active.join_next()=>res.unwrap()
                }
            }
        };
        let work = async {
            let now = operator::now().unwrap() + 10420;
            let mut node = Operator::from_invite(endpoint, &invite).unwrap();
            assert!(node.contact(now).await.unwrap().is_none());
            assert!(operator::installed_seen(&home, "outside", &binding).is_some());
            let mut node: Operator =
                serde_json::from_slice(&serde_json::to_vec(&node).unwrap()).unwrap();
            assert!(node.contact(now).await.unwrap().is_none());
            let (repair, saved, existing) = operator::setup_ticket(&home, "outside", None).unwrap();
            assert!(existing);
            assert!(operator::setup_seen(&home, "outside", &saved, true).is_some());
            let now = operator::now().unwrap();
            node.replace_route(endpoint, &repair).await.unwrap();
            assert!(node.replace_route(endpoint, &repair).await.is_err());
            assert!(node.contact(now).await.unwrap().is_none());
            assert!(operator::setup_seen(&home, "outside", &saved, true).is_some());
            operator::revoke(&home, "outside").unwrap();
            assert!(node.contact(now).await.is_err());
        };
        tokio::select! {_=proxy=>panic!("proxy stopped"),_=work=>{}}
    };
    tokio::select! {
        result=tokio::time::timeout(Duration::from_secs(20),checks)=>result.unwrap(),
        result=serve_bound(Path::new("."),tcp,cfg)=>panic!("{result:?}"),
    }
    for _ in 0..100 {
        if std::fs::remove_dir_all(&home).is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!home.exists());
}
