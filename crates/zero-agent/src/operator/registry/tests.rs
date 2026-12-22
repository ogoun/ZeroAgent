use super::super::{Profile, change, invite, list, project_nodes, revoke, serve};
use super::*;
use std::{path::PathBuf, time::Instant};
use tokio::{net::TcpListener, task::JoinSet};
use za_operator::{Frequency, Kind, Operator};

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("operator-{}", za_protocol::RunId::new()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        // Windows holds the WAL handles while the cancelled writer is dropped.
        for _ in 0..100 {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 145)) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("test profile cleanup failed: {e}"),
            }
        }
        panic!("test profile still in use");
    }
}

#[tokio::test]
async fn migrate_preserves_identity_grants_jobs_and_live_invitations() {
    let tmp = Home::new();
    let home = tmp.0.as_path();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let mut old = Profile::open(home, CONTROLLER, Controller::new).unwrap();
    let at = now().unwrap();
    let code = old.data.invite("old", at).unwrap();
    let mut worker = Operator::from_invite(address, &code, at).unwrap();
    let accept = async {
        for _ in 0..2 {
            let req = old
                .data
                .receive(socket.accept().await.unwrap().0, at)
                .await
                .unwrap();
            old.data.authorize(req, at).unwrap().send().await.unwrap();
        }
    };
    let (_, joined) = tokio::join!(accept, worker.contact(at));
    assert!(joined.unwrap().is_none());
    old.data
        .assign("old", "p", Some(("trusted", "first")))
        .unwrap();
    old.data
        .schedule("old", Kind::Listeners, Frequency::Weekly, at)
        .unwrap();
    let ticket = old.data.invite("pending", at).unwrap();
    let before = old.data.status();
    old.save(home).unwrap();
    assert_eq!(list(home).unwrap(), before);
    assert!(old.save(home).is_err());
    let db = Registry::open(home, false).unwrap();
    let p = db.project("p").unwrap();
    assert_eq!(p.authorization("old", "p", "trusted"), Some("first"));
    assert_eq!(p.authorization("old", "p", "changed"), None);
    assert!(db.project("other").unwrap().status().is_empty());
    let service = tokio::spawn({
        let home = home.to_owned();
        async move { serve(&home, socket).await }
    });
    let job = worker.contact(at).await.unwrap().unwrap();
    assert_eq!(job.kind, Kind::Listeners);
    let mut pending = Operator::from_invite(address, &ticket, at).unwrap();
    pending.contact(at).await.unwrap();
    assert!(
        change(home, "pending", &before[1].binding, |hub| hub
            .revoke("pending"))
        .is_err()
    );
    revoke(home, "old").unwrap();
    assert!(db.project("p").unwrap().status().is_empty());
    assert!(worker.contact(at).await.is_err());
    let _ = invite(home, "old").unwrap();
    assert!(change(home, "old", &before[0].binding, |hub| hub.revoke("old")).is_err());
    assert_eq!(list(home).unwrap().len(), 2);
    service.abort();
    let _ = service.await;
    tokio::task::yield_now().await;
}

#[test]
fn broken_profiles_are_never_overwritten() {
    let tmp = Home::new();
    let home = tmp.0.as_path();
    let broken = b"invalid controller file";
    CONTROLLER.replace(home, None, Some(broken)).unwrap();
    assert_eq!(invite(home, "any").err(), Some(Error::Storage));
    assert_eq!(CONTROLLER.read(home).unwrap().unwrap(), broken);
}

#[test]
fn expiry_and_rollback_are_scoped_to_the_right_node() {
    let tmp = Home::new();
    let mut db = Registry::open(&tmp.0, true).unwrap();
    let _ = db.issue("One", 1000).unwrap();
    assert_eq!(db.issue("one", 1599).err(), Some(Error::Name));
    let _ = db.issue("two", 1100).unwrap();
    let _ = db.issue("one", 1600).unwrap();
    assert_eq!(
        db.change("two", |hub| {
            hub.revoke("two")?;
            Err::<(), _>(Error::Job)
        }),
        Err(Error::Job)
    );
    assert_eq!(
        db.list()
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &fs::metadata(CONTROLLER.path(&tmp.0)).unwrap().permissions()
        ) & 0o077,
        0
    );
}

async fn contact_all(nodes: Vec<Operator>) -> Vec<Operator> {
    let concurrency = if nodes.len() > 1000 { 96 } else { 12 };
    let mut active = JoinSet::new();
    let mut ready = Vec::new();
    for mut node in nodes {
        active.spawn(async move {
            let reply = node.contact(now().unwrap()).await;
            assert!(matches!(reply, Ok(None)), "{} {reply:?}", node.name());
            node
        });
        if active.len() >= concurrency {
            ready.push(active.join_next().await.unwrap().unwrap())
        }
    }
    while let Some(node) = active.join_next().await {
        ready.push(node.unwrap());
    }
    ready
}

async fn exercise_fleet(count: usize) {
    let tmp = Home::new();
    let home = tmp.0.as_path();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut db = Registry::open(home, true).unwrap();
    let mut workers = Vec::new();
    let t = Instant::now();
    for n in 1..=count {
        let at = now().unwrap();
        let name = format!("lab-{n:05}");
        let (ticket, _) = db.issue(&name, at).unwrap();
        workers.push(Operator::from_invite(address, &ticket, at).unwrap());
    }
    eprintln!("{count} invitations + worker profiles {:?}", t.elapsed());
    assert_eq!(
        db.issue("LAB-00065", now().unwrap()).err(),
        Some(Error::Name)
    );
    drop(db);
    let service = tokio::spawn({
        let home = home.to_owned();
        async move { serve(&home, listener).await }
    });
    let t = Instant::now();
    let workers = contact_all(workers).await;
    eprintln!("{count} enrollments + first polls {:?}", t.elapsed());
    let t = Instant::now();
    let mut workers = contact_all(workers).await;
    eprintln!("{count} subsequent polls {:?}", t.elapsed());
    let t = Instant::now();
    let nodes = list(home).unwrap();
    assert_eq!(nodes.len(), count);
    assert!(
        nodes
            .iter()
            .all(|n| n.last_seen.is_some() && n.expires.is_none())
    );
    let last = nodes.last().unwrap();
    let page = project_nodes(home, "p", None, "", usize::MAX).unwrap();
    assert_eq!(page["total"], count);
    assert_eq!(
        page["nodes"].as_array().unwrap().last().unwrap()["name"],
        last.name
    );
    let found = project_nodes(home, "p", None, &last.name.to_uppercase(), 0).unwrap();
    assert_eq!(found["total"], 1);
    eprintln!(
        "list + last page + search {:?}, db bytes {}",
        t.elapsed(),
        fs::metadata(CONTROLLER.path(home)).unwrap().len()
    );
    change(home, &last.name, &last.binding, |hub| {
        hub.assign(&last.name, "p", Some(("trusted", "v1")))
    })
    .unwrap();
    assert_eq!(
        Registry::open(home, false)
            .unwrap()
            .project("p")
            .unwrap()
            .status()
            .len(),
        1
    );
    revoke(home, &last.name).unwrap();
    let rejected = workers.iter_mut().find(|n| n.name() == last.name).unwrap();
    assert!(rejected.contact(now().unwrap()).await.is_err());
    assert_eq!(list(home).unwrap().len(), count - 1);
    service.abort();
    let _ = service.await;
    tokio::task::yield_now().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn over_sixty_four_real_enrollments() {
    exercise_fleet(101).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "15,000 TLS sessions on loopback"]
async fn fleet_5000() {
    exercise_fleet(5000).await;
}
