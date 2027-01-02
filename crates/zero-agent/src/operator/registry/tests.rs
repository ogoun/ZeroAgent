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

#[test]
fn legacy_alert_flag_without_a_current_reason_is_silent() {
    let dir = Home::new();
    let _ = invite(&dir.0, "lab").unwrap();
    let db = Registry::open(&dir.0, false).unwrap();
    assert_eq!(
        db.db
            .execute("UPDATE nodes SET alert=1 WHERE name='lab'", [])
            .unwrap(),
        1
    );
    assert_eq!(db.alerts().unwrap().status().len(), 1);
    assert!(super::super::warnings(&dir.0).unwrap().is_empty());
}

#[test]
fn ssh_key_trust_is_per_address_and_never_replaced_on_conflict() {
    let dir = Home::new();
    let endpoint = "192.0.2.1:22".parse().unwrap();
    let db = Registry::open(&dir.0, true).unwrap();
    assert!(!db.ssh_key(endpoint, "first", false).unwrap());
    assert!(db.ssh_key(endpoint, "first", true).unwrap());
    drop(db);
    let db = Registry::open(&dir.0, false).unwrap();
    assert_eq!(db.ssh_key(endpoint, "second", false), Err(Error::Untrusted));
    assert_eq!(db.ssh_key(endpoint, "second", true), Err(Error::Untrusted));
    assert!(db.ssh_key(endpoint, "first", false).unwrap());
    assert!(
        !db.ssh_key("192.0.2.1:2222".parse().unwrap(), "second", false)
            .unwrap()
    );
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
    let mut worker = Operator::from_invite(address, &code).unwrap();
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
    let mut pending = Operator::from_invite(address, &ticket).unwrap();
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
fn dispatch_claim_rolls_back_with_queue_and_survives_reopen() {
    let tmp = Home::new();
    let mut db = Registry::open(&tmp.0, true).unwrap();
    db.issue("lab", 1000).unwrap();
    let effect = Some("run:7:2");
    assert_eq!(
        db.dispatch::<()>(None, "lab", effect, |_| Err(Error::Changed)),
        Err(Error::Changed)
    );
    db.dispatch(None, "lab", effect, |_| Ok(((), vec!["lab".into()])))
        .unwrap();
    drop(db);
    let db = Registry::open(&tmp.0, false).unwrap();
    for project in [None, Some("another")] {
        assert_eq!(
            db.dispatch::<()>(project, "lab", effect, |_| panic!(
                "duplicate reached queue"
            )),
            Err(Error::Duplicate)
        );
    }
    db.dispatch(None, "lab", Some("run:7:3"), |_| {
        Ok(((), vec!["lab".into()]))
    })
    .unwrap();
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

#[tokio::test]
async fn rename_preserves_worker_grants_and_schedules_and_keeps_ip_private() {
    let temp = Home::new();
    let dir = &temp.0;
    let mut db = Registry::open(dir, true).unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let at = now().unwrap();
    let (ticket, stale) = db.issue("old", at).unwrap();
    let access = |proof| super::super::project_access(dir, "project", proof).unwrap();
    assert_eq!(access("trusted"), "no_enrolled_nodes");
    let _ = db.issue("taken", at).unwrap();
    let mut worker = Operator::from_invite(address, &ticket).unwrap();
    let service = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    worker.contact(at).await.unwrap();
    let binding = db.node("old").unwrap().status().remove(0).binding;
    assert_eq!(access("trusted"), "not_assigned");
    db.change("old", |hub| {
        hub.assign("old", "project", Some(("trusted", "grant")))?;
        hub.tag("old", vec!["local".into()])?;
        hub.manage(
            "old",
            za_operator::Management {
                protected: false,
                group: Some("example".into()),
                group_auto: true,
                node_auto: None,
            },
        )?;
        hub.schedule("old", Kind::Listeners, Frequency::Weekly, at)
    })
    .unwrap();
    assert_eq!(db.rename("old", &stale, "new"), Err(Error::Changed));
    assert_eq!(access("trusted"), "assigned");
    assert_eq!(access("changed"), "trust_changed");
    for bad in ["TAKEN", "", "two words", "a.b"] {
        assert_eq!(db.rename("old", &binding, bad), Err(Error::Name));
    }
    db.rename("old", &binding, "OLD").unwrap();
    db.rename("OLD", &binding, "new").unwrap();
    assert_eq!(db.rename("OLD", &binding, "other"), Err(Error::Changed));
    let hub = Registry::open(dir, false)
        .unwrap()
        .project("project")
        .unwrap();
    assert!(hub.details("old").is_none());
    hub.check_binding("new", &binding).unwrap();
    assert_eq!(
        hub.authorization("new", "project", "trusted"),
        Some("grant")
    );
    let details = hub.details("new").unwrap();
    assert!(details.management.automatic());
    assert_eq!(details.tags, ["local"]);
    assert_eq!(hub.last_ip("new"), Some(address.ip()));
    assert!(
        !serde_json::to_string(&(hub.status(), details))
            .unwrap()
            .contains("127.0.0.1")
    );
    let page = project_nodes(dir, "project", Some("trusted"), "127.0.", 0).unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["nodes"][0]["address"], "127.0.0.1");
    assert_eq!(page["nodes"][0]["enabled"], true);
    assert_eq!(
        worker.contact(at).await.unwrap().unwrap().kind,
        Kind::Listeners
    );
    assert_eq!(db.rename("new", &binding, "again"), Err(Error::Busy));
    service.abort();
    let _ = service.await;
    tokio::task::yield_now().await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn independent_group_preserves_skips_and_never_resubmits() {
    exercise_independent(3).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "5000 TLS workers and paged console receipts, run in release mode"]
async fn independent_5000() {
    exercise_independent(5000).await
}

async fn exercise_independent(count: usize) {
    use super::super::{fleet, probe};
    use serde_json::json;
    use za_operator::{ConsoleMode, ConsoleResult, Inventory, Management, Platform, Report};
    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let info = Inventory {
        platform: Platform::Debian,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    // First worker was seen by a previous controller, well outside the contact window.
    let at = now().unwrap() - 900;
    let mut profile = Profile::open(dir, CONTROLLER, Controller::new).unwrap();
    let ticket = profile.data.invite("absent", at).unwrap();
    let mut absent = Operator::from_invite(address, &ticket).unwrap();
    let accept = async {
        for _ in 0..2 {
            let req = profile
                .data
                .receive(socket.accept().await.unwrap().0, at)
                .await
                .unwrap();
            profile
                .data
                .authorize(req, at)
                .unwrap()
                .send()
                .await
                .unwrap();
        }
    };
    let (_, joined) = tokio::join!(accept, absent.check_in(at, info.clone()));
    assert!(joined.unwrap().is_none());
    profile.save(dir).unwrap();
    let mut db = Registry::open(dir, false).unwrap();
    let mut workers = Vec::new();
    let t = Instant::now();
    for i in 1..count {
        let at = now().unwrap();
        let name = format!("lab-{i:05}");
        let token = db.issue(&name, at).unwrap().0;
        workers.push(Operator::from_invite(address, &token).unwrap());
    }
    let server = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    let mut active = JoinSet::new();
    let mut ready = Vec::new();
    for mut node in workers {
        let info = info.clone();
        active.spawn(async move {
            assert!(node.check_in(now().unwrap(), info).await.unwrap().is_none());
            node
        });
        if active.len() >= 64 {
            ready.push(active.join_next().await.unwrap().unwrap());
        }
    }
    while let Some(node) = active.join_next().await {
        ready.push(node.unwrap());
    }
    eprintln!("{count} enrollments {:?}", t.elapsed());
    let t = Instant::now();
    let tx = db.db.unchecked_transaction().unwrap();
    for row in db.list().unwrap() {
        let name = &row.name;
        let mut hub = db.node(name).unwrap();
        hub.assign(name, "p", Some(("trust", name))).unwrap();
        hub.manage(
            name,
            Management {
                group: Some("lab".into()),
                group_auto: true,
                ..Default::default()
            },
        )
        .unwrap();
        if name == "lab-00001" {
            hub.console(
                name,
                za_operator::Console {
                    stage: None,
                    platform: Platform::Debian,
                    text: "echo prior".into(),
                    maintenance: None,
                },
                now().unwrap(),
                11,
                Some(name),
                "previous",
            )
            .unwrap();
        }
        let record = hub.take_records().remove(name).unwrap();
        write_row(&tx, name, &record).unwrap();
        sync_projects(&tx, name, &record).unwrap();
    }
    tx.commit().unwrap();
    if count > 1000 {
        // Refresh contacts after setup. Never pretend that a stale poll is fresh.
        let mut pool = JoinSet::new();
        let mut fresh = Vec::new();
        for mut node in ready {
            if node.name() == "lab-00001" {
                fresh.push(node);
                continue;
            }
            let info = info.clone();
            pool.spawn(async move {
                assert!(node.check_in(now().unwrap(), info).await.unwrap().is_none());
                node
            });
            if pool.len() >= 64 {
                fresh.push(pool.join_next().await.unwrap().unwrap());
            }
        }
        while let Some(n) = pool.join_next().await {
            fresh.push(n.unwrap());
        }
        ready = fresh;
    }
    eprintln!("assign and refresh {:?}", t.elapsed());
    let nodes = fleet::members(&db.project("p").unwrap(), "p", "trust");
    let mut args: fleet::Args = serde_json::from_value(
        json!({"node":"*","group":"lab","action":"command","command":"echo verify"}),
    )
    .unwrap();
    let scope = Some(("p", "trust"));
    assert_eq!(nodes.len(), count);
    assert!(args.preapproved(&nodes));
    let atomic = probe::command(&db, &args, &nodes, scope, "run", "atomic").unwrap();
    assert_eq!(atomic["queued"], 0);
    args.independent = true;
    assert!(args.preapproved(&nodes));
    let t = Instant::now();
    let work = tokio::task::spawn_blocking({
        let dir = dir.clone();
        let args = args.clone();
        let nodes = nodes.clone();
        move || {
            probe::command(
                &Registry::open(&dir, false).unwrap(),
                &args,
                &nodes,
                scope,
                "run",
                "dispatch",
            )
        }
    });
    let started = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if db.node("lab-00002").unwrap().pending_command(
                "lab-00002",
                probe::command_batch("dispatch"),
                "run",
            ) {
                break true;
            }
            if work.is_finished() {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(started, "worker did not receive a queue entry");
    eprintln!("dispatch {:?}", t.elapsed());
    let t = Instant::now();
    let mut pool = JoinSet::new();
    let mut received = 0;
    for mut node in ready {
        let info = info.clone();
        pool.spawn(async move {
            let job = node.check_in(now().unwrap(), info).await.unwrap().unwrap();
            let prior = node.name() == "lab-00001";
            assert_eq!(
                node.take_command().unwrap().text,
                if prior { "echo prior" } else { "echo verify" }
            );
            node.complete(
                job,
                Report::Command(ConsoleResult {
                    code: 0,
                    stdout: "fixture".into(),
                    stderr: String::new(),
                    truncated: false,
                }),
            )
            .unwrap();
            node.deliver().await.unwrap();
            !prior
        });
        if pool.len() >= 64 {
            received += usize::from(pool.join_next().await.unwrap().unwrap());
        }
    }
    while let Some(ok) = pool.join_next().await {
        received += usize::from(ok.unwrap());
    }
    assert_eq!(received, count - 2);
    eprintln!(
        "{received} deliveries and synthetic receipts {:?}",
        t.elapsed()
    );
    let first = work.await.unwrap().unwrap();
    assert_eq!(first["queued"], count - 2);
    assert_eq!(first["skipped"], 2);
    assert_eq!(first["nodes"][0]["result"], "offline");
    assert_eq!(first["nodes"][1]["result"], "busy");
    assert!(
        absent
            .check_in(now().unwrap(), info)
            .await
            .unwrap()
            .is_none()
    );
    drop(db);
    let db = Registry::open(dir, false).unwrap();
    assert_eq!(
        probe::command(&db, &args, &nodes, scope, "run", "dispatch"),
        Err(Error::Duplicate)
    );
    let t = Instant::now();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let report:fleet::Args=serde_json::from_value(json!({"node":"*","group":"lab","action":"report","batch":first["batch"],"offset":offset})).unwrap();
        let page = probe::command(&db, &report, &nodes, scope, "run", "check").unwrap();
        assert_eq!(page["total"], count);
        for row in page["nodes"].as_array().unwrap() {
            if offset < 2 {
                assert_eq!(row["not_queued"], true);
                assert_eq!(row, &first["nodes"][offset]);
            } else {
                assert_eq!(row["result"]["command"]["code"], 0);
            }
            offset += 1;
        }
        pages += 1;
        if page["next_offset"].is_null() {
            break;
        }
        assert_eq!(page["next_offset"], offset);
    }
    assert_eq!(offset, count);
    eprintln!("{pages} report pages after reopening {:?}", t.elapsed());
    server.abort();
    let _ = server.await;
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
        workers.push(Operator::from_invite(address, &ticket).unwrap());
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
    {
        use super::super::directory::{Edit, Mode, apply};
        let t = Instant::now();
        let names: Vec<String> = serde_json::from_value(page["matches"].clone()).unwrap();
        assert_eq!(names.len(), count);
        apply(
            home,
            page["revision"].as_str().unwrap().into(),
            Edit::Create {
                names,
                group: "Staging".into(),
                mode: Mode::Auto,
            },
        )
        .unwrap();
        eprintln!("{count} grouped in {:?}", t.elapsed());
        let t = Instant::now();
        let end = project_nodes(home, "p", None, "STAGING", usize::MAX).unwrap();
        assert_eq!(end["total"], count);
        assert_eq!(end["groups"]["Staging"]["count"], count);
        assert_eq!(end["nodes"][0]["automatic"], true);
        assert_ne!(end["revision"], page["revision"]);
        eprintln!("group search + last page {:?}", t.elapsed());
    }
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn query_service_locations_on_an_enrolled_node_by_tag() {
    use za_operator::{Inventory, Platform, Report, ServicePaths, UnitPaths};
    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let mut db = Registry::open(dir, true).unwrap();
    let at = now().unwrap();
    let token = db.issue("lab", at).unwrap().0;
    let mut node = Operator::from_invite(address, &token).unwrap();
    let server = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    let info = Inventory {
        platform: Platform::Debian,
        services: true,
        service_paths: true,
        console: Some(za_operator::ConsoleMode::Confirm),
        ..Default::default()
    };
    node.check_in(at, info.clone()).await.unwrap();
    db.change("lab", |hub| hub.tag("lab", vec!["photos".into()]))
        .unwrap();
    let poll = async {
        let job = loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if let Some(job) = node.check_in(now().unwrap(), info.clone()).await.unwrap() {
                break job;
            }
        };
        assert_eq!(
            job.kind,
            Kind::ServicePaths("photos".to_string().try_into().unwrap())
        );
        let report = ServicePaths {
            units: vec![UnitPaths {
                unit: "photos-web".to_string().try_into().unwrap(),
                directories: [("MEDIA_ROOT".into(), "/mnt/gallery".into())].into(),
            }],
            partial: false,
        };
        node.complete(job, Report::ServicePaths(report)).unwrap();
        node.deliver().await.unwrap();
    };
    let (answer, _) = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(
            super::super::direct::ask_locations(dir, "photos", "photos"),
            poll
        )
    })
    .await
    .unwrap();
    assert_eq!(
        answer["units"][0]["directories"]["MEDIA_ROOT"],
        "/mnt/gallery"
    );
    let poll = async {
        let job = loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if let Some(job) = node.check_in(now().unwrap(), info.clone()).await.unwrap() {
                break job;
            }
        };
        let cmd = node.take_command().unwrap();
        assert_eq!(job.kind, Kind::Command(cmd.id()));
        assert_eq!(cmd.observation(), Some(za_operator::Observation::Services));
        node.complete(
            job,
            Report::Command(za_operator::ConsoleResult {
                code: 0,
                stdout: "demo-web.service loaded active running".into(),
                stderr: String::new(),
                truncated: false,
            }),
        )
        .unwrap();
        node.deliver().await.unwrap();
    };
    let (answer, _) = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(super::super::direct::ask_services(dir, "photos"), poll)
    })
    .await
    .unwrap();
    assert_eq!(answer["stdout"], "demo-web.service loaded active running");
    let snapshot = db.node("lab").unwrap();
    let history = snapshot.overview("lab").unwrap();
    let last = history.history.last().unwrap();
    assert_eq!(last.report, Report::Exit { code: 0 });
    assert!(
        snapshot
            .command_result("lab", last.job.batch.unwrap(), "other-run")
            .is_none()
    );
    assert!(
        !serde_json::to_string(&history)
            .unwrap()
            .contains("demo-web")
    );
    server.abort();
    let _ = server.await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rolling_operator_update_keeps_access_but_capability_loss_stops_dispatch() {
    exercise_console_receipt(false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "holds a real loopback job past the former 32 second cutoff"]
async fn delayed_console_receipt_is_observed_without_resubmitting() {
    exercise_console_receipt(true).await
}

async fn exercise_console_receipt(delayed: bool) {
    use super::super::{direct, fleet, listener, probe, tool};
    use serde_json::json;
    use za_operator::{ConsoleMode, Inventory, Platform, Report};

    let temp = Home::new();
    let dir = &temp.0;
    let mut db = Registry::open(dir, true).unwrap();
    let server = listener::start(dir, "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = server.address;
    let id = crate::home::project_id(dir).unwrap();
    let mut info = Inventory {
        platform: Platform::Debian,
        version: Some([0, 0, 3]),
        self_update: true,
        services: true,
        maintenance: true,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    let mut workers = Vec::new();
    for name in ["first", "second"] {
        let at = now().unwrap();
        let token = db.issue(name, at).unwrap().0;
        let mut op = Operator::from_invite(addr, &token).unwrap();
        op.check_in(at, info.clone()).await.unwrap();
        db.change(name, |hub| hub.assign(name, &id, Some(("trust", "grant"))))
            .unwrap();
        workers.push(op);
    }
    let hub = db.project(&id).unwrap();
    let nodes = fleet::members(&hub, &id, "trust");
    let version = fleet::digest(&id, "trust", &nodes).unwrap();
    let store = za_store::ProjectStore::open(&dir.join("journal")).unwrap();
    let route = Some(&direct::Route::Project);
    let register = |saved: Option<&tool::SavedRoster>| {
        tool::register(
            &mut za_core::ToolRegistry::default(),
            dir,
            dir,
            &store,
            "trust".into(),
            saved,
            route,
            None,
        )
    };
    let roster = register(None).unwrap().roster;
    let checkpoint = |hash| roster.scope(&store, hash, route);
    let saved = checkpoint(version.clone()).await.unwrap();
    let legacy = checkpoint(fleet::legacy_digest(&id, "trust", &nodes).unwrap())
        .await
        .unwrap();
    let saved = tool::SavedRoster::load(&store, &json!({"operator_scope":saved}))
        .await
        .unwrap()
        .unwrap();
    let legacy = tool::SavedRoster::load(&store, &json!({"operator_scope":legacy}))
        .await
        .unwrap()
        .unwrap();
    assert!(register(Some(&legacy)).unwrap().replay.is_none());
    let single = fleet::direct_member(&hub, "first").unwrap();
    let prior = format!(
        "direct:{}",
        fleet::legacy_digest("direct-v1", "first", &single).unwrap()
    );
    direct::register(
        dir,
        "first",
        Some(&prior),
        &mut za_core::ToolRegistry::default(),
    )
    .await
    .unwrap();
    let direct = direct::register(dir, "first", None, &mut za_core::ToolRegistry::default())
        .await
        .unwrap()
        .0;
    let inventory: fleet::Args =
        serde_json::from_value(json!({"node":"second","action":"inventory"})).unwrap();
    let inspect = || inventory.perform(&db, &id, "trust", &version, Some(&nodes), None);
    assert_eq!(inspect().unwrap()["total"], 1);
    // A different node updates during the run, without changing any grant.
    info.version = Some([0, 0, 5]);
    workers[0]
        .check_in(now().unwrap(), info.clone())
        .await
        .unwrap();
    assert_eq!(inspect().unwrap()["total"], 1);
    assert!(register(Some(&saved)).unwrap().replay.is_none());
    assert!(register(Some(&legacy)).is_none());
    assert!(
        direct::register(
            dir,
            "first",
            Some(&prior),
            &mut za_core::ToolRegistry::default()
        )
        .await
        .is_err()
    );
    let live = db.node("first").unwrap();
    assert_eq!(
        live.details("first").unwrap().inventory.version,
        info.version
    );
    direct::register(
        dir,
        "first",
        Some(&direct),
        &mut za_core::ToolRegistry::default(),
    )
    .await
    .unwrap();
    let command: fleet::Args = serde_json::from_value(json!({
        "node":"first","action":"command","command":"systemctl list-units --type=service --all"
    }))
    .unwrap();
    let scope = Some((id.as_str(), "trust"));
    // A second version change after dispatch must not hide a successful receipt.
    let guard = std::sync::Arc::new(());
    let mut result = tokio::task::spawn_blocking({
        let foreground = std::sync::Arc::downgrade(&guard);
        let dir = dir.clone();
        let id = id.clone();
        let nodes = nodes.clone();
        let command = command.clone();
        move || {
            probe::await_command(
                &Registry::open(&dir, false).unwrap(),
                &command,
                &nodes,
                Some((&id, "trust")),
                "run",
                "first-call",
                probe::CommandWait {
                    deadline: None,
                    foreground: Some(foreground),
                },
            )
        }
    });
    let job = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            if let Some(job) = workers[0]
                .check_in(now().unwrap(), info.clone())
                .await
                .unwrap()
            {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        job.kind,
        Kind::Command(workers[0].take_command().unwrap().id())
    );
    let batch = probe::command_batch("first-call");
    let receipts = |run: &str| probe::receipts(&db.project(&id).unwrap(), &nodes, run, batch);
    assert_eq!(
        receipts("run"),
        [("first".into(), za_core::OperatorJob::Pending)]
    );
    assert!(receipts("other-run").is_empty());
    if delayed {
        tokio::time::sleep(std::time::Duration::from_secs(34)).await;
        assert!(
            !result.is_finished(),
            "returned pending while the worker still had its lease"
        );
        drop(guard);
        let partial = tokio::time::timeout(std::time::Duration::from_secs(5), result)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(partial["nodes"][0]["result"], "pending");
        let report: fleet::Args = serde_json::from_value(json!({
            "node":"first","action":"report","batch":partial["batch"]
        }))
        .unwrap();
        result = tokio::task::spawn_blocking({
            let dir = dir.clone();
            let id = id.clone();
            let nodes = nodes.clone();
            move || {
                probe::command(
                    &Registry::open(&dir, false).unwrap(),
                    &report,
                    &nodes,
                    Some((&id, "trust")),
                    "run",
                    "resumed",
                )
            }
        });
        tokio::time::sleep(std::time::Duration::from_secs(14)).await;
        assert!(
            !result.is_finished(),
            "resume stopped waiting for its own job"
        );
    }
    workers[0]
        .complete(
            job,
            Report::Command(za_operator::ConsoleResult {
                code: 0,
                stdout: "sample".into(),
                stderr: String::new(),
                truncated: false,
            }),
        )
        .unwrap();
    workers[0].deliver().await.unwrap();
    info.version = Some([0, 0, 6]);
    workers[0]
        .check_in(now().unwrap(), info.clone())
        .await
        .unwrap();
    let reply = result.await.unwrap().unwrap();
    assert_eq!(reply["nodes"][0]["result"]["command"]["stdout"], "sample");
    assert_eq!(
        receipts("run"),
        [("first".into(), za_core::OperatorJob::Exit(0))]
    );
    assert!(receipts("other-run").is_empty());
    let report: fleet::Args = serde_json::from_value(json!({
        "node":"first","action":"report","batch":reply["batch"]
    }))
    .unwrap();
    assert_eq!(
        probe::command(&db, &report, &nodes, scope, "run", "report").unwrap()["nodes"],
        reply["nodes"]
    );
    assert_eq!(
        probe::command(&db, &command, &nodes, scope, "run", "first-call"),
        Err(Error::Duplicate)
    );
    info.maintenance = false;
    workers[0].check_in(now().unwrap(), info).await.unwrap();
    assert!(register(Some(&saved)).is_none());
    assert_eq!(inspect(), Err(Error::Changed));
    assert_eq!(
        probe::command(&db, &command, &nodes, scope, "run", "second-call"),
        Err(Error::Changed)
    );
    let live = db.node("first").unwrap();
    let overview = live.overview("first").unwrap();
    assert!(overview.schedules.is_empty() && overview.active.is_none());
    assert_eq!(overview.history.len(), 1);
    drop(server);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_review_is_atomic_and_tracks_mixed_os_results() {
    use super::super::fleet::{Args, panel};
    use serde_json::{Value, json};
    use za_operator::{Inventory, Platform, RecipeId, Report};
    let temp = Home::new();
    let dir = &temp.0;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, listener).await }
    });
    let mut hosts = Vec::new();
    let mut db = Registry::open(dir, true).unwrap();
    for i in 0..31 {
        let name = format!("lab-{i:02}");
        let at = now().unwrap();
        let token = db.issue(&name, at).unwrap().0;
        let mut op = Operator::from_invite(addr, &token).unwrap();
        let platform = if i < 20 {
            Platform::Debian
        } else {
            Platform::Windows
        };
        let revision = RecipeId::from_local("verify", if i < 20 { "true" } else { "exit 0" });
        let info = Inventory {
            platform,
            maintenance: false,
            listeners: true,
            security_updates: true,
            services: true,
            service_paths: true,
            packages: true,
            console: Some(za_operator::ConsoleMode::Confirm),
            version: None,
            self_update: false,
            update_failed: false,
            recipes: [("verify".into(), revision)].into(),
        };
        op.check_in(at, info.clone()).await.unwrap();
        db.change(&name, |hub| {
            hub.tag(
                &name,
                vec![
                    "Office".into(),
                    if i % 2 == 0 {
                        "web".into()
                    } else {
                        "db".into()
                    },
                ],
            )?;
            hub.assign(
                &name,
                if i == 30 { "other" } else { "p" },
                Some(("trust", &format!("grant{i}"))),
            )
        })
        .unwrap();
        hosts.push((op, info));
    }
    let ask = |v: Value, proof: Option<&str>| {
        let args: Args = serde_json::from_value(v).unwrap();
        panel(dir, "p", "trust", &args, proof)
    };
    let request = json!({"node":"*","action":"recipe_daily","recipe":"verify","os":"linux","tags":["office","WEB"]});
    let members = super::super::fleet::members(&db.project("p").unwrap(), "p", "trust");
    // The advertised capabilities depend on the enrolled worker, including
    // for a conversation that did not start with a request about updates.
    {
        use super::super::{direct, fleet};
        let name = "lab-00";
        let mut reg = za_core::ToolRegistry::default();
        let (version, _) = direct::register(dir, name, None, &mut reg).await.unwrap();
        let tool = reg.get("operator_task").unwrap();
        let schema = &tool.spec().schema;
        let action = "security_updates_once";
        assert!(
            schema.parameters["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(action))
        );
        let args = json!({"node":name,"action":action});
        assert_eq!(tool.scope_denial(&args), None);
        assert!(!tool.remote_observation(&args) && !tool.remote_preapproved(&args));
        let selected = fleet::direct_member(&db.enrolled().unwrap(), name).unwrap();
        let legacy = fleet::digest("direct-security-v1", name, &selected).unwrap();
        let legacy = format!("direct:{legacy}");
        assert_ne!(legacy, version);
        let mut restored = za_core::ToolRegistry::default();
        assert_eq!(
            direct::register(dir, name, Some(&legacy), &mut restored)
                .await
                .unwrap()
                .0,
            version
        );
        assert!(
            direct::register(dir, "lab-01", Some(&legacy), &mut restored)
                .await
                .is_err()
        );
    }
    let shell = json!({"node":"*", "action":"command","command":"echo sample"});
    let mixed: Args = serde_json::from_value(shell.clone()).unwrap();
    assert!(mixed.approval(&members).is_none());
    let mut linux = shell;
    linux["os"] = json!("linux");
    linux["tags"] = json!(["web"]);
    let command: Args = serde_json::from_value(linux.clone()).unwrap();
    assert!(!command.read_only(&members));
    let review = command.approval(&members).unwrap();
    assert!(review.contains("/bin/sh") && review.ends_with("echo sample"));
    for i in 0..31 {
        assert_eq!(
            review.contains(&format!("lab-{i:02}")),
            i < 20 && i % 2 == 0
        );
    }
    assert_eq!(ask(linux.clone(), None), Err(Error::Job));
    linux["command"] = json!("systemctl list-units --type=service --all");
    assert!(
        serde_json::from_value::<Args>(linux)
            .unwrap()
            .read_only(&members)
    );
    let args: Args = serde_json::from_value(request.clone()).unwrap();
    let approval = |ru| crate::ui::dialog::with_language(ru, || args.approval(&members).unwrap());
    assert!(approval(false).contains("Run local recipe 'verify' daily until cancelled? Nodes 10"));
    assert!(approval(true).contains("«verify» ежедневно до отмены? Узлов 10"));
    for action in [
        "inventory",
        "report",
        "listeners_once",
        "packages_check",
        "service_status",
        "service_paths",
    ] {
        let mut input = json!({"node":"lab-00","action":action});
        if matches!(action, "service_status" | "service_paths") {
            input["service"] = "sshd".into()
        }
        let parsed: Args = serde_json::from_value(input.clone()).unwrap();
        assert!(parsed.observation() && parsed.direct_allowed(&members));
        input["recipe"] = "verify".into();
        assert!(
            !serde_json::from_value::<Args>(input)
                .unwrap()
                .direct_allowed(&members)
        );
    }
    for action in [
        "listeners_weekly",
        "security_updates_once",
        "security_updates_daily",
        "packages_update_once",
        "recipe_once",
        "recipe_daily",
        "recipe_weekly",
        "cancel_batch",
    ] {
        let parsed: Args =
            serde_json::from_value(json!({"node":"lab-00","action":action})).unwrap();
        assert!(!parsed.observation());
    }
    let package_job = json!({"node":"lab-01","action":"packages_update_once"});
    let parsed: Args = serde_json::from_value(package_job.clone()).unwrap();
    assert!(parsed.direct_allowed(&members));
    assert!(parsed.approval(&members).unwrap().contains("APT"));
    let preview = ask(package_job.clone(), None).unwrap();
    assert!(
        db.node("lab-01")
            .unwrap()
            .overview("lab-01")
            .unwrap()
            .schedules
            .is_empty()
    );
    assert_eq!(
        ask(
            json!({"node":"lab-02","action":"packages_update_once"}),
            preview["proof"].as_str()
        ),
        Err(Error::Changed)
    );
    let batch = ask(package_job, preview["proof"].as_str()).unwrap();
    assert_eq!(
        db.node("lab-01")
            .unwrap()
            .overview("lab-01")
            .unwrap()
            .schedules[0]
            .kind,
        Kind::PackageUpdates
    );
    let cancel = json!({"node":"lab-01","action":"cancel_batch","batch":batch["batch"]});
    let proof = ask(cancel.clone(), None).unwrap();
    assert_eq!(
        ask(cancel, proof["proof"].as_str()).unwrap()["cancelled_schedules"],
        1
    );
    let query = json!({"node":"lab-00","action":"report"});
    assert_eq!(ask(query, None).unwrap()["total"], 1);
    let single = json!({"node":"lab-27","action":"security_updates_once"});
    let confirm = ask(single.clone(), None).unwrap();
    let single_job = ask(single, confirm["proof"].as_str()).unwrap();
    assert_eq!(single_job["count"], 1);
    let stop = json!({"node":"*","action":"cancel_batch","batch":single_job["batch"]});
    let review = ask(stop.clone(), None).unwrap();
    assert_eq!(review["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(
        ask(stop, review["proof"].as_str()).unwrap()["cancelled_schedules"],
        1
    );
    let view = ask(request.clone(), None).unwrap();
    assert_eq!(view["nodes"].as_array().unwrap().len(), 10);
    let approve = view["proof"].as_str().unwrap();
    let inv = ask(json!({"node":"*","action":"inventory"}), None).unwrap();
    assert_eq!(inv["total"], 30);
    assert!(!inv.to_string().contains("grant"));
    assert!(ask(json!({"node":"lab-00,lab-30","action":"inventory"}), None).is_err());
    assert!(
        ask(
            json!({"node":"*","action":"recipe_once","recipe":"exit 7"}),
            None
        )
        .is_err()
    );
    assert!(ask(json!({"node":"*","action":"listeners_once"}), Some(approve)).is_err());
    let retag = |list| db.change("lab-00", |hub| hub.tag("lab-00", list)).unwrap();
    retag(vec!["other".into()]);
    assert_eq!(ask(request.clone(), Some(approve)), Err(Error::Changed));
    retag(vec!["web".into(), "office".into()]);
    let last = "lab-18";
    let k = Kind::Recipe(hosts[18].1.recipes["verify"]);
    db.change(last, |h| h.schedule(last, k, Frequency::Once, now()?))
        .unwrap();
    assert_eq!(ask(request.clone(), Some(approve)), Err(Error::Job));
    assert!(
        db.node("lab-00")
            .unwrap()
            .overview("lab-00")
            .unwrap()
            .schedules
            .is_empty()
    );
    db.change(last, |h| h.cancel(last, k)).unwrap();
    let queued = ask(request.clone(), Some(approve)).unwrap();
    assert_eq!(queued["count"], 10);
    let batch = &queued["batch"];
    let report = json!({"node":"*","action":"report","batch":batch});
    assert_eq!(ask(report.clone(), None).unwrap()["counts"]["queued"], 10);
    let report_args: Args = serde_json::from_value(report.clone()).unwrap();
    let roster = super::super::fleet::members(&db.project("p").unwrap(), "p", "trust");
    let queried = super::super::probe::command(
        &db,
        &report_args,
        &roster,
        Some(("p", "trust")),
        "run",
        "test:1:1",
    )
    .unwrap();
    assert_eq!(queried["counts"]["queued"], 10);
    db.change("lab-06", |hub| hub.assign("lab-06", "p", None))
        .unwrap();
    for (i, (op, info)) in hosts.iter_mut().enumerate() {
        if i == 4 {
            info.recipes
                .insert("verify".into(), RecipeId::from_local("verify", "changed"));
        }
        let job = op.check_in(now().unwrap(), info.clone()).await.unwrap();
        if i >= 20 || i % 2 != 0 || i == 4 || i == 6 {
            assert!(job.is_none());
            continue;
        }
        let job = job.unwrap();
        assert_eq!(job.kind, k);
        assert!(job.batch.is_none());
        op.complete(
            job,
            Report::Exit {
                code: if i == 2 { 7 } else { 0 },
            },
        )
        .unwrap();
        op.deliver().await.unwrap();
    }
    let result = ask(report, None).unwrap();
    assert_eq!(
        result["counts"],
        json!({"completed":7,"failed":1,"denied":1})
    );
    let cancel = json!({"node":"*","action":"cancel_batch","batch":batch});
    let receipt = ask(cancel.clone(), None).unwrap();
    assert_eq!(
        ask(cancel, receipt["proof"].as_str()).unwrap()["cancelled_schedules"],
        8
    );
    assert!(
        db.node("lab-06")
            .unwrap()
            .overview("lab-06")
            .unwrap()
            .schedules
            .is_empty()
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn package_check_diagnoses_a_legacy_debian_worker_and_recovers_the_cached_count() {
    use super::super::{fleet, probe, tool};
    use serde_json::json;
    use za_operator::{ConsoleMode, ConsoleResult, Inventory, Platform, Report};
    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut db = Registry::open(dir, true).unwrap();
    let t = now().unwrap();
    let ticket = db.issue("lab", t).unwrap().0;
    let mut worker = Operator::from_invite(socket.local_addr().unwrap(), &ticket).unwrap();
    let server = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    let inv = Inventory {
        platform: Platform::Debian,
        packages: true,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    worker.check_in(t, inv.clone()).await.unwrap();
    let nodes = fleet::direct_member(&db.node("lab").unwrap(), "lab").unwrap();
    let home = dir.clone();
    let request = tokio::task::spawn_blocking(move || {
        let args = serde_json::from_value(json!({"node":"lab","action":"packages_check"})).unwrap();
        probe::query(
            &Registry::open(&home, false).unwrap(),
            &args,
            &nodes,
            None,
            Kind::PackageCheck,
        )
    });
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        for round in 0..2 {
            let job=loop {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                if let Some(job)=worker.check_in(now().unwrap(),inv.clone()).await.unwrap() {break job;}
            };
            let report=if round==0 {
                assert_eq!(job.kind,Kind::PackageCheck);
                Report::Unsupported
            } else {
                let cmd=worker.take_command().unwrap();
                assert_eq!(job.kind,Kind::Command(cmd.id()));
                assert!(cmd.text.contains("apt_pkg"));
                Report::Command(ConsoleResult{ code:0,
                    stdout:json!({"os_id":true,"codename":true,"python3_apt":false,"cached_upgradable":7}).to_string(),
                    stderr:String::new(), truncated:false })
            };
            worker.complete(job,report).unwrap();
            worker.deliver().await.unwrap();
        }
    }).await.unwrap();
    let receipt = request.await.unwrap().unwrap();
    assert_eq!(receipt["nodes"][0]["result"]["packages"]["available"], 7);
    let output = tool::outcome(Ok(Ok(receipt)));
    assert!(!output.is_error && output.content.contains("apt_list"));
    let summary = output.operator_summary.unwrap();
    assert!(!summary.issues[0].apt.as_ref().unwrap().python3_apt);
    assert!(
        worker
            .check_in(now().unwrap(), inv)
            .await
            .unwrap()
            .is_none()
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn redundant_independent_hint_checks_only_the_requested_workers_once() {
    use super::super::{direct, fleet, listener, probe, tool};
    use serde_json::json;
    use za_operator::{Inventory, Platform, Report};

    let temp = Home::new();
    let dir = &temp.0;
    let mut db = Registry::open(dir, true).unwrap();
    let server = listener::start(dir, "127.0.0.1:0".parse().unwrap()).unwrap();
    let project = crate::home::project_id(dir).unwrap();
    let info = Inventory {
        platform: Platform::Debian,
        packages: true,
        ..Default::default()
    };
    let mut workers = Vec::new();
    let names = (0..20)
        .map(|i| format!("worker-{i:02}"))
        .collect::<Vec<_>>();
    for name in &names {
        let at = now().unwrap();
        let token = db.issue(name, at).unwrap().0;
        let mut op = Operator::from_invite(server.address, &token).unwrap();
        op.check_in(at, info.clone()).await.unwrap();
        db.change(name, |hub| {
            hub.assign(name, &project, Some(("trust", "grant")))
        })
        .unwrap();
        workers.push(op);
    }
    let mut reg = za_core::ToolRegistry::default();
    let store = za_store::ProjectStore::open(&dir.join("journal")).unwrap();
    tool::register(
        &mut reg,
        dir,
        dir,
        &store,
        "trust".into(),
        None,
        Some(&direct::Route::Project),
        None,
    )
    .unwrap();
    let task = reg.get("operator_task").unwrap();
    let targets = names[..18].join(",");
    let value = json!({"action":"packages_check","node":targets,"independent":true});
    assert_eq!(task.scope_denial(&value), None);
    assert!(task.remote_observation(&value));
    let mut bad = value.clone();
    bad["service"] = json!("unrelated");
    assert!(task.scope_denial(&bad).is_some());
    assert!(task.rejected_arguments(&bad).unwrap().contains("service"));
    assert!(!task.remote_observation(&bad));
    bad = value.clone();
    bad["node"] = json!(format!("{targets},unknown"));
    assert!(task.scope_denial(&bad).unwrap().contains("selection"));
    assert_eq!(task.rejected_arguments(&bad), None);
    assert!(!task.remote_observation(&bad));

    let args: fleet::Args = serde_json::from_value(value).unwrap();
    let nodes = fleet::members(&db.project(&project).unwrap(), &project, "trust");
    let request = tokio::task::spawn_blocking({
        let dir = dir.clone();
        let project = project.clone();
        let nodes = nodes.clone();
        let args = args.clone();
        move || {
            probe::query(
                &Registry::open(&dir, false).unwrap(),
                &args,
                &nodes,
                Some((&project, "trust")),
                Kind::PackageCheck,
            )
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(25), async {
        for (i, op) in workers.iter_mut().take(18).enumerate() {
            let job = loop {
                if let Some(job) = op.check_in(now().unwrap(), info.clone()).await.unwrap() {
                    break job;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            };
            assert_eq!(job.kind, Kind::PackageCheck);
            op.complete(
                job,
                Report::Packages {
                    available: i as u32,
                },
            )
            .unwrap();
            op.deliver().await.unwrap();
        }
    })
    .await
    .unwrap();
    let result = request.await.unwrap().unwrap();
    assert_eq!(result["total"], 18);
    assert_eq!(result["nodes"].as_array().unwrap().len(), 18);
    for (i, name) in names.iter().enumerate() {
        if i < 18 {
            assert_eq!(result["nodes"][i]["name"], *name);
            assert_eq!(result["nodes"][i]["result"]["packages"]["available"], i);
        }
        let hub = db.node(name).unwrap();
        let status = hub.overview(name).unwrap();
        assert_eq!(status.history.len(), usize::from(i < 18));
        assert!(status.active.is_none() && status.schedules.is_empty());
    }
    // A real grant change must still stop dispatch, even with the hint.
    db.change(&names[0], |hub| {
        hub.assign(&names[0], &project, Some(("trust", "different")))
    })
    .unwrap();
    assert_eq!(
        probe::query(
            &db,
            &args,
            &nodes,
            Some((&project, "trust")),
            Kind::PackageCheck
        ),
        Err(Error::Changed)
    );
    drop(server);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_checks_wait_for_selected_workers_and_never_resubmit() {
    use super::super::{directory, fleet, listener, probe, tool};
    use serde_json::json;
    use tokio::time::{sleep, timeout};
    use za_operator::{ConsoleMode, Inventory, Platform, Report};

    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let at = now().unwrap() - 900;
    let mut profile = Profile::open(dir, CONTROLLER, Controller::new).unwrap();
    let info = Inventory {
        platform: Platform::Debian,
        packages: true,
        services: true,
        listeners: true,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    let mut workers = Vec::new();
    for name in ["first", "later", "unrelated"] {
        let token = profile.data.invite(name, at).unwrap();
        let mut node = Operator::from_invite(addr, &token).unwrap();
        let accept = async {
            for _ in 0..2 {
                let req = profile
                    .data
                    .receive(socket.accept().await.unwrap().0, at)
                    .await
                    .unwrap();
                profile
                    .data
                    .authorize(req, at)
                    .unwrap()
                    .send()
                    .await
                    .unwrap();
            }
        };
        let (_, joined) = tokio::join!(accept, node.check_in(at, info.clone()));
        assert!(joined.unwrap().is_none());
        profile
            .data
            .assign(name, "p", Some(("trusted", "original")))
            .unwrap();
        workers.push(node);
    }
    // A worker sent a poll and was issued a job before shutdown. Until its
    // deadline a missing result is not proof of a disconnected server.
    profile
        .data
        .schedule("unrelated", Kind::Listeners, Frequency::Once, at)
        .unwrap();
    let accept = async {
        let req = profile
            .data
            .receive(socket.accept().await.unwrap().0, at)
            .await
            .unwrap();
        profile
            .data
            .authorize(req, at)
            .unwrap()
            .send()
            .await
            .unwrap();
    };
    let (_, issued) = tokio::join!(accept, workers[2].check_in(at, info.clone()));
    assert_eq!(issued.unwrap().unwrap().kind, Kind::Listeners);
    profile.save(dir).unwrap();
    drop(socket);
    let db = Registry::open(dir, false).unwrap();
    let nodes = fleet::members(&db.project("p").unwrap(), "p", "trusted");
    let scope = Some(("p", "trusted"));
    let busy =
        serde_json::from_value(json!({"node":"unrelated","action":"packages_check"})).unwrap();
    let report = probe::query(&db, &busy, &nodes, scope, Kind::PackageCheck).unwrap();
    assert_eq!(report["nodes"][0]["result"], "busy");
    assert!(report["nodes"][0]["contact_age_s"].as_u64().unwrap() >= 900);
    assert!(report.get("batch").is_none());

    let service = listener::start(dir, addr).unwrap();
    workers[0]
        .check_in(now().unwrap(), info.clone())
        .await
        .unwrap();
    let pair = "first,later";
    let hub = db.project("p").unwrap();
    let members = fleet::members(&hub, "p", "trusted");
    let snapshot = probe::contacts(&hub, &members, now().unwrap(), None);
    assert_eq!((snapshot.recent, snapshot.total), (1, 3));
    assert_eq!(snapshot.stale, ["later", "unrelated"]);
    for action in ["inventory", "report"] {
        let query: fleet::Args =
            serde_json::from_value(json!({"node":pair,"action":action})).unwrap();
        let rows = query.report(&hub, &members).unwrap();
        assert_eq!(rows["nodes"][0]["online"], true);
        assert_eq!(rows["nodes"][1]["online"], false);
        assert!(rows["nodes"][1]["contact_age_s"].as_u64().unwrap() >= 900);
    }
    let single: fleet::Args =
        serde_json::from_value(json!({"node":"later","action":"report"})).unwrap();
    assert_eq!(single.report(&hub, &members).unwrap()["online"], false);
    let args =
        serde_json::from_value(json!({"node":pair,"action":"packages_check","independent":true}))
            .unwrap();
    let cmd =
        serde_json::from_value(json!({"node":pair,"action":"command","command":"pwd"})).unwrap();
    // Simulate expiry of the wait. Atomic command rollback must retain the
    // actual blocker, not mark the first node as successful.
    let stopped = probe::command(&db, &cmd, &nodes, scope, "owner", "test:1:1").unwrap();
    assert_eq!(stopped["nodes"][0]["name"], "later");
    assert_eq!(stopped["nodes"][0]["result"], "offline");
    assert!(stopped.get("batch").is_none());
    let out = tool::outcome(Ok(Ok(stopped)));
    let summary = out.operator_summary.unwrap();
    assert!(out.is_error && summary.none_queued && summary.total == 2);
    assert!(summary.issues[0].contact_age_s.unwrap() >= 900);
    for value in [
        json!({"node":"*", "action":"report"}),
        json!({"node":"*", "action":"inventory"}),
        json!({"node":"*", "action":"security_updates_daily"}),
        json!({"node":"first", "action":"packages_check"}),
        json!({"node":"*", "action":"packages_check", "offset":3}),
    ] {
        let local = serde_json::from_value(value).unwrap();
        timeout(
            Duration::from_secs(2),
            probe::wait_for_poll(dir, &local, &nodes),
        )
        .await
        .unwrap()
        .unwrap();
    }
    let lookup =
        serde_json::from_value(json!({"node":"*","action":"service_status","service":"example"}))
            .unwrap();
    for pending in [&cmd, &lookup] {
        assert!(
            timeout(
                Duration::from_millis(100),
                probe::wait_for_poll(dir, pending, &nodes)
            )
            .await
            .is_err()
        );
    }
    for name in ["first", "later"] {
        assert!(
            db.node(name)
                .unwrap()
                .overview(name)
                .unwrap()
                .schedules
                .is_empty()
        );
    }
    let request = async {
        probe::wait_for_poll(dir, &args, &nodes).await.unwrap();
        let home = dir.clone();
        let nodes = nodes.clone();
        tokio::task::spawn_blocking(move || {
            probe::query(
                &Registry::open(&home, false).unwrap(),
                &args,
                &nodes,
                scope,
                Kind::PackageCheck,
            )
        })
        .await
        .unwrap()
        .unwrap()
    };
    let respond = async {
        sleep(Duration::from_millis(240)).await;
        assert!(
            workers[1]
                .check_in(now().unwrap(), info.clone())
                .await
                .unwrap()
                .is_none()
        );
        for (i, node) in workers.iter_mut().take(2).enumerate() {
            let job = loop {
                sleep(Duration::from_millis(100)).await;
                if let Some(job) = node.check_in(now().unwrap(), info.clone()).await.unwrap() {
                    break job;
                }
            };
            assert_eq!(job.kind, Kind::PackageCheck);
            node.complete(
                job,
                Report::Packages {
                    available: i as u32 + 3,
                },
            )
            .unwrap();
            node.deliver().await.unwrap();
        }
    };
    let (result, _) = timeout(Duration::from_secs(10), async {
        tokio::join!(request, respond)
    })
    .await
    .unwrap();
    assert_eq!(result["nodes"][0]["result"]["packages"]["available"], 3);
    assert_eq!(result["nodes"][1]["result"]["packages"]["available"], 4);
    let hub = db.project("p").unwrap();
    let members = fleet::members(&hub, "p", "trusted");
    let snapshot = probe::contacts(&hub, &members, now().unwrap(), None);
    assert_eq!((snapshot.recent, snapshot.total), (2, 3));
    assert_eq!(snapshot.stale, ["unrelated"]);
    assert_eq!(single.report(&hub, &members).unwrap()["online"], true);
    let batch = result["batch"].as_u64().unwrap();
    for name in ["first", "later"] {
        let hub = db.node(name).unwrap();
        let state = hub.overview(name).unwrap();
        assert_eq!(state.history.len(), 1);
        assert!(state.schedules.is_empty());
        assert_eq!(state.history[0].job.batch, Some(batch));
    }
    // A real worker returns after the controller lost the tool receipt.
    // An expired command is neither a permission refusal nor an exit.
    let key = za_protocol::EffectKey("interrupted:2:1".into());
    db.change("later", |hub| {
        hub.console(
            "later",
            za_operator::Console {
                stage: None,
                maintenance: None,
                platform: info.platform,
                text: "pwd".into(),
            },
            at,
            probe::command_batch(&key.0),
            Some("original"),
            "owner",
        )
    })
    .unwrap();
    let recover = |key| {
        let hub = db.project("p").unwrap();
        let members = fleet::members(&hub, "p", "trusted");
        probe::contacts(&hub, &members, now().unwrap(), Some(key))
    };
    let attention = || {
        let view = serde_json::from_value(json!({"sort":"attention"})).unwrap();
        directory::page(dir, "p", Some("trusted"), "", 0, &view).unwrap()["nodes"].clone()
    };
    let before = attention();
    let pending = before
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "later")
        .unwrap();
    assert_eq!(pending["job"]["state"], "queued");
    assert!(pending["job"]["result_at"].is_null());
    assert_eq!(
        recover(za_protocol::EffectKey("another:2:1".into())).matched,
        0
    );
    assert_eq!(
        recover(key.clone()).recovered,
        [("later".into(), za_core::OperatorJob::Pending)]
    );
    assert!(
        workers[1]
            .check_in(now().unwrap(), info.clone())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        recover(key).recovered,
        [("later".into(), za_core::OperatorJob::Expired)]
    );
    let after = attention();
    assert_eq!(after[0]["name"], "later");
    assert_eq!(after[0]["job"]["state"], "unknown");
    assert!(after[0]["job"]["result_at"].is_u64());
    assert!(after[0]["last_seen"].is_u64());
    db.change("later", |hub| hub.assign("later", "p", None))
        .unwrap();
    assert_eq!(
        probe::command(&db, &cmd, &nodes, scope, "owner", "test:1:1"),
        Err(Error::Changed)
    );
    assert!(
        db.node("first")
            .unwrap()
            .overview("first")
            .unwrap()
            .schedules
            .is_empty()
    );
    drop(service);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_operator_rejoins_during_a_single_read_after_restart() {
    use super::super::{direct, fleet, listener, probe, tool};
    use serde_json::json;
    use za_operator::{ConsoleMode, ConsoleResult, Inventory, Platform, Report};
    let temp = Home::new();
    let dir = &temp.0;
    let info = Inventory {
        platform: Platform::Debian,
        listeners: true,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    // Simulate the last successful contact with an earlier agent, without a
    // real two-minute sleep or editing protected rows in the SQLite index.
    let at = now().unwrap() - 900;
    let mut profile = Profile::open(dir, CONTROLLER, Controller::new).unwrap();
    let token = profile.data.invite("lab", at).unwrap();
    let mut node = Operator::from_invite(address, &token).unwrap();
    let accept = async {
        for _ in 0..2 {
            let req = profile
                .data
                .receive(socket.accept().await.unwrap().0, at)
                .await
                .unwrap();
            profile
                .data
                .authorize(req, at)
                .unwrap()
                .send()
                .await
                .unwrap();
        }
    };
    let (_, joined) = tokio::join!(accept, node.check_in(at, info.clone()));
    assert!(joined.unwrap().is_none());
    profile.data.tag("lab", vec!["photos".into()]).unwrap();
    profile.save(dir).unwrap();
    drop(socket);
    let db = Registry::open(dir, false).unwrap();
    let nodes = fleet::direct_member(&db.node("lab").unwrap(), "lab").unwrap();
    let args: fleet::Args =
        serde_json::from_value(json!({"node":"lab","action":"listeners_once"})).unwrap();
    let result = probe::query(&db, &args, &nodes, None, Kind::Listeners).unwrap();
    assert!(result.get("batch").is_none());
    assert_eq!(result["nodes"][0]["result"], "offline");
    let out = tool::outcome(Ok(Ok(result)));
    assert!(out.is_error && out.operator_notice == Some(za_core::OperatorNotice::Offline));
    assert!(out.content.contains("Nothing was queued"));
    let service = listener::start(dir, address).unwrap();
    let until = listener::startup_deadline(dir).unwrap();
    assert!(listener::startup_deadline(&dir.join("other")).is_none());
    // Cancellation while waiting must not dispatch later.
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(250),
            direct::ask_services(dir, "photos")
        )
        .await
        .is_err()
    );
    let poll = async {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        assert_eq!(listener::startup_deadline(dir), Some(until));
        assert!(
            db.node("lab")
                .unwrap()
                .overview("lab")
                .unwrap()
                .schedules
                .is_empty()
        );
        assert!(
            node.check_in(now().unwrap(), info.clone())
                .await
                .unwrap()
                .is_none()
        );
        let job = loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if let Some(job) = node.check_in(now().unwrap(), info.clone()).await.unwrap() {
                break job;
            }
        };
        let cmd = node.take_command().unwrap();
        assert_eq!(cmd.observation(), Some(za_operator::Observation::Services));
        node.complete(
            job,
            Report::Command(ConsoleResult {
                code: 0,
                stdout: "demo.service loaded active running".into(),
                stderr: String::new(),
                truncated: false,
            }),
        )
        .unwrap();
        node.deliver().await.unwrap();
    };
    let (answer, _) = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(direct::ask_services(dir, "photos"), poll)
    })
    .await
    .unwrap();
    assert_eq!(answer["stdout"], "demo.service loaded active running");
    assert_eq!(
        db.node("lab")
            .unwrap()
            .overview("lab")
            .unwrap()
            .history
            .len(),
        1
    );
    drop(service);
    assert!(listener::startup_deadline(dir).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_notice_reconciles_on_contact_and_dismissal_checks_the_receipt() {
    use za_operator::{ConsoleMode, ConsoleResult, Inventory, Platform, Report};
    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut db = Registry::open(dir, true).unwrap();
    let t = now().unwrap();
    let ticket = db.issue("lab", t).unwrap().0;
    let mut worker = Operator::from_invite(socket.local_addr().unwrap(), &ticket).unwrap();
    let service = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    let inv = Inventory {
        platform: Platform::Debian,
        security_updates: true,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    worker.check_in(t, inv.clone()).await.unwrap();
    let binding = db.list().unwrap()[0].binding.clone();
    let page = || project_nodes(dir, "p", None, "lab", 0).unwrap()["nodes"][0].clone();
    for iteration in 0..2 {
        db.change("lab", |hub| {
            hub.schedule("lab", Kind::SecurityUpdates, Frequency::Once, t)
        })
        .unwrap();
        let update = worker.check_in(t, inv.clone()).await.unwrap().unwrap();
        assert_eq!(update.kind, Kind::SecurityUpdates);
        worker
            .complete(
                update,
                Report::Updated {
                    installed: 63,
                    remaining: 0,
                    reboot: true,
                },
            )
            .unwrap();
        worker.deliver().await.unwrap();
        assert_eq!(super::super::warnings(dir).unwrap()["lab"], ["reboot"]);
        let card = page();
        assert_eq!(card["reboot"]["id"], update.id);
        assert!(
            change(dir, "lab", "wrong", |hub| hub
                .dismiss_reboot("lab", update.id))
            .is_err()
        );
        assert!(
            change(dir, "lab", &binding, |hub| hub
                .dismiss_reboot("lab", update.id + 1))
            .is_err()
        );
        if iteration == 0 {
            let probe = worker.check_in(t, inv.clone()).await.unwrap().unwrap();
            let command = worker.take_command().unwrap();
            assert!(command.text.contains("/run/reboot-required"));
            assert_eq!(probe.kind, Kind::Command(command.id()));
            worker
                .complete(
                    probe,
                    Report::Command(ConsoleResult {
                        code: 0,
                        stdout: "0\n".into(),
                        stderr: String::new(),
                        truncated: false,
                    }),
                )
                .unwrap();
            worker.deliver().await.unwrap();
            assert_eq!(page()["reboot"]["status"], "clear");
        } else {
            change(dir, "lab", &binding, |hub| {
                hub.dismiss_reboot("lab", update.id)
            })
            .unwrap();
            assert_eq!(page()["reboot"]["dismissed"], true);
        }
        assert!(worker.check_in(t, inv.clone()).await.unwrap().is_none());
        assert!(super::super::warnings(dir).unwrap().is_empty());
        assert!(db.alerts().unwrap().status().is_empty());
        let tasks = super::super::overview(dir, "lab", &binding).unwrap();
        assert_eq!(tasks["reboot"], page()["reboot"]);
        assert_eq!(tasks["history"].as_array().unwrap().len(), iteration + 1);
        assert_eq!(
            tasks["history"][iteration]["report"]["updated"]["reboot"],
            true
        );
    }
    service.abort();
    let _ = service.await;
    tokio::task::yield_now().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn management_follows_enrollment_and_mixed_groups_still_ask() {
    use super::super::{
        directory::{Edit, Mode, View, apply, page},
        fleet::{Args, members},
        probe,
    };
    use serde_json::json;
    use za_operator::{ConsoleMode, Inventory, Platform};
    let temp = Home::new();
    let dir = &temp.0;
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let mut db = Registry::open(dir, true).unwrap();
    let server = tokio::spawn({
        let home = dir.clone();
        async move { serve(&home, socket).await }
    });
    let info = Inventory {
        platform: Platform::Debian,
        console: Some(ConsoleMode::Confirm),
        ..Default::default()
    };
    let mut workers = Vec::new();
    for name in ["lab", "stage", "prod"] {
        let t = now().unwrap();
        let ticket = db.issue(name, t).unwrap().0;
        let mut worker = Operator::from_invite(addr, &ticket).unwrap();
        worker.check_in(t, info.clone()).await.unwrap();
        db.change(name, |hub| {
            hub.tag(name, vec!["site".to_owned()])?;
            hub.assign(name, "p", Some(("trust", name)))
        })
        .unwrap();
        workers.push(worker);
    }
    let list = || page(dir, "p", Some("trust"), "", 0, &View::default()).unwrap();
    let proof = || list()["revision"].as_str().unwrap().to_string();
    let select = || members(&db.project("p").unwrap(), "p", "trust");
    let script = |name: &str| {
        serde_json::from_value::<Args>(
            json!({"node":name,"action":"command","command":"echo test"}),
        )
        .unwrap()
    };
    let group: Args = serde_json::from_value(
        json!({"node":"*","group":"Лаб","action":"command","command":"echo test"}),
    )
    .unwrap();
    let first = proof();
    assert!(!script("lab").preapproved(&select()));
    assert!(!group.preapproved(&select()));
    apply(
        dir,
        first.clone(),
        Edit::Create {
            names: vec!["stage".into(), "lab".into()],
            group: "Лаб".into(),
            mode: Mode::Auto,
        },
    )
    .unwrap();
    assert!(group.preapproved(&select()));
    assert!(!script("*").preapproved(&select()));
    assert!(!script("lab,prod").preapproved(&select()));
    assert!(script("lab,stage").preapproved(&select()));
    let old = select();
    let view = serde_json::from_value(
        json!({"os":"linux","sort":"name","desc":true,"mode":"auto","group":"Лаб"}),
    )
    .unwrap();
    assert_eq!(
        page(dir, "p", None, "SITE", 0, &view).unwrap()["matches"],
        json!(["stage", "lab"])
    );
    assert_eq!(page(dir, "p", None, "лаб", 0, &view).unwrap()["total"], 2);
    assert_eq!(
        apply(
            dir,
            first,
            Edit::Disband {
                group: "Лаб".into()
            }
        ),
        Err(Error::Changed)
    );
    let before = proof();
    assert!(
        apply(
            dir,
            before.clone(),
            Edit::Override {
                names: vec!["lab".into(), "unknown".into()],
                mode: Mode::Confirm
            }
        )
        .is_err()
    );
    assert_eq!(proof(), before);
    workers[0]
        .check_in(now().unwrap(), info.clone())
        .await
        .unwrap();
    assert_eq!(proof(), before);
    apply(
        dir,
        before,
        Edit::Override {
            names: vec!["lab".into()],
            mode: Mode::Confirm,
        },
    )
    .unwrap();
    assert!(!group.preapproved(&select()));
    assert_eq!(
        probe::verify(&db.node("lab").unwrap(), "lab", &old["lab"], None),
        Err(Error::Changed)
    );
    assert_eq!(
        probe::command(&db, &group, &old, Some(("p", "trust")), "owner", "test:1:1"),
        Err(Error::Changed)
    );
    assert!(
        db.node("stage")
            .unwrap()
            .overview("stage")
            .unwrap()
            .active
            .is_none()
    );
    apply(
        dir,
        proof(),
        Edit::Update {
            group: "Лаб".into(),
            name: "Test".into(),
            mode: Mode::Confirm,
        },
    )
    .unwrap();
    assert!(!script("stage").preapproved(&select()));
    apply(
        dir,
        proof(),
        Edit::Move {
            names: vec!["prod".into()],
            group: Some("Test".into()),
        },
    )
    .unwrap();
    apply(
        dir,
        proof(),
        Edit::Update {
            group: "Test".into(),
            name: "Test".into(),
            mode: Mode::Auto,
        },
    )
    .unwrap();
    assert!(script("prod,stage").preapproved(&select()));
    assert!(!script("lab").preapproved(&select()));
    apply(
        dir,
        proof(),
        Edit::Override {
            names: vec!["lab".into()],
            mode: Mode::Inherit,
        },
    )
    .unwrap();
    assert!(script("*").preapproved(&select()));
    revoke(dir, "prod").unwrap();
    let t = now().unwrap();
    let token = Registry::open(dir, false)
        .unwrap()
        .issue("prod", t)
        .unwrap()
        .0;
    let mut replacement = Operator::from_invite(addr, &token).unwrap();
    replacement.check_in(t, info).await.unwrap();
    assert!(
        !db.node("prod")
            .unwrap()
            .details("prod")
            .unwrap()
            .management
            .automatic()
    );
    apply(
        dir,
        proof(),
        Edit::Disband {
            group: "Test".into(),
        },
    )
    .unwrap();
    assert!(!script("stage").preapproved(&select()));
    assert_eq!(list()["groups"], json!({}));
    server.abort();
    let _ = server.await;
}
