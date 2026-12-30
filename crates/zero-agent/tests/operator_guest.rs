//! A real worker on loopback. A controller persists the outcome but loses
//! the first acknowledgement. A fresh worker must resend only the receipt.
#![cfg(any(windows, target_os = "linux"))]
mod support;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use support::process::{Env, env_in};
use tokio::net::TcpListener;
use za_operator::{Controller, Frequency, Kind};
use zeroize::Zeroizing;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Fixture {
    server: TcpListener,
    hub: Controller,
    worker: Arc<Env>,
}
impl Fixture {
    /// Count authenticated exchanges instead of using wall-clock sleeps.
    async fn run(
        &mut self,
        ticket: Option<Zeroizing<String>>,
        allow: bool,
        drop_reply: Option<usize>,
    ) -> (bool, usize) {
        let address = self.server.local_addr().unwrap().to_string();
        let worker = Arc::clone(&self.worker);
        let mut process = tokio::task::spawn_blocking(move || {
            if let Some(ticket) = ticket {
                let out =
                    worker.command_input(&["operator", "join", "--agent", &address], &ticket, &[]);
                assert!(
                    !out.stdout.contains(ticket.as_str()) && !out.stderr.contains(ticket.as_str())
                );
                out.status.success()
            } else if worker.home.join("recipes.toml").is_file() {
                let file = worker.home.join("recipes.toml");
                worker
                    .run(&[
                        "operator",
                        "run",
                        "--once",
                        "--recipes",
                        file.to_str().unwrap(),
                    ])
                    .status
                    .success()
            } else if allow {
                worker
                    .run(&["operator", "run", "--once", "--allow-listeners"])
                    .status
                    .success()
            } else {
                worker.run(&["operator", "run", "--once"]).status.success()
            }
        });
        let mut count = 0;
        loop {
            tokio::select! {
                result=&mut process => return (result.unwrap(),count),
                incoming=self.server.accept()=>{
                    let socket=incoming.unwrap().0;
                    let Ok(req)=self.hub.receive(socket,now()).await else { continue };
                    let Ok(reply)=self.hub.authorize(req,now()) else {continue};
                    count+=1;
                    if Some(count)!=drop_reply { reply.send().await.unwrap(); }
                }
            }
        }
    }

    fn history(&self) -> Vec<serde_json::Value> {
        serde_json::to_value(self.hub.overview("lab").unwrap()).unwrap()["history"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[test]
fn boot_status_does_not_compete_with_the_worker_for_the_execution_lock() {
    let node = env_in("operator", "boot-status", "");
    std::fs::create_dir_all(&node.home).unwrap();
    let worker = std::fs::File::create(node.home.join("operator-execution.lock")).unwrap();
    worker.try_lock().unwrap();
    let status = node.run(&["operator", "autostart", "status"]);
    assert!(status.status.success() && status.stdout.contains("disabled"));
    assert!(
        !node
            .run(&["operator", "autostart", "disable"])
            .status
            .success()
    );
}

#[test]
fn boot_changes_require_a_registered_profile_or_a_valid_invitation() {
    let mut node = env_in("operator", "boot", "");
    node.home = node.home.join("fresh");
    assert!(!node.home.exists());
    let state = node.run(&["operator", "autostart", "status"]);
    assert!(state.status.success() && state.stdout.contains("disabled"));
    let enable = node.run(&["operator", "autostart", "enable"]);
    assert!(!enable.status.success());
    for transient in [true, false] {
        let mut args = vec!["operator", "join", "--agent", "127.0.0.1:1", "--autostart"];
        if transient {
            args.push("--start");
        }
        let bad = node.command_input(&args, "invalid", &[]);
        assert!(!bad.status.success());
        if transient {
            assert!(bad.stderr.contains("--start") && bad.stderr.contains("--autostart"));
        } else {
            assert!(
                bad.stderr
                    .contains(&za_operator::install::BootIssue::Invitation.marker())
            );
        }
        assert!(!node.home.join("operator-boot").exists());
        assert!(!node.home.join("operator-node.bin").exists());
    }
    assert!(
        node.run(&["operator", "autostart", "disable"])
            .status
            .success()
    );
}

#[test]
fn ssh_join_requires_an_absolute_data_directory_before_reading_the_invite() {
    let node = env_in("operator", "missing-home", "");
    for home in ["", "relative"] {
        let output = node.run_env_in(
            None,
            &["operator", "join", "--agent", "127.0.0.1:1", "--autostart"],
            &[("ZA_HOME", home)],
            &["HOME", "XDG_DATA_HOME", "LOCALAPPDATA"],
        );
        assert!(!output.status.success());
        assert!(
            output
                .stderr
                .contains(&za_operator::install::BootIssue::Home.marker())
        );
    }
}

#[tokio::test]
async fn fresh_ssh_join_reports_an_existing_profile_without_changing_it() {
    let mut f = Fixture {
        server: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        hub: Controller::new().unwrap(),
        worker: Arc::new(env_in("operator", "existing", "")),
    };
    let ticket = f.hub.invite("original", now()).unwrap();
    assert_eq!(f.run(Some(ticket), false, None).await, (true, 2));
    let profile = f.worker.home.join("operator-node.bin");
    let before = Zeroizing::new(std::fs::read(&profile).unwrap());
    let other = f.hub.invite("new", now()).unwrap();
    let output = f.worker.command_input(
        &["operator", "join", "--agent", "127.0.0.1:1", "--autostart"],
        &other,
        &[],
    );
    assert!(!output.status.success());
    assert!(
        output
            .stderr
            .contains(&za_operator::install::BootIssue::Ownership.marker())
    );
    assert!(!output.stderr.contains(other.as_str()));
    assert!(!output.stdout.contains(other.as_str()));
    assert!(std::fs::read(profile).unwrap() == *before);
    assert!(!f.worker.home.join("operator-boot").exists());
}

#[tokio::test]
async fn join_start_polls_after_join_exits_and_stop_releases_the_profile() {
    let mut f = Fixture {
        server: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        hub: Controller::new().unwrap(),
        worker: Arc::new(env_in("operator", "start", "")),
    };
    let ticket = f.hub.invite("lab", now()).unwrap();
    let address = f.server.local_addr().unwrap().to_string();
    let worker = f.worker.clone();
    let join = tokio::task::spawn_blocking(move || {
        let out = worker.command_input(
            &["operator", "join", "--agent", &address, "--start"],
            &ticket,
            &[],
        );
        out.status.success()
            && !out.stdout.contains(ticket.as_str())
            && !out.stderr.contains(ticket.as_str())
    });
    // Drop one TLS handshake after enrollment and the first runner poll.
    // Only the original controller can complete the next exchange.
    let connected = tokio::time::timeout(std::time::Duration::from_secs(45), async {
        for attempt in 0..5 {
            let socket = f.server.accept().await.ok()?.0;
            if attempt == 3 {
                drop(socket);
                continue;
            }
            let request = f.hub.receive(socket, now()).await.ok()?;
            f.hub.authorize(request, now()).ok()?.send().await.ok()?;
        }
        join.await.ok()
    })
    .await;
    let marker = f.worker.home.join("operator-run.pid");
    let active = marker.is_file();
    let stopped = f.worker.run(&["operator", "stop"]);
    assert_eq!(connected.unwrap(), Some(true));
    assert!(active && stopped.status.success() && !marker.exists());
    assert_eq!(f.run(None, false, None).await, (true, 1));
}

#[tokio::test]
async fn local_recipe_is_pinned_and_returns_status_only() {
    let mut f = Fixture {
        server: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        hub: Controller::new().unwrap(),
        worker: Arc::new(env_in("operator", "recipes", "")),
    };
    let ticket = f.hub.invite("lab", now()).unwrap();
    assert_eq!(f.run(Some(ticket), false, None).await, (true, 2));
    let path = f.worker.home.join("recipes.toml");
    let script = "echo private-output\nexit 7";
    std::fs::write(&path, format!("[commands]\nverify='''{script}'''\n")).unwrap();
    assert_eq!(f.run(None, false, None).await, (true, 1));
    let k = Kind::Recipe(za_operator::RecipeId::from_local("verify", script));
    f.hub.schedule("lab", k, Frequency::Once, now()).unwrap();
    assert_eq!(f.run(None, false, None).await, (true, 2));
    let history = f.history();
    assert_eq!(history[0]["report"]["exit"]["code"], 7);
    assert!(
        !serde_json::to_string(&history)
            .unwrap()
            .contains("private-output")
    );
    f.hub.schedule("lab", k, Frequency::Daily, now()).unwrap();
    std::fs::write(path, "[commands]\nverify='exit 5'\n").unwrap();
    assert_eq!(f.run(None, false, None).await, (true, 1));
    assert_eq!(f.history()[1]["report"], "denied");
    assert!(f.hub.overview("lab").unwrap().schedules.is_empty());
}

#[tokio::test]
async fn recover_saved_report_on_next_process() {
    let mut f = Fixture {
        server: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        hub: Controller::new().unwrap(),
        worker: Arc::new(env_in("operator", "receipt", "")),
    };
    let ticket = f.hub.invite("lab", now()).unwrap();
    assert_eq!(f.run(Some(ticket), false, None).await, (true, 2));
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(f.worker.home.join("operator-node.bin"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
    f.hub
        .schedule("lab", Kind::Listeners, Frequency::Weekly, now())
        .unwrap();
    assert_eq!(f.run(None, true, Some(2)).await, (false, 2));
    let before = f.history();
    assert_eq!(before.len(), 1);
    let list = before[0]["report"]["ports"]["tcp"]
        .as_array()
        .expect("TCP result");
    assert!(
        list.iter()
            .any(|port| port.as_u64() == Some(f.server.local_addr().unwrap().port() as u64))
    );
    assert_eq!(f.run(None, true, None).await, (true, 2));
    assert!(f.history() == before);
    assert_eq!(f.run(None, true, None).await, (true, 1));
    f.hub.cancel("lab", Kind::Listeners).unwrap();
    f.hub
        .schedule("lab", Kind::Listeners, Frequency::Once, now())
        .unwrap();
    assert_eq!(f.run(None, false, None).await, (true, 2));
    assert!(f.history()[1]["report"]["ports"]["tcp"].is_array());
    f.hub.revoke("lab").unwrap();
    assert_eq!(f.run(None, true, None).await, (false, 0));
    assert!(
        f.worker
            .run(&["operator", "forget", "lab"])
            .status
            .success()
    );
}

// Import a prior controller receipt. Never schedule an actual installation.
#[tokio::test]
#[ignore = "Reads the local Debian/Ubuntu or Windows Update restart indicator"]
async fn real_reboot_check_after_controller_upgrade_survives_lost_ack() {
    let mut f = Fixture {
        server: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        hub: Controller::new().unwrap(),
        worker: Arc::new(env_in("operator", "reboot-flag", "")),
    };
    let ticket = f.hub.invite("lab", now()).unwrap();
    assert_eq!(f.run(Some(ticket), false, None).await, (true, 2));
    let mut seed = serde_json::to_value(&f.hub).unwrap();
    let queue = &mut seed["nodes"]["lab"]["queue"];
    queue["sequence"] = 17.into();
    queue["history"] = serde_json::json!([{
        "at":now()-300,
        "job":{"id":17,"kind":"security_updates","deadline":now()-5},
        "report":{"updated":{"installed":63,"remaining":0,"reboot":true}}
    }]);
    f.hub = serde_json::from_value(seed).unwrap();
    let state = |f: &Fixture| serde_json::to_value(f.hub.overview("lab").unwrap().reboot).unwrap();
    let history = f.history();
    assert_eq!(state(&f)["status"], "pending");
    assert_eq!(f.run(None, false, Some(2)).await, (false, 2));
    let result = state(&f);
    assert!(matches!(
        result["status"].as_str(),
        Some("clear" | "required")
    ));
    assert_eq!(f.run(None, false, None).await, (true, 2));
    assert_eq!(state(&f), result);
    assert_eq!(f.history(), history);
    println!("Restart flag checked, status {}", result["status"]);
}
