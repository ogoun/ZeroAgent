use super::*;
use tokio::net::TcpListener;

const NOW: u64 = 1000;

#[tokio::test]
async fn staged_file_is_digest_bound_and_uses_the_binary_channel() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let mut inv = crate::Inventory {
        platform: crate::Platform::Debian,
        console: Some(crate::ConsoleMode::Confirm),
        version: Some([0, 0, 19]),
        ..Default::default()
    };
    let mut cmd = crate::Console {
        stage: Some(crate::Transfer::Upload(
            crate::Stage::new(vec![0xab; 128 * 1024 + 17]).unwrap(),
        )),
        platform: inv.platform,
        text: String::new(),
        maintenance: None,
    };
    assert!(cmd.valid());
    assert!(!cmd.permitted(&inv));
    inv.version = Some([0, 0, 20]);
    assert!(cmd.permitted(&inv));
    assert!(crate::Stage::new(vec![1; crate::Stage::MAX + 1]).is_err());
    let mut other = cmd.clone();
    other.stage = Some(crate::Transfer::Upload(
        crate::Stage::new(vec![0xac; 128 * 1024 + 17]).unwrap(),
    ));
    assert_ne!(other.id(), cmd.id());
    cmd.text = "run".into();
    assert!(!cmd.valid());
    cmd.text.clear();
    let pair = async {
        for _ in 0..2 {
            step(&listener, &mut hub, NOW).await.unwrap();
        }
    };
    let (_, joined) = tokio::join!(pair, worker.check_in(NOW, inv.clone()));
    assert!(joined.unwrap().is_none());
    hub.console("lab", cmd.clone(), NOW, 1, None, "owner")
        .unwrap();
    let (s, r) = tokio::join!(step(&listener, &mut hub, NOW), worker.check_in(NOW, inv));
    s.unwrap();
    r.unwrap().unwrap();
    assert_eq!(worker.take_command(), Some(cmd));
}

#[tokio::test]
async fn download_is_versioned_binary_and_consumed_once_by_the_requesting_run() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let mut inv = crate::Inventory {
        platform: crate::Platform::Debian,
        console: Some(crate::ConsoleMode::Confirm),
        version: Some([0, 0, 25]),
        ..Default::default()
    };
    let cmd = crate::Console {
        stage: Some(crate::Transfer::Download {
            source: "/opt/snap.bin".into(),
        }),
        platform: inv.platform,
        text: String::new(),
        maintenance: None,
    };
    assert!(cmd.valid());
    assert!(!cmd.permitted(&inv));
    inv.version = Some([0, 0, 26]);
    assert!(cmd.permitted(&inv));
    let pair = async {
        for _ in 0..2 {
            step(&listener, &mut hub, NOW).await.unwrap();
        }
    };
    let (_, joined) = tokio::join!(pair, worker.check_in(NOW, inv.clone()));
    assert!(joined.unwrap().is_none());
    hub.console("lab", cmd.clone(), NOW, 1, None, "owner")
        .unwrap();
    let (s, r) = tokio::join!(step(&listener, &mut hub, NOW), worker.check_in(NOW, inv));
    s.unwrap();
    let job = r.unwrap().unwrap();
    assert_eq!(worker.take_command(), Some(cmd));
    let data = crate::Stage::new(vec![0xab; 128 * 1024 + 17]).unwrap();
    let (s, r) = tokio::join!(
        step(&listener, &mut hub, NOW),
        worker.send_download(job, &data)
    );
    s.unwrap();
    r.unwrap();
    assert!(hub.take_download("lab", 1, "other").is_err());
    assert!(hub.take_download("lab", 2, "owner").is_err());
    assert_eq!(hub.take_download("lab", 1, "owner").unwrap(), data);
    assert!(hub.take_download("lab", 1, "owner").is_err());
}

#[tokio::test]
async fn protected_node_requires_the_approved_recovery_even_in_auto_mode() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let mut inv = crate::Inventory {
        platform: crate::Platform::Debian,
        security_updates: true,
        console: Some(crate::ConsoleMode::Confirm),
        ..Default::default()
    };
    let pair = async {
        for _ in 0..2 {
            step(&listener, &mut hub, NOW).await.unwrap();
        }
    };
    let (_, joined) = tokio::join!(pair, worker.check_in(NOW, inv.clone()));
    assert!(joined.unwrap().is_none());
    let policy = crate::Management {
        protected: true,
        node_auto: Some(true),
        ..Default::default()
    };
    hub.schedule("lab", Kind::SecurityUpdates, Frequency::Daily, NOW)
        .unwrap();
    assert_eq!(hub.manage("lab", policy.clone()), Err(Error::Busy));
    hub.cancel("lab", Kind::SecurityUpdates).unwrap();
    hub.manage("lab", policy).unwrap();
    assert!(
        hub.schedule("lab", Kind::SecurityUpdates, Frequency::Daily, NOW)
            .is_err()
    );
    let mut cmd = crate::Console {
        stage: None,
        platform: inv.platform,
        text: "apply".into(),
        maintenance: None,
    };
    assert!(
        hub.console("lab", cmd.clone(), NOW, 1, None, "owner")
            .is_err()
    );
    cmd.maintenance = Some(crate::Maintenance {
        resume_after: None,
        precheck: "ready".into(),
        verify: "healthy".into(),
        rollback: "undo".into(),
        restored: "baseline".into(),
    });
    // Older operators do not advertise support. Never downgrade to bare apply.
    assert!(
        hub.console("lab", cmd.clone(), NOW, 1, None, "owner")
            .is_err()
    );
    inv.maintenance = true;
    let (s, r) = tokio::join!(
        step(&listener, &mut hub, NOW),
        worker.check_in(NOW, inv.clone())
    );
    s.unwrap();
    r.unwrap();
    let mut other = cmd.clone();
    other.maintenance.as_mut().unwrap().rollback = "other".into();
    assert_ne!(other.id(), cmd.id());
    for (batch, code, alert) in [(1, 72, true), (2, 70, true), (3, 71, false)] {
        hub.console("lab", cmd.clone(), NOW, batch, None, "owner")
            .unwrap();
        let (s, r) = tokio::join!(
            step(&listener, &mut hub, NOW),
            worker.check_in(NOW, inv.clone())
        );
        s.unwrap();
        let job = r.unwrap().unwrap();
        assert_eq!(worker.take_command(), Some(cmd.clone()));
        assert_eq!(worker.arm(job, other.clone()), Err(Error::Job));
        worker.arm(job, cmd.clone()).unwrap();
        worker = serde_json::from_slice(&serde_json::to_vec(&worker).unwrap()).unwrap();
        assert_eq!(worker.recovery().unwrap(), Some((job, cmd.clone())));
        assert_eq!(worker.deliver().await, Err(Error::Job));
        worker
            .complete(
                job,
                Report::Command(crate::ConsoleResult {
                    code,
                    stdout: String::new(),
                    stderr: String::new(),
                    truncated: false,
                }),
            )
            .unwrap();
        assert!(worker.recovery().unwrap().is_none());
        let (s, r) = tokio::join!(step(&listener, &mut hub, NOW), worker.deliver());
        s.unwrap();
        r.unwrap();
        hub = serde_json::from_slice(&serde_json::to_vec(&hub).unwrap()).unwrap();
        assert_eq!(
            hub.overview("lab")
                .unwrap()
                .warnings()
                .contains(&"recovery_unverified"),
            alert
        );
    }
}

#[tokio::test]
async fn restart_after_claim_reports_interrupted_once() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    assert_eq!(
        hub.schedule("lab", Kind::SecurityUpdates, Frequency::Daily, NOW),
        Err(Error::Job)
    );
    let pair = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW).await.unwrap();
    };
    let (_, joined) = tokio::join!(pair, worker.contact(NOW));
    assert!(joined.unwrap().is_none());
    hub.schedule("lab", Kind::SecurityUpdates, Frequency::Daily, NOW)
        .unwrap();
    let (s, c) = tokio::join!(step(&listener, &mut hub, NOW), worker.contact(NOW));
    s.unwrap();
    assert_eq!(c.unwrap().unwrap().kind, Kind::SecurityUpdates);
    let mut reloaded: Operator =
        serde_json::from_slice(&serde_json::to_vec(&worker).unwrap()).unwrap();
    let tick = async {
        step(&listener, &mut hub, NOW + 1).await.unwrap();
        step(&listener, &mut hub, NOW + 1).await.unwrap();
    };
    let (_, result) = tokio::join!(tick, reloaded.contact(NOW + 1));
    assert!(result.unwrap().is_none());
    let state = serde_json::to_value(hub.overview("lab")).unwrap();
    assert_eq!(state["history"][0]["report"], "interrupted");
    assert_eq!(state["schedules"][0]["due"], NOW + 86400);
}

async fn fixture() -> (TcpListener, Controller, Operator, Operator) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut hub = Controller::new().unwrap();
    let code = hub.invite("lab", NOW).unwrap();
    let worker = || Operator::from_invite(listener.local_addr().unwrap(), &code).unwrap();
    let (a, b) = (worker(), worker());
    (listener, hub, a, b)
}

async fn step(listener: &TcpListener, hub: &mut Controller, now: u64) -> Result<()> {
    let (socket, _) = listener.accept().await.unwrap();
    let request = hub.receive(socket, now).await?;
    hub.authorize(request, now)?.send().await
}

#[tokio::test]
async fn project_access_does_not_follow_regrants_or_a_reused_name() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let grant = Some(("trust", "first"));
    let invitation = hub.status().pop().unwrap().binding;
    assert!(!hub.installed("lab", &invitation));
    assert_eq!(hub.assign("lab", "project", grant), Err(Error::Job));
    let accept = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW + 1).await.unwrap();
    };
    let (_, contact) = tokio::join!(accept, worker.contact(NOW));
    contact.unwrap();
    assert!(!hub.assigned("lab", "project"));
    assert!(hub.installed("lab", &invitation));
    assert!(!hub.installed("lab", "other"));
    hub.assign("lab", "project", grant).unwrap();
    let mut hub: Controller = serde_json::from_slice(&serde_json::to_vec(&hub).unwrap()).unwrap();
    assert_eq!(hub.authorization("lab", "project", "trust"), Some("first"));
    assert_eq!(hub.authorization("lab", "other", "trust"), None);
    assert_eq!(hub.authorization("lab", "project", "changed"), None);
    hub.assign("lab", "project", None).unwrap();
    assert_eq!(hub.authorization("lab", "project", "trust"), None);
    hub.assign("lab", "project", Some(("trust", "second")))
        .unwrap();
    assert_eq!(hub.authorization("lab", "project", "trust"), Some("second"));
    let binding = hub.status().pop().unwrap().binding;
    hub.revoke("lab").unwrap();
    hub.invite("lab", NOW + 5).unwrap();
    assert!(!hub.assigned("lab", "project"));
    assert!(hub.check_binding("lab", &binding).is_err());
}

#[tokio::test]
async fn enrollment_then_permanent_poll_rejects_reuse_and_revocation() {
    let (listener, mut hub, mut worker, mut copy) = fixture().await;
    assert_eq!(hub.invite("LAB", NOW).err(), Some(Error::Name));
    let accept = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW + 1).await.unwrap();
    };
    let (_, contact) = tokio::join!(accept, worker.contact(NOW));
    contact.unwrap();
    assert!(worker.pending.is_none());
    assert_eq!(
        hub.status(),
        vec![Status {
            binding: blake3::hash(&worker.auth.cert).to_hex().to_string(),
            name: "lab".into(),
            expires: None,
            last_seen: Some(NOW + 1)
        }]
    );
    let reject = async {
        for _ in 0..2 {
            assert_eq!(
                step(&listener, &mut hub, NOW + 2).await,
                Err(Error::Untrusted)
            );
        }
    };
    let (_, contact) = tokio::join!(reject, copy.contact(NOW + 2));
    assert!(contact.is_err());
    let revoke = async {
        let (socket, _) = listener.accept().await.unwrap();
        let request = hub.receive(socket, NOW + 3).await.unwrap();
        hub.revoke("lab").unwrap();
        assert_eq!(
            hub.authorize(request, NOW + 3).err(),
            Some(Error::Invitation)
        );
    };
    let (_, contact) = tokio::join!(revoke, worker.contact(NOW + 3));
    assert!(contact.is_err());
    assert!(hub.status().is_empty());
}

#[tokio::test]
async fn ticket_cannot_poll_even_with_an_open_tls_channel() {
    let (listener, mut hub, worker, _) = fixture().await;
    let ticket = &worker.pending.as_ref().unwrap().1;
    let (server, client) = tokio::join!(
        step(&listener, &mut hub, NOW),
        worker.call(ticket, Message::Poll)
    );
    assert_eq!(server, Err(Error::Invitation));
    assert!(client.is_err());
    let expire = async {
        let (socket, _) = listener.accept().await.unwrap();
        let req = hub.receive(socket, NOW).await.unwrap();
        assert_eq!(
            hub.authorize(req, NOW + LIFETIME).err(),
            Some(Error::Invitation)
        );
    };
    let (_, client) = tokio::join!(
        expire,
        worker.call(
            ticket,
            Message::Enroll {
                cert: worker.auth.cert.clone()
            }
        )
    );
    assert!(client.is_err());
}

#[tokio::test]
async fn recover_commit_with_lost_receipt() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let accept = async {
        let (socket, _) = listener.accept().await.unwrap();
        let request = hub.receive(socket, NOW).await.unwrap();
        drop(hub.authorize(request, NOW).unwrap());
        step(&listener, &mut hub, NOW + 1).await.unwrap();
    };
    let (_, contact) = tokio::join!(accept, worker.contact(NOW));
    contact.unwrap();
    assert!(worker.pending.is_none());
    assert_eq!(hub.status()[0].last_seen, Some(NOW + 1));
}

#[test]
fn validate_invitation_and_public_status() {
    let mut hub = Controller::new().unwrap();
    for bad in ["", "a/b", "a@b", "user:123", "127.0.0.1"] {
        assert_eq!(hub.invite(bad, NOW).err(), Some(Error::Name));
    }
    let code = hub.invite("A-1", NOW).unwrap();
    let addr = "127.0.0.1:42".parse().unwrap();
    assert_eq!(
        Operator::from_invite(addr, "").err(),
        Some(BootIssue::InvitationInput.into())
    );
    assert_eq!(
        Operator::from_invite("0.0.0.0:42".parse().unwrap(), &code).err(),
        Some(BootIssue::InvitationAddress.into())
    );
    assert!(Operator::from_invite(addr, &code).is_ok());
    assert_eq!(
        Operator::from_invite(addr, "bfg1.invalid").err(),
        Some(Error::Invitation)
    );
    let status = hub.status().remove(0);
    hub.check_binding("A-1", &status.binding).unwrap();
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({"name":"A-1","expires":1600,"last_seen":null,"binding":status.binding})
    );
    assert!(hub.invite("A-1", NOW + LIFETIME).is_ok());
    assert_eq!(hub.check_binding("A-1", &status.binding), Err(Error::Job));
}

#[tokio::test]
async fn issuer_controls_enrollment_and_remaining_job_time_in_both_directions() {
    let at = 1_800_000_000;
    for (worker_time, kind, ttl) in [
        (at - 10_800, Kind::Listeners, 3600),
        (at + 10_800, Kind::PackageCheck, 60),
        (at + 86400 * 9, Kind::Listeners, 3600),
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let mut hub = Controller::new().unwrap();
        let code = hub.invite("lab", at).unwrap();
        let mut worker = Operator::from_invite(listener.local_addr().unwrap(), &code).unwrap();
        let info = crate::Inventory {
            platform: crate::Platform::Debian,
            packages: true,
            listeners: true,
            ..updating(crate::release::current())
        };
        let accept = async {
            step(&listener, &mut hub, at).await.unwrap();
            step(&listener, &mut hub, at).await.unwrap();
        };
        let (_, result) = tokio::join!(accept, worker.check_in(worker_time, info.clone()));
        assert!(result.unwrap().is_none());
        assert_eq!(hub.status()[0].last_seen, Some(at));
        hub.schedule("lab", kind, Frequency::Once, at).unwrap();
        let old = serde_json::to_vec(&worker).unwrap();
        let (res, result) = tokio::join!(
            step(&listener, &mut hub, at),
            worker.check_in(worker_time, info.clone())
        );
        res.unwrap();
        let job = result.unwrap().unwrap();
        assert_eq!(job.deadline, worker_time + ttl);
        assert!(job.issued_at.is_none());
        // Losing a response can't restart the lease.
        let mut retried: Operator = serde_json::from_slice(&old).unwrap();
        let (res, result) = tokio::join!(
            step(&listener, &mut hub, at + 47),
            retried.check_in(worker_time + 47, info)
        );
        res.unwrap();
        assert_eq!(result.unwrap(), Some(job));
        assert_eq!(
            hub.overview("lab").unwrap().active.unwrap().deadline,
            at + ttl
        );
    }
}

#[tokio::test]
async fn controller_rejects_used_replaced_and_expired_repairs() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let addr = listener.local_addr().unwrap();
    let accept = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW).await.unwrap();
    };
    let (_, contact) = tokio::join!(accept, worker.contact(NOW + 100_000));
    contact.unwrap();
    let binding = hub.status()[0].binding.clone();
    let first = hub.issue_repair("lab", &binding, None, NOW).unwrap();
    let second = hub.issue_repair("lab", &binding, None, NOW).unwrap();
    assert_ne!(first.as_str(), second.as_str());
    for (code, ok) in [(&first, false), (&second, true), (&second, false)] {
        let (res, result) = tokio::join!(
            step(&listener, &mut hub, NOW + 1),
            worker.replace_route(addr, code)
        );
        res.unwrap();
        assert_eq!(result.is_ok(), ok);
    }
    let code = hub.issue_repair("lab", &binding, None, NOW).unwrap();
    let (res, result) = tokio::join!(
        step(&listener, &mut hub, NOW + LIFETIME),
        worker.replace_route(addr, &code)
    );
    res.unwrap();
    assert_eq!(result, Err(BootIssue::InvitationExpired.into()));
    assert_eq!(hub.status()[0].last_seen, Some(NOW));
}

fn updating(version: crate::release::Version) -> crate::Inventory {
    crate::Inventory {
        platform: if cfg!(windows) {
            crate::Platform::Windows
        } else {
            crate::Platform::Linux
        },
        version: Some(version),
        self_update: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn only_offer_idle_paired_operators_strictly_newer_releases() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    assert!(matches!(worker.update().await, Err(Error::Job)));
    let enroll = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW).await.unwrap();
    };
    let (_, joined) = tokio::join!(
        enroll,
        worker.check_in(NOW, updating(crate::release::current()))
    );
    assert!(joined.unwrap().is_none());
    assert!(!worker.update_available());
    let (res, request) = tokio::join!(step(&listener, &mut hub, NOW), worker.update());
    res.unwrap();
    assert!(request.unwrap().is_none());
    let mut disabled = updating([0, 0, 0]);
    disabled.self_update = false;
    for info in [
        updating([u32::MAX, 0, 0]),
        disabled,
        crate::Inventory::default(),
    ] {
        let (res, job) = tokio::join!(step(&listener, &mut hub, NOW), worker.check_in(NOW, info));
        res.unwrap();
        assert!(job.unwrap().is_none());
        assert!(!worker.update_available());
    }
    let (res, request) = tokio::join!(step(&listener, &mut hub, NOW), worker.update());
    assert!(matches!(res, Err(Error::Untrusted)));
    assert!(request.is_err());
    let (res, job) = tokio::join!(
        step(&listener, &mut hub, NOW),
        worker.check_in(NOW, updating([0, 0, 0]))
    );
    res.unwrap();
    assert!(job.unwrap().is_none());
    assert!(worker.update_available());
    hub.schedule("lab", Kind::Listeners, Frequency::Once, NOW)
        .unwrap();
    let (res, job) = tokio::join!(
        step(&listener, &mut hub, NOW),
        worker.check_in(NOW, updating([0, 0, 0]))
    );
    res.unwrap();
    assert!(job.unwrap().is_some());
    assert!(!worker.update_available());
    assert!(matches!(worker.update().await, Err(Error::Job)));
}

#[tokio::test]
#[ignore = "requires the signed release in ZA_TEST_OPERATOR_RELEASE/operator-updates"]
async fn signed_release_over_the_paired_channel() {
    let (listener, mut hub, mut worker, _) = fixture().await;
    let home = std::env::var_os("ZA_TEST_OPERATOR_RELEASE").unwrap();
    let home = std::path::Path::new(&home);
    let server = async {
        step(&listener, &mut hub, NOW).await.unwrap();
        step(&listener, &mut hub, NOW).await.unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let req = hub.receive(socket, NOW).await.unwrap();
        hub.authorize(req, NOW)
            .unwrap()
            .send_from(home)
            .await
            .unwrap();
    };
    let client = async {
        assert!(
            worker
                .check_in(NOW, updating([0, 0, 0]))
                .await
                .unwrap()
                .is_none()
        );
        assert!(worker.update_available());
        let signed = worker.update_from([0, 0, 0]).await.unwrap().unwrap();
        assert_eq!(signed.version(), crate::release::current());
        let file = if cfg!(windows) {
            "windows-x86_64/bfg.exe"
        } else {
            "linux-x86_64/bfg"
        };
        assert!(signed.matches(&home.join("operator-updates").join(file)));
    };
    tokio::join!(server, client);
}
