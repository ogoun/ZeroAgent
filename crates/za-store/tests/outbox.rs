use za_store::ProjectStore;
#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

#[tokio::test]
async fn old_question_is_bound_to_the_delivered_request_and_scope() {
    use serde_json::json;
    use za_protocol::{Actor, EventKind, NewEvent, RunId, RunRole};

    let dir = unique_dir::unique_dir("za-store", "question-scope");
    let db = ProjectStore::open(&dir).unwrap();
    let (run, parallel) = (RunId::new(), RunId::new());
    for id in [run, parallel] {
        db.create_run(za_store::NewRun {
            id,
            parent_id: None,
            role: RunRole::Top,
            project_id: "proj".into(),
            model_profile: None,
        })
        .await
        .unwrap();
    }
    let event = |run_id, kind, payload| NewEvent {
        run_id,
        parent_seq: None,
        actor: Actor::Runtime,
        kind,
        payload,
        tainted: false,
    };
    let question = |run_id, kind: &str, question: &str| {
        event(
            run_id,
            EventKind::InterruptOpened,
            json!({"kind":kind,"payload":{"question":question}}),
        )
    };
    db.append(event(run, EventKind::ModelRequest, json!({})))
        .await
        .unwrap();
    let req = db
        .latest_event(run, EventKind::ModelRequest)
        .await
        .unwrap()
        .unwrap();
    let payload =
        serde_json::to_vec(&(run, json!({"seq":req.seq.0,"calls":[{"name":"ask_user"}]}))).unwrap();
    let row = db
        .outbox_put(
            "history:a".into(),
            format!("history:{}", req.id.0.simple()),
            payload.clone(),
        )
        .await
        .unwrap();
    db.append(question(run, "approval", "Permission"))
        .await
        .unwrap();
    db.append(question(parallel, "input", "Parallel task"))
        .await
        .unwrap();
    db.append(question(run, "input", "Original question"))
        .await
        .unwrap();
    db.append(event(run, EventKind::ModelRequest, json!({})))
        .await
        .unwrap();
    db.append(question(run, "input", "Next question"))
        .await
        .unwrap();
    assert!(
        db.delivered_questions("history:a".into())
            .await
            .unwrap()
            .is_empty()
    );
    db.outbox_mark(row.id, "sent", None, None).await.unwrap();
    assert!(
        db.delivered_questions("history:b".into())
            .await
            .unwrap()
            .is_empty()
    );
    let next = db
        .latest_event(run, EventKind::ModelRequest)
        .await
        .unwrap()
        .unwrap();
    let ordinary = serde_json::to_vec(&(
        run,
        json!({"seq":next.seq.0,"prompt":"Excluded until Monday","calls":[]}),
    ))
    .unwrap();
    let msg = db
        .outbox_put(
            "history:a".into(),
            format!("history:{}", next.id.0.simple()),
            ordinary.clone(),
        )
        .await
        .unwrap();
    db.outbox_mark(msg.id, "sent", None, None).await.unwrap();
    assert_eq!(
        db.delivered_questions("history:a".into()).await.unwrap(),
        vec![
            (ordinary, String::new()),
            (payload, "Original question".to_string())
        ]
    );
}

#[tokio::test]
async fn backlog_counts_only_pending_and_never_discards_old_entries() {
    let dir = unique_dir::unique_dir("za-store", "outbox-warning");
    let db = ProjectStore::open(&dir).unwrap();
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    c.execute_batch(
        "INSERT INTO memory_outbox(scope,idem_key,request,state,created_at)
         VALUES ('a','old',x'00','pending',datetime('now','-30 days')),
                ('b','new',x'00','pending',datetime('now','-29 days')),
                ('b','fail',x'00','failed',datetime('now','-31 days')),
                ('a','sent',x'00','sent',datetime('now','-31 days')),
                ('a','drop',x'00','dropped',datetime('now','-31 days'));",
    )
    .unwrap();
    let stats = db.outbox_stats().await.unwrap();
    assert_eq!((stats.pending, stats.failed, stats.overdue), (2, 1, 1));
    assert!(stats.warn);
    assert!(!stats.high_volume());
    assert_eq!(db.outbox_list().await.unwrap().len(), 3);
    let first = db.outbox_page(0, 1).await.unwrap();
    assert_eq!(first.len(), 1);
    let cursor = first[0].id;
    assert!(db.outbox_page(cursor, 0).await.unwrap().is_empty());
    c.execute_batch(
        "UPDATE memory_outbox SET state='sent' WHERE idem_key='old';
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<9998)
         INSERT INTO memory_outbox(scope,idem_key,request) SELECT 'a','k'||i,x'00' FROM n;",
    )
    .unwrap();
    let next = db.outbox_page(cursor, 25).await.unwrap();
    assert_eq!(next.len(), 25);
    assert_eq!((next[0].id, next[1].state.as_str()), (cursor + 1, "failed"));
    assert!(next.windows(2).all(|p| p[0].id < p[1].id));
    let stats = db.outbox_stats().await.unwrap();
    assert_eq!((stats.pending, stats.overdue), (9999, 0));
    assert!(!stats.warn);
    db.outbox_put("a".into(), "limit".into(), vec![1])
        .await
        .unwrap();
    let stats = db.outbox_stats().await.unwrap();
    assert!(stats.warn && stats.high_volume());
    assert_eq!(stats.pending, 10_000);
}

#[tokio::test]
async fn v3_upgrade_crash_replay_order_and_terminal_states() {
    let dir = unique_dir::unique_dir("za-store", "outbox");
    {
        let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
        c.execute_batch(include_str!("../migrations/0001_init.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0002_usage.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0003_audit.sql"))
            .unwrap();
        c.execute_batch(
            "PRAGMA user_version=3; INSERT INTO audit(seq,prev_hash,hash) VALUES (1,'a','b')",
        )
        .unwrap();
    }
    // A diagnostic on an old journal must not run a migration.
    {
        let db = ProjectStore::open_read_only(&dir).unwrap();
        assert_eq!(db.outbox_stats().await.unwrap().pending, 0);
    }
    let db = ProjectStore::open(&dir).unwrap();
    let put = |s: &ProjectStore, k: &str| {
        let s = s.clone();
        let key = k.to_owned();
        async move { s.outbox_put("a".into(), key, vec![42]).await.unwrap().id }
    };
    let id = put(&db, "x").await;
    assert!(
        db.outbox_put("b".into(), "x".into(), vec![42])
            .await
            .is_err()
    );
    assert!(
        db.outbox_put("a".into(), "x".into(), vec![43])
            .await
            .is_err()
    );
    drop(db);
    let db = ProjectStore::open(&dir).unwrap();
    assert_eq!(put(&db, "x").await, id);
    let second = put(&db, "y").await;
    assert!(second > id);
    assert_eq!(db.outbox_stats().await.unwrap().pending, 2);
    assert!(db.outbox_first("b".into()).await.unwrap().is_none());
    assert_eq!(db.outbox_first("a".into()).await.unwrap().unwrap().id, id);
    db.outbox_mark(id, "sent", None, Some(vec![7]))
        .await
        .unwrap();
    assert!(!db.outbox_mark(id, "dropped", None, None).await.unwrap());
    assert_eq!(
        db.outbox_first("a".into()).await.unwrap().unwrap().id,
        second
    );
    db.outbox_mark(second, "failed", Some("invalid".into()), None)
        .await
        .unwrap();
    assert_eq!(db.outbox_list().await.unwrap()[0].attempts, 1);
    assert_eq!(db.outbox_stats().await.unwrap().failed, 1);
    assert!(db.outbox_mark(second, "dropped", None, None).await.unwrap());
    assert!(db.outbox_list().await.unwrap().is_empty());
    let c = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    assert_eq!(
        c.query_row("SELECT count(*) FROM audit", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
