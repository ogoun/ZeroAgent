use super::*;
use tokio::net::TcpListener;

const NOW: u64 = 1000;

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
    let worker = || Operator::from_invite(listener.local_addr().unwrap(), &code, NOW).unwrap();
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
        Operator::from_invite(addr, &code, NOW + LIFETIME).err(),
        Some(Error::Invitation)
    );
    assert_eq!(
        Operator::from_invite(addr, "bfg1.invalid", NOW).err(),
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
