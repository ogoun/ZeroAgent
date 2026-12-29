#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

use serde_json::json;
use za_protocol::{Actor, EventKind, NewEvent, RunId, RunRole, Seq};
use za_store::{
    NewRun, ProjectStore, StoreError, UsageRow,
    progress::{cost, read},
};

async fn run(store: &ProjectStore, parent_id: Option<RunId>) -> RunId {
    let id = RunId::new();
    store
        .create_run(NewRun {
            id,
            project_id: "p".into(),
            parent_id,
            role: if parent_id.is_some() {
                RunRole::Worker
            } else {
                RunRole::Top
            },
            model_profile: None,
        })
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn project_needs_a_reply_only_for_paused_resumable_open_human_requests() {
    use za_protocol::RunStatus;
    let dir = unique_dir::unique_dir("za-store", "project-reply");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let attention = || {
        za_store::progress::project_status(&dir)
            .unwrap()
            .unwrap()
            .attention
    };
    db.set_status(root, RunStatus::Running, 0).await.unwrap();
    db.open_interrupt("timer", root, "timer", json!({}))
        .await
        .unwrap();
    db.open_interrupt("choice", root, "input", json!({"question":"private"}))
        .await
        .unwrap();
    assert_eq!(attention(), None);
    db.set_status(root, RunStatus::Paused, 1).await.unwrap();
    assert_eq!(attention(), None);
    db.save_snapshot(root, Seq(1), json!({"task":"private"}))
        .await
        .unwrap();
    assert_eq!(attention(), Some("input"));
    db.resolve_interrupt_as("choice", json!({}), Actor::User)
        .await
        .unwrap();
    assert_eq!(attention(), None);
    for kind in ["approval", "trust", "unknown_outcome"] {
        db.open_interrupt(kind, root, kind, json!({}))
            .await
            .unwrap();
        assert_eq!(attention(), Some(kind));
        db.resolve_interrupt_as(kind, json!({}), Actor::User)
            .await
            .unwrap();
        assert_eq!(attention(), None);
    }
    db.open_interrupt("old", root, "approval", json!({}))
        .await
        .unwrap();
    assert_eq!(attention(), Some("approval"));
    let newer = run(&db, None).await;
    db.set_status(newer, RunStatus::Running, 0).await.unwrap();
    assert_eq!(attention(), None);
    db.set_status(newer, RunStatus::Done, 1).await.unwrap();
    assert_eq!(attention(), None);
    assert_eq!(db.paused_runs().await.unwrap(), vec![root]);
}

#[tokio::test]
async fn adjacent_schema_reports_check_shape_in_the_same_snapshot() {
    use za_store::{backup::schema_plan, progress::page};
    let dir = unique_dir::unique_dir("za-store", "next-schema");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let worker = run(&db, Some(root)).await;
    let path = dir.join("journal.db");
    let next = schema_plan(&dir).unwrap().supported + 1;
    drop(db);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE events ADD COLUMN optional_info TEXT")
        .unwrap();
    conn.pragma_update(None, "user_version", next).unwrap();
    let report = || read(&dir, Some(root), None, 10);
    assert!(schema_plan(&dir).unwrap().next_schema_reports);
    assert_eq!(report().unwrap().unwrap().agents[1].id, worker);
    assert_eq!(cost(&dir, None).unwrap().unwrap().root, root);
    assert_eq!(page(&dir, None).unwrap().items.len(), 2);
    assert!(matches!(
        ProjectStore::open_read_only(&dir),
        Err(StoreError::SchemaTooNew { .. })
    ));
    assert!(matches!(
        ProjectStore::open(&dir),
        Err(StoreError::SchemaTooNew { .. })
    ));
    conn.pragma_update(None, "user_version", next + 1).unwrap();
    assert!(!schema_plan(&dir).unwrap().next_schema_reports);
    assert!(matches!(report(), Err(StoreError::SchemaTooNew { .. })));
    conn.pragma_update(None, "user_version", next).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE; ALTER TABLE events RENAME COLUMN payload TO body")
        .unwrap();
    assert!(schema_plan(&dir).unwrap().next_schema_reports);
    assert!(report().is_ok());
    conn.execute_batch("COMMIT").unwrap();
    assert!(!schema_plan(&dir).unwrap().next_schema_reports);
    assert!(matches!(report(), Err(StoreError::SchemaTooNew { .. })));
    assert!(matches!(
        page(&dir, None),
        Err(StoreError::SchemaTooNew { .. })
    ));
    assert!(matches!(
        cost(&dir, None),
        Err(StoreError::SchemaTooNew { .. })
    ));
}

#[tokio::test]
async fn journal_pages_do_not_drift_or_read_payloads() {
    let dir = unique_dir::unique_dir("za-store", "journal-page");
    let db = ProjectStore::open(&dir).unwrap();
    let page = |before| za_store::progress::page(&dir, before).unwrap();
    assert!(page(None).items.is_empty());
    let id = run(&db, None).await;
    let append = |n| {
        (0..n)
            .map(|_| NewEvent {
                run_id: id,
                parent_seq: None,
                actor: Actor::Runtime,
                kind: EventKind::Unknown("untrusted-kind".into()),
                payload: json!({"text":"private-text"}),
                tainted: true,
            })
            .collect()
    };
    db.append_batch(append(100)).await.unwrap();
    let window = page(None);
    assert_eq!(window.items.len(), 100);
    assert_eq!(window.items[0].seq, 2);
    assert_eq!(window.items[99].seq, 101);
    assert_eq!(window.before, Some(2));
    assert!(
        window
            .items
            .iter()
            .all(|e| e.kind == "unknown" && e.agent == id)
    );
    let display = serde_json::to_string(&window.items).unwrap();
    assert!(!display.contains("private") && !display.contains("untrusted"));
    db.append_batch(append(3)).await.unwrap();
    let first = page(window.before);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].seq, 1);
    assert_eq!(first.items[0].kind, "run.created");
    assert_eq!(first.before, None);
    assert!(page(Some(1)).items.is_empty());
}

#[tokio::test]
async fn live_tool_ignores_intermediate_events_and_stops_at_finish_or_pause() {
    let dir = unique_dir::unique_dir("za-store", "active-tool");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    db.set_status(root, za_protocol::RunStatus::Running, 0)
        .await
        .unwrap();
    for (kind, actor, name, current) in [
        (EventKind::ToolStarted, Actor::Runtime, "bash", Some("bash")),
        (
            EventKind::MemoryTool,
            Actor::Runtime,
            "hidden",
            Some("bash"),
        ),
        (EventKind::ToolFinished, Actor::Tool, "bash", None),
        (
            EventKind::ToolStarted,
            Actor::Runtime,
            "local_analyze",
            Some("local_analyze"),
        ),
        (EventKind::ToolFinished, Actor::Tool, "local_analyze", None),
        (EventKind::ToolStarted, Actor::Runtime, "hidden", None),
        (EventKind::ToolStarted, Actor::User, "read", None),
        (
            EventKind::ToolStarted,
            Actor::Runtime,
            "web_fetch",
            Some("web_fetch"),
        ),
        (EventKind::TurnStarted, Actor::Runtime, "hidden", None),
        (EventKind::ToolStarted, Actor::Runtime, "edit", Some("edit")),
    ] {
        db.append(NewEvent {
            run_id: root,
            parent_seq: None,
            actor,
            kind,
            tainted: false,
            payload: json!({"name":name, "arguments":"hidden"}),
        })
        .await
        .unwrap();
        let report = db.live_tree(root).await.unwrap();
        assert_eq!(report.agents[0].tool.as_deref(), current);
        assert!(!serde_json::to_string(&report).unwrap().contains("hidden"));
    }
    db.set_status(root, za_protocol::RunStatus::Pausing, 1)
        .await
        .unwrap();
    assert!(db.live_tree(root).await.unwrap().agents[0].tool.is_none());
}

#[tokio::test]
async fn last_request_uses_current_context_and_only_registered_labels() {
    let dir = unique_dir::unique_dir("za-store", "live-context");
    let db = ProjectStore::open(&dir).unwrap();
    let id = run(&db, None).await;
    db.set_status(id, za_protocol::RunStatus::Running, 0)
        .await
        .unwrap();
    let labels = || {
        std::collections::BTreeMap::from([
            ("hidden-first".to_string(), "Alpha".to_string()),
            ("hidden-next".to_string(), "Beta".to_string()),
        ])
    };
    for (endpoint, ctx, actor, tainted, name, tokens) in [
        (
            "hidden-first",
            json!({"estimate":75,"window":100}),
            Actor::Runtime,
            false,
            Some("Alpha"),
            Some(75),
        ),
        (
            "hidden-next",
            json!({"estimate":7,"window":200}),
            Actor::Runtime,
            false,
            Some("Beta"),
            Some(7),
        ),
        (
            "hidden-next",
            json!(null),
            Actor::Runtime,
            false,
            Some("Beta"),
            None,
        ),
        (
            "hidden-unknown",
            json!({"estimate":7,"window":0}),
            Actor::Runtime,
            false,
            None,
            None,
        ),
        (
            "hidden-first",
            json!({"estimate":7,"window":200}),
            Actor::User,
            false,
            None,
            None,
        ),
        (
            "hidden-next",
            json!({"estimate":7,"window":200}),
            Actor::Runtime,
            true,
            None,
            None,
        ),
    ] {
        db.append(NewEvent {
            run_id: id,
            parent_seq: None,
            actor,
            kind: EventKind::ModelRequest,
            tainted,
            payload: json!({"endpoint":endpoint,"context":ctx,"prompt":"hidden-input"}),
        })
        .await
        .unwrap();
        let tree = db.live_tree_named(id, labels()).await.unwrap();
        let row = &tree.agents[0];
        assert!(row.quiet_ms.is_some());
        assert_eq!(row.model.as_deref(), name);
        assert_eq!(row.context.as_ref().map(|m| m.estimate), tokens);
        assert!(!serde_json::to_string(&tree).unwrap().contains("hidden-"));
        let report = read(&dir, Some(id), None, 1).unwrap().unwrap();
        assert_eq!(
            report.agents[0].context.as_ref().map(|m| m.estimate),
            tokens
        );
    }
}

#[tokio::test]
async fn live_tree_reports_truncation_and_preserves_parentage() {
    let dir = unique_dir::unique_dir("za-store", "live-tree");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let parent = run(&db, Some(root)).await;
    for _ in 0..30 {
        run(&db, Some(parent)).await;
    }
    let report = db.live_tree(root).await.unwrap();
    assert_eq!(report.agents.len(), 32);
    assert!(!report.more);
    assert_eq!(report.agents[2].parent, Some(parent));
    run(&db, Some(root)).await;
    let report = db.live_tree(root).await.unwrap();
    assert_eq!(report.agents.len(), 32);
    assert!(report.more);
}

#[tokio::test]
async fn snapshot_during_write_filters_tree_and_payloads() {
    let dir = unique_dir::unique_dir("za-store", "progress");
    let db = ProjectStore::open(&dir).unwrap();
    assert!(read(&dir, None, None, 10).unwrap().is_none());
    assert!(cost(&dir, None).unwrap().is_none());
    let root = run(&db, None).await;
    let child = run(&db, Some(root)).await;
    let unrelated = run(&db, None).await;
    for (id, price) in [(root, Some(0.5)), (child, None), (unrelated, Some(1.0))] {
        db.record_usage(
            id,
            UsageRow {
                model: "private".into(),
                input: 10,
                cached: 5,
                output: 4,
                reasoning: 2,
                gpu_ms: Some(9),
                cost_usd: price,
            },
            json!({}),
        )
        .await
        .unwrap();
    }
    for (id, kind, payload) in [
        (root, EventKind::ModelRequest, json!({"prompt":"private"})),
        (
            child,
            EventKind::ToolStarted,
            json!({"name":"edit","arguments":"private"}),
        ),
        (
            root,
            EventKind::ToolStarted,
            json!({"name":"private\u{1b}"}),
        ),
        (
            child,
            EventKind::MemoryTool,
            json!({"outcome":"queued","text":"private"}),
        ),
    ] {
        db.append(NewEvent {
            run_id: id,
            parent_seq: None,
            actor: Actor::Runtime,
            kind,
            tainted: true,
            payload,
        })
        .await
        .unwrap();
    }
    let before = db.read_after(Seq(0), 100).await.unwrap().len();
    let live = db.live_tree(root).await.unwrap();
    assert_eq!(live.root, root);
    assert_eq!(live.agents.len(), 2);
    assert!(!live.more);
    assert_eq!(live.agents[1].parent, Some(root));
    assert_eq!(live.agents[1].usage.input, 10);
    assert_eq!(live.agents[1].usage.metered, 1);
    assert_eq!(live.agents[1].gpu_measured, 1);
    assert_eq!(live.agents[0].priced + live.agents[1].priced, 1);
    assert_eq!(live.agents[1].quiet_ms, None);
    assert_eq!(live.agents[0].last.as_ref().unwrap().detail, None);
    let body = serde_json::to_string(&live).unwrap();
    for rejected in ["private", &unrelated.to_string()] {
        assert!(!body.contains(rejected));
    }
    assert!(db.live_tree(child).await.is_err());
    let bill = cost(&dir, Some(child)).unwrap().unwrap();
    assert_eq!(bill.root, root);
    assert_eq!(bill.agents.len(), 2);
    assert_eq!(bill.totals.known_usd, Some(0.5));
    assert_eq!(bill.totals.unpriced, 1);
    assert_eq!(bill.totals.fresh, 10);
    assert_eq!(bill.totals.cached, 10);
    assert_eq!(bill.totals.output, 8);
    assert_eq!(bill.agents[1].cost.known_usd, None);
    let encoded = serde_json::to_string(&bill).unwrap();
    for rejected in [
        "edit",
        "private",
        "queued",
        "memory.tool",
        &unrelated.to_string(),
    ] {
        assert!(!encoded.contains(rejected));
    }
    assert_eq!(cost(&dir, None).unwrap().unwrap().last_seq, bill.last_seq);
    assert!(matches!(
        cost(&dir, Some(RunId::new())),
        Err(StoreError::UnknownRun(_))
    ));
    let report = read(&dir, None, None, 100).unwrap().unwrap();
    assert_eq!(report.root, root);
    assert_eq!(report.agents.len(), 2);
    assert_eq!(report.agents[1].parent, Some(root));
    assert_eq!(report.totals.usage.input, 20);
    assert_eq!(report.totals.usage.metered, 2);
    assert_eq!(report.totals.usage.cost_usd, 0.5);
    assert_eq!(report.totals.unpriced_calls, 1);
    assert_eq!(report.totals.requests, 1);
    assert_eq!(report.totals.tools_started, 2);
    assert!(report.recent.windows(2).all(|w| w[0].seq < w[1].seq));
    let encoded = serde_json::to_string(&report).unwrap();
    assert!(!encoded.contains("private") && !encoded.contains(&unrelated.to_string()));
    let focused = read(&dir, None, Some(child), 2).unwrap().unwrap();
    assert_eq!(focused.totals.usage, report.totals.usage);
    assert_eq!(focused.recent.len(), 2);
    assert!(focused.recent.iter().all(|e| e.agent == child));
    assert_eq!(focused.recent[0].detail.as_deref(), Some("edit"));
    assert_eq!(focused.recent[1].detail.as_deref(), Some("queued"));
    assert!(matches!(
        read(&dir, Some(root), Some(unrelated), 2),
        Err(StoreError::UnknownRun(_))
    ));
    assert_eq!(
        read(&dir, Some(child), None, 1).unwrap().unwrap().root,
        root
    );
    assert_eq!(before, db.read_after(Seq(0), 100).await.unwrap().len());
}

#[test]
fn missing_store_is_not_created() {
    let dir = unique_dir::unique_dir("za-store", "progress-missing");
    assert!(read(&dir, None, None, 12).is_err());
    assert!(cost(&dir, None).is_err());
    assert!(!dir.join("journal.db").exists());
}

#[tokio::test]
async fn important_counts_actions_across_only_one_tree_without_exporting_text() {
    use za_protocol::EventKind::*;
    let dir = unique_dir::unique_dir("za-store", "important");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let other = run(&db, None).await;
    let worker = run(&db, Some(root)).await;
    for (run_id, actor, kind, payload) in [
        (
            worker,
            Actor::Tool,
            ToolFinished,
            json!({"name":"multi_edit","is_error":false}),
        ),
        (
            worker,
            Actor::Runtime,
            ToolStarted,
            json!({"name":"bash","arguments":{"cmd":"private-action"}}),
        ),
        (
            worker,
            Actor::Tool,
            ToolFinished,
            json!({"name":"bash","is_error":false,"command_ok":false}),
        ),
        (
            worker,
            Actor::Tool,
            ToolFinished,
            json!({"name":"write","is_error":true}),
        ),
        (
            other,
            Actor::Tool,
            ToolFinished,
            json!({"name":"edit","is_error":false}),
        ),
        (
            root,
            Actor::User,
            InterruptResolved,
            json!({"response":{"approved":true,"note":"private-action"}}),
        ),
        (
            root,
            Actor::User,
            InterruptResolved,
            json!({"response":{"approved":false}}),
        ),
        (root, Actor::Runtime, BudgetExceeded, json!({})),
        (
            root,
            Actor::Runtime,
            GrantAdded,
            json!({"path":"private-action"}),
        ),
        (root, Actor::Runtime, CheckpointCreated, json!({})),
        (root, Actor::Runtime, WebRequest, json!({})),
        (
            worker,
            Actor::Tool,
            MemoryWrite,
            json!({"outcome":"written"}),
        ),
        (root, Actor::Runtime, BoundaryOutside, json!({})),
        (worker, Actor::Runtime, ModelRequest, json!({})),
    ] {
        db.append(NewEvent {
            run_id,
            parent_seq: None,
            actor,
            kind,
            payload,
            tainted: false,
        })
        .await
        .unwrap();
    }
    let report = za_store::progress::important(&dir, worker)
        .unwrap()
        .unwrap();
    assert_eq!(report.cost.requests, 1);
    assert_eq!(report.cost.known_usd, None);
    let row = json!(report);
    assert_eq!(row["incomplete"], false);
    assert_eq!(row["errors"], 2);
    assert!(!row.to_string().contains("private-action"));
    for name in [
        "edits",
        "commands",
        "grants",
        "approvals",
        "limits",
        "checkpoints",
        "web",
        "writes",
        "outside",
    ] {
        assert_eq!(row[name], 1, "{name}");
    }
}

#[tokio::test]
async fn cost_reopens_read_only_and_versions_only_its_tree() {
    let dir = unique_dir::unique_dir("za-store", "cost");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let bill = || cost(&dir, Some(root)).unwrap().unwrap();
    let start = bill().last_seq;
    let _other = run(&db, None).await;
    assert_eq!(bill().last_seq, start);
    let worker = run(&db, Some(root)).await;
    for _ in 0..2 {
        db.append(NewEvent {
            run_id: worker,
            parent_seq: None,
            actor: Actor::Runtime,
            kind: EventKind::ModelRequest,
            tainted: true,
            payload: json!({"operation":"override","cost_eq":42}),
        })
        .await
        .unwrap();
    }
    let row = UsageRow {
        model: "local".into(),
        input: 10,
        cached: 8,
        output: 4,
        reasoning: 1,
        gpu_ms: None,
        cost_usd: Some(0.0),
    };
    db.record_usage(worker, row, json!({"price": 42}))
        .await
        .unwrap();
    let snapshot = bill();
    assert!(snapshot.last_seq > start);
    assert_eq!(snapshot.totals.known_usd, Some(0.0));
    assert_eq!(snapshot.totals.requests, 2);
    assert_eq!(snapshot.totals.metered, 1);
    assert_eq!(snapshot.totals.fresh, 2);
    drop(db);
    let path = dir.join("journal.db");
    let original = std::fs::read(&path).unwrap();
    assert_eq!(bill().last_seq, snapshot.last_seq);
    assert_eq!(original, std::fs::read(&path).unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 9999).unwrap();
    drop(conn);
    assert!(matches!(
        cost(&dir, None),
        Err(StoreError::SchemaTooNew { .. })
    ));
    std::fs::rename(&path, dir.join("unavailable.db")).unwrap();
    assert!(cost(&dir, Some(root)).is_err());
    assert!(!path.exists());
}

#[tokio::test]
async fn task_activity_is_limited_to_the_run_tree_and_uses_actual_attempts() {
    let dir = unique_dir::unique_dir("za-store", "activity");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let worker = run(&db, Some(root)).await;
    let other = run(&db, None).await;
    for (run_id, kind, actor, payload) in [
        (
            worker,
            EventKind::ToolStarted,
            Actor::Runtime,
            json!({"name":"ask_user","arguments":"private"}),
        ),
        (
            root,
            EventKind::ToolFinished,
            Actor::Tool,
            json!({"is_error":true}),
        ),
        (
            root,
            EventKind::ModelRequest,
            Actor::Runtime,
            json!({"turn_attempt":0}),
        ),
        (
            worker,
            EventKind::ModelRequest,
            Actor::Runtime,
            json!({"turn_attempt":2}),
        ),
        (
            other,
            EventKind::ToolStarted,
            Actor::Runtime,
            json!({"name":"ask_user"}),
        ),
    ] {
        db.append(NewEvent {
            run_id,
            parent_seq: None,
            actor,
            kind,
            tainted: false,
            payload,
        })
        .await
        .unwrap();
    }
    let detail = za_store::progress::cost_with_memory(&dir, Some(worker))
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(detail.activity).unwrap(),
        json!({"questions":1,"tools":1,"errors":1,"retries":1})
    );
    assert!(cost(&dir, Some(root)).unwrap().unwrap().activity.is_none());
}

#[tokio::test]
async fn model_time_counts_only_unique_matching_usage_in_the_selected_tree() {
    let dir = unique_dir::unique_dir("za-store", "model-time");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let worker = run(&db, Some(root)).await;
    let unrelated = run(&db, None).await;
    let row = UsageRow {
        model: "private-profile".into(),
        input: 10,
        cached: 8,
        output: 4,
        reasoning: 1,
        gpu_ms: None,
        cost_usd: None,
    };
    let sample = json!({"endpoint":row.model, "duration_ms":42, "ttft_ms":7,
        "usage":{"input":10,"cached":8,"output":4,"reasoning":1}});
    db.record_usage(unrelated, row.clone(), sample.clone())
        .await
        .unwrap();
    db.record_usage(root, row.clone(), sample.clone())
        .await
        .unwrap();
    let mut compact = sample.clone();
    compact["kind"] = json!("compact");
    compact["ttft_ms"] = json!(null);
    compact["duration_ms"] = json!(15);
    db.record_usage(worker, row.clone(), compact).await.unwrap();
    for (field, value) in [
        ("duration_ms", json!(-1)),
        ("ttft_ms", json!(43)),
        ("endpoint", json!("other")),
        ("kind", json!("other")),
    ] {
        let mut bad = sample.clone();
        bad[field] = value;
        db.record_usage(worker, row.clone(), bad).await.unwrap();
    }
    let mut changed = sample.clone();
    changed["usage"]["cached"] = json!(2);
    db.record_usage(worker, row.clone(), changed).await.unwrap();
    let repeated = db
        .record_usage(worker, row.clone(), sample.clone())
        .await
        .unwrap();
    let tainted = db
        .record_usage(worker, row.clone(), sample.clone())
        .await
        .unwrap();
    let zero = db
        .record_usage(
            worker,
            row,
            json!({"endpoint":"private-profile","duration_ms":0,"ttft_ms":0,
        "usage":{"input":10,"cached":8,"output":4,"reasoning":1}}),
        )
        .await
        .unwrap();
    drop(db);
    let conn = rusqlite::Connection::open(dir.join("journal.db")).unwrap();
    conn.execute(
        "INSERT INTO usage SELECT * FROM usage WHERE seq=?1",
        [i64::try_from(repeated.0).unwrap()],
    )
    .unwrap();
    conn.execute(
        "UPDATE events SET tainted=1 WHERE seq=?1",
        [i64::try_from(tainted.0).unwrap()],
    )
    .unwrap();
    let plain = serde_json::to_value(cost(&dir, Some(root)).unwrap().unwrap()).unwrap();
    assert!(plain.get("model_time").is_none());
    let detail = za_store::progress::cost_with_memory(&dir, Some(worker))
        .unwrap()
        .unwrap();
    let data = serde_json::to_value(detail).unwrap();
    assert_eq!(data["last_seq"], zero.0);
    assert_eq!(
        data["model_time"],
        json!({"calls":11,"measured":3,"elapsed_ms":57,
        "first_tokens":2,"ttft_ms":7,"compact_calls":1,"compact_ms":15})
    );
    assert_eq!(data["agents"][0]["model_time"]["elapsed_ms"], 42);
    assert_eq!(data["agents"][1]["model_time"]["measured"], 2);
    assert_eq!(data["totals"], plain["totals"]);
    assert!(!data.to_string().contains("private-profile"));
    let mut measurements = za_store::progress::profile_timing(&dir).unwrap();
    let timing = measurements.remove("private-profile").unwrap();
    assert!(measurements.is_empty());
    assert_eq!((timing.calls, timing.output), (1, 4));
    assert_eq!((timing.duration_ms, timing.ttft_ms), (42, 7));
}

#[tokio::test]
async fn pending_mail_is_counted_only_for_the_recipient() {
    use za_store::bus::{Address, Kind};
    let dir = unique_dir::unique_dir("za-store", "progress-peer");
    let db = ProjectStore::open(&dir).unwrap();
    let root = run(&db, None).await;
    let child = run(&db, Some(root)).await;
    let id = db
        .mailbox(root, str::to_owned)
        .send(
            za_protocol::EffectKey::derive(root, 1, 1),
            Address::Run(child),
            Kind::Status,
            "private",
        )
        .await
        .unwrap();
    let report = || read(&dir, Some(root), None, 10).unwrap().unwrap();
    assert_eq!(report().agents[0].pending_messages, 0);
    assert_eq!(report().agents[1].pending_messages, 1);
    assert!(
        !serde_json::to_string(&report())
            .unwrap()
            .contains("private")
    );
    db.accept_peer(child, id).await.unwrap();
    assert_eq!(report().agents[1].pending_messages, 0);
}
