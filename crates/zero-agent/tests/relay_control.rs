//! Browser Relay service startup and lost control reply over TLS, WebSocket and yamux.
#[path = "../../../test-support/fake_zam.rs"]
mod fake_zam;
mod support;

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use support::process::{env_in, strip_private_env};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use za_peer::{Channel, Endpoint, Failure, PeerTransport, Stream, Tunnel};
use za_protocol::{EventKind, RunId, RunRole, RunStatus, Seq, audit_action};
use za_store::NewRun;

struct Service(Child);
struct PrivateKey(std::path::PathBuf);
impl Drop for PrivateKey {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn browser_relay_starts_without_a_user_profile() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    let e = env_in("relay-control", "system-service", "");
    let bind = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = bind.local_addr().unwrap();
    let path = e.project.join("relay.json");
    let cfg = json!({
        "key": blake3::hash(uuid::Uuid::now_v7().as_bytes()).to_hex().to_string(),
        "origin": "https://relay.example.org",
        "listen": addr,
        "behind_proxy": true,
    });
    fs::write(&path, cfg.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bfg"));
    strip_private_env(&mut cmd)
        .args(["relay", "serve-ui", "--config"])
        .arg(&path)
        .current_dir(&e.project)
        .stdin(Stdio::null());
    for key in ["ZA_HOME", "HOME", "XDG_DATA_HOME", "LOCALAPPDATA"] {
        cmd.env_remove(key);
    }
    drop(bind);
    let mut service = Service(cmd.spawn().unwrap());
    let end = Instant::now() + Duration::from_secs(10);
    let mut tcp = loop {
        assert_eq!(service.0.try_wait().unwrap(), None, "Relay exited early");
        if let Ok(tcp) = TcpStream::connect_timeout(&addr, Duration::from_millis(100)) {
            break tcp;
        }
        assert!(Instant::now() < end, "Relay never listened");
        std::thread::sleep(Duration::from_millis(30));
    };
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.write_all(b"GET /agents HTTP/1.1\r\nHost: relay.example.org\r\nX-Forwarded-Proto: https\r\nConnection: close\r\n\r\n").unwrap();
    let mut reply = String::new();
    tcp.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200") && reply.ends_with("[]"));
}

fn relay(dir: &Path, program: &Path) -> (Service, String, String, Vec<u8>) {
    let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let pem = pair.cert.pem();
    fs::write(dir.join("cert.pem"), &pem).unwrap();
    fs::write(dir.join("key.pem"), pair.signing_key.serialize_pem()).unwrap();
    let out = strip_private_env(Command::new(program).arg("token"))
        .output()
        .unwrap();
    assert!(out.status.success());
    let keys = toml::from_str::<toml::Table>(std::str::from_utf8(&out.stdout).unwrap()).unwrap();
    let hash = keys["current_sha256"].as_str().unwrap();
    let cfg = dir.join("settings.toml");
    fs::write(&cfg,format!("listen='127.0.0.1:0'\ncertificate='cert.pem'\nprivate_key='key.pem'\ncurrent_sha256='{hash}'\n")).unwrap();
    let mut service = Service(
        strip_private_env(Command::new(program).args(["serve", "--config"]).arg(&cfg))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    BufReader::new(service.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    assert!(address.starts_with("TLS 127.0.0.1:"));
    let endpoint = format!("wss://{}", address[4..].trim());
    (
        service,
        endpoint,
        keys["token"].as_str().unwrap().to_owned(),
        pem.into_bytes(),
    )
}

async fn connect(endpoint: &Endpoint, token: &str) -> Tunnel {
    loop {
        let verified = endpoint.verify("client").await.unwrap();
        match verified.authenticate(token).await {
            Ok(mut peer) => {
                while !peer
                    .peers()
                    .await
                    .unwrap()
                    .iter()
                    .any(|name| name == "worker")
                {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                return peer.multiplex().await.unwrap();
            }
            Err(Failure::Duplicate) => tokio::time::sleep(Duration::from_millis(80)).await,
            Err(e) => panic!("authenticate: {e:?}"),
        }
    }
}

async fn submit(peer: &Tunnel, channel: Channel, request: &Value) -> Stream {
    let mut stream = peer.sender().open("worker", channel).await.unwrap();
    let data = serde_json::to_vec(request).unwrap();
    stream.write_u32(data.len() as u32).await.unwrap();
    stream.write_all(&data).await.unwrap();
    stream.flush().await.unwrap();
    stream
}

async fn result(mut stream: Stream) -> Value {
    let n = stream.read_u32().await.unwrap();
    assert!((1..=32768).contains(&n));
    let mut data = vec![0; n as usize];
    stream.read_exact(&mut data).await.unwrap();
    serde_json::from_slice(&data).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "set BFG_TEST_RELAY to a separately built zero-agent-relay binary"]
async fn lost_control_reply_reconnects_and_applies_once() {
    tokio::time::timeout(Duration::from_secs(90), exercise())
        .await
        .expect("relay control timeout");
}

async fn exercise() {
    let bin = std::env::var_os("BFG_TEST_RELAY").expect("BFG_TEST_RELAY");
    let vault = fake_zam::FakeZam::start().await;
    let auth = uuid::Uuid::now_v7().to_string();
    vault.require_token(&auth);
    let e = env_in(
        "relay-control",
        "disconnect",
        &format!("[memory]\nurl='{}'\n", vault.url()),
    );
    let _private = PrivateKey(e.home.join("key.pem"));
    let (_relay, url, key, pem) = relay(&e.home, Path::new(&bin));
    vault.add_vault("knowledge", "network", "token", Some(&key));
    let endpoint = Endpoint::new(&url, Some(&pem)).unwrap();
    let sharing = e.home.join("relay.toml");
    let configure = |verb: &str| {
        let cfg = format!(
            "address='{url}'\nname='worker'\ncertificate='cert.pem'\nkey_ref='network'\n[projects.demo]\npath='{}'\nverbs=['{verb}']\n",
            e.project.display()
        );
        fs::write(&sharing, cfg).unwrap();
    };
    configure("view");
    e.trust();
    let run = RunId::new();
    {
        let store = e.store();
        store
            .create_run(NewRun {
                id: run,
                project_id: "demo".into(),
                parent_id: None,
                role: RunRole::Top,
                model_profile: None,
            })
            .await
            .unwrap();
        store.set_status(run, RunStatus::Running, 0).await.unwrap();
    }
    let mut worker = Service(
        strip_private_env(&mut Command::new(env!("CARGO_BIN_EXE_bfg")))
            .args(["relay", "connect"])
            .env("ZA_HOME", &e.home)
            .env("ZA_MEMORY_TOKEN", &auth)
            .env_remove("LLAMA_URL")
            .current_dir(&e.project)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let peer = connect(&endpoint, &key).await;
    assert!(!vault.reveals().is_empty());
    let command = uuid::Uuid::now_v7();
    let q = json!({"method":"control","action":"pause","run":run,"generation":1,"command_id":command,"project":"demo"});
    assert_eq!(
        result(submit(&peer, Channel::Control, &q).await).await["result"],
        "denied"
    );
    configure("control");
    assert_eq!(
        result(submit(&peer, Channel::Files, &q).await).await["result"],
        "denied"
    );
    assert!(e.store().pending_stops().await.unwrap().is_empty());

    // Once the first byte of the reply arrives the worker has persisted the
    // request. Drop the whole connection without receiving a usable receipt.
    let mut partial = submit(&peer, Channel::Control, &q).await;
    partial.read_u8().await.unwrap();
    drop(partial);
    drop(peer);
    let peer = connect(&endpoint, &key).await;
    let ack = result(submit(&peer, Channel::Control, &q).await).await;
    assert_eq!(ack["result"], "accepted");
    assert_eq!(ack["command_id"], command.to_string());
    assert_eq!(result(submit(&peer, Channel::Control, &q).await).await, ack);
    let mut mismatch = q;
    mismatch["action"] = json!("cancel");
    assert_eq!(
        result(submit(&peer, Channel::Control, &mismatch).await).await["result"],
        "denied"
    );
    assert!(worker.0.try_wait().unwrap().is_none());
    drop(peer);
    drop(worker);

    let out = e.run(&[
        "run",
        "--project",
        e.project_arg(),
        "--resume",
        &run.to_string(),
    ]);
    assert_eq!(out.code(), Some(4), "{out:?}");
    let store = e.store();
    assert_eq!(
        store.get_run(run).await.unwrap().unwrap().status,
        RunStatus::Paused
    );
    assert!(store.pending_stops().await.unwrap().is_empty());
    assert_eq!(
        store
            .audit_by(audit_action::PEER_CONTROL, &command.to_string())
            .await
            .unwrap()
            .len(),
        1
    );
    let events = store.read_run(run, Seq(0), 100).await.unwrap();
    let controls = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::ControlRequested | EventKind::ControlApplied | EventKind::ControlAck
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        controls.iter().map(|e| &e.kind).collect::<Vec<_>>(),
        [
            &EventKind::ControlRequested,
            &EventKind::ControlAck,
            &EventKind::ControlApplied,
            &EventKind::ControlAck
        ]
    );
    for event in controls {
        assert_eq!(event.payload["command"], ack["request"]["command"]);
    }
    store.verify_audit().await.unwrap().unwrap();
}
