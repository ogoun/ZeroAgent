#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

use std::time::Duration;
use za_protocol::{EffectKey, RunId, RunRole, Seq};
use za_store::{
    NewRun, ProjectStore,
    bus::{Address, Constraints, Kind, Mailbox, WorkState},
};

async fn run(db: &ProjectStore, parent: Option<RunId>, role: RunRole) -> RunId {
    let id = RunId::new();
    db.create_run(NewRun {
        id,
        parent_id: parent,
        role,
        project_id: "proj".into(),
        model_profile: None,
    })
    .await
    .unwrap();
    id
}

fn box_for(db: &ProjectStore, run: RunId) -> Mailbox {
    db.mailbox(run, |text| text.replace("private", "[masked]"))
}

#[tokio::test]
async fn team_tally_spans_resumes_and_children_without_counting_another_root() {
    use serde_json::json;
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus::*};
    let dir = unique_dir::unique_dir("za-store", "team-budget");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(root), RunRole::Worker).await;
    let other = run(&db, None, RunRole::Top).await;
    for who in [root, child, other] {
        db.set_status(who, Running, 0).await.unwrap();
    }
    let event = |run_id, kind, payload| NewEvent {
        run_id,
        parent_seq: None,
        actor: Actor::Runtime,
        kind,
        payload,
        tainted: false,
    };
    let plan = db
        .append(event(
            root,
            EventKind::TeamPlanned,
            json!({"selected":2,"parts":2,"expected_requests":5}),
        ))
        .await
        .unwrap();
    for who in [child, other, root] {
        db.append(event(who, EventKind::ModelRequest, json!({})))
            .await
            .unwrap();
    }
    db.set_status(root, Pausing, 1).await.unwrap();
    db.set_status(root, Paused, 2).await.unwrap();
    let paused = db
        .latest_event(root, EventKind::TeamMeasured)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(paused.parent_seq, Some(plan));
    assert_eq!(paused.payload["requests"], 2);
    assert_eq!(paused.payload["terminal"], false);
    db.set_status(root, Running, 3).await.unwrap();
    db.append(event(root, EventKind::ModelRequest, json!({})))
        .await
        .unwrap();
    db.set_status(root, Done, 4).await.unwrap();
    let done = db
        .latest_event(root, EventKind::TeamMeasured)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.payload["requests"], 3);
    assert_eq!(done.payload["delta"], -2);
    assert_eq!(done.payload["terminal"], true);
}

#[tokio::test]
async fn two_revisions_survive_duplicate_ack_and_keep_independent_instructions() {
    use serde_json::json;
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus::*};
    let dir = unique_dir::unique_dir("za-store", "swarm-revision");
    let db = ProjectStore::open(&dir).unwrap();
    let owner = run(&db, None, RunRole::Top).await;
    let a = run(&db, Some(owner), RunRole::Worker).await;
    let b = run(&db, Some(owner), RunRole::Worker).await;
    for who in [owner, a, b] {
        db.set_status(who, Running, 0).await.unwrap();
    }
    let event = |run_id, kind, payload| NewEvent {
        run_id,
        parent_seq: None,
        actor: Actor::Runtime,
        kind,
        payload,
        tainted: false,
    };
    let base = db
        .append(event(
            owner,
            EventKind::ReviewPlanned,
            json!({"members":[a,b],"decision":{"selected":2,"recommended":1}}),
        ))
        .await
        .unwrap();
    let mut previous = base;
    let mut ids = Vec::new();
    for worker in [b, a] {
        let req = db
            .request_worker_correction(owner, worker, 1, "private text".into(), false)
            .await
            .unwrap();
        let ack = || {
            event(
                worker,
                EventKind::ControlApplied,
                json!({"action":"correct","command":req.command}),
            )
        };
        db.append(ack()).await.unwrap();
        db.append(ack()).await.unwrap();
        ids.push(req.command);
        let rev = db
            .latest_event(owner, EventKind::SwarmRevised)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rev.parent_seq, Some(previous));
        previous = rev.seq;
        assert_eq!(rev.payload["version"], ids.len() + 1);
        assert_eq!(rev.payload["base"], base.0);
        assert!(!rev.payload.to_string().contains("private"));
        assert_eq!(rev.payload["items"][1]["instruction"], ids[0]);
        if worker == a {
            assert_eq!(rev.payload["items"][0]["instruction"], ids[1]);
            assert_eq!(rev.payload["items"][1]["change"], "kept");
        }
    }
    db.request_worker_control(owner, b, 1, za_store::StopAction::Cancel)
        .await
        .unwrap();
    db.set_status(b, Cancelling, 1).await.unwrap();
    db.set_status(b, Cancelled, 2).await.unwrap();
    let cancel = db
        .latest_event(owner, EventKind::SwarmRevised)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancel.parent_seq, Some(previous));
    previous = cancel.seq;
    assert_eq!(cancel.payload["items"][0]["change"], "kept");
    assert_eq!(cancel.payload["items"][1]["change"], "withdrawn");
    let history = db.stop_receipts(b).await.unwrap();
    assert_eq!(
        history.last().unwrap().request.action,
        za_store::StopAction::Cancel
    );
    assert_eq!(
        history.last().unwrap().status,
        za_store::StopStatus::Applied
    );
    db.append(event(owner, EventKind::ReviewMeasured, json!({})))
        .await
        .unwrap();
    let (_, followup) = db
        .request_top_correction(owner, "follow-up".into(), true)
        .await
        .unwrap();
    db.append(event(
        owner,
        EventKind::ControlApplied,
        json!({"action":"correct","command":followup.command}),
    ))
    .await
    .unwrap();
    assert_eq!(
        db.latest_event(owner, EventKind::SwarmRevised)
            .await
            .unwrap()
            .unwrap()
            .seq,
        previous
    );
}

async fn draft(db: &ProjectStore, from: RunId, owner: RunId, step: u64) -> Seq {
    box_for(db, from)
        .send(
            EffectKey::derive(from, step, 1),
            Address::Run(owner),
            Kind::WorkItem,
            "draft",
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn revise_read_plan_requires_a_complete_snapshot_and_preserves_a_failed_revision() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "revise-read-plan");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Orchestrator).await;
    let worker = run(&db, Some(top), RunRole::Worker).await;
    db.set_status(top, RunStatus::Running, 0).await.unwrap();
    let queue = box_for(&db, top);
    let mut tasks = vec![];
    for i in 0..3 {
        let id = draft(&db, worker, top, i).await;
        let w = queue
            .configure(
                id,
                1,
                Constraints {
                    reads: vec!["corpus.jsonl".into()],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        tasks.push(queue.approve(id, w.version).await.unwrap());
    }
    let before = blake3::hash(b"a");
    let after = blake3::hash(b"b");
    let first = queue.claim_next_read(worker).await.unwrap().unwrap();
    let cancel = tasks[1].id;
    let revise = |items, skip| {
        queue.revise_read_plan(
            items,
            std::collections::BTreeSet::from([skip]),
            before,
            after,
            1,
        )
    };
    assert!(revise(tasks.clone(), cancel).await.is_err());
    let done = box_for(&db, worker)
        .finish(first.id, first.lease_epoch)
        .await
        .unwrap();
    assert!(revise(tasks.clone(), cancel).await.is_err());
    tasks[0] = done;
    assert!(revise(tasks[1..].to_vec(), cancel).await.is_err());
    assert!(revise(tasks.clone(), done.id).await.is_err());
    for item in &tasks {
        assert_eq!(queue.work_item(item.id).await.unwrap(), *item);
    }
    revise(tasks.clone(), cancel).await.unwrap();
    assert!(revise(tasks.clone(), cancel).await.is_err());
    assert_eq!(queue.work_item(done.id).await.unwrap(), done);
    let withdrawn = queue.work_item(cancel).await.unwrap();
    assert_eq!(withdrawn.state, WorkState::Draft);
    assert_eq!(withdrawn.lease_epoch, 0);
    assert!(
        queue
            .assign(cancel, tasks[1].version, worker)
            .await
            .is_err()
    );
    let last = queue.claim_next_read(worker).await.unwrap().unwrap();
    assert_eq!(last.id, tasks[2].id);
    box_for(&db, worker)
        .finish(last.id, last.lease_epoch)
        .await
        .unwrap();
    assert!(queue.claim_next_read(worker).await.unwrap().is_none());
    db.set_status(top, RunStatus::Done, 1).await.unwrap();
    assert!(queue.approve(cancel, withdrawn.version).await.is_err());
}

#[tokio::test]
async fn read_queue_keeps_100_completions_and_revokes_the_other_100_on_correction() {
    use za_protocol::{Actor, EventKind, NewEvent};
    use za_store::progress::{QueueCounts, read};
    let dir = unique_dir::unique_dir("za-store", "read-queue");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let queue = box_for(&db, top);
    let mut workers = Vec::new();
    for _ in 0..8 {
        workers.push(run(&db, Some(top), RunRole::Worker).await);
    }
    let mut ids = Vec::new();
    for index in 0..200 {
        let id = draft(&db, workers[index % workers.len()], top, index as u64).await;
        queue.ack(id).await.unwrap();
        let spec = Constraints {
            reads: vec![format!("articles/{index}.txt")],
            ..Default::default()
        };
        let item = queue.configure(id, 1, spec).await.unwrap();
        queue.approve(id, item.version).await.unwrap();
        ids.push(id);
    }
    let summary = || {
        let report = read(&dir, Some(top), None, 1).unwrap().unwrap();
        assert!(report.agents.iter().skip(1).all(|a| a.queue.is_none()));
        report.agents.into_iter().next().unwrap().queue.unwrap()
    };
    assert_eq!(
        summary(),
        QueueCounts {
            ready: 200,
            ..Default::default()
        }
    );
    for (i, &id) in ids.iter().take(100).enumerate() {
        let worker = workers[i % workers.len()];
        let lease = queue.claim_next_read(worker).await.unwrap().unwrap();
        assert_eq!(lease.id, id);
        box_for(&db, worker)
            .finish(id, lease.lease_epoch)
            .await
            .unwrap();
    }
    let (a, b) = tokio::join!(
        queue.claim_next_read(workers[0]),
        queue.claim_next_read(workers[1])
    );
    let a = a.unwrap().unwrap();
    let b = b.unwrap().unwrap();
    assert_ne!(a.id, b.id);
    assert!(queue.claim_next_read(workers[0]).await.unwrap().is_none());
    assert_eq!(
        summary(),
        QueueCounts {
            done: 100,
            ready: 98,
            running: 2,
            ..Default::default()
        }
    );
    db.record_input(NewEvent {
        run_id: top,
        parent_seq: None,
        actor: Actor::User,
        kind: EventKind::TurnInput,
        payload: serde_json::json!({"mode":"interrupt","text":"change remaining articles"}),
        tainted: false,
    })
    .await
    .unwrap();
    drop(queue);
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    let queue = box_for(&db, top);
    assert_eq!(
        summary(),
        QueueCounts {
            done: 100,
            draft: 100,
            ..Default::default()
        }
    );
    assert!(
        box_for(&db, workers[0])
            .finish(a.id, a.lease_epoch)
            .await
            .is_err()
    );
    assert!(queue.claim_next_read(workers[2]).await.unwrap().is_none());
    let last = *ids.last().unwrap();
    let revised = queue.work_item(last).await.unwrap();
    queue.approve(last, revised.version).await.unwrap();
    let new = queue.claim_next_read(workers[2]).await.unwrap().unwrap();
    assert_eq!(new.id, last);
    box_for(&db, workers[2])
        .finish(last, new.lease_epoch)
        .await
        .unwrap();
    assert_eq!(
        summary(),
        QueueCounts {
            done: 101,
            draft: 99,
            ..Default::default()
        }
    );
}

#[tokio::test]
async fn read_batches_commit_in_order_or_roll_back_every_receipt() {
    let dir = unique_dir::unique_dir("za-store", "read-batch");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let a = run(&db, Some(top), RunRole::Worker).await;
    let b = run(&db, Some(top), RunRole::Worker).await;
    let other = run(&db, None, RunRole::Top).await;
    let stranger = run(&db, Some(other), RunRole::Worker).await;
    let owner = box_for(&db, top);
    let draft = |from: RunId, i: u64| {
        (
            box_for(&db, from),
            EffectKey::derive(from, i, 1),
            format!("part {i}"),
        )
    };
    let path = "batch.jsonl";
    for proposals in [
        vec![draft(a, 1), draft(stranger, 2)],
        vec![draft(a, 1), draft(a, 1)],
        vec![],
        vec![draft(a, 1); 33],
    ] {
        assert!(owner.approve_reads(proposals, path.into()).await.is_err());
    }
    assert!(
        owner
            .approve_reads(vec![draft(a, 1)], "../other".into())
            .await
            .is_err()
    );
    assert!(owner.inbox(8).await.unwrap().is_empty());
    let ids = owner
        .approve_reads(vec![draft(a, 1), draft(b, 2)], path.into())
        .await
        .unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids[0] < ids[1]);
    assert!(owner.inbox(8).await.unwrap().is_empty());
    assert!(
        owner
            .claim_reads(vec![(ids[0], a), (ids[1], stranger)])
            .await
            .is_err()
    );
    assert!(owner.claim_reads(vec![(ids[1], a)]).await.is_err());
    let before = owner.work_item(ids[0]).await.unwrap();
    assert_eq!(
        (before.state, before.version, before.lease_epoch),
        (WorkState::Ready, 3, 0)
    );
    let leases = owner
        .claim_reads(vec![(ids[0], a), (ids[1], b)])
        .await
        .unwrap();
    let mut stale = leases[1];
    stale.lease_epoch += 1;
    let completed = |lease| vec![(box_for(&db, a), leases[0]), (box_for(&db, b), lease)];
    assert!(owner.finish_reads(completed(stale)).await.is_err());
    assert_eq!(owner.work_item(ids[0]).await.unwrap(), leases[0]);
    owner.finish_reads(completed(leases[1])).await.unwrap();
    assert!(owner.finish_reads(completed(leases[1])).await.is_err());
    for id in ids {
        let w = owner.work_item(id).await.unwrap();
        assert_eq!((w.state, w.version, w.lease_epoch), (WorkState::Done, 5, 1));
    }
}

#[tokio::test]
async fn read_dispatch_never_uses_write_scope_or_a_foreign_worker_and_fences_old_leases() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "read-dispatch");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let other = run(&db, None, RunRole::Top).await;
    let stranger = run(&db, Some(other), RunRole::Worker).await;
    let first = run(&db, Some(top), RunRole::Worker).await;
    let next = run(&db, Some(top), RunRole::Worker).await;
    let queue = box_for(&db, top);
    for (i, scope) in [
        Constraints::default(),
        Constraints {
            writes: vec!["edit".into()],
            reads: vec!["ref".into()],
            ..Default::default()
        },
        Constraints {
            reads: vec!["file".into()],
            ..Default::default()
        },
    ]
    .into_iter()
    .enumerate()
    {
        let id = draft(&db, first, top, i as u64).await;
        let item = queue.configure(id, 1, scope).await.unwrap();
        queue.approve(id, item.version).await.unwrap();
        if i < 2 {
            assert!(queue.claim_next_read(first).await.unwrap().is_none());
        }
    }
    assert!(queue.claim_next_read(stranger).await.is_err());
    let old = queue.claim_next_read(first).await.unwrap().unwrap();
    assert!(queue.claim_next_read(next).await.unwrap().is_none());
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute(
        "UPDATE work_items SET lease_expires=0 WHERE state='running'",
        [],
    )
    .unwrap();
    let report = za_store::progress::read(&dir, Some(top), None, 1)
        .unwrap()
        .unwrap();
    assert_eq!(report.agents[0].queue.as_ref().unwrap().expired, 1);
    let lease = queue.claim_next_read(next).await.unwrap().unwrap();
    assert_eq!(lease.id, old.id);
    assert_eq!(lease.lease_epoch, old.lease_epoch + 1);
    assert!(
        box_for(&db, first)
            .finish(old.id, old.lease_epoch)
            .await
            .is_err()
    );
    db.set_status(first, RunStatus::Running, 0).await.unwrap();
    db.set_status(first, RunStatus::Pausing, 1).await.unwrap();
    assert!(queue.claim_next_read(first).await.is_err());
}

#[tokio::test]
async fn progress_keeps_assignment_order_and_rechecks_worker_receipts_after_restart() {
    use serde_json::json;
    use za_protocol::{Actor, EffectClass, EventKind, NewEvent, RunStatus};
    use za_store::{bus::FileResult, progress::read};
    let dir = unique_dir::unique_dir("za-store", "progress-read-receipts");
    let db = ProjectStore::open(&dir).unwrap();
    let owner = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(owner), RunRole::Worker).await;
    let other = run(&db, Some(owner), RunRole::Worker).await;
    db.set_status(child, RunStatus::Running, 0).await.unwrap();
    let queue = box_for(&db, owner);
    let path = "src/LocalOnly.rs";
    let event = |kind, payload| NewEvent {
        run_id: owner,
        kind,
        payload,
        parent_seq: None,
        actor: Actor::Runtime,
        tainted: false,
    };
    let plan = json!({"serial":true,"file_results":2,"first":2,"members":[child,other],
        "items":[{"step":path},{"step":"src/B.rs"}]});
    db.append(event(EventKind::WorkPlanned, plan.clone()))
        .await
        .unwrap();
    let id = draft(&db, child, owner, 1).await;
    queue
        .configure(
            id,
            1,
            Constraints {
                writes: vec![path.to_owned()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    queue.approve(id, 2).await.unwrap();
    let lease = queue.assign(id, 3, child).await.unwrap();
    let key = EffectKey::derive(child, 2, 1);
    db.record_intent(
        child,
        &key,
        EffectClass::ReadOnly,
        "read",
        json!({"path":path}),
    )
    .await
    .unwrap();
    let receipt = db
        .record_receipt(
            child,
            &key,
            json!({"outcome":"ok","value":{"is_error":false,
                "read_stamp":{"target":"1".repeat(64),"basis":"a".repeat(64)}}}),
        )
        .await
        .unwrap();
    let hash = blake3::hash(b"same").to_string();
    let result = FileResult {
        path: path.to_owned(),
        before: hash.clone(),
        after: hash.clone(),
        read_receipt: Some(receipt),
    };
    db.set_status(child, RunStatus::Done, 1).await.unwrap();
    assert!(queue.accept_file(child, lease, result).await.unwrap());
    db.append(event(
        EventKind::WorkMeasured,
        json!({"completed":1,"interrupted":true}),
    ))
    .await
    .unwrap();
    drop(queue);
    drop(db);
    let files = || {
        let report = read(&dir, Some(owner), None, 10).unwrap().unwrap();
        let data = serde_json::to_value(report.agents[0].work.as_ref().unwrap()).unwrap();
        assert!(!data.to_string().contains(path) && !data.to_string().contains(&hash));
        data["files"].clone()
    };
    assert_eq!(
        files(),
        json!([{"number":1,"status":"interrupted"},
        {"number":2,"status":"accepted","changed":false,"read_receipt":receipt}])
    );
    // Подмена номера квитанции у уже принятого результата не даёт подтверждения.
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute(
        "UPDATE events SET payload=json_set(payload,'$.result.value.is_error',json('true'))
        WHERE seq=?1",
        [i64::try_from(receipt.0).unwrap()],
    )
    .unwrap();
    assert_eq!(files()[1], json!({"number":2,"status":"unconfirmed"}));
    c.execute(
        "UPDATE events SET payload=json_set(payload,'$.result.value.is_error',json('false'))
        WHERE seq=?1",
        [i64::try_from(receipt.0).unwrap()],
    )
    .unwrap();
    assert_eq!(files()[1]["read_receipt"], json!(receipt));
    assert_eq!(
        c.execute(
            "UPDATE events SET payload=json_set(payload,'$.result.read_receipt',?1)
        WHERE kind='work.changed' AND json_type(payload,'$.result')='object'",
            [i64::try_from(id.0).unwrap()]
        )
        .unwrap(),
        1
    );
    assert_eq!(files()[1], json!({"number":2,"status":"unconfirmed"}));
    c.execute(
        "UPDATE events SET payload=json_set(payload,'$.file_results',1) WHERE kind='work.planned'",
        [],
    )
    .unwrap();
    assert!(files().is_null());
}

#[tokio::test]
async fn file_result_is_bound_to_scope_version_and_epoch_and_survives_restart_once() {
    use za_protocol::{EventKind, RunStatus};
    use za_store::bus::FileResult;
    let dir = unique_dir::unique_dir("za-store", "file-result");
    let db = ProjectStore::open(&dir).unwrap();
    let parent = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(parent), RunRole::Worker).await;
    db.set_status(child, RunStatus::Running, 0).await.unwrap();
    let queue = box_for(&db, parent);
    let id = draft(&db, child, parent, 1).await;
    let path = "src/Example.py".to_string();
    queue
        .configure(
            id,
            1,
            Constraints {
                writes: vec![path.clone()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    queue.approve(id, 2).await.unwrap();
    let lease = queue.assign(id, 3, child).await.unwrap();
    let result = FileResult {
        path,
        before: blake3::hash(b"a").to_string(),
        after: blake3::hash(b"b").to_string(),
        read_receipt: None,
    };
    // Успешная квитанция того же исполнителя с другим классом действия.
    let key = EffectKey::derive(child, 2, 1);
    db.record_intent(
        child,
        &key,
        za_protocol::EffectClass::Idempotent,
        "read",
        serde_json::json!({"path":result.path}),
    )
    .await
    .unwrap();
    let wrong_class = db
        .record_receipt(
            child,
            &key,
            serde_json::json!({
                "outcome":"ok","value":{"is_error":false}
            }),
        )
        .await
        .unwrap();
    db.set_status(child, RunStatus::Done, 1).await.unwrap();
    let mut stale = lease;
    stale.version -= 1;
    assert!(
        !queue
            .accept_file(child, stale, result.clone())
            .await
            .unwrap()
    );
    stale = lease;
    stale.lease_epoch += 1;
    assert!(
        !queue
            .accept_file(child, stale, result.clone())
            .await
            .unwrap()
    );
    for bad in [
        FileResult {
            read_receipt: Some(wrong_class),
            ..result.clone()
        },
        FileResult {
            read_receipt: Some(id),
            ..result.clone()
        },
        FileResult {
            path: "other".into(),
            ..result.clone()
        },
        FileResult {
            after: "bad".into(),
            ..result.clone()
        },
    ] {
        assert!(queue.accept_file(child, lease, bad).await.is_err());
    }
    assert_eq!(queue.work_item(id).await.unwrap(), lease);
    assert!(
        queue
            .accept_file(child, lease, result.clone())
            .await
            .unwrap()
    );
    drop(queue);
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    let queue = box_for(&db, parent);
    assert!(
        !queue
            .accept_file(child, lease, result.clone())
            .await
            .unwrap()
    );
    assert!(
        !queue
            .accept_file(
                child,
                lease,
                FileResult {
                    after: result.before.clone(),
                    ..result.clone()
                }
            )
            .await
            .unwrap()
    );
    let events = db.read_run(parent, Seq(0), 100).await.unwrap();
    let mut accepted = events
        .iter()
        .filter(|e| e.kind == EventKind::WorkChanged && e.payload.get("result").is_some());
    let event = accepted.next().unwrap();
    assert!(accepted.next().is_none());
    let done = queue.work_item(id).await.unwrap();
    assert!(queue.confirms_file(done, result.clone()).await.unwrap());
    assert!(!queue.confirms_file(lease, result.clone()).await.unwrap());
    assert!(
        !queue
            .confirms_file(
                done,
                FileResult {
                    read_receipt: Some(id),
                    ..result.clone()
                }
            )
            .await
            .unwrap()
    );
    assert_eq!(event.parent_seq, Some(id));
    assert_eq!(event.payload["version"], lease.version + 1);
    assert_eq!(event.payload["result"], serde_json::json!(result));
    assert_eq!(queue.work_item(id).await.unwrap().state, WorkState::Done);
}

#[tokio::test]
async fn withdrawal_requires_parent_and_new_approval_before_reassignment() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "withdrawal");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let stranger = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(top), RunRole::Worker).await;
    db.set_status(child, RunStatus::Running, 0).await.unwrap();
    let queue = box_for(&db, top);
    let id = draft(&db, child, top, 1).await;
    let ready = queue.approve(id, 1).await.unwrap();
    let lease = queue.assign(id, ready.version, child).await.unwrap();
    assert!(queue.withdraw_worker(child).await.is_err());
    db.set_status(child, RunStatus::Cancelling, 1)
        .await
        .unwrap();
    db.set_status(child, RunStatus::Cancelled, 2).await.unwrap();
    assert!(box_for(&db, stranger).withdraw_worker(child).await.is_err());
    queue.withdraw_worker(child).await.unwrap();
    let item = queue.work_item(id).await.unwrap();
    assert_eq!(item.state, WorkState::Draft);
    assert_eq!(item.version, lease.version + 1);
    assert_eq!((item.worker, item.expires_ms), (None, None));
    assert!(
        box_for(&db, child)
            .heartbeat(id, lease.lease_epoch)
            .await
            .is_err()
    );
    assert!(queue.approve(id, lease.version).await.is_err());
    let next = run(&db, Some(top), RunRole::Worker).await;
    assert!(queue.assign(id, item.version, next).await.is_err());
    let ready = queue.approve(id, item.version).await.unwrap();
    let fresh = queue.assign(id, ready.version, next).await.unwrap();
    assert_eq!(fresh.lease_epoch, lease.lease_epoch + 1);
    queue.withdraw_worker(child).await.unwrap();
    assert_eq!(queue.work_item(id).await.unwrap(), fresh);
}

#[tokio::test]
async fn durable_interrupt_revokes_lease_before_wakeup_and_survives_reopen() {
    use serde_json::json;
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus};
    for kind in [EventKind::TurnInput, EventKind::ControlRequested] {
        let dir = unique_dir::unique_dir("za-store", "interrupt");
        let db = ProjectStore::open(&dir).unwrap();
        let top = run(&db, None, RunRole::Top).await;
        let stranger = run(&db, None, RunRole::Top).await;
        let child = run(&db, Some(top), RunRole::Worker).await;
        db.set_status(child, RunStatus::Running, 0).await.unwrap();
        let queue = box_for(&db, top);
        let id = draft(&db, child, top, 1).await;
        let ready = queue.approve(id, 1).await.unwrap();
        let lease = queue.assign(id, ready.version, child).await.unwrap();
        let input = |run_id, actor, mode| NewEvent {
            run_id,
            parent_seq: None,
            actor,
            kind: kind.clone(),
            payload: if kind == EventKind::TurnInput {
                json!({"mode":mode,"text":"urgent"})
            } else {
                json!({"mode":mode,"action":"correct","command":"c1","note":"x".repeat(za_store::BLOB_THRESHOLD)})
            },
            tainted: false,
        };
        assert!(
            db.record_input(input(top, Actor::Model, "interrupt"))
                .await
                .is_err()
        );
        db.record_input(input(stranger, Actor::User, "interrupt"))
            .await
            .unwrap();
        db.record_input(input(top, Actor::User, "queue"))
            .await
            .unwrap();
        assert_eq!(queue.work_item(id).await.unwrap(), lease);
        let seq = db
            .record_input(input(top, Actor::User, "interrupt"))
            .await
            .unwrap();
        drop(queue);
        drop(db);

        let db = ProjectStore::open(&dir).unwrap();
        let queue = box_for(&db, top);
        let item = queue.work_item(id).await.unwrap();
        assert_eq!(item.state, WorkState::Draft);
        assert_eq!(
            (item.version, item.worker, item.expires_ms),
            (lease.version + 1, None, None)
        );
        let changes = db.read_run(top, seq, 3).await.unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(
            (changes[0].kind.clone(), changes[0].parent_seq),
            (EventKind::WorkChanged, Some(id))
        );
        let worker = box_for(&db, child);
        assert!(worker.heartbeat(id, lease.lease_epoch).await.is_err());
        assert!(worker.finish(id, lease.lease_epoch).await.is_err());
        db.set_status(child, RunStatus::Done, 1).await.unwrap();
        assert!(
            !queue
                .retire_worker(child, Some((id, lease.lease_epoch)))
                .await
                .unwrap()
        );
        assert_eq!(queue.work_item(id).await.unwrap(), item);
        let next = run(&db, Some(top), RunRole::Worker).await;
        let ready = queue.approve(id, item.version).await.unwrap();
        let fresh = queue.assign(id, ready.version, next).await.unwrap();
        assert_eq!(fresh.lease_epoch, lease.lease_epoch + 1);
        assert!(
            box_for(&db, next)
                .finish(id, fresh.lease_epoch)
                .await
                .is_ok()
        );
    }
}

#[tokio::test]
async fn user_cancel_is_durable_and_limited_to_one_worker_and_lease() {
    use za_protocol::RunStatus;
    use za_store::{StopAction, StopStatus};
    let dir = unique_dir::unique_dir("za-store", "worker-cancel");
    let db = ProjectStore::open(&dir).unwrap();
    let parent = run(&db, None, RunRole::Top).await;
    let foreign = run(&db, None, RunRole::Top).await;
    let first = run(&db, Some(parent), RunRole::Worker).await;
    let second = run(&db, Some(parent), RunRole::Worker).await;
    for id in [parent, foreign, first, second] {
        db.set_status(id, RunStatus::Running, 0).await.unwrap();
    }
    let queue = box_for(&db, parent);
    let a = draft(&db, first, parent, 1).await;
    let b = draft(&db, second, parent, 2).await;
    let assign = async |id, worker| {
        let ready = queue.approve(id, 1).await.unwrap();
        queue.assign(id, ready.version, worker).await.unwrap()
    };
    let lease = assign(a, first).await;
    let other = assign(b, second).await;
    assert!(
        db.request_worker_control(foreign, first, 1, StopAction::Cancel)
            .await
            .is_err()
    );
    assert!(
        db.request_worker_control(second, first, 1, StopAction::Cancel)
            .await
            .is_err()
    );
    assert!(
        db.request_worker_control(parent, parent, 1, StopAction::Cancel)
            .await
            .is_err()
    );
    assert!(
        db.request_worker_control(parent, first, 0, StopAction::Cancel)
            .await
            .is_err()
    );
    assert!(db.request_stop(first, 1, StopAction::Cancel).await.is_err());
    assert_eq!(queue.work_item(a).await.unwrap(), lease);
    let request = db
        .request_worker_control(parent, first, 1, StopAction::Cancel)
        .await
        .unwrap();
    assert_eq!(
        db.request_worker_control(parent, first, 1, StopAction::Cancel)
            .await
            .unwrap(),
        request
    );
    let revoked = queue.work_item(a).await.unwrap();
    assert_eq!((revoked.state, revoked.worker), (WorkState::Draft, None));
    assert_eq!(queue.work_item(b).await.unwrap(), other);
    assert!(
        box_for(&db, first)
            .finish(a, lease.lease_epoch)
            .await
            .is_err()
    );
    assert!(db.pending_stop(parent).await.unwrap().is_none());
    assert!(db.pending_stop(second).await.unwrap().is_none());
    let ready = queue.approve(a, revoked.version).await.unwrap();
    assert!(queue.assign(a, ready.version, first).await.is_err());
    drop(queue);
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    assert_eq!(db.pending_stop(first).await.unwrap(), Some(request.clone()));
    db.set_status(first, RunStatus::Cancelling, 1)
        .await
        .unwrap();
    db.set_status(first, RunStatus::Cancelled, 2).await.unwrap();
    assert!(
        db.request_worker_control(parent, first, 3, StopAction::Cancel)
            .await
            .is_err()
    );
    let live = db.live_tree(parent).await.unwrap();
    let row = live.agents.iter().find(|r| r.id == first).unwrap();
    assert_eq!(row.generation, 3);
    assert_eq!(row.stops[0].status, StopStatus::Applied);
    let report = za_store::progress::read(&dir, Some(parent), None, 1)
        .unwrap()
        .unwrap();
    assert!(report.stops.is_empty());
    assert_eq!(
        report.agents.iter().find(|r| r.id == first).unwrap().stops[0].request,
        request
    );
    assert_eq!(box_for(&db, parent).work_item(b).await.unwrap(), other);
}

#[tokio::test]
async fn user_cancel_overrides_resume_and_pause_keeps_assignment() {
    use za_protocol::RunStatus::*;
    use za_store::{StopAction::*, StopStatus::*};
    let dir = unique_dir::unique_dir("za-store", "worker-resume");
    let db = ProjectStore::open(&dir).unwrap();
    let owner = run(&db, None, RunRole::Top).await;
    let worker = run(&db, Some(owner), RunRole::Worker).await;
    db.set_status(owner, Running, 0).await.unwrap();
    db.set_status(worker, Running, 0).await.unwrap();
    let queue = box_for(&db, owner);
    let item = draft(&db, worker, owner, 1).await;
    let ready = queue.approve(item, 1).await.unwrap();
    let lease = queue.assign(item, ready.version, worker).await.unwrap();
    let request = |g, action| db.request_worker_control(owner, worker, g, action);
    assert!(db.request_stop(owner, 1, Resume).await.is_err());
    assert!(request(1, Resume).await.is_err());
    request(1, Pause).await.unwrap();
    db.set_status(worker, Pausing, 1).await.unwrap();
    db.set_status(worker, Paused, 2).await.unwrap();
    assert!(request(1, Resume).await.is_err());
    assert_eq!(queue.work_item(item).await.unwrap(), lease);
    box_for(&db, worker)
        .heartbeat(item, lease.lease_epoch)
        .await
        .unwrap();
    request(3, Resume).await.unwrap();
    db.set_status(worker, Running, 3).await.unwrap();
    request(4, Pause).await.unwrap();
    db.set_status(worker, Pausing, 4).await.unwrap();
    db.set_status(worker, Paused, 5).await.unwrap();
    request(6, Resume).await.unwrap();
    request(6, Cancel).await.unwrap();
    assert!(request(6, Resume).await.is_err());
    assert_eq!(queue.work_item(item).await.unwrap().state, WorkState::Draft);
    db.set_status(worker, Cancelling, 6).await.unwrap();
    db.set_status(worker, Cancelled, 7).await.unwrap();
    assert!(request(8, Resume).await.is_err());
    let history = db.stop_receipts(worker).await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|r| (r.request.action, r.status))
            .collect::<Vec<_>>(),
        [
            (Pause, Applied),
            (Resume, Applied),
            (Pause, Applied),
            (Resume, Rejected),
            (Cancel, Applied)
        ]
    );
}

#[tokio::test]
async fn user_correction_is_scoped_waits_for_receipt_and_keeps_lease() {
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus::*};
    use za_store::{StopAction::*, StopStatus::*};
    let dir = unique_dir::unique_dir("za-store", "worker-correct");
    let db = ProjectStore::open(&dir).unwrap();
    let owner = run(&db, None, RunRole::Top).await;
    let worker = run(&db, Some(owner), RunRole::Worker).await;
    let other = run(&db, None, RunRole::Top).await;
    for who in [owner, worker, other] {
        db.set_status(who, Running, 0).await.unwrap();
    }
    let queue = box_for(&db, owner);
    let item = draft(&db, worker, owner, 1).await;
    let ready = queue.approve(item, 1).await.unwrap();
    let lease = queue.assign(item, ready.version, worker).await.unwrap();
    let request = |g, action| db.request_worker_control(owner, worker, g, action);
    let correct = |g, text: String| db.request_worker_correction(owner, worker, g, text, true);
    assert!(
        db.request_worker_correction(other, worker, 1, "private".into(), false)
            .await
            .is_err()
    );
    assert!(request(1, Correct).await.is_err());
    assert!(db.request_stop(owner, 1, Correct).await.is_err());
    assert!(correct(0, "private".into()).await.is_err());
    assert!(correct(1, " ".into()).await.is_err());
    assert!(correct(1, "ы".repeat(1025)).await.is_err());
    request(1, Pause).await.unwrap();
    assert!(correct(1, "private".into()).await.is_err());
    db.set_status(worker, Pausing, 1).await.unwrap();
    db.set_status(worker, Paused, 2).await.unwrap();
    let saved = correct(3, "private".repeat(200)).await.unwrap();
    assert!(correct(3, "duplicate".into()).await.is_err());
    request(3, Resume).await.unwrap();
    db.set_status(worker, Running, 3).await.unwrap();
    assert!(db.pending_stop(worker).await.unwrap().is_none());
    assert_eq!(queue.work_item(item).await.unwrap(), lease);
    let event = |actor, command: &str| NewEvent {
        run_id: worker,
        parent_seq: None,
        actor,
        kind: EventKind::ControlApplied,
        payload: serde_json::json!({"action":"correct","command":command}),
        tainted: false,
    };
    db.append(event(Actor::User, &saved.command)).await.unwrap();
    db.append(event(Actor::Runtime, &"0".repeat(32)))
        .await
        .unwrap();
    let history = db.stop_receipts(worker).await.unwrap();
    assert_eq!(history.last().unwrap().status, PendingSafePoint);
    assert!(!serde_json::to_string(&history).unwrap().contains("private"));
    db.append(event(Actor::Runtime, &saved.command))
        .await
        .unwrap();
    assert_eq!(
        db.stop_receipts(worker)
            .await
            .unwrap()
            .last()
            .unwrap()
            .status,
        Applied
    );
    correct(4, "pending".into()).await.unwrap();
    request(4, Cancel).await.unwrap();
    db.set_status(worker, Cancelling, 4).await.unwrap();
    db.set_status(worker, Cancelled, 5).await.unwrap();
    let history = db.stop_receipts(worker).await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|r| (r.request.action, r.status))
            .collect::<Vec<_>>(),
        [
            (Pause, Applied),
            (Resume, Applied),
            (Correct, Applied),
            (Correct, Rejected),
            (Cancel, Applied)
        ]
    );
    assert!(db.stop_receipts(owner).await.unwrap().is_empty());
}

#[tokio::test]
async fn user_correction_survives_many_pauses_and_requires_both_events() {
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus::*};
    use za_store::{StopAction::*, StopStatus::*};
    let dir = unique_dir::unique_dir("za-store", "worker-correct-many");
    let db = ProjectStore::open(&dir).unwrap();
    let owner = run(&db, None, RunRole::Top).await;
    let worker = run(&db, Some(owner), RunRole::Worker).await;
    db.set_status(owner, Running, 0).await.unwrap();
    let mut generation = db.set_status(worker, Running, 0).await.unwrap().generation;
    let saved = db
        .request_worker_correction(owner, worker, generation, "private".into(), false)
        .await
        .unwrap();
    for _ in 0..7 {
        db.request_worker_control(owner, worker, generation, Pause)
            .await
            .unwrap();
        generation = db
            .set_status(worker, Pausing, generation)
            .await
            .unwrap()
            .generation;
        generation = db
            .set_status(worker, Paused, generation)
            .await
            .unwrap()
            .generation;
        db.request_worker_control(owner, worker, generation, Resume)
            .await
            .unwrap();
        generation = db
            .set_status(worker, Running, generation)
            .await
            .unwrap()
            .generation;
    }
    let receipt = || {
        za_store::progress::read(&dir, Some(owner), None, 1)
            .unwrap()
            .unwrap()
            .agents
            .into_iter()
            .find(|a| a.id == worker)
            .unwrap()
            .stops
            .into_iter()
            .find(|r| r.request == saved)
            .map(|r| r.status)
    };
    assert_eq!(receipt(), Some(PendingSafePoint));
    db.append(NewEvent {
        run_id: worker,
        parent_seq: None,
        actor: Actor::Runtime,
        kind: EventKind::ControlApplied,
        payload: serde_json::json!({"action":"correct","command":saved.command}),
        tainted: false,
    })
    .await
    .unwrap();
    assert_eq!(receipt(), Some(Applied));
    drop(db);
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute_batch("CREATE TEMP TABLE saved AS SELECT * FROM events")
        .unwrap();
    for edit in [
        "UPDATE events SET actor='user' WHERE kind='control.applied'",
        "UPDATE events SET tainted=1 WHERE kind='control.applied'",
        "UPDATE events SET payload=json_remove(payload,'$.note') WHERE kind='control.requested'",
        "UPDATE events SET payload=json_set(payload,'$.mode','unknown') WHERE kind='control.requested'",
        "DELETE FROM events WHERE kind='control.applied'",
    ] {
        assert!(c.execute(edit, []).unwrap() > 0);
        assert_eq!(receipt(), None, "{edit}");
        c.execute_batch("INSERT OR REPLACE INTO events SELECT * FROM saved")
            .unwrap();
        assert_eq!(receipt(), Some(Applied));
    }
}

#[tokio::test]
async fn live_correction_receipts_cover_more_than_the_recent_history() {
    use za_protocol::RunStatus::*;
    use za_store::StopStatus;
    let dir = unique_dir::unique_dir("za-store", "correction-range");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    db.set_status(top, Running, 0).await.unwrap();
    let mut ids = Vec::new();
    for i in 0..30 {
        let (seq, req) = db
            .request_top_correction(top, format!("note {i}"), false)
            .await
            .unwrap();
        ids.push((req.command, seq));
    }
    db.set_status(top, Paused, 1).await.unwrap();
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    assert_eq!(db.pending_top_corrections(top).await.unwrap(), ids);
    db.resume_top(top, 2).await.unwrap();
    db.set_status(top, Done, 3).await.unwrap();
    assert!(db.pending_top_corrections(top).await.unwrap().is_empty());
    let rows = db.correction_receipts(top, ids[0].1).await.unwrap();
    assert_eq!(rows.len(), ids.len());
    for (row, (command, _)) in rows.iter().zip(ids) {
        assert_eq!(row.status, StopStatus::Rejected);
        assert_eq!(row.request.command, command);
    }
    assert_eq!(db.stop_receipts(top).await.unwrap().len(), 25);
}

#[tokio::test]
async fn top_corrections_keep_individual_receipts_across_pause_and_cancel() {
    use za_protocol::{Actor, EventKind, NewEvent, RunStatus::*};
    use za_store::{StopAction, StopStatus::*};
    let dir = unique_dir::unique_dir("za-store", "top-corrections");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let worker = run(&db, Some(top), RunRole::Worker).await;
    for id in [top, worker] {
        db.set_status(id, Running, 0).await.unwrap();
    }
    assert!(
        db.request_top_correction(worker, "abc".into(), false)
            .await
            .is_err()
    );
    for note in [" ".into(), "x\0y".into(), "я".repeat(16385)] {
        assert!(db.request_top_correction(top, note, false).await.is_err());
    }
    let mut ids = Vec::new();
    for note in [
        "\u{1}".repeat(32768),
        "private".into(),
        "next".into(),
        "last".into(),
    ] {
        let (_, req) = db
            .request_top_correction(top, note, !ids.is_empty())
            .await
            .unwrap();
        assert_eq!(req.generation, 1);
        assert_eq!(req.command.len(), 16);
        ids.push(req.command);
    }
    assert_eq!(db.stop_receipts(top).await.unwrap().len(), 4);
    assert!(db.pending_stop(top).await.unwrap().is_none());
    let mut g = 1;
    for _ in 0..13 {
        db.set_status(top, Paused, g).await.unwrap();
        db.resume_top(top, g + 1).await.unwrap();
        g += 2;
    }
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    let apply = |i: usize, actor, tainted| {
        db.append(NewEvent {
            run_id: top,
            parent_seq: None,
            actor,
            kind: EventKind::ControlApplied,
            payload: serde_json::json!({"action":"correct","command":ids[i]}),
            tainted,
        })
    };
    apply(2, Actor::Tool, false).await.unwrap();
    apply(2, Actor::Runtime, true).await.unwrap();
    for i in [1, 0, 1] {
        apply(i, Actor::Runtime, false).await.unwrap();
    }
    let report = || {
        let rows = za_store::progress::read(&dir, Some(top), None, 1)
            .unwrap()
            .unwrap()
            .stops;
        ids.iter()
            .map(|id| {
                rows.iter()
                    .find(|r| &r.request.command == id)
                    .map(|r| r.status)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        report(),
        [
            Some(Applied),
            Some(Applied),
            Some(PendingSafePoint),
            Some(PendingSafePoint)
        ]
    );
    db.request_stop(top, g, StopAction::Cancel).await.unwrap();
    assert!(
        db.request_top_correction(top, "late".into(), false)
            .await
            .is_err()
    );
    db.set_status(top, Cancelling, g).await.unwrap();
    db.set_status(top, Cancelled, g + 1).await.unwrap();
    apply(2, Actor::Runtime, false).await.unwrap();
    let events = db.read_after(Seq(0), 1000).await.unwrap();
    let acks = events
        .iter()
        .filter(|e| e.kind == EventKind::ControlAck && e.payload["action"] == "correct")
        .collect::<Vec<_>>();
    assert_eq!(acks.len(), 8);
    assert!(acks.iter().all(|e| e.payload.get("note").is_none()));
    assert_eq!(
        report(),
        [Some(Applied), Some(Applied), Some(Rejected), Some(Rejected)]
    );
    drop(db);
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute(
        "UPDATE events SET tainted=1 WHERE kind='control.applied'",
        [],
    )
    .unwrap();
    assert_eq!(report(), [None, None, Some(Rejected), Some(Rejected)]);
    c.execute(
        "UPDATE events SET actor='tool' WHERE kind='control.requested'",
        [],
    )
    .unwrap();
    assert_eq!(report(), [None; 4]);
}

#[tokio::test]
async fn explicit_top_resume_commits_once_with_the_expected_transition() {
    use za_protocol::RunStatus::*;
    use za_store::{StopAction, StopStatus};
    let dir = unique_dir::unique_dir("za-store", "resume-top");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let worker = run(&db, Some(top), RunRole::Worker).await;
    for id in [top, worker] {
        assert!(db.resume_top(id, 0).await.is_err());
        db.set_status(id, Running, 0).await.unwrap();
        db.set_status(id, Paused, 1).await.unwrap();
    }
    assert!(db.resume_top(worker, 2).await.is_err());
    assert_eq!(db.get_run(worker).await.unwrap().unwrap().status, Paused);
    assert!(db.stop_receipts(worker).await.unwrap().is_empty());
    assert!(db.resume_top(top, 1).await.is_err());
    assert!(db.stop_receipts(top).await.unwrap().is_empty());
    let (a, b) = tokio::join!(db.resume_top(top, 2), db.resume_top(top, 2));
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(a.or(b).unwrap().generation, 3);
    db.set_status(top, BlockedOnBudget, 3).await.unwrap();
    assert_eq!(db.resume_top(top, 4).await.unwrap().from, BlockedOnBudget);
    // Возврат после ответа или восстановления не является командой /resume.
    db.set_status(top, Paused, 5).await.unwrap();
    db.set_status(top, Running, 6).await.unwrap();
    assert!(db.pending_stop(top).await.unwrap().is_none());
    drop(db);
    let report = || {
        za_store::progress::read(&dir, Some(top), None, 1)
            .unwrap()
            .unwrap()
            .stops
    };
    let rows = report();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].request.command, rows[1].request.command);
    for (row, generation) in rows.iter().zip([2, 4]) {
        assert_eq!(row.request.action, StopAction::Resume);
        assert_eq!(row.status, StopStatus::Applied);
        assert_eq!(row.request.generation, generation);
    }
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute_batch("CREATE TEMP TABLE saved AS SELECT * FROM events")
        .unwrap();
    for edit in [
        "UPDATE events SET payload=json_set(payload,'$.from','queued') WHERE kind='run.status' AND json_extract(payload,'$.to')='running'",
        "DELETE FROM events WHERE kind='control.applied'",
        "UPDATE events SET tainted=1 WHERE kind='control.applied'",
        "UPDATE events SET payload=json_set(payload,'$.generation',70) WHERE kind='control.applied'",
    ] {
        assert!(c.execute(edit, []).unwrap() > 0);
        assert!(report().is_empty(), "{edit}");
        c.execute_batch("INSERT OR REPLACE INTO events SELECT * FROM saved")
            .unwrap();
        assert_eq!(report().len(), 2);
    }
}

#[tokio::test]
async fn stop_report_requires_the_original_request_and_both_runtime_receipts() {
    use za_protocol::RunStatus;
    use za_store::{StopAction, StopStatus};
    let dir = unique_dir::unique_dir("za-store", "stop-receipts");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(top), RunRole::Worker).await;
    db.set_status(top, RunStatus::Running, 0).await.unwrap();
    let saved = db.request_stop(top, 1, StopAction::Pause).await.unwrap();
    let report = || {
        za_store::progress::read(&dir, Some(child), None, 1)
            .unwrap()
            .unwrap()
            .stops
    };
    assert_eq!(report()[0].status, StopStatus::PendingSafePoint);
    db.set_status(top, RunStatus::Pausing, 1).await.unwrap();
    db.set_status(top, RunStatus::Paused, 2).await.unwrap();
    let rows = report();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].request, saved);
    assert_eq!(rows[0].status, StopStatus::Applied);
    drop(db);
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute_batch("CREATE TEMP TABLE saved AS SELECT * FROM events")
        .unwrap();
    for edit in [
        "UPDATE events SET actor='runtime' WHERE kind='control.requested'",
        "UPDATE events SET tainted=1 WHERE kind='control.ack'",
        "UPDATE events SET schema_v=99 WHERE kind='control.ack'",
        "UPDATE events SET payload=json_set(payload,'$.generation',2) WHERE kind='control.requested'",
        "UPDATE events SET payload=json_set(payload,'$.command','arbitrary text') WHERE kind LIKE 'control.%'",
        "DELETE FROM events WHERE json_extract(payload,'$.status')='pending_safe_point'",
        "DELETE FROM events WHERE json_extract(payload,'$.status')='applied'",
        "DELETE FROM events WHERE kind='run.status' AND json_extract(payload,'$.to')='paused'",
        "UPDATE events SET payload=json_set(payload,'$.generation',23) WHERE kind='run.status'",
    ] {
        assert!(c.execute(edit, []).unwrap() > 0);
        assert!(report().is_empty(), "{edit}");
        c.execute_batch("INSERT OR REPLACE INTO events SELECT * FROM saved")
            .unwrap();
        assert_eq!(report().len(), 1);
    }
}

#[tokio::test]
async fn stop_report_and_recovery_reject_an_orphan_ack() {
    let dir = unique_dir::unique_dir("za-store", "orphan-ack");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    db.set_status(top, za_protocol::RunStatus::Running, 0)
        .await
        .unwrap();
    db.request_stop(top, 1, za_store::StopAction::Cancel)
        .await
        .unwrap();
    drop(db);
    {
        let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
        assert_eq!(
            c.execute(
                "UPDATE events SET actor='runtime' WHERE kind='control.requested'",
                []
            )
            .unwrap(),
            1
        );
    }
    let db = ProjectStore::open(&dir).unwrap();
    assert!(db.pending_stop(top).await.is_err());
    assert!(db.stop_receipts(top).await.unwrap().is_empty());
    assert_eq!(
        db.get_run(top).await.unwrap().unwrap().status,
        za_protocol::RunStatus::Running
    );
}

#[tokio::test]
async fn committed_cancel_blocks_new_approvals_before_status_transition() {
    let dir = unique_dir::unique_dir("za-store", "cancel-pending");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(top), RunRole::Worker).await;
    db.set_status(top, za_protocol::RunStatus::Running, 0)
        .await
        .unwrap();
    let queue = box_for(&db, top);
    let id = draft(&db, child, top, 1).await;
    queue.approve(id, 1).await.unwrap();
    queue.assign(id, 2, child).await.unwrap();
    db.request_stop(top, 1, za_store::StopAction::Cancel)
        .await
        .unwrap();
    let item = queue.work_item(id).await.unwrap();
    assert_eq!(item.state, WorkState::Draft);
    assert!(queue.approve(id, item.version).await.is_err());
    assert!(box_for(&db, child).finish(id, 1).await.is_err());
}

#[tokio::test]
async fn cancelling_retracts_ready_and_running_work_but_keeps_confirmed_results() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "cancel");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let child = run(&db, Some(top), RunRole::Worker).await;
    let queue = box_for(&db, top);
    let done = draft(&db, child, top, 1).await;
    let active = draft(&db, child, top, 2).await;
    let waiting = draft(&db, child, top, 3).await;
    for id in [done, active, waiting] {
        queue.approve(id, 1).await.unwrap();
    }
    queue.assign(done, 2, child).await.unwrap();
    box_for(&db, child).finish(done, 1).await.unwrap();
    queue.assign(active, 2, child).await.unwrap();
    db.set_status(top, RunStatus::Cancelling, 0).await.unwrap();
    assert_eq!(queue.work_item(done).await.unwrap().state, WorkState::Done);
    for id in [active, waiting] {
        let item = queue.work_item(id).await.unwrap();
        assert_eq!(item.state, WorkState::Draft);
        assert!(queue.approve(id, item.version).await.is_err());
    }
}

#[tokio::test]
async fn retirement_requires_terminal_child_current_epoch_and_explicit_success() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "retirement");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let stranger = run(&db, None, RunRole::Top).await;
    let queue = box_for(&db, top);
    for (status, epoch, done) in [
        (RunStatus::Done, Some(1), true),
        (RunStatus::Done, Some(2), false),
        (RunStatus::Done, None, false),
        (RunStatus::Blocked, Some(1), false),
    ] {
        let child = run(&db, Some(top), RunRole::Worker).await;
        db.set_status(child, RunStatus::Running, 0).await.unwrap();
        let x = draft(&db, child, top, 1).await;
        let scope = Constraints {
            writes: vec!["src/shared.py".into()],
            ..Default::default()
        };
        queue.configure(x, 1, scope).await.unwrap();
        queue.approve(x, 2).await.unwrap();
        queue.assign(x, 3, child).await.unwrap();
        let confirmation = epoch.map(|e| (x, e));
        assert!(queue.retire_worker(child, confirmation).await.is_err());
        db.set_status(child, status, 1).await.unwrap();
        assert!(
            box_for(&db, stranger)
                .retire_worker(child, confirmation)
                .await
                .is_err()
        );
        assert_eq!(
            queue.retire_worker(child, confirmation).await.unwrap(),
            done
        );
        assert!(!queue.retire_worker(child, confirmation).await.unwrap());
        let work = queue.work_item(x).await.unwrap();
        assert_eq!(
            work.state,
            if done {
                WorkState::Done
            } else {
                WorkState::Ready
            }
        );
        assert!(work.expires_ms.is_none());
        assert!(box_for(&db, child).finish(x, 1).await.is_err());
    }
}

#[tokio::test]
async fn work_dependencies_reject_cycle_and_foreign_edges_atomically() {
    let dir = unique_dir::unique_dir("za-store", "dependencies");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let orch = run(&db, Some(top), RunRole::Orchestrator).await;
    let a = run(&db, Some(orch), RunRole::Worker).await;
    let queue = box_for(&db, orch);
    let x = draft(&db, a, orch, 1).await;
    let y = draft(&db, a, orch, 2).await;
    let z = draft(&db, a, orch, 3).await;
    let other = draft(&db, a, top, 4).await;
    let depends = |deps| Constraints {
        deps,
        ..Default::default()
    };
    queue.configure(z, 1, depends(vec![y])).await.unwrap();
    queue.configure(y, 1, depends(vec![x, x])).await.unwrap();
    for edges in [vec![x], vec![z], vec![other]] {
        assert!(queue.configure(x, 1, depends(edges)).await.is_err());
    }
    assert!(
        queue
            .configure(z, 2, depends(vec![x, other]))
            .await
            .is_err()
    );
    assert!(queue.approve(y, 2).await.is_err());
    queue.approve(x, 1).await.unwrap();
    let lease = queue.assign(x, 2, a).await.unwrap();
    assert!(queue.approve(y, 2).await.is_err());
    box_for(&db, a).finish(x, lease.lease_epoch).await.unwrap();
    queue.approve(y, 2).await.unwrap();
    assert!(queue.approve(z, 2).await.is_err());
}

#[tokio::test]
async fn scopes_fence_parallel_writers_and_notify_only_affected_readers() {
    let dir = unique_dir::unique_dir("za-store", "scopes");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let orch = run(&db, Some(top), RunRole::Orchestrator).await;
    let queue = box_for(&db, orch);
    let a = run(&db, Some(orch), RunRole::Worker).await;
    let b = run(&db, Some(orch), RunRole::Worker).await;
    let c = run(&db, Some(orch), RunRole::Worker).await;
    let d = run(&db, Some(orch), RunRole::Worker).await;
    let x = draft(&db, a, orch, 1).await;
    let y = draft(&db, a, orch, 2).await;
    let z = draft(&db, a, orch, 3).await;
    let u = draft(&db, a, orch, 4).await;
    let scope = |writes: &[&str], reads: &[&str]| Constraints {
        reads: reads.iter().map(|p| p.to_string()).collect(),
        writes: writes.iter().map(|p| p.to_string()).collect(),
        ..Default::default()
    };
    for bad in ["src/../b", "/tmp", "a//b", "src.", "C:/src", "private"] {
        assert!(queue.configure(x, 1, scope(&[bad], &[])).await.is_err());
    }
    for (id, limits) in [
        (x, scope(&["SRC"], &[])),
        (y, scope(&["src\\lib.rs"], &[])),
        (z, scope(&[], &["src/lib.rs", "src"])),
        (u, scope(&["src2"], &["docs"])),
    ] {
        queue.configure(id, 1, limits).await.unwrap();
        queue.approve(id, 2).await.unwrap();
        assert!(
            queue
                .configure(id, 3, Constraints::default())
                .await
                .is_err()
        );
    }
    queue.assign(z, 3, c).await.unwrap();
    queue.assign(u, 3, d).await.unwrap();
    let (left, right) = tokio::join!(queue.assign(x, 3, a), queue.assign(y, 3, b));
    assert_ne!(left.is_ok(), right.is_ok());
    let (winner, other, next) = if left.is_ok() { (a, b, y) } else { (b, a, x) };
    let lease = left.or(right).unwrap();
    let sender = box_for(&db, winner);
    sender.finish(lease.id, lease.lease_epoch).await.unwrap();
    assert!(sender.finish(lease.id, lease.lease_epoch).await.is_err());
    queue.assign(next, 3, other).await.unwrap();
    let notices = db.peer_inbox(c, 8).await.unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, Kind::ChangeNotice);
    assert_eq!(notices[0].sender, winner);
    assert!(!notices[0].body.contains("src"));
    for target in [a, b, d, top] {
        assert!(db.peer_inbox(target, 1).await.unwrap().is_empty());
    }
}

// AC-SWM-4. Two independent owners race on the same journal. Both requests
// reach the queue before either writer can finish or release its lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_writers_are_exclusive_in_100_races_across_trees() {
    use std::sync::Arc;
    use tokio::sync::Barrier;
    use za_store::StoreError;

    let dir = unique_dir::unique_dir("za-store", "writer-races");
    let db = ProjectStore::open(&dir).unwrap();
    let left = run(&db, None, RunRole::Top).await;
    let right = run(&db, None, RunRole::Top).await;
    let owners = [left, right];
    let independent = run(&db, Some(left), RunRole::Worker).await;
    let queue = box_for(&db, left);
    let outside = draft(&db, independent, left, 1).await;
    queue
        .configure(
            outside,
            1,
            Constraints {
                writes: vec!["src2".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    queue.approve(outside, 2).await.unwrap();
    let control = queue.assign(outside, 3, independent).await.unwrap();
    let mut wins = [0; 2];
    for step in 1..=100 {
        // Keep the disjoint writer active even on slow disks. A heartbeat
        // must never reacquire an expired lease or change the epoch.
        if step % 10 == 0 {
            let active = box_for(&db, independent)
                .heartbeat(control.id, control.lease_epoch)
                .await
                .unwrap();
            assert_eq!(active.lease_epoch, control.lease_epoch);
        }
        let workers = [
            run(&db, Some(left), RunRole::Worker).await,
            run(&db, Some(right), RunRole::Worker).await,
        ];
        let pair = match step % 5 {
            0 => ["src/a.rs", "src/a.rs"],
            1 => ["SRC", "src/a.rs"],
            2 => ["src/МОДУЛЬ", "Src\\модуль\\a.rs"],
            3 => ["src/%_/b.rs", "src/%_"],
            _ => ["src/sub/f.rs", "src\\SUB\\F.rs"],
        };
        let mut jobs = Vec::new();
        let gate = Arc::new(Barrier::new(2));
        for i in [step as usize & 1, (step as usize & 1) ^ 1] {
            let id = draft(&db, workers[i], owners[i], step).await;
            let q = box_for(&db, owners[i]);
            let scoped = q
                .configure(
                    id,
                    1,
                    Constraints {
                        writes: vec![format!("independent/{i}"), pair[i].into()],
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let ready = q.approve(id, scoped.version).await.unwrap();
            let start = gate.clone();
            jobs.push(tokio::spawn(async move {
                start.wait().await;
                (i, ready, q.assign(id, ready.version, workers[i]).await)
            }));
        }
        let a = jobs.pop().unwrap().await.unwrap();
        let b = jobs.pop().unwrap().await.unwrap();
        let ((winner, _, lease), (loser, waiting, denial)) =
            if a.2.is_ok() { (a, b) } else { (b, a) };
        let lease = lease.unwrap();
        assert!(
            matches!(denial, Err(StoreError::Bus("область записи занята"))),
            "race {step}: {denial:?}"
        );
        wins[winner] += 1;
        let blocked = box_for(&db, owners[loser]);
        assert_eq!(blocked.work_item(waiting.id).await.unwrap(), waiting);
        assert!(
            blocked
                .assign(waiting.id, waiting.version, workers[loser])
                .await
                .is_err()
        );
        box_for(&db, workers[winner])
            .finish(lease.id, lease.lease_epoch)
            .await
            .unwrap();
        let retry = blocked
            .assign(waiting.id, waiting.version, workers[loser])
            .await
            .unwrap();
        box_for(&db, workers[loser])
            .finish(retry.id, retry.lease_epoch)
            .await
            .unwrap();
    }
    box_for(&db, independent)
        .finish(control.id, control.lease_epoch)
        .await
        .unwrap();
    assert_eq!(wins.iter().sum::<u32>(), 100);
    println!(
        "overlap races=100 simultaneous=0 left={} right={} retries=100 disjoint=1",
        wins[0], wins[1]
    );
}

#[tokio::test]
async fn review_counts_belong_to_the_accepted_finding_and_current_plan() {
    use serde_json::json;
    use za_protocol::{Actor, EventKind, NewEvent};
    use za_store::bus::ReviewEvidence;
    let dir = unique_dir::unique_dir("za-store", "review-evidence");
    let db = ProjectStore::open(&dir).unwrap();
    let parent = run(&db, None, RunRole::Top).await;
    let one = run(&db, Some(parent), RunRole::Worker).await;
    let two = run(&db, Some(parent), RunRole::Worker).await;
    let plan = |payload| NewEvent {
        run_id: parent,
        parent_seq: None,
        kind: EventKind::ReviewPlanned,
        actor: Actor::Runtime,
        payload,
        tainted: false,
    };
    db.append(plan(json!({"decision":{"recommended":2,"selected":2}})))
        .await
        .unwrap();
    let store = &db;
    let finding = |worker| async move {
        let sender = box_for(store, worker);
        sender
            .send(
                EffectKey::derive(worker, 1, 1),
                Address::Run(parent),
                Kind::Finding,
                r#"{"exact_read_lines":8,"text":"peer-only"}"#,
            )
            .await
            .unwrap()
    };
    let first = finding(one).await;
    let second = finding(two).await;
    let summary = || {
        let progress = za_store::progress::read(&dir, Some(parent), None, 1)
            .unwrap()
            .unwrap();
        let view = json!(progress);
        assert!(!view.to_string().contains("peer-only"));
        view["agents"][0]["review"]["evidence"].clone()
    };
    assert!(summary().is_null());
    let ok = ReviewEvidence {
        cited: 3,
        matched: 2,
    };
    let bad = ReviewEvidence {
        cited: 1,
        matched: 2,
    };
    assert!(db.accept_review(parent, first, bad).await.is_err());
    assert!(
        db.accept_review(
            parent,
            first,
            ReviewEvidence {
                cited: 9,
                matched: 1
            }
        )
        .await
        .is_err()
    );
    assert_eq!(db.peer_inbox(parent, 2).await.unwrap().len(), 2);
    let seq = db.accept_review(parent, first, ok).await.unwrap();
    let empty = ReviewEvidence {
        cited: 0,
        matched: 0,
    };
    assert_eq!(seq, db.accept_review(parent, first, empty).await.unwrap());
    assert_eq!(
        summary(),
        json!({"reports":1,"reports_with_matches":1,"cited":3,"matched":2})
    );
    db.accept_review(parent, second, empty).await.unwrap();
    assert_eq!(
        summary(),
        json!({"reports":2,"reports_with_matches":1,"cited":3,"matched":2})
    );
    // Временный журнал. При противоречии между событием и ссылкой
    // доставки прежняя статистика не должна оставаться достоверной.
    let conn = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    conn.execute(
        "UPDATE events SET payload=json_set(payload,'$.message',?2) WHERE seq=?1",
        rusqlite::params![
            i64::try_from(seq.0).unwrap(),
            i64::try_from(second.0).unwrap()
        ],
    )
    .unwrap();
    assert!(summary().is_null());
    conn.execute(
        "UPDATE events SET payload=json_set(payload,'$.message',?2) WHERE seq=?1",
        rusqlite::params![
            i64::try_from(seq.0).unwrap(),
            i64::try_from(first.0).unwrap()
        ],
    )
    .unwrap();
    assert_eq!(summary()["reports"], 2);
    db.append(plan(json!({"audit":true}))).await.unwrap();
    assert!(summary().is_null());
    db.append(plan(json!({"decision":{"recommended":1,"selected":1}})))
        .await
        .unwrap();
    assert!(summary().is_null());
}

#[tokio::test]
async fn restart_and_replay_preserve_address_order_and_receipt() {
    let dir = unique_dir::unique_dir("za-store", "bus");
    let (a, b, other, first, second) = {
        let db = ProjectStore::open(&dir).unwrap();
        let a = run(&db, None, RunRole::Top).await;
        let b = run(&db, Some(a), RunRole::Worker).await;
        let other = run(&db, None, RunRole::Top).await;
        let sender = box_for(&db, a);
        let key = EffectKey::derive(a, 1, 1);
        let first = sender
            .send(key.clone(), Address::Run(b), Kind::Finding, "private")
            .await
            .unwrap();
        let second = sender
            .send(
                EffectKey::derive(a, 1, 2),
                Address::Run(b),
                Kind::Question,
                "next",
            )
            .await
            .unwrap();
        assert!(
            sender
                .send(key.clone(), Address::Run(b), Kind::Status, "different")
                .await
                .is_err()
        );
        assert!(
            sender
                .send(
                    EffectKey::derive(a, 2, 1),
                    Address::Run(other),
                    Kind::Status,
                    "x"
                )
                .await
                .is_err()
        );
        assert!(box_for(&db, other).ack(first).await.is_err());
        let pending = box_for(&db, b).inbox(1).await.unwrap();
        assert_eq!(pending[0].seq, first);
        assert_eq!(pending[0].body, "[masked]");
        assert!(pending[0].tainted);
        (a, b, other, first, second)
    };
    {
        let db = ProjectStore::open(&dir).unwrap();
        let listener = box_for(&db, b);
        assert_eq!(
            box_for(&db, a)
                .send(
                    EffectKey::derive(a, 1, 1),
                    Address::Run(b),
                    Kind::Finding,
                    "private"
                )
                .await
                .unwrap(),
            first
        );
        let got = listener.wait_events(Duration::ZERO).await.unwrap();
        assert_eq!(
            got.iter().map(|m| m.seq).collect::<Vec<_>>(),
            [first, second]
        );
        let ack = listener.ack(first).await.unwrap();
        assert_eq!(listener.ack(first).await.unwrap(), ack);
        assert!(box_for(&db, other).inbox(1).await.unwrap().is_empty());
        let report = za_store::progress::read(&dir, Some(a), None, 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            report
                .recent
                .iter()
                .filter(|e| e.kind == "bus.accepted")
                .count(),
            1
        );
        assert!(!serde_json::to_string(&report).unwrap().contains("[masked]"));
    }
    let db = ProjectStore::open(&dir).unwrap();
    let got = box_for(&db, b).inbox(5).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].seq, second);
}

#[tokio::test]
async fn subscribed_only_and_wait_during_publish() {
    let dir = unique_dir::unique_dir("za-store", "topics");
    let db = ProjectStore::open(&dir).unwrap();
    let a = run(&db, None, RunRole::Top).await;
    let b = run(&db, Some(a), RunRole::Worker).await;
    let c = run(&db, Some(a), RunRole::Worker).await;
    let d = run(&db, None, RunRole::Top).await;
    let target = box_for(&db, b);
    let publisher = box_for(&db, a);
    for id in [b, d] {
        box_for(&db, id)
            .subscribe("contract".into(), true)
            .await
            .unwrap();
    }
    assert!(target.subscribe("*".into(), true).await.is_err());
    let publish = async {
        tokio::time::sleep(Duration::from_millis(15)).await;
        publisher
            .send(
                EffectKey::derive(a, 2, 1),
                Address::Topic("contract".into()),
                Kind::ChangeNotice,
                "updated",
            )
            .await
            .unwrap()
    };
    let (items, seq) = tokio::join!(target.wait_events(Duration::from_secs(3)), publish);
    assert_eq!(items.unwrap()[0].seq, seq);
    target.subscribe("contract".into(), false).await.unwrap();
    box_for(&db, c)
        .subscribe("contract".into(), true)
        .await
        .unwrap();
    assert_eq!(
        publisher
            .send(
                EffectKey::derive(a, 2, 1),
                Address::Topic("contract".into()),
                Kind::ChangeNotice,
                "updated"
            )
            .await
            .unwrap(),
        seq
    );
    for id in [a, c, d] {
        assert!(box_for(&db, id).inbox(5).await.unwrap().is_empty());
    }
    assert_eq!(target.inbox(5).await.unwrap().len(), 1);
    target.ack(seq).await.unwrap();
    assert!(
        target
            .wait_events(Duration::from_millis(10))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn draft_cas_and_lease_fencing() {
    let dir = unique_dir::unique_dir("za-store", "work");
    let db = ProjectStore::open(&dir).unwrap();
    let top = run(&db, None, RunRole::Top).await;
    let orch = run(&db, Some(top), RunRole::Orchestrator).await;
    let a = run(&db, Some(orch), RunRole::Worker).await;
    let b = run(&db, Some(orch), RunRole::Worker).await;
    let queue = box_for(&db, orch);
    let id = box_for(&db, a)
        .send(
            EffectKey::derive(a, 1, 1),
            Address::Run(orch),
            Kind::WorkItem,
            "set state ready",
        )
        .await
        .unwrap();
    assert_eq!(queue.work_item(id).await.unwrap().state, WorkState::Draft);
    assert!(box_for(&db, a).approve(id, 1).await.is_err());
    assert!(box_for(&db, top).approve(id, 1).await.is_err());
    assert!(queue.assign(id, 1, b).await.is_err());
    let ready = queue.approve(id, 1).await.unwrap();
    assert_eq!(ready.state, WorkState::Ready);
    let (left, right) = tokio::join!(
        queue.assign(id, ready.version, a),
        queue.assign(id, ready.version, b)
    );
    assert_ne!(left.is_ok(), right.is_ok());
    let running = left.or(right).unwrap();
    let old = running.worker.unwrap();
    let new = if old == b { a } else { b };
    let epoch = running.lease_epoch;
    box_for(&db, old).heartbeat(id, epoch).await.unwrap();
    assert!(queue.assign(id, running.version, new).await.is_err());
    assert!(box_for(&db, new).finish(id, epoch).await.is_err());
    drop(queue);
    drop(db);
    rusqlite::Connection::open(dir.join("journal.db"))
        .unwrap()
        .execute("UPDATE work_items SET lease_expires=0", [])
        .unwrap();
    let db = ProjectStore::open(&dir).unwrap();
    assert!(box_for(&db, old).heartbeat(id, epoch).await.is_err());
    let work = box_for(&db, orch)
        .assign(id, running.version, new)
        .await
        .unwrap();
    assert_eq!(work.lease_epoch, epoch + 1);
    assert!(box_for(&db, old).finish(id, epoch).await.is_err());
    assert!(box_for(&db, new).finish(id, epoch).await.is_err());
    assert_eq!(
        box_for(&db, new)
            .finish(id, work.lease_epoch)
            .await
            .unwrap()
            .state,
        WorkState::Done
    );
    assert!(
        box_for(&db, new)
            .finish(id, work.lease_epoch)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn bounds_and_idempotence_before_rate_limit() {
    let dir = unique_dir::unique_dir("za-store", "bus-rate");
    let db = ProjectStore::open(&dir).unwrap();
    let a = run(&db, None, RunRole::Top).await;
    let b = run(&db, Some(a), RunRole::Worker).await;
    let sender = box_for(&db, a);
    let send = |i| {
        sender.send(
            EffectKey::derive(a, i, 1),
            Address::Run(b),
            Kind::Artifact,
            "ref",
        )
    };
    assert!(
        sender
            .send(
                EffectKey::derive(a, 0, 1),
                Address::Run(b),
                Kind::Artifact,
                &"a".repeat(8193)
            )
            .await
            .is_err()
    );
    for i in 1..=32 {
        send(i).await.unwrap();
    }
    assert!(send(33).await.is_err());
    send(1).await.unwrap();
    assert_eq!(box_for(&db, b).inbox(100).await.unwrap().len(), 32);
    assert_eq!(db.read_after(Seq(0), 100).await.unwrap().len(), 34);
}
