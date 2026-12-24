//! Conformance-тесты журнала `ProjectStore` (ARC-034).

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::json;
use za_protocol::{Actor, BlobHash, EventKind, NewEvent, RunId, RunRole, RunStatus, Seq};
use za_store::{
    AUDIT_GENESIS, AuditBreak, AuditNew, BLOB_THRESHOLD, Durability, NewRun, ProjectStore,
    StatusChange, StoreError, StoreOptions, UsageRow, UsageTotals,
};

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;
use unique_dir::unique_dir;

/// Чистый каталог теста `CARGO_TARGET_TMPDIR/za-store/<name>-<pid>-<n>`.
fn dir(name: &str) -> PathBuf {
    unique_dir("za-store", name)
}

fn open(name: &str) -> ProjectStore {
    ProjectStore::open(&dir(name)).unwrap()
}

fn ev_for(run: RunId) -> NewEvent {
    NewEvent {
        run_id: run,
        parent_seq: None,
        actor: Actor::Runtime,
        kind: EventKind::TurnStarted,
        payload: json!({"b": 1, "a": [1, 2]}),
        tainted: false,
    }
}

fn ev() -> NewEvent {
    ev_for(RunId::new())
}

#[test]
fn schema_preview_observes_committed_wal_and_never_downgrades_future_versions() {
    use za_store::backup::{list, schema_plan};
    let d = dir("schema-preview");
    let path = d.join("journal.db");
    let latest = schema_plan(&d).unwrap().supported;
    assert!(!path.exists());
    let c = rusqlite::Connection::open(&path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.pragma_update(None, "user_version", latest - 1).unwrap();
    c.execute_batch("BEGIN IMMEDIATE").unwrap();
    c.pragma_update(None, "user_version", latest + 1).unwrap();
    let committed = schema_plan(&d).unwrap();
    assert_eq!(committed.current, Some(latest - 1));
    assert_eq!(committed.pending, vec![latest]);
    assert!(committed.backup_required);
    c.execute_batch("COMMIT").unwrap();
    let future = schema_plan(&d).unwrap();
    assert_eq!(future.current, Some(latest + 1));
    assert!(future.pending.is_empty());
    assert!(!future.backup_required);
    assert!(!d.join("journal.lock").exists());
    assert!(list(&d).unwrap().is_empty());
    assert_eq!(user_version(&d), latest + 1);
}

#[test]
fn schema_preview_can_read_a_running_project() {
    let d = dir("live-preview");
    let store = ProjectStore::open(&d).unwrap();
    let report = za_store::backup::schema_plan(&d).unwrap();
    assert_eq!(report.current, Some(report.supported));
    assert!(report.pending.is_empty());
    assert!(!report.backup_required);
    drop(store);
}

#[tokio::test]
async fn seq_is_monotonic_and_read_after_resumes() {
    let s = open("seq");
    let a = s.append(ev()).await.unwrap();
    let b = s.append(ev()).await.unwrap();
    assert!(b > a);
    let tail = s.read_after(a, 10).await.unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].seq, b);
}

#[tokio::test]
async fn appended_event_reads_back_intact() {
    let s = open("roundtrip");
    let run = RunId::new();
    let mut e = ev_for(run);
    e.parent_seq = Some(Seq(1));
    e.actor = Actor::Tool;
    e.kind = EventKind::Unknown("future.thing".into());
    e.tainted = true;
    let seq = s.append(e.clone()).await.unwrap();
    let got = s.read_run(run, Seq(0), 10).await.unwrap();
    assert_eq!(got.len(), 1);
    let g = &got[0];
    assert_eq!(g.seq, seq);
    assert_eq!(g.run_id, run);
    assert_eq!(g.parent_seq, Some(Seq(1)));
    assert_eq!(g.actor, Actor::Tool);
    assert_eq!(g.kind, e.kind);
    assert_eq!(g.payload, e.payload);
    assert_eq!(g.schema_v, za_protocol::SCHEMA_V);
    assert_eq!(g.blob_ref, None);
    assert!(g.tainted);
}

#[tokio::test]
async fn concurrent_appends_get_unique_seq() {
    let s = open("concurrent");
    let mut tasks = Vec::new();
    for _ in 0..100 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move { s.append(ev()).await.unwrap() }));
    }
    let mut seqs = HashSet::new();
    for t in tasks {
        assert!(seqs.insert(t.await.unwrap()), "повтор seq");
    }
    assert_eq!(seqs.len(), 100);
    assert_eq!(s.read_after(Seq(0), 1000).await.unwrap().len(), 100);
}

#[tokio::test]
async fn tool_start_matches_only_this_run_and_resolves_large_arguments() {
    let s = open("tool-start");
    let run = RunId::new();
    let foreign = RunId::new();
    let tool = |id, name: &str, len| NewEvent {
        kind: EventKind::ToolStarted,
        payload: json!({"name": name, "arguments":{"text":"x".repeat(len)}}),
        ..ev_for(id)
    };
    s.append_batch(vec![
        tool(foreign, "web_search", 0),
        tool(run, "web_fetch", BLOB_THRESHOLD + 1),
        NewEvent {
            kind: EventKind::ToolFinished,
            ..tool(run, "web_search", 0)
        },
    ])
    .await
    .unwrap();
    assert!(s.has_tool_start(foreign, "web_search").await.unwrap());
    assert!(!s.has_tool_start(run, "web_search").await.unwrap());
    s.append(tool(run, "web_search", BLOB_THRESHOLD + 1))
        .await
        .unwrap();
    s.append_batch((0..513).map(|_| tool(run, "read", 0)).collect())
        .await
        .unwrap();
    assert!(s.has_tool_start(run, "web_search").await.unwrap());
    assert!(!s.has_tool_start(run, "search").await.unwrap());
}

#[tokio::test]
async fn append_batch_is_ordered_and_read_run_filters() {
    let s = open("batch");
    let run = RunId::new();
    let other = s.append(ev()).await.unwrap();
    let seqs = s
        .append_batch(vec![ev_for(run), ev_for(run), ev_for(run)])
        .await
        .unwrap();
    assert_eq!(seqs.len(), 3);
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    assert!(seqs[0] > other);
    let got: Vec<Seq> = s
        .read_run(run, Seq(0), 10)
        .await
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(got, seqs);
    let after_first: Vec<Seq> = s
        .read_run(run, seqs[0], 1)
        .await
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(after_first, vec![seqs[1]]);
    assert!(s.append_batch(Vec::new()).await.unwrap().is_empty());
}

#[tokio::test]
async fn boundary_pages_keep_a_fixed_tail_and_defer_concurrent_input() {
    let d = dir("boundary-pages");
    let run = RunId::new();
    let s = ProjectStore::open(&d).unwrap();
    assert_eq!(s.last_event_seq(run).await.unwrap(), Seq(0));
    let row = |kind| NewEvent {
        kind,
        ..ev_for(run)
    };
    let text = "x".repeat(BLOB_THRESHOLD + 1);
    let input = || NewEvent {
        kind: EventKind::TurnInput,
        actor: Actor::User,
        payload: json!({"text": text}),
        ..ev_for(run)
    };
    let ids = s
        .append_batch(vec![
            row(EventKind::AgentHeartbeat),
            row(EventKind::WorkPlanned),
            NewEvent {
                run_id: RunId::new(),
                ..input()
            },
            input(),
            row(EventKind::ModelDelta),
            NewEvent {
                tainted: true,
                ..row(EventKind::ControlRequested)
            },
            row(EventKind::WorkMeasured),
            row(EventKind::AgentHeartbeat),
        ])
        .await
        .unwrap();
    let tail = s.last_event_seq(run).await.unwrap();
    assert_eq!(tail, ids[7]);
    let page = s.boundary_events(run, Seq(0), tail, 2).await.unwrap();
    assert_eq!([page[0].seq, page[1].seq], [ids[1], ids[3]]);
    assert!(page[1].blob_ref.is_some());
    assert_eq!(page[1].payload["text"], text);
    let late = s.append(input()).await.unwrap();
    let next = s.boundary_events(run, page[1].seq, tail, 8).await.unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!([next[0].seq, next[1].seq], [ids[5], ids[6]]);
    assert!(next[0].tainted);
    drop(s);
    let s = ProjectStore::open(&d).unwrap();
    let end = s.last_event_seq(run).await.unwrap();
    let remaining = s.boundary_events(run, tail, end, 8).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].seq, late);
    assert_eq!(s.read_run(run, Seq(0), 16).await.unwrap().len(), 8);
}

#[tokio::test]
async fn resume_index_is_built_for_existing_runs_without_rewriting_history() {
    let d = dir("resume-index");
    let run = RunId::new();
    let s = ProjectStore::open(&d).unwrap();
    let ids = s
        .append_batch(
            [
                EventKind::TurnFinished,
                EventKind::AgentHeartbeat,
                EventKind::EffectIntent,
                EventKind::EffectReceipt,
                EventKind::RunStatus,
                EventKind::TurnFinished,
            ]
            .into_iter()
            .map(|kind| NewEvent {
                kind,
                ..ev_for(run)
            })
            .collect(),
        )
        .await
        .unwrap();
    let original = s.read_run(run, Seq(0), 16).await.unwrap();
    drop(s);
    // Simulate the last release's schema in this private test database.
    rusqlite::Connection::open(d.join("journal.db"))
        .unwrap()
        .execute_batch(
            "DROP INDEX events_boundary; DROP INDEX events_resume; DROP INDEX events_run_kind;",
        )
        .unwrap();
    let s = ProjectStore::open(&d).unwrap();
    let state = s.resume_events(run, ids[0], ids[4], 16).await.unwrap();
    assert_eq!(state.len(), 2);
    assert_eq!([state[0].seq, state[1].seq], [ids[2], ids[4]]);
    assert!(
        s.boundary_events(run, Seq(0), ids[5], 16)
            .await
            .unwrap()
            .is_empty()
    );
    let restored = s.read_run(run, Seq(0), 16).await.unwrap();
    assert_eq!(restored, original);
}

#[tokio::test]
async fn order_comes_from_seq_not_clock() {
    // Review Focus 3: часы пошли назад — порядок задаёт seq, а не ts.
    let d = dir("clock");
    let run = RunId::new();
    let mut appended = Vec::new();
    {
        let s = ProjectStore::open(&d).unwrap();
        for _ in 0..5 {
            appended.push(s.append(ev_for(run)).await.unwrap());
        }
    }
    // Переписываем ts в обратном порядке: чем больше seq, тем раньше время.
    {
        let c = rusqlite::Connection::open(d.join("journal.db")).unwrap();
        let n = c
            .execute(
                "UPDATE events SET ts = strftime('%Y-%m-%dT%H:%M:%SZ', 1000000000 - seq * 3600, 'unixepoch')",
                [],
            )
            .unwrap();
        assert_eq!(n, 5);
    }
    let s = ProjectStore::open(&d).unwrap();
    for got in [
        s.read_after(Seq(0), 10).await.unwrap(),
        s.read_run(run, Seq(0), 10).await.unwrap(),
    ] {
        let seqs: Vec<Seq> = got.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, appended);
        // Время действительно убывает, значит порядок не от ts.
        assert!(got.windows(2).all(|w| w[0].ts > w[1].ts));
    }
}

#[tokio::test]
async fn append_durable_interleaves_with_normal_appends() {
    // Durable- и обычные записи вперемешку: все подтверждены, seq уникальны и читаются.
    let s = open("durable");
    let mut tasks = Vec::new();
    for i in 0..40 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move {
            if i % 4 == 0 {
                s.append_durable(ev()).await.unwrap()
            } else {
                s.append(ev()).await.unwrap()
            }
        }));
    }
    let mut seqs = HashSet::new();
    for t in tasks {
        assert!(seqs.insert(t.await.unwrap()));
    }
    let got: HashSet<Seq> = s
        .read_after(Seq(0), 100)
        .await
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(got, seqs);
}

#[tokio::test]
async fn full_durability_option_works() {
    let mut opts = StoreOptions::default();
    assert_eq!(opts.durability, Durability::Normal);
    opts.durability = Durability::Full;
    let s = ProjectStore::open_with(&dir("full-durability"), opts).unwrap();
    let a = s.append(ev()).await.unwrap();
    let b = s.append_durable(ev()).await.unwrap();
    assert!(b > a);
    assert_eq!(s.read_after(Seq(0), 10).await.unwrap().len(), 2);
}

#[test]
fn second_open_is_locked() {
    let d = dir("lock");
    let _a = ProjectStore::open(&d).unwrap();
    assert!(matches!(ProjectStore::open(&d), Err(StoreError::Locked)));
}

#[test]
fn lock_is_released_on_drop() {
    let d = dir("relock");
    drop(ProjectStore::open(&d).unwrap());
    ProjectStore::open(&d).unwrap();
}

/// R1-M (M14 ревью задачи 5): журнал только для чтения не мигрирует схему, не пишет и не
/// создаётся; блокировка — как у обычного открытия.
#[tokio::test]
async fn read_only_open_neither_migrates_nor_writes() {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../za-agent/tests/golden/r1b1_v1");
    let src = golden.join("mid_step");
    let d = dir("read-only");
    std::fs::copy(src.join("store/journal.db"), d.join("journal.db")).unwrap();
    assert_eq!(user_version(&d), 2, "фикстура не схемы 2");
    let run: RunId = serde_json::from_value(json!(
        std::fs::read_to_string(src.join("run.txt")).unwrap().trim()
    ))
    .unwrap();
    {
        let s = ProjectStore::open_read_only(&d).unwrap();
        // Второй процесс журнал не откроет — ни так, ни для записи.
        assert!(matches!(
            ProjectStore::open_read_only(&d),
            Err(StoreError::Locked)
        ));
        assert!(matches!(ProjectStore::open(&d), Err(StoreError::Locked)));
        assert!(s.get_run(run).await.unwrap().is_some());
        // Таблицы `audit` в схеме 2 ещё нет: миграции не было.
        assert!(s.last_audit("trust.").await.is_err());
        assert_eq!(
            s.append_audit(n("user", "grant.added", "/x", json!({})))
                .await
                .unwrap_err(),
            StoreError::Closed
        );
    }
    assert_eq!(user_version(&d), 2, "журнал только для чтения мигрирован");
    // Нет журнала — ошибка, каталог не создаётся.
    let none = dir("read-only-none").join("absent");
    assert!(matches!(
        ProjectStore::open_read_only(&none),
        Err(StoreError::Io(_))
    ));
    assert!(!none.exists());
    // Схема новее известной — отказ.
    let d = dir("read-only-new");
    drop(ProjectStore::open(&d).unwrap());
    rusqlite::Connection::open(d.join("journal.db"))
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        ProjectStore::open_read_only(&d),
        Err(StoreError::SchemaTooNew { found: 99, .. })
    ));
}

#[tokio::test]
async fn resume_lookup_only_opens_a_writer_for_pending_recovery() {
    let d = dir("resume-pending");
    let s = ProjectStore::open(&d).unwrap();
    let id = s.create_run(new_run(None)).await.unwrap().id;
    s.set_status(id, RunStatus::Running, 0).await.unwrap();
    drop(s);
    let read = ProjectStore::open_for_resume(&d, Some(id)).unwrap();
    assert!(read.pending_stop(id).await.unwrap().is_none());
    assert_eq!(read.resume_candidates().await.unwrap(), [id]);
    assert!(read.paused_runs().await.unwrap().is_empty());
    assert_eq!(
        read.get_run(id).await.unwrap().unwrap().status,
        RunStatus::Running
    );
    assert_eq!(
        read.request_interactive_pause(id).await.unwrap_err(),
        StoreError::Closed
    );
    assert!(matches!(ProjectStore::open(&d), Err(StoreError::Locked)));
    drop(read);
    let writer = ProjectStore::open(&d).unwrap();
    let command = writer.request_interactive_pause(id).await.unwrap().command;
    drop(writer);
    let picker = ProjectStore::open_for_resume(&d, None).unwrap();
    assert_eq!(picker.pending_stops().await.unwrap()[0].0, id);
    assert_eq!(
        picker.request_interactive_pause(id).await.unwrap_err(),
        StoreError::Closed
    );
    drop(picker);
    let recovery = ProjectStore::open_for_resume(&d, Some(id)).unwrap();
    let existing = recovery.request_interactive_pause(id).await.unwrap();
    assert_eq!(existing.command, command);
    assert_eq!(recovery.pending_stops().await.unwrap().len(), 1);
}

#[tokio::test]
async fn resume_lookup_checks_schema_and_backs_up_before_migration() {
    let d = dir("resume-legacy");
    let path = d.join("journal.db");
    assert!(ProjectStore::open_for_resume(&d, None).is_err());
    assert!(!path.exists());
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../za-agent/tests/golden/r1b1_v1/mid_step/store/journal.db");
    std::fs::copy(src, &path).unwrap();
    assert_eq!(user_version(&d), 2);
    let newer = za_store::backup::schema_plan(&d).unwrap().supported;
    let migrated = ProjectStore::open_for_resume(&d, None).unwrap();
    assert!(migrated.last_audit("trust.").await.is_ok());
    drop(migrated);
    assert_eq!(user_version(&d), newer);
    assert_eq!(za_store::backup::list(&d).unwrap().len(), 1);
    let lookup = ProjectStore::open_for_resume(&d, None).unwrap();
    assert_eq!(
        lookup.create_run(new_run(None)).await.unwrap_err(),
        StoreError::Closed
    );
    drop(lookup);
    rusqlite::Connection::open(path)
        .unwrap()
        .pragma_update(None, "user_version", newer + 1)
        .unwrap();
    assert!(matches!(
        ProjectStore::open_for_resume(&d, None),
        Err(StoreError::SchemaTooNew { .. })
    ));
    assert_eq!(user_version(&d), newer + 1);
    assert_eq!(za_store::backup::list(&d).unwrap().len(), 1);
}

#[test]
fn open_creates_missing_directory() {
    let d = dir("mkdir").join("вложенный каталог");
    ProjectStore::open(&d).unwrap();
    assert!(d.join("journal.db").exists());
    assert!(d.join("journal.lock").exists());
}

/// ARC-035: пока читатель держит снимок, WAL растёт; после закрытия читателя
/// следующие записи писателя обрезают файл WAL.
#[tokio::test]
async fn wal_shrinks_after_long_reader_closes() {
    const MIB: u64 = 1024 * 1024;
    let d = dir("wal-growth");
    let s = ProjectStore::open(&d).unwrap();
    let wal = d.join("journal.db-wal");
    s.append(ev()).await.unwrap();

    // Отдельное соединение держит транзакцию чтения: WAL нельзя начать заново.
    let reader = rusqlite::Connection::open(d.join("journal.db")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let n: i64 = reader
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    let fill = "x".repeat(60 * 1024);
    for i in 0..200 {
        let mut e = ev();
        e.payload = json!({"i": i, "fill": fill});
        s.append(e).await.unwrap();
    }
    let grown = std::fs::metadata(&wal).unwrap().len();
    assert!(grown > 10 * MIB, "WAL вырос до {grown} байт");

    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    for _ in 0..40 {
        s.append(ev()).await.unwrap();
    }
    let after = std::fs::metadata(&wal).map_or(0, |m| m.len());
    assert!(
        after < grown / 4,
        "WAL не уменьшился: было {grown}, стало {after} байт"
    );
    assert_eq!(
        s.read_after(Seq(0), usize::MAX).await.unwrap().len(),
        241,
        "данные на месте"
    );
}

#[tokio::test]
async fn disk_full_is_an_error_not_a_panic() {
    // Review Focus 1: маленький max_page_count имитирует заполненный диск.
    let d = dir("full");
    let mut opts = StoreOptions::default();
    opts.max_page_count = Some(64);
    let s = ProjectStore::open_with(&d, opts).unwrap();
    let before = s.append(ev()).await.unwrap();
    // Payload уходит в blob, но до 1 МиБ blob лежит в строке `blobs` и в БД не влезает.
    let mut big = ev();
    big.payload = json!({ "data": "x".repeat(512 * 1024) });
    assert!(matches!(s.append(big).await, Err(StoreError::Full)));
    // Подтверждённое событие на месте, писатель жив и принимает новые записи.
    let got = s.read_after(Seq(0), 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].seq, before);
    let after = s.append(ev()).await.unwrap();
    assert!(after > before);
    drop(s);
    // После переоткрытия без ограничения данные целы.
    let s = ProjectStore::open(&d).unwrap();
    let seqs: Vec<Seq> = s
        .read_after(Seq(0), 10)
        .await
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(seqs, vec![before, after]);
}

#[test]
fn sqlite_version_is_at_least_3_51_3() {
    let s = open("version");
    let v: Vec<u32> = s
        .sqlite_version()
        .split('.')
        .map(|p| p.parse().unwrap())
        .collect();
    assert!(
        (v[0], v[1], v[2]) >= (3, 51, 3),
        "SQLite {} старше 3.51.3",
        s.sqlite_version()
    );
}

fn new_run(parent: Option<RunId>) -> NewRun {
    NewRun {
        id: RunId::new(),
        project_id: "p".into(),
        parent_id: parent,
        role: if parent.is_some() {
            RunRole::Worker
        } else {
            RunRole::Top
        },
        model_profile: None,
    }
}

#[tokio::test]
async fn cancelled_stream_has_one_durable_copy_without_approvals_or_ambiguous_jobs() {
    let s = open("cancelled-copy");
    let state = json!({"step":4,"next":"boundary","setup":{"project_id":"p","endpoint":"saved"},
        "grants":["temporary"],"inbox_after":7,"messages":["prior"]});
    for (outcome, pending) in [
        ("calls", false),
        ("interrupted", true),
        ("interrupted", false),
    ] {
        let run = s.create_run(new_run(None)).await.unwrap().id;
        s.set_status(run, RunStatus::Running, 0).await.unwrap();
        if pending {
            s.record_intent(
                run,
                &za_protocol::EffectKey::derive(run, 3, 1),
                za_protocol::EffectClass::NonIdempotent,
                "operator_task",
                json!({}),
            )
            .await
            .unwrap();
        }
        let earlier = s
            .append(NewEvent {
                kind: EventKind::TurnFinished,
                payload: json!({"step":4,"outcome":outcome}),
                ..ev_for(run)
            })
            .await
            .unwrap();
        s.save_snapshot(run, earlier, state.clone()).await.unwrap();
        s.set_status(run, RunStatus::Cancelling, 1).await.unwrap();
        let seq = s
            .append(NewEvent {
                kind: EventKind::ControlApplied,
                payload: json!({"action":"cancel"}),
                ..ev_for(run)
            })
            .await
            .unwrap();
        s.set_status(run, RunStatus::Cancelled, 2).await.unwrap();
        // Simulate a crash before the terminal snapshot is committed.
        assert!(s.interrupted_cancellations().await.unwrap().is_empty());
        s.save_snapshot(run, seq, state.clone()).await.unwrap();
        if pending || outcome != "interrupted" {
            assert!(
                s.fork_cancelled(run, seq, state.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            continue;
        }
        assert_eq!(
            s.interrupted_cancellations().await.unwrap(),
            vec![(run, seq)]
        );
        assert!(
            s.fork_cancelled(run, seq, json!({}))
                .await
                .unwrap()
                .is_none()
        );
        let (a, b) = tokio::join!(
            s.fork_cancelled(run, seq, state.clone()),
            s.fork_cancelled(run, seq, state.clone())
        );
        let copy = a.unwrap().xor(b.unwrap()).unwrap();
        assert_eq!(s.fork_source(copy).await.unwrap(), Some(run));
        assert_eq!(
            s.get_run(run).await.unwrap().unwrap().status,
            RunStatus::Cancelled
        );
        assert_eq!(s.latest_snapshot(run).await.unwrap().unwrap().1, state);
        assert_eq!(s.paused_runs().await.unwrap(), vec![copy]);
        let (_, snap) = s.latest_snapshot(copy).await.unwrap().unwrap();
        assert_eq!(snap["messages"], state["messages"]);
        assert_eq!(snap["grants"], json!([]));
        assert_eq!(snap["inbox_after"], 0);
        assert!(s.interrupted_cancellations().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn large_payload_goes_to_blob_and_reads_back() {
    let d = dir("blob-payload");
    let s = ProjectStore::open(&d).unwrap();
    let run = RunId::new();
    let mut e = ev_for(run);
    e.payload = json!({ "data": "y".repeat(100 * 1024) });
    let seq = s.append(e.clone()).await.unwrap();
    let small = s.append(ev_for(run)).await.unwrap();
    let got = s.read_run(run, Seq(0), 10).await.unwrap();
    assert_eq!(got[0].seq, seq);
    let h = got[0].blob_ref.clone().expect("blob_ref не заполнен");
    assert_eq!(got[0].payload, e.payload);
    assert_eq!(got[1].seq, small);
    assert_eq!(got[1].blob_ref, None);
    let all = s.read_after(Seq(0), 10).await.unwrap();
    assert_eq!(all[0].payload, e.payload);
    assert_eq!(all[0].blob_ref, Some(h.clone()));
    assert!(s.get_blob(&h).await.unwrap().unwrap().len() > BLOB_THRESHOLD);
    drop(s);
    // В строке события вместо payload лежит `null`.
    let c = rusqlite::Connection::open(d.join("journal.db")).unwrap();
    let raw: String = c
        .query_row(
            "SELECT payload FROM events WHERE seq = ?1",
            [i64::try_from(seq.0).unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, "null");
}

#[tokio::test]
async fn payload_at_threshold_stays_inline() {
    let s = open("blob-edge");
    let run = RunId::new();
    let mut e = ev_for(run);
    // Канонический JSON `"…"` ровно BLOB_THRESHOLD байт: порог не превышен.
    e.payload = json!("z".repeat(BLOB_THRESHOLD - 2));
    s.append(e.clone()).await.unwrap();
    let got = s.read_run(run, Seq(0), 1).await.unwrap();
    assert_eq!(got[0].blob_ref, None);
    assert_eq!(got[0].payload, e.payload);
}

#[tokio::test]
async fn blob_is_content_addressed_and_idempotent() {
    let s = open("blob-small");
    let a = s.put_blob(b"hello").await.unwrap();
    let b = s.put_blob(b"hello").await.unwrap();
    assert_eq!(a, b);
    assert_eq!(a.0, blake3::hash(b"hello").to_hex().to_string());
    assert_eq!(
        s.get_blob(&a).await.unwrap().as_deref(),
        Some(&b"hello"[..])
    );
    let missing = BlobHash("0".repeat(64));
    assert_eq!(s.get_blob(&missing).await.unwrap(), None);
}

#[tokio::test]
async fn blob_over_one_mib_is_a_file() {
    let d = dir("blob-file");
    let s = ProjectStore::open(&d).unwrap();
    let data = vec![7u8; 1024 * 1024 + 1];
    let h = s.put_blob(&data).await.unwrap();
    assert_eq!(s.put_blob(&data).await.unwrap(), h);
    assert!(d.join("blobs").join(&h.0).is_file());
    assert_eq!(s.get_blob(&h).await.unwrap(), Some(data.clone()));
    drop(s);
    let s = ProjectStore::open(&d).unwrap();
    assert_eq!(s.get_blob(&h).await.unwrap(), Some(data));
}

/// Строка blob есть, а файл пропал (например, после отключения питания):
/// повторный `put_blob` тех же данных восстанавливает файл.
#[tokio::test]
async fn put_blob_restores_missing_file() {
    let d = dir("blob-restore");
    let s = ProjectStore::open(&d).unwrap();
    let data = vec![9u8; 1024 * 1024 + 7];
    let h = s.put_blob(&data).await.unwrap();
    let file = d.join("blobs").join(&h.0);
    std::fs::remove_file(&file).unwrap();
    assert!(
        s.get_blob(&h).await.is_err(),
        "файла нет — чтение не удаётся"
    );

    assert_eq!(s.put_blob(&data).await.unwrap(), h);
    assert!(file.is_file());
    assert_eq!(s.get_blob(&h).await.unwrap(), Some(data.clone()));

    // Файл другой длины (оборванная запись) тоже переписывается.
    std::fs::write(&file, &data[..10]).unwrap();
    assert_eq!(s.put_blob(&data).await.unwrap(), h);
    assert_eq!(s.get_blob(&h).await.unwrap(), Some(data));
}

/// Подменённое содержимое файла blob — повреждение журнала, а не ошибка SQLite.
#[tokio::test]
async fn tampered_blob_file_is_corruption() {
    let d = dir("blob-tampered");
    let s = ProjectStore::open(&d).unwrap();
    let data = vec![3u8; 1024 * 1024 + 1];
    let h = s.put_blob(&data).await.unwrap();
    let mut other = data.clone();
    other[0] = 4;
    std::fs::write(d.join("blobs").join(&h.0), &other).unwrap();
    assert!(matches!(s.get_blob(&h).await, Err(StoreError::Corrupt(_))));
}

#[tokio::test]
async fn create_run_writes_row_and_event() {
    let s = open("run-create");
    let nr = new_run(None);
    let r = s.create_run(nr.clone()).await.unwrap();
    assert_eq!(r.id, nr.id);
    assert_eq!(r.root_id, nr.id);
    assert_eq!(r.parent_id, None);
    assert_eq!(r.role, RunRole::Top);
    assert_eq!(r.status, RunStatus::Queued);
    assert_eq!(r.generation, 0);
    assert_eq!(s.get_run(nr.id).await.unwrap(), Some(r));
    assert_eq!(s.get_run(RunId::new()).await.unwrap(), None);
    let evs = s.read_run(nr.id, Seq(0), 10).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, EventKind::RunCreated);
    assert_eq!(evs[0].actor, Actor::Runtime);
    // Повторное создание с тем же id отклоняется и не пишет второе событие.
    assert!(s.create_run(nr.clone()).await.is_err());
    assert_eq!(s.read_run(nr.id, Seq(0), 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn child_inherits_root() {
    let s = open("run-root");
    let top = s.create_run(new_run(None)).await.unwrap();
    let mid = s.create_run(new_run(Some(top.id))).await.unwrap();
    let leaf = s.create_run(new_run(Some(mid.id))).await.unwrap();
    assert_eq!(mid.root_id, top.root_id);
    assert_eq!(leaf.root_id, top.root_id);
    assert_eq!(leaf.parent_id, Some(mid.id));
    let orphan = new_run(Some(RunId::new()));
    let parent = orphan.parent_id.unwrap();
    assert_eq!(
        s.create_run(orphan).await,
        Err(StoreError::UnknownRun(parent))
    );
}

#[tokio::test]
async fn set_status_bumps_generation_and_logs_event() {
    let s = open("run-status");
    let r = s.create_run(new_run(None)).await.unwrap();
    assert_eq!(
        s.set_status(r.id, RunStatus::Running, 0).await,
        Ok(StatusChange {
            from: RunStatus::Queued,
            generation: 1
        })
    );
    let got = s.get_run(r.id).await.unwrap().unwrap();
    assert_eq!((got.status, got.generation), (RunStatus::Running, 1));
    let evs = s.read_run(r.id, Seq(0), 10).await.unwrap();
    assert_eq!(evs.len(), 2);
    assert_eq!(evs[1].kind, EventKind::RunStatus);
    assert_eq!(
        evs[1].payload,
        json!({"from": "queued", "to": "running", "generation": 1})
    );
    let unknown = RunId::new();
    assert_eq!(
        s.set_status(unknown, RunStatus::Running, 0).await,
        Err(StoreError::UnknownRun(unknown))
    );
}

#[tokio::test]
async fn set_status_with_reason_logs_reason() {
    let s = open("run-status-reason");
    let r = s.create_run(new_run(None)).await.unwrap();
    s.set_status(r.id, RunStatus::Running, 0).await.unwrap();
    assert_eq!(
        s.set_status_with_reason(r.id, RunStatus::Paused, 1, Some("needs_decision"))
            .await,
        Ok(StatusChange {
            from: RunStatus::Running,
            generation: 2
        })
    );
    let got = s.get_run(r.id).await.unwrap().unwrap();
    assert_eq!((got.status, got.generation), (RunStatus::Paused, 2));
    let evs = s.read_run(r.id, Seq(0), 10).await.unwrap();
    assert_eq!(
        evs[2].payload,
        json!({"from": "running", "to": "paused", "generation": 2, "reason": "needs_decision"})
    );
    // Без причины payload прежний, поля `reason` нет.
    s.set_status_with_reason(r.id, RunStatus::Running, 2, None)
        .await
        .unwrap();
    let evs = s.read_run(r.id, Seq(0), 10).await.unwrap();
    assert_eq!(
        evs[3].payload,
        json!({"from": "paused", "to": "running", "generation": 3})
    );
}

#[tokio::test]
async fn invalid_transition_is_rejected() {
    let s = open("run-invalid");
    let r = s.create_run(new_run(None)).await.unwrap();
    let g = s
        .set_status(r.id, RunStatus::Cancelled, 0)
        .await
        .unwrap()
        .generation;
    assert_eq!(
        s.set_status(r.id, RunStatus::Running, g).await,
        Err(StoreError::InvalidTransition {
            from: RunStatus::Cancelled,
            to: RunStatus::Running
        })
    );
    // Отказ ничего не меняет: generation та же, нового события нет.
    let got = s.get_run(r.id).await.unwrap().unwrap();
    assert_eq!((got.status, got.generation), (RunStatus::Cancelled, g));
    assert_eq!(s.read_run(r.id, Seq(0), 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn stale_generation_is_rejected() {
    // SWM-064: команда со старой generation отклоняется.
    let s = open("run-stale");
    let r = s.create_run(new_run(None)).await.unwrap();
    s.set_status(r.id, RunStatus::Running, 0).await.unwrap();
    assert_eq!(
        s.set_status(r.id, RunStatus::Pausing, 0).await,
        Err(StoreError::StaleGeneration { current: 1 })
    );
    let got = s.get_run(r.id).await.unwrap().unwrap();
    assert_eq!((got.status, got.generation), (RunStatus::Running, 1));
    assert_eq!(s.read_run(r.id, Seq(0), 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn latest_snapshot_is_the_highest_seq() {
    let s = open("snapshots");
    let r = s.create_run(new_run(None)).await.unwrap();
    assert_eq!(s.latest_snapshot(r.id).await.unwrap(), None);
    for n in [5u64, 9, 7] {
        s.save_snapshot(r.id, Seq(n), json!({ "step": n }))
            .await
            .unwrap();
    }
    assert_eq!(
        s.latest_snapshot(r.id).await.unwrap(),
        Some((Seq(9), json!({"step": 9})))
    );
    // Повторное сохранение того же seq заменяет снимок.
    s.save_snapshot(r.id, Seq(9), json!({"step": "again"}))
        .await
        .unwrap();
    assert_eq!(
        s.latest_snapshot(r.id).await.unwrap(),
        Some((Seq(9), json!({"step": "again"})))
    );
    assert_eq!(s.latest_snapshot(RunId::new()).await.unwrap(), None);
}

/// Файл `journal.db`, который не является базой SQLite, — повреждённый журнал,
/// а не повторяемый сбой SQLite.
#[test]
fn garbage_file_is_corrupt_not_sqlite() {
    let d = dir("garbage_db");
    let garbage: Vec<u8> = b"not a database"
        .iter()
        .copied()
        .cycle()
        .take(8192)
        .collect();
    std::fs::write(d.join("journal.db"), garbage).unwrap();
    match ProjectStore::open(&d) {
        Err(StoreError::Corrupt(_)) => {}
        other => panic!("ожидался Corrupt, получено {:?}", other.err()),
    }
}

fn usage_row() -> UsageRow {
    UsageRow {
        model: "local".into(),
        input: 100,
        cached: 40,
        output: 10,
        reasoning: 5,
        gpu_ms: Some(7),
        cost_usd: Some(0.25),
    }
}

#[tokio::test]
async fn usage_rows_sum_per_run() {
    let s = open("usage-sum");
    let run_a = s.create_run(new_run(None)).await.unwrap().id;
    let run_b = s.create_run(new_run(None)).await.unwrap().id;
    let payloads = [json!({"turn": 1, "x": "a"}), json!({"turn": 2, "x": "b"})];
    for p in &payloads {
        s.record_usage(run_a, usage_row(), p.clone()).await.unwrap();
    }
    s.record_usage(run_b, usage_row(), json!({"turn": 1}))
        .await
        .unwrap();

    assert_eq!(
        s.usage_totals(run_a).await.unwrap(),
        UsageTotals {
            calls: 2,
            metered: 2,
            input: 200,
            cached: 80,
            output: 20,
            reasoning: 10,
            gpu_ms: 14,
            cost_usd: 0.5,
        }
    );
    assert_eq!(s.usage_totals(run_b).await.unwrap().calls, 1);
    assert_eq!(
        s.usage_totals(RunId::new()).await.unwrap(),
        UsageTotals::default()
    );

    let usage: Vec<_> = s
        .read_run(run_a, Seq(0), 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EventKind::ModelUsage)
        .collect();
    assert_eq!(usage.len(), 2);
    assert!(usage.iter().all(|e| e.actor == Actor::Model));
    assert_eq!(usage[0].payload, payloads[0]);
    assert_eq!(usage[1].payload, payloads[1]);
}

#[tokio::test]
async fn usage_row_shares_ts_and_seq_with_its_event() {
    let d = dir("usage-ts");
    let s = ProjectStore::open(&d).unwrap();
    let run = s.create_run(new_run(None)).await.unwrap().id;
    let seq = s.record_usage(run, usage_row(), json!({})).await.unwrap();
    let ev = s
        .read_run(run, Seq(0), 100)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.kind == EventKind::ModelUsage)
        .unwrap();
    let (row_seq, row_ts): (i64, String) = rusqlite::Connection::open(d.join("journal.db"))
        .unwrap()
        .query_row("SELECT seq, ts FROM usage", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((ev.seq, row_seq as u64), (seq, seq.0));
    assert_eq!(row_ts, ev.ts.to_string());
}

#[tokio::test]
async fn schedule_billing_uses_a_complete_stream_of_requests_and_matching_charges() {
    let s = open("billing-proof");
    let run = s.create_run(new_run(None)).await.unwrap().id;
    assert_eq!(s.verified_tokens(run).await.unwrap(), None);
    for (turn, kind) in [(1, None), (1, Some("compact")), (2, None)] {
        let mut p = json!({"turn":turn,"endpoint":"local","effect_key":format!("{turn}-{kind:?}")});
        if let Some(kind) = kind {
            p["kind"] = json!(kind);
        }
        s.append(NewEvent {
            kind: EventKind::ModelRequest,
            payload: p.clone(),
            ..ev_for(run)
        })
        .await
        .unwrap();
        assert_eq!(s.verified_tokens(run).await.unwrap(), None);
        p["usage"] = json!({"input":100,"cached":40,"output":10,"reasoning":5});
        s.record_usage(run, usage_row(), p).await.unwrap();
    }
    assert_eq!(s.verified_tokens(run).await.unwrap(), Some(330));
    s.append(NewEvent {
        kind: EventKind::ModelUsage,
        actor: Actor::Model,
        ..ev_for(run)
    })
    .await
    .unwrap();
    assert_eq!(s.verified_tokens(run).await.unwrap(), None);
}

#[tokio::test]
async fn pricing_stops_at_the_last_observed_event() {
    let s = open("pricing-through");
    let run = s.create_run(new_run(None)).await.unwrap().id;
    let other = s.create_run(new_run(None)).await.unwrap().id;
    let mut row = usage_row();
    row.cost_usd = None;
    let missing = s.record_usage(run, row.clone(), json!({})).await.unwrap();
    row.cost_usd = Some(0.0);
    let free = s.record_usage(run, row, json!({})).await.unwrap();
    s.record_usage(other, usage_row(), json!({})).await.unwrap();
    let paid = s.record_usage(run, usage_row(), json!({})).await.unwrap();
    for (seq, calls, known) in [
        (missing, 1, None),
        (free, 2, Some(0.0)),
        (paid, 3, Some(0.25)),
    ] {
        let p = s.pricing_through(run, seq).await.unwrap();
        assert_eq!((p.calls, p.unpriced, p.known_usd), (calls, 1, known));
    }
}

#[tokio::test]
async fn usage_without_gpu_and_cost_sums_as_zero() {
    let s = open("usage-null");
    let run = s.create_run(new_run(None)).await.unwrap().id;
    let mut row = usage_row();
    row.gpu_ms = None;
    row.cost_usd = None;
    s.record_usage(run, row, json!({})).await.unwrap();
    let t = s.usage_totals(run).await.unwrap();
    assert_eq!((t.calls, t.gpu_ms, t.cost_usd), (1, 0, 0.0));
}

#[tokio::test]
async fn usage_for_unknown_run_is_rejected() {
    let s = open("usage-unknown");
    let run = RunId::new();
    assert_eq!(
        s.record_usage(run, usage_row(), json!({})).await,
        Err(StoreError::UnknownRun(run))
    );
}

#[tokio::test]
async fn migrations_apply_to_v1_journal() {
    let d = dir("migrate-v1");
    let (run, seq) = {
        let s = ProjectStore::open(&d).unwrap();
        let run = s.create_run(new_run(None)).await.unwrap().id;
        let seq = s.append(ev_for(run)).await.unwrap();
        (run, seq)
    };
    // Журнал R0: схема версии 1 без таблицы `usage`.
    {
        let c = rusqlite::Connection::open(d.join("journal.db")).unwrap();
        c.execute_batch("DROP TABLE usage; PRAGMA user_version = 1;")
            .unwrap();
    }

    let s = ProjectStore::open(&d).unwrap();
    let version: u32 = rusqlite::Connection::open(d.join("journal.db"))
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 5);
    let old = s.read_run(run, Seq(0), 100).await.unwrap();
    assert!(
        old.iter()
            .any(|e| e.seq == seq && e.kind == EventKind::TurnStarted)
    );
    s.record_usage(run, usage_row(), json!({})).await.unwrap();
    assert_eq!(s.usage_totals(run).await.unwrap().calls, 1);
    // Журнал R0 и R1-A (схема 1) получает и аудит (миграция 3).
    let a = s
        .append_audit(n("user", "grant.added", "/x", json!({})))
        .await
        .unwrap();
    assert_eq!((a.seq, a.prev_hash.as_str()), (1, AUDIT_GENESIS));
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
}

// --- Журнал аудита (R1-C1 D91) ---

fn n(actor: &str, action: &str, target: &str, payload: serde_json::Value) -> AuditNew {
    AuditNew {
        actor: actor.into(),
        action: action.into(),
        target: target.into(),
        payload,
    }
}

fn user_version(d: &std::path::Path) -> u32 {
    rusqlite::Connection::open(d.join("journal.db"))
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn audit_chain_links_and_verifies() {
    let s = open("audit-chain");
    let a = s
        .append_audit(n("user", "trust.granted", "/p", json!({"files": {}})))
        .await
        .unwrap();
    let b = s
        .append_audit(n("user", "grant.added", "/x", json!({"mode": "ro"})))
        .await
        .unwrap();
    assert_eq!(a.prev_hash, AUDIT_GENESIS);
    assert_eq!(b.prev_hash, a.hash);
    assert_eq!((a.seq, b.seq), (1, 2));
    assert_eq!(a.hash.len(), 64);
    assert_ne!(a.hash, b.hash);
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
    // Записи читаются такими, какими их вернула запись.
    assert_eq!(
        s.audit_entries(0, 10).await.unwrap(),
        vec![a.clone(), b.clone()]
    );
    assert_eq!(s.audit_entries(1, 10).await.unwrap(), vec![b.clone()]);
    assert_eq!(s.audit_entries(0, 1).await.unwrap(), vec![a.clone()]);
    assert_eq!(s.last_audit("trust.").await.unwrap(), Some(a));
    assert_eq!(s.last_audit("grant.").await.unwrap(), Some(b));
    assert_eq!(s.last_audit("approval.").await.unwrap(), None);
}

/// Голова цепочки — якорь против удаления хвоста (m1): `(seq, hash)` последней записи.
#[tokio::test]
async fn audit_head_is_last_entry() {
    let s = open("audit-head");
    assert_eq!(s.audit_head().await.unwrap(), None);
    s.append_audit(n("user", "grant.added", "/x", json!({})))
        .await
        .unwrap();
    let b = s
        .append_audit(n("user", "trust.revoked", "/p", json!({})))
        .await
        .unwrap();
    assert_eq!(s.audit_head().await.unwrap(), Some((2, b.hash)));
}

/// Хэш записи считается по формуле D91: BLAKE3 от `prev_hash`, нулевого байта и
/// канонического JSON полей записи.
#[tokio::test]
async fn audit_hash_follows_formula() {
    let s = open("audit-formula");
    let a = s
        .append_audit(n("user", "grant.added", "/x", json!({"b": 1, "a": 2})))
        .await
        .unwrap();
    let body = json!({
        "seq": a.seq, "actor": a.actor, "action": a.action, "target": a.target,
        "payload": a.payload, "ts": a.ts,
    });
    let mut h = blake3::Hasher::new();
    h.update(AUDIT_GENESIS.as_bytes());
    h.update(&[0]);
    h.update(za_protocol::canonical_json(&body).as_bytes());
    assert_eq!(a.hash, h.finalize().to_hex().to_string());
}

/// Подделка после закрытия хранилища: изменённые payload, target, хэш, удалённая
/// середина, не-JSON и `NULL` в поле.
#[test]
fn tampered_payload_breaks_chain() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let tamper = |name: &str, sql: &str, at: u64| {
        let d = dir(name);
        {
            let s = ProjectStore::open(&d).unwrap();
            rt.block_on(async {
                for i in 0..3 {
                    s.append_audit(n("user", "grant.added", "/x", json!({"i": i})))
                        .await
                        .unwrap();
                }
            });
        }
        rusqlite::Connection::open(d.join("journal.db"))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let s = ProjectStore::open(&d).unwrap();
        assert_eq!(
            rt.block_on(s.verify_audit()).unwrap(),
            Err(AuditBreak { seq: at }),
            "{sql}"
        );
        // Решения по аудиту (доверие) на разорванной цепочке не принимаются.
        assert!(
            matches!(
                rt.block_on(s.last_audit("grant.")),
                Err(StoreError::Corrupt(_))
            ),
            "{sql}"
        );
    };
    tamper(
        "audit-tamper-payload",
        r#"UPDATE audit SET payload = '{"i":7}' WHERE seq = 1"#,
        1,
    );
    tamper(
        "audit-tamper-target",
        "UPDATE audit SET target = '/y' WHERE seq = 2",
        2,
    );
    tamper(
        "audit-tamper-hash",
        "UPDATE audit SET hash = prev_hash WHERE seq = 3",
        3,
    );
    tamper("audit-tamper-gap", "DELETE FROM audit WHERE seq = 2", 3);
    tamper(
        "audit-tamper-json",
        "UPDATE audit SET payload = 'not json' WHERE seq = 1",
        1,
    );
    tamper(
        "audit-tamper-null",
        "UPDATE audit SET ts = NULL WHERE seq = 2",
        2,
    );
}

#[tokio::test]
async fn parallel_appends_keep_one_chain() {
    let s = open("audit-parallel");
    let tasks: Vec<_> = (0..2)
        .map(|t| {
            let s = s.clone();
            tokio::spawn(async move {
                for i in 0..50 {
                    s.append_audit(n("user", "grant.added", "/x", json!({"t": t, "i": i})))
                        .await
                        .unwrap();
                }
            })
        })
        .collect();
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
    let all = s.audit_entries(0, 1000).await.unwrap();
    let seqs: Vec<u64> = all.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=100).collect::<Vec<_>>());
}

#[tokio::test]
async fn resolve_with_audit_is_atomic() {
    let s = open("audit-resolve");
    let run = s.create_run(new_run(None)).await.unwrap().id;
    s.open_interrupt("appr-1", run, "approval", json!({"tool": "bash"}))
        .await
        .unwrap();
    let audit = || {
        vec![n(
            "user",
            "approval.resolved",
            "appr-1",
            json!({"approved": true}),
        )]
    };
    assert!(
        s.resolve_with_audit("appr-1", json!({"approved": true}), audit())
            .await
            .unwrap()
    );
    let row = s.interrupt("appr-1").await.unwrap().unwrap();
    assert_eq!(row.status, za_store::INTERRUPT_RESOLVED);
    assert_eq!(row.response, Some(json!({"approved": true})));
    let first = s.audit_entries(0, 10).await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].target, "appr-1");
    // Повтор: прерывание уже решено — `false`, новой записи аудита нет.
    assert!(
        !s.resolve_with_audit("appr-1", json!({"approved": false}), audit())
            .await
            .unwrap()
    );
    assert_eq!(s.audit_entries(0, 10).await.unwrap(), first);
    assert_eq!(
        s.interrupt("appr-1").await.unwrap().unwrap().response,
        Some(json!({"approved": true}))
    );
    // Неизвестное прерывание — ошибка, аудит не пишется.
    assert_eq!(
        s.resolve_with_audit("appr-2", json!({}), audit()).await,
        Err(StoreError::UnknownInterrupt("appr-2".into()))
    );
    assert_eq!(s.audit_entries(0, 10).await.unwrap(), first);
    // Событие `interrupt.resolved` записано один раз, от имени пользователя.
    let resolved: Vec<_> = s
        .read_run(run, Seq(0), 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EventKind::InterruptResolved)
        .collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].actor, Actor::User);
    // Несколько записей одного ответа идут подряд одной цепочкой (доверие, D83).
    s.open_interrupt("trust-1", run, "trust", json!({}))
        .await
        .unwrap();
    let two = vec![
        n(
            "user",
            "approval.resolved",
            "trust-1",
            json!({"approved": true}),
        ),
        n("user", "trust.granted", "/p", json!({"files": {}})),
    ];
    assert!(
        s.resolve_with_audit("trust-1", json!({"trusted": true}), two)
            .await
            .unwrap()
    );
    let all = s.audit_entries(0, 10).await.unwrap();
    assert_eq!(all.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(all[2].prev_hash, all[1].hash);
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
}

/// R1-C2, ревью задачи 5 (Ruling m2): запись, единственная на ключ эффекта. Повтор с тем
/// же ключом, действием и объектом новой записи не даёт; иной ключ, действие или объект —
/// новая запись. Ключ лежит в `payload.effect_key`; выборка по действию и объекту — по
/// порядку записей.
#[tokio::test]
async fn audit_once_per_effect_key() {
    let s = open("audit-once");
    let a = s
        .append_audit_once(
            n("agent", "rule_of_two", "run-1", json!({"call_id": "w1"})),
            "k:1",
        )
        .await
        .unwrap()
        .expect("первая запись");
    assert_eq!(a.payload, json!({"call_id": "w1", "effect_key": "k:1"}));
    // Повтор того же ключа (замыкание слота после сбоя) — без записи.
    let again = s
        .append_audit_once(
            n("agent", "rule_of_two", "run-1", json!({"call_id": "w1"})),
            "k:1",
        )
        .await
        .unwrap();
    assert_eq!(again, None);
    // Иной ключ, иной объект, иное действие — новые записи.
    for (action, target, key) in [
        ("rule_of_two", "run-1", "k:2"),
        ("rule_of_two", "run-2", "k:1"),
        ("other", "run-1", "k:1"),
    ] {
        assert!(
            s.append_audit_once(n("agent", action, target, json!({})), key)
                .await
                .unwrap()
                .is_some(),
            "{action} {target} {key}"
        );
    }
    // Обычная запись того же действия с иным `effect_key` повтор не подавляет и не
    // подавляется.
    s.append_audit(n(
        "agent",
        "rule_of_two",
        "run-1",
        json!({"effect_key": "k:3"}),
    ))
    .await
    .unwrap();
    assert_eq!(
        s.append_audit_once(n("agent", "rule_of_two", "run-1", json!({})), "k:3")
            .await
            .unwrap(),
        None
    );
    let by = s.audit_by("rule_of_two", "run-1").await.unwrap();
    assert_eq!(
        by.iter()
            .map(|e| e.payload["effect_key"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["k:1", "k:2", "k:3"]
    );
    assert_eq!(by[0], a);
    assert!(s.audit_by("rule_of_two", "run-3").await.unwrap().is_empty());
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
}

/// Пустой журнал: цепочка цела, записей нет.
#[tokio::test]
async fn empty_audit_verifies() {
    let s = open("audit-empty");
    assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
    assert_eq!(s.audit_entries(0, 10).await.unwrap(), vec![]);
    assert_eq!(s.last_audit("").await.unwrap(), None);
}

/// Журналы R1-B1 (схема 2, golden `za-agent/tests/golden/r1b1_v1`) открываются: миграция 3
/// применяется к копии один раз, run и прерывание на месте, аудит пишется; повторное
/// открытие ничего не меняет.
#[tokio::test]
async fn migration_3_opens_golden_r1b1_journals() {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../za-agent/tests/golden/r1b1_v1");
    for name in ["approval", "mid_step"] {
        let src = golden.join(name);
        let d = dir(&format!("golden-{name}"));
        std::fs::copy(src.join("store/journal.db"), d.join("journal.db")).unwrap();
        assert_eq!(user_version(&d), 2, "{name}: фикстура не схемы 2");
        let run: RunId = serde_json::from_value(json!(
            std::fs::read_to_string(src.join("run.txt")).unwrap().trim()
        ))
        .unwrap();
        let events = {
            let s = ProjectStore::open(&d).unwrap();
            assert!(s.get_run(run).await.unwrap().is_some(), "{name}");
            let events = s.read_run(run, Seq(0), usize::MAX).await.unwrap();
            assert!(!events.is_empty(), "{name}");
            if let Ok(id) = std::fs::read_to_string(src.join("interrupt.txt")) {
                let audit = vec![n("user", "approval.resolved", id.trim(), json!({}))];
                assert!(
                    s.resolve_with_audit(id.trim(), json!({"approved": true}), audit)
                        .await
                        .unwrap()
                );
            } else {
                s.append_audit(n("user", "grant.added", "/x", json!({})))
                    .await
                    .unwrap();
            }
            assert_eq!(s.verify_audit().await.unwrap(), Ok(()));
            events
        };
        assert_eq!(user_version(&d), 5, "{name}");
        // Повторное открытие: миграция не повторяется, данные и цепочка те же.
        let s = ProjectStore::open(&d).unwrap();
        assert_eq!(user_version(&d), 5, "{name}");
        let again = s.read_run(run, Seq(0), usize::MAX).await.unwrap();
        assert!(again.len() >= events.len(), "{name}: пропали события");
        assert_eq!(again[..events.len()], events[..], "{name}");
        assert_eq!(s.audit_entries(0, 10).await.unwrap().len(), 1, "{name}");
        assert_eq!(s.verify_audit().await.unwrap(), Ok(()), "{name}");
    }
}
