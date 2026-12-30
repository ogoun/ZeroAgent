use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn request(addr: SocketAddr, method: &str, path: &str, host: &str, extra: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\nContent-Length: 0\r\n\r\n"
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut result = String::new();
    socket.read_to_string(&mut result).await.unwrap();
    result
}

#[tokio::test]
async fn traefik_can_move_two_live_agents_to_another_domain() {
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
    cfg.validate().unwrap();
    let invite = channel::Invitation {
        url: String::new(),
        channel,
        key,
    }
    .encode()
    .unwrap();
    let i = channel::Invitation::decode(&invite).unwrap();
    let mut target = registry::Target {
        id: token().unwrap(),
        alias: "studio".into(),
        key: i.key,
        channel: Some(i.channel),
        url: i.url,
        ssh: None,
    };
    let checks = async {
        let _one = agent::open(&target).await.unwrap();
        assert!(matches!(
            agent::open(&target).await,
            Err(agent::Problem::Alias)
        ));
        let mut bad = target.clone();
        bad.key = token().unwrap();
        assert!(matches!(agent::open(&bad).await, Err(agent::Problem::Key)));
        target.alias = "office".into();
        let _two = agent::open(&target).await.unwrap();
        let proto = "X-Forwarded-Proto: https\r\n";
        for host in ["old.example.org", "new.example.org:9443"] {
            let h = format!("{proto}X-Forwarded-Host: {host}\r\nOrigin: https://{host}\r\n");
            let result = request(addr, "GET", "/agents", host, &h).await;
            assert!(
                result.starts_with("HTTP/1.1 200")
                    && result.contains("studio")
                    && result.contains("office"),
                "{result}"
            );
            assert!(!result.contains(&target.key));
            assert!(
                request(addr, "POST", "/a/missing/code", host, &h)
                    .await
                    .starts_with("HTTP/1.1 503")
            );
            assert!(
                request(addr, "GET", "/_bfg/connect", host, &h)
                    .await
                    .starts_with("HTTP/1.1 404")
            );
        }
        for h in [
            "",
            "X-Forwarded-Proto: http\r\n",
            "X-Forwarded-Proto: wss\r\n",
            "X-Forwarded-Proto: wss\r\nUpgrade: websocket\r\n",
            "X-Forwarded-Proto: https\r\nOrigin: https://old.example.org\r\n",
            "X-Forwarded-Proto: https\r\nX-Forwarded-Host: old.example.org\r\n",
            "X-Forwarded-Proto: https\r\nX-Forwarded-Proto: https\r\n",
        ] {
            assert!(
                request(addr, "GET", "/agents", "new.example.org", h)
                    .await
                    .starts_with("HTTP/1.1 403")
            );
        }
        for extra in [
            "",
            "Upgrade: h2c\r\n",
            "Upgrade: websocket\r\nX-Forwarded-Proto: https\r\n",
            "Upgrade: websocket\r\nX-Forwarded-Host: other.example.org\r\n",
            "Upgrade: websocket\r\nOrigin: https://other.example.org\r\n",
        ] {
            let h = format!("X-Forwarded-Proto: wss\r\n{extra}");
            assert!(
                request(addr, "GET", "/_bfg/operator", "new.example.org", &h)
                    .await
                    .starts_with("HTTP/1.1 403")
            );
        }
        assert!(
            request(addr, "POST", "/a/studio/code", "new.example.org", proto)
                .await
                .starts_with("HTTP/1.1 403")
        );
        target.alias = "other".into();
        target.channel = Some(channel::provision(addr, addr).unwrap().1);
        assert!(matches!(
            agent::open(&target).await,
            Err(agent::Problem::Tls)
        ));
    };
    tokio::select! {
        result=tokio::time::timeout(Duration::from_secs(8), checks)=>result.unwrap(),
        result=serve_bound(Path::new("."),tcp,cfg)=>panic!("{result:?}"),
    }
}

#[test]
fn direct_mode_needs_a_public_identifier_and_proxy_needs_no_origin() {
    let addr = "192.0.2.10:22".parse().unwrap();
    let bind = "0.0.0.0:8787".parse().unwrap();
    let (identity, link) = channel::provision(addr, bind).unwrap();
    assert_eq!(link.address.to_string(), "192.0.2.10:8787");
    let mut cfg = Config {
        origin: "https://relay.example.org".into(),
        listen: bind,
        key: token().unwrap(),
        cert: None,
        private_key: None,
        behind_proxy: true,
        auto_tls: false,
        channel: Some(identity),
    };
    assert!(cfg.validate().is_err());
    cfg.behind_proxy = false;
    cfg.auto_tls = true;
    cfg.validate().unwrap();
    for bad in [
        "https://127.0.0.1",
        "https://[::1]",
        "https://192.168.1.1",
        "http://relay.example.org",
        "https://relay.example.org:8787",
        "https://relay.example.org/path",
        "https://relay.lan",
    ] {
        cfg.origin = bad.into();
        assert!(cfg.validate().is_err(), "{bad}");
    }
}
