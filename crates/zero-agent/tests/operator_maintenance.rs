//! Exercise the real child process and a loopback controller. Additional
//! ignored tests on Linux use a private HTTP service or a transient OS unit.
#![cfg(any(windows, target_os = "linux"))]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use za_operator::{Console, Controller, Maintenance, Management};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Lab {
    root: PathBuf,
    listener: Option<TcpListener>,
    hub: Controller,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Lab {
    fn cli(&self) -> Command {
        let mut c = Command::new(
            std::env::var_os("BFG_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_bfg").into()),
        );
        c.current_dir(&self.root)
            .env("ZA_HOME", self.root.join("worker"))
            .arg("operator")
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        c
    }
    fn start(&self) -> Child {
        self.cli().args(["run", "--once"]).spawn().unwrap()
    }
    async fn exchange(&mut self) {
        let (socket, _) = self.listener.as_ref().unwrap().accept().await.unwrap();
        let request = self.hub.receive(socket, now()).await.unwrap();
        self.hub
            .authorize(request, now())
            .unwrap()
            .send()
            .await
            .unwrap();
    }
    async fn finish(&mut self, mut child: Child) {
        for _ in 0..1500 {
            if let Some(rc) = child.try_wait().unwrap() {
                assert!(rc.success(), "worker exited with {rc}");
                return;
            }
            tokio::select! {
                incoming = self.listener.as_ref().unwrap().accept() => {
                    let request = self.hub.receive(incoming.unwrap().0, now()).await.unwrap();
                    self.hub.authorize(request, now()).unwrap().send().await.unwrap();
                }
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("test worker timeout");
    }
    fn queue(&mut self, batch: u64, cmd: Console) {
        self.hub
            .console("lab", cmd, now(), batch, None, "test")
            .unwrap();
    }
    fn result(&self, batch: u64) -> i32 {
        self.hub.command_result("lab", batch, "test").unwrap().code
    }
    fn state(&self) -> String {
        std::fs::read_to_string(self.root.join("service")).unwrap()
    }
}

async fn paired() -> Lab {
    let dir = if cfg!(target_os = "linux") && std::env::var_os("BFG_TEST_BIN").is_some() {
        std::env::current_dir().unwrap()
    } else {
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = dir.join(format!("maintenance-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir(&root).unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let mut lab = Lab {
        root,
        listener: Some(socket),
        hub: Controller::new().unwrap(),
    };
    let ticket = lab.hub.invite("lab", now()).unwrap();
    let mut join = lab
        .cli()
        .args(["join", "--agent", &address.to_string()])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    join.stdin
        .take()
        .unwrap()
        .write_all(ticket.as_bytes())
        .unwrap();
    drop(ticket);
    lab.finish(join).await;
    lab.finish(lab.start()).await;
    let info = &lab.hub.details("lab").unwrap().inventory;
    assert!(info.maintenance);
    lab.hub
        .manage(
            "lab",
            Management {
                protected: true,
                node_auto: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

    lab
}

#[tokio::test]
async fn maintenance_survives_loss_of_controller_and_worker_without_reapplying() {
    let mut lab = paired().await;
    let address = lab.listener.as_ref().unwrap().local_addr().unwrap();
    let platform = lab.hub.details("lab").unwrap().inventory.platform;
    let p = lab.root.display().to_string();
    assert!(!p.contains('\''));
    let test = |value: &str| {
        if cfg!(windows) {
            format!("if ([IO.File]::ReadAllText('{p}/service') -ne '{value}') {{ exit 1 }}")
        } else {
            format!("test \"$(cat '{p}/service')\" = '{value}'")
        }
    };
    let set = |value: &str| {
        if cfg!(windows) {
            format!("[IO.File]::WriteAllText('{p}/service','{value}')")
        } else {
            format!("printf %s '{value}' > '{p}/service'")
        }
    };
    let count = if cfg!(windows) {
        format!("[IO.File]::AppendAllText('{p}/count','x')")
    } else {
        format!("printf x >> '{p}/count'")
    };
    let mut cmd = Console {
        stage: None,
        platform,
        text: set("new"),
        maintenance: Some(Maintenance {
            resume_after: None,
            precheck: test("old"),
            verify: test("new"),
            rollback: set("old"),
            restored: test("old"),
        }),
    };
    std::fs::write(lab.root.join("service"), "busy").unwrap();
    lab.queue(1, cmd.clone());
    lab.finish(lab.start()).await;
    assert_eq!((lab.result(1), lab.state()), (70, "busy".into()));
    std::fs::write(lab.root.join("service"), "old").unwrap();
    lab.queue(2, cmd.clone());
    lab.finish(lab.start()).await;
    assert_eq!((lab.result(2), lab.state()), (0, "new".into()));
    std::fs::write(lab.root.join("service"), "old").unwrap();
    cmd.text = set("maintenance");
    lab.queue(3, cmd.clone());
    lab.finish(lab.start()).await;
    assert_eq!((lab.result(3), lab.state()), (71, "old".into()));

    // Lost network after dispatch: both failure and recovery are local.
    cmd.text = format!("{}; exit 1", set("maintenance"));
    lab.queue(4, cmd.clone());
    let mut worker = lab.start();
    tokio::time::timeout(Duration::from_secs(12), lab.exchange())
        .await
        .unwrap();
    lab.listener = None;
    assert!(!worker.wait().unwrap().success());
    assert_eq!(lab.state(), "old");
    lab.listener = Some(TcpListener::bind(address).await.unwrap());
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(4), 71);

    // Abrupt death after apply started. Restart with the controller still down.
    let wait = if cfg!(windows) {
        "Start-Sleep -Seconds 4"
    } else {
        "exec sleep 4"
    };
    cmd.text = format!("{count}; {}; {wait}", set("maintenance"));
    lab.queue(5, cmd.clone());
    let mut worker = lab.start();
    tokio::time::timeout(Duration::from_secs(12), lab.exchange())
        .await
        .unwrap();
    lab.listener = None;
    for _ in 0..500 {
        if lab.state() == "maintenance" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(lab.state(), "maintenance");
    worker.kill().unwrap();
    worker.wait().unwrap();
    assert!(!lab.start().wait().unwrap().success());
    assert_eq!(lab.state(), "old");
    lab.listener = Some(TcpListener::bind(address).await.unwrap());
    lab.finish(lab.start()).await;
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(5), 71);
    assert_eq!(
        std::fs::read_to_string(lab.root.join("count")).unwrap(),
        "x"
    );

    // A successful rollback exit alone cannot establish service health.
    cmd.text = set("maintenance");
    cmd.maintenance.as_mut().unwrap().rollback = count;
    lab.queue(6, cmd);
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(6), 72);
    assert_eq!(
        std::fs::read_to_string(lab.root.join("count")).unwrap(),
        "xxxx"
    );
    assert!(lab.hub.overview("lab").unwrap().recovery_unverified);
}

/// A successful exit and an HTTP 200 can still conceal a data loss.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "Needs Python 3, SQLite and an isolated Linux test directory"]
async fn restores_http_access_and_sqlite_data_before_reconnecting() {
    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut lab = paired().await;
    let address = lab.listener.as_ref().unwrap().local_addr().unwrap();
    let platform = lab.hub.details("lab").unwrap().inventory.platform;
    let fixture = lab.root.join("service.py");
    std::fs::write(&fixture, include_bytes!("support/maintenance_http.py")).unwrap();
    let script = fixture.to_str().unwrap();
    assert!(!script.contains('\''));
    let run = |arg: &str| {
        Command::new("/usr/bin/python3")
            .args(["-I", script, arg])
            .status()
            .unwrap()
            .success()
    };
    let _server = Server(
        Command::new("/usr/bin/python3")
            .args(["-I", script, "serve"])
            .spawn()
            .unwrap(),
    );
    let root = lab.root.clone();
    let wait = |file: &'static str| {
        let path = root.join(file);
        async move {
            tokio::time::timeout(Duration::from_secs(12), async {
                while !path.exists() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
        }
    };
    wait("port").await;
    assert!(run("baseline"));
    let action = |name: &str| format!("/usr/bin/python3 -I '{script}' {name}");
    let mut cmd = Console {
        stage: None,
        platform,
        text: action("migrate-broken"),
        maintenance: Some(Maintenance {
            resume_after: None,
            precheck: action("precheck"),
            verify: action("healthy"),
            rollback: action("rollback"),
            restored: action("baseline"),
        }),
    };
    // Missing backup must prevent entry into maintenance.
    lab.queue(10, cmd.clone());
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(10), 70);
    assert!(!lab.root.join("changed").exists());
    assert!(run("baseline"));
    assert!(run("backup"));
    lab.queue(11, cmd.clone());
    let mut worker = lab.start();
    tokio::time::timeout(Duration::from_secs(12), lab.exchange())
        .await
        .unwrap();
    wait("changed").await;
    assert!(run("unavailable"));
    lab.listener = None;
    std::fs::write(lab.root.join("release"), b"").unwrap();
    assert!(!worker.wait().unwrap().success());
    assert!(lab.root.join("wrong-data").is_file());
    assert!(run("baseline"));
    lab.listener = Some(TcpListener::bind(address).await.unwrap());
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(11), 71);

    cmd.text = action("migrate");
    lab.queue(12, cmd);
    lab.finish(lab.start()).await;
    assert_eq!(lab.result(12), 0);
    assert!(run("healthy"));
}

/// Run explicitly on an isolated systemd test machine with BFG_TEST_BIN
/// pointing to the release worker. No installed unit or real node is used.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "Starts and crashes its own transient systemd test unit"]
async fn systemd_restores_offline_and_stops_the_orphaned_apply() {
    struct Transient(String);
    impl Drop for Transient {
        fn drop(&mut self) {
            let _ = Command::new("systemctl").args(["stop", &self.0]).status();
        }
    }
    let exe = PathBuf::from(std::env::var_os("BFG_TEST_BIN").unwrap())
        .canonicalize()
        .unwrap();
    let mut lab = paired().await;
    let address = lab.listener.as_ref().unwrap().local_addr().unwrap();
    let platform = lab.hub.details("lab").unwrap().inventory.platform;
    let p = lab.root.display().to_string();
    assert!(!p.contains('\''));
    let path = format!("'{p}/service'");
    std::fs::write(lab.root.join("service"), "old").unwrap();
    let baseline = format!("grep -qx old {path}");
    lab.queue(9,Console {
        stage: None,
        platform, text: format!("printf x >> '{p}/count'; printf maintenance > {path}; sleep 9; printf late > {path}"),
        maintenance: Some(Maintenance {
            resume_after: None,
            precheck: baseline.clone(), verify: "exit 1".into(),
            rollback: format!("printf old > {path}"), restored: baseline,
        }),
    });
    let name = format!("bfg-test-recover-{}-{}.service", std::process::id(), now());
    assert!(
        Command::new("systemd-run")
            .args([
                "--no-ask-password",
                "--collect",
                "--unit",
                &name,
                "--service-type=exec",
                "--property=NoNewPrivileges=yes",
                "--property=UMask=0077",
                "--property=Restart=on-failure",
                "--property=RestartSec=5s",
                &format!("--setenv=ZA_HOME={p}/worker"),
            ])
            .arg(exe)
            .args(["operator", "run"])
            .status()
            .unwrap()
            .success()
    );
    let unit = Transient(name);
    tokio::time::timeout(Duration::from_secs(12), lab.exchange())
        .await
        .unwrap();
    lab.listener = None;
    for _ in 0..200 {
        if lab.state() == "maintenance" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(lab.state(), "maintenance");
    assert!(
        Command::new("systemctl")
            .args(["kill", "--signal=SIGKILL", "--kill-whom=main", &unit.0])
            .status()
            .unwrap()
            .success()
    );
    for _ in 0..150 {
        if lab.state() == "old" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(lab.state(), "old");
    // Let the original delayed writer's deadline pass before reconnecting.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(lab.state(), "old");
    lab.listener = Some(TcpListener::bind(address).await.unwrap());
    tokio::time::timeout(Duration::from_secs(40), lab.exchange())
        .await
        .unwrap();
    assert_eq!(lab.result(9), 71);
    assert_eq!(
        std::fs::read_to_string(lab.root.join("count")).unwrap(),
        "x"
    );
}
