use super::*;
use crate::operator::NODE;
use std::cell::Cell;
use tokio::net::TcpListener;
use za_operator::{ConsoleMode, Controller, Inventory, Maintenance, Platform};

struct Fake {
    boot: &'static str,
    ready: bool,
    instance: u32,
    requests: Cell<usize>,
}
impl Machine for Fake {
    async fn ready(&self, _: &Path) -> bool {
        self.ready
    }
    fn instance(&self) -> String {
        self.instance.to_string()
    }
    async fn boot(&self, _: &Console, _: Option<&str>) -> Option<String> {
        Some(self.boot.into())
    }
    async fn apply(&self, _: &Console) -> bool {
        self.requests.set(self.requests.get() + 1);
        // Power cut before the shutdown command returns.
        std::future::pending().await
    }
    async fn wait(&self, _: u64) {}
}

fn reopen(home: &Path) -> Profile<Operator> {
    Profile::open(home, NODE, || Err(Error::Storage)).unwrap()
}

async fn exchange(socket: &TcpListener, controller: &mut Controller) {
    let (stream, _) = socket.accept().await.unwrap();
    let req = controller.receive(stream, now().unwrap()).await.unwrap();
    controller
        .authorize(req, now().unwrap())
        .unwrap()
        .send()
        .await
        .unwrap();
}

async fn scenario(
    condition: ResumeAfter,
    verify: &str,
    changed: bool,
    expected: i32,
    reason: &str,
) {
    let home = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".tmp")
        .join(format!("boot-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&home).unwrap();
    let mut hub = Controller::new().unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let invite = hub.invite("lab", now().unwrap()).unwrap();
    let mut profile = Profile::open(&home, NODE, || {
        Operator::from_invite(socket.local_addr().unwrap(), &invite, now()?)
    })
    .unwrap();
    let inv = Inventory {
        maintenance: true,
        platform: if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Debian
        },
        version: Some([0, 0, 22]),
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    let (_, joined) = tokio::join!(
        async {
            for _ in 0..2 {
                exchange(&socket, &mut hub).await;
            }
        },
        profile.data.check_in(now().unwrap(), inv.clone())
    );
    assert!(joined.unwrap().is_none());
    let cmd = Console {
        stage: None,
        platform: inv.platform,
        text: "arbitrary approved action".into(),
        maintenance: Some(Maintenance {
            resume_after: Some(condition),
            precheck: "exit 0".into(),
            verify: verify.into(),
            rollback: "exit 0".into(),
            restored: "exit 0".into(),
        }),
    };
    hub.console("lab", cmd.clone(), now().unwrap(), 9, None, "run")
        .unwrap();
    assert!(hub.pending_restart("run"));
    assert!(!hub.pending_restart("other-run"));
    assert_eq!(
        hub.console("lab", cmd.clone(), now().unwrap(), 10, None, "run"),
        Err(Error::Busy)
    );
    let (_, job) = tokio::join!(
        exchange(&socket, &mut hub),
        profile.data.check_in(now().unwrap(), inv)
    );
    let job = job.unwrap().unwrap();
    assert_eq!(profile.data.take_command(), Some(cmd.clone()));
    profile.save(&home).unwrap();
    let mut machine = Fake {
        boot: "old",
        ready: false,
        instance: 1,
        requests: Cell::new(0),
    };
    let refused = start_with(&mut profile, &home, job, &cmd, &machine)
        .await
        .unwrap();
    assert!(matches!(refused,Report::Command(c) if c.code==70));
    assert_eq!(machine.requests.get(), 0);
    machine.ready = true;
    // Simulate a competing profile write, which must prevent dispatch.
    let mut stale = reopen(&home);
    stale.original = None;
    assert!(
        start_with(&mut stale, &home, job, &cmd, &machine)
            .await
            .is_err()
    );
    assert_eq!(machine.requests.get(), 0);
    tokio::select! {
        biased;
        _=start_with(&mut profile,&home,job,&cmd,&machine)=>panic!("request should be interrupted"),
        _=tokio::task::yield_now()=>{}
    }
    drop(profile);
    assert_eq!(machine.requests.get(), 1);
    let mut after = reopen(&home);
    let (saved, actual) = after.data.recovery().unwrap().unwrap();
    assert_eq!(saved, job);
    assert_eq!(actual, cmd);
    assert!(matches!(after.data.deliver().await, Err(Error::Job)));
    machine.instance += 1;
    if changed {
        machine.boot = "new";
    }
    let report = resume_with(&mut after, &home, saved, &actual, &machine, None)
        .await
        .unwrap();
    assert!(
        matches!(&report,Report::Command(c) if c.code==expected && c.stdout.contains(reason)),
        "{report:?}"
    );
    assert_eq!(machine.requests.get(), 1);
    if expected == 71 {
        let mut interrupted = reopen(&home);
        assert!(interrupted.data.restart_marker().unwrap().2);
        let again = resume_with(&mut interrupted, &home, saved, &actual, &machine, None)
            .await
            .unwrap();
        assert!(
            matches!(again,Report::Command(c) if c.code==71 && c.stdout.contains("baseline_verified"))
        );
    }
    after.data.complete(saved, report).unwrap();
    after.save(&home).unwrap();
    let mut offline = reopen(&home);
    assert!(offline.data.recovery().unwrap().is_none());
    assert!(offline.data.restart_marker().is_none());
    let (_, ack) = tokio::join!(exchange(&socket, &mut hub), offline.data.deliver());
    ack.unwrap();
    assert!(!hub.pending_restart("run"));
    assert_eq!(hub.command_result("lab", 9, "run").unwrap().code, expected);
    assert_eq!(hub.overview("lab").unwrap().history.len(), 1);
    assert_eq!(machine.requests.get(), 1);
    std::fs::remove_dir_all(&home).unwrap();
}

#[tokio::test]
async fn verifies_new_boot_and_delivers_saved_receipt() {
    scenario(ResumeAfter::NewBoot, "exit 0", true, 0, "resume_verified").await;
}

#[tokio::test]
async fn service_restart_cannot_prove_reboot() {
    scenario(
        ResumeAfter::NewBoot,
        "exit 0",
        false,
        71,
        "restart_not_observed",
    )
    .await;
}

#[tokio::test]
async fn failed_health_check_recovers_without_second_reboot() {
    scenario(
        ResumeAfter::NewBoot,
        "exit 1",
        true,
        71,
        "rollback_verified",
    )
    .await;
}

#[tokio::test]
async fn native_boot_identity_is_stable() {
    let cmd = Console {
        stage: None,
        maintenance: None,
        platform: if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        },
        text: String::new(),
    };
    let first = Host.boot(&cmd, None).await;
    assert!(first.is_some());
    assert_eq!(first, Host.boot(&cmd, first.as_deref()).await);
}

#[tokio::test]
async fn approved_worker_restart_accepts_a_new_process_on_the_same_boot() {
    scenario(
        ResumeAfter::OperatorRestart,
        "exit 0",
        false,
        0,
        "resume_verified",
    )
    .await;
}
