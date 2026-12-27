//! A private ACME directory signs the actual CSR. No network beyond loopback.
use super::*;
use crate::ui::profile::{RELAY_ACCOUNT, RELAY_CERT};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rcgen::{CertificateParams, CertificateSigningRequestParams, CertifiedIssuer, KeyPair};
use rustls::{ClientConfig, RootCertStore, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::TlsConnector;

const DOMAIN: &str = "relay.example.org";
fn client(root: &CertificateDer<'static>) -> ClientConfig {
    let mut store = RootCertStore::empty();
    store.add(root.clone()).unwrap();
    ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(store)
        .with_no_client_auth()
}
struct Directory {
    base: String,
    name: &'static str,
    kind: &'static str,
    challenge_name: &'static str,
    relay: SocketAddr,
    issuer: CertifiedIssuer<'static, KeyPair>,
    validated: AtomicBool,
    orders: AtomicUsize,
    cert: Mutex<String>,
}
fn decode(data: &[u8], name: &str) -> Vec<u8> {
    B64.decode(
        serde_json::from_slice::<Value>(data).unwrap()[name]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}
async fn api(State(dir): State<Arc<Directory>>, uri: axum::http::Uri, body: Bytes) -> Response {
    let url = |path: &str| format!("{}/{}", dir.base, path);
    let mut res = Response::builder().header("replay-nonce", token().unwrap());
    let data = match uri.path() {
        "/directory" => {
            json!({"newNonce":url("nonce"),"newAccount":url("account"),"newOrder":url("new"),
                "meta":{"profiles":{"shortlived":"test"}}})
        }
        "/nonce" => return res.body(Body::empty()).unwrap(),
        "/account" => {
            res = res.header("location", url("key"));
            json!({})
        }
        "/new" => {
            let payload: Value = serde_json::from_slice(&decode(&body, "payload")).unwrap();
            assert_eq!(
                payload["identifiers"],
                json!([{"type":dir.kind,"value":dir.name}])
            );
            if dir.kind == "ip" {
                assert_eq!(payload["profile"], "shortlived");
            } else {
                assert!(payload.get("profile").is_none());
            }
            dir.orders.fetch_add(1, Ordering::SeqCst);
            res = res.header("location", url("order"));
            json!({"status":"pending","authorizations":[url("auth")],"finalize":url("sign")})
        }
        "/auth" => json!({"status":if dir.validated.load(Ordering::SeqCst){"valid"}else{"pending"},
            "identifier":{"type":dir.kind,"value":dir.name},
            "challenges":[{"type":"tls-alpn-01","url":url("challenge"),"token":token().unwrap(),"status":"pending"}]}),
        "/challenge" => {
            // The one-time ALPN certificate is self-signed and has a critical
            // ACME extension. A normal verifier must see it but refuse it.
            let mut cfg = client(dir.issuer.der());
            cfg.alpn_protocols = vec![b"acme-tls/1".to_vec()];
            let tcp = TcpStream::connect(dir.relay).await.unwrap();
            let error = TlsConnector::from(Arc::new(cfg))
                .connect(dir.challenge_name.try_into().unwrap(), tcp)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    error
                        .get_ref()
                        .and_then(|e| e.downcast_ref::<rustls::Error>()),
                    Some(rustls::Error::InvalidCertificate(_))
                ),
                "{error:?}"
            );
            dir.validated.store(true, Ordering::SeqCst);
            json!({"type":"tls-alpn-01","url":url("challenge"),"status":"valid"})
        }
        "/order" if dir.cert.lock().unwrap().is_empty() => {
            json!({"status":"ready","authorizations":[url("auth")],"finalize":url("sign")})
        }
        "/order" => {
            json!({"status":"valid","certificate":url("cert"),"authorizations":[url("auth")],"finalize":url("sign")})
        }
        "/sign" => {
            assert!(dir.validated.load(Ordering::SeqCst));
            let der = decode(&decode(&body, "payload"), "csr");
            let csr = CertificateSigningRequestParams::from_der(&der.into()).unwrap();
            *dir.cert.lock().unwrap() = csr.signed_by(&dir.issuer).unwrap().pem();
            json!({"status":"valid","certificate":url("cert"),"authorizations":[],"finalize":url("sign")})
        }
        "/cert" => {
            return res
                .body(Body::from(dir.cert.lock().unwrap().clone()))
                .unwrap();
        }
        path => panic!("unexpected ACME endpoint {path}"),
    };
    res.body(Body::from(data.to_string())).unwrap()
}
fn site(browser: Router) -> Site {
    Site {
        private: None,
        public: None,
        managed: None,
        browser,
        agents: Router::new(),
    }
}
async fn check_https(dir: &Directory, addr: SocketAddr) {
    let tls = TlsConnector::from(Arc::new(client(dir.issuer.der())));
    let mut io = tls
        .connect(
            dir.name.try_into().unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        )
        .await
        .unwrap();
    io.write_all(
        format!(
            "GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            dir.name
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut response = String::new();
    io.read_to_string(&mut response).await.unwrap();
    assert!(response.ends_with("relay online"), "{response}");
}

#[tokio::test]
async fn replaces_expired_certificate_and_restarts_from_disk_without_an_order() {
    exercise("dns", DOMAIN, DOMAIN, true).await;
}

#[tokio::test]
async fn first_ip_certificate_uses_shortlived_profile_and_reverse_sni() {
    exercise("ip", "192.0.2.10", "10.2.0.192.in-addr.arpa", false).await;
}

async fn exercise(
    kind: &'static str,
    name: &'static str,
    challenge_name: &'static str,
    renew: bool,
) {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ca = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let mut params = CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let dir = Arc::new(Directory {
        name,
        kind,
        challenge_name,
        base: format!("https://{}", tcp.local_addr().unwrap()),
        relay: public.local_addr().unwrap(),
        issuer: CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap(),
        validated: AtomicBool::new(false),
        orders: AtomicUsize::new(0),
        cert: Mutex::default(),
    });
    let mut directory = site(Router::new().fallback(api).with_state(dir.clone()));
    directory.public = Some(
        server(
            vec![ca.cert.der().clone()],
            PrivatePkcs8KeyDer::from(ca.signing_key.serialize_der()).into(),
        )
        .unwrap(),
    );
    let root = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join(token().unwrap());
    std::fs::create_dir(&root).unwrap();
    let endpoint = format!("{}/directory", dir.base);
    let domains = [name.to_string()];
    let mut params = CertificateParams::new(domains.to_vec()).unwrap();
    params.not_before = rcgen::date_time_ymd(2000, 1, 1);
    params.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let key = KeyPair::generate().unwrap();
    let expired = format!(
        "{}\n{}",
        key.serialize_pem(),
        params.self_signed(&key).unwrap().pem()
    );
    if renew {
        RELAY_CERT
            .replace(&root, None, Some(expired.as_bytes()))
            .unwrap();
    }
    let config = || {
        let mut roots = RootCertStore::empty();
        roots.add(ca.cert.der().clone()).unwrap();
        roots.add(dir.issuer.der().clone()).unwrap();
        acme::Config {
            name: name.into(),
            directory: endpoint.clone(),
            dir: root.clone(),
            roots,
        }
    };
    let relay = || site(Router::new().fallback(|| async { "relay online" }));
    let (status, mut events) = tokio::sync::watch::channel(Certificate::Pending);
    let checks = async {
        events.changed().await.unwrap();
        assert!(
            *events.borrow_and_update() == Certificate::Loaded,
            "ACME issuance failed"
        );
        assert!(RELAY_ACCOUNT.exists(&root));
        assert!(RELAY_CERT.read(&root).unwrap().unwrap().as_slice() != expired.as_bytes());
        check_https(&dir, dir.relay).await;
    };
    tokio::select! {
        result=directory.listen(tcp)=>panic!("{result:?}"),
        result=relay().automatic(public,config(),&status)=>panic!("{result:?}"),
        result=tokio::time::timeout(Duration::from_secs(12),checks)=>result.unwrap(),
    }
    assert_eq!(dir.orders.load(Ordering::SeqCst), 1);
    let next = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = next.local_addr().unwrap();
    let (status, mut events) = tokio::sync::watch::channel(Certificate::Pending);
    tokio::select! {
        result=relay().automatic(next,config(),&status)=>panic!("{result:?}"),
        result=tokio::time::timeout(Duration::from_secs(5), async {
            events.changed().await.unwrap();
            assert!(*events.borrow()==Certificate::Loaded);
            check_https(&dir,addr).await;
        })=>result.unwrap(),
    }
    // The issuer is offline. A valid certificate already due for renewal
    // must continue to serve browsers even after an unsuccessful attempt.
    let mut due = CertificateParams::new(domains.to_vec()).unwrap();
    let now = std::time::SystemTime::now();
    due.not_before = (now - Duration::from_secs(5 * 86400)).into();
    due.not_after = (now + Duration::from_secs(86400)).into();
    let due = format!(
        "{}\n{}",
        key.serialize_pem(),
        due.signed_by(&key, &dir.issuer).unwrap().pem()
    );
    let previous = RELAY_CERT.read(&root).unwrap().unwrap();
    RELAY_CERT
        .replace(&root, Some(&previous), Some(due.as_bytes()))
        .unwrap();
    let next = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = next.local_addr().unwrap();
    let (status, mut events) = tokio::sync::watch::channel(Certificate::Pending);
    tokio::select! {
        result=relay().automatic(next,config(),&status)=>panic!("{result:?}"),
        result=tokio::time::timeout(Duration::from_secs(6), async {
            events.wait_for(|s| *s==Certificate::Retrying).await.unwrap();
            check_https(&dir,addr).await;
            assert!(RELAY_CERT.read(&root).unwrap().unwrap() == due.as_bytes());
        })=>result.unwrap(),
    }
    std::fs::remove_dir_all(root).unwrap();
}
