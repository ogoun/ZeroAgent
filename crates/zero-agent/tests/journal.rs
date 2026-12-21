//! Журнал проекта из бинарника: открытие с ограниченным повтором на `Locked`, выгрузка
//! событий run (`journal export`), аудит ответа на прерывание (`answer`, `audit`, R1-C1 D91)
//! и сообщение о журнале, занятом запущенным run.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use za_protocol::{Actor, EventKind, NewEvent, RunId, RunRole, Seq};
use za_store::{AuditEntry, INTERRUPT_RESOLVED, NewRun, ProjectStore, StoreError};
use zero_agent::journal::open_retrying;

mod support;
use support::process::{Env, env_in, unique_dir};

fn dir(name: &str) -> PathBuf {
    unique_dir("zero-agent-journal", name)
}

/// Чистые `ZA_HOME` и проект теста.
fn env(name: &str) -> Env {
    env_in("zero-agent-journal", name, "")
}

#[test]
fn terminal_language_preserves_trust_and_permission_keys() {
    let e = env("terminal-lang");
    std::fs::write(e.project.join("AGENTS.md"), "Use this folder").unwrap();
    for (vars, trust, intro, mode) in [
        (
            &[][..],
            "Trust this folder?",
            "Type a task",
            "Ask before edits",
        ),
        (
            &[("ZA_LANG", "ru")][..],
            "Доверять этой папке?",
            "Введите задачу",
            "Правки и команды",
        ),
    ] {
        let out = e.command_input(&[], "/help\n/trust\nn\n/mode\n\n/exit\n", vars);
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.contains(&format!("{trust} [y/N]")), "{out:?}");
        assert!(out.stderr.contains(intro), "{out:?}");
        assert!(out.stderr.contains(mode), "{out:?}");
        assert!(out.stderr.contains("/memory full"), "{out:?}");
    }
}

#[test]
fn articles_survive_a_process_restart_and_deny_reuse_of_a_finished_plan() {
    let e = env("articles-restart");
    let file = e.project.join("корпус 1.jsonl");
    let data = "{\"text\":\"Карта звёзд private-article\"}\n".repeat(200);
    std::fs::write(&file, &data).unwrap();
    assert_eq!(e.trust().code(), Some(0));
    let first = e.dialog("/articles --step корпус 1.jsonl | карта\n/exit\n", &[]);
    assert_eq!(first.code(), Some(0), "{first:?}");
    assert!(first.stderr.contains("Разобрано 100 из 200"), "{first:?}");
    let id = first
        .stderr
        .split("/articles --next ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let next = format!("/articles --next {id} корпус 1.jsonl | луна\n/exit\n");
    let finished = e.dialog(&next, &[]);
    assert!(
        finished
            .stderr
            .contains("Версия 1 · строки 1–100 · совпадения в 100 из 100"),
        "{finished:?}"
    );
    assert!(
        finished
            .stderr
            .contains("Версия 2 · строки 101–200 · совпадения в 0 из 100"),
        "{finished:?}"
    );
    assert!(!finished.stderr.contains("private-article"));
    let repeated = e.dialog(&next, &[]);
    assert!(
        repeated.stderr.contains("состояние очереди изменились"),
        "{repeated:?}"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), data);
}

#[test]
fn articles_withdraw_all_remaining_rows_across_processes() {
    let e = env("articles-skip");
    std::fs::write(
        e.project.join("in.jsonl"),
        "{\"text\":\"тест\"}\n".repeat(103),
    )
    .unwrap();
    assert_eq!(e.trust().code(), Some(0));
    let paused = e.dialog("/articles --step in.jsonl | тест\n/exit\n", &[]);
    let id = paused
        .stderr
        .split("/articles --next ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let cmd = format!("/articles --next {id} --skip 101-103 in.jsonl | ТЕСТ\n/exit\n");
    let out = e.dialog(&cmd, &[]);
    assert!(
        out.stderr
            .contains("фраза прежняя · сохранено 100 · к выполнению 0 · отменено 3"),
        "{out:?}"
    );
    assert!(!out.stderr.contains("Пауза."));
    assert!(
        e.dialog(&cmd, &[])
            .stderr
            .contains("Состав подборки или состояние очереди изменились")
    );
    let db = rusqlite::Connection::open_with_flags(
        e.journal_dir().join("journal.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let unleased:i64=db.query_row("SELECT count(*) FROM work_items WHERE state='draft' AND lease_owner IS NULL AND lease_epoch=0",
        [],|r|r.get(0)).unwrap();
    assert_eq!(unleased, 3);
}

#[test]
fn articles_reject_paths_and_bad_documents_before_scheduling() {
    let e = env("articles-filter");
    assert_eq!(e.trust().code(), Some(0));
    std::fs::write(e.project.join("broken.jsonl"), "{\"text\":\"x\"}\n{}\n").unwrap();
    let o = e.dialog(
        "/articles ../bad.jsonl | alpha\n/articles .hidden.jsonl | alpha\n/articles broken.jsonl | alpha\n/exit\n",
        &[],
    );
    assert!(o.stderr.contains("Введите /articles"), "{o:?}");
    assert!(o.stderr.contains("недоступен для просмотра"), "{o:?}");
    assert!(o.stderr.contains("с 1–200 статьями"), "{o:?}");
    assert!(!o.stderr.contains("Разобрано"));
    let path = e.journal_dir().join("journal.db");
    if path.exists() {
        let db =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let scheduled: i64 = db
            .query_row(
                "SELECT (SELECT count(*) FROM runs) + (SELECT count(*) FROM work_items)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(scheduled, 0);
    }
}

#[test]
fn sqlx_preview_is_offline_and_never_applies_pending_sql() {
    let e = env("sqlx");
    let dir = e.project.join("migrations");
    std::fs::create_dir(&dir).unwrap();
    let db = e.project.join("project.sqlite");
    let run = |arg: &str| e.run(&["migrations", "--project", e.project_arg(), arg, "--json"]);
    assert_eq!(run("project.sqlite").code(), Some(1));
    assert!(!db.exists());
    let script = b"CREATE TABLE private_data(id INTEGER);";
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE unrelated(n);").unwrap();
    std::fs::write(dir.join("1_private_description.sql"), script).unwrap();
    std::fs::write(dir.join("3_test.up.sql"), "DROP TABLE private_data;").unwrap();
    std::fs::write(dir.join("3_test.down.sql"), "SELECT 0;").unwrap();
    std::fs::write(dir.join("02_test.sql"), "INVALID SQL").unwrap();
    let read = || {
        let out = run("project.sqlite");
        assert_eq!(out.code(), Some(0), "{out:?}");
        assert!(!format!("{out:?}").contains("private"));
        serde_json::from_str::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(read()["pending"], json!([1, 2, 3]));
    conn.execute_batch("CREATE TABLE _sqlx_migrations(version BIGINT PRIMARY KEY, description TEXT NOT NULL, installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,success BOOLEAN NOT NULL,checksum BLOB NOT NULL,execution_time BIGINT NOT NULL);").unwrap();
    conn.execute("INSERT INTO _sqlx_migrations (version,description,success,checksum,execution_time) VALUES(1,'private_value',1,?1,10)", [ring::digest::digest(&ring::digest::SHA384,script).as_ref()]).unwrap();
    drop(conn);
    let before = std::fs::read(&db).unwrap();
    let result = read();
    assert_eq!(result["pending"], json!([2, 3]));
    assert_eq!(result["applied"], 1);
    assert_eq!(result["pending_bytes"], 35);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert_eq!(std::fs::read_dir(&e.project).unwrap().count(), 2);
    assert!(!e.journal_dir().exists());
    let fail = |arg: &str, state: &str| {
        let out = run(arg);
        assert_eq!(out.code(), Some(1), "{out:?}");
        assert_eq!(
            serde_json::from_str::<Value>(&out.stdout).unwrap()["state"],
            state,
            "{out:?}"
        );
        assert!(!format!("{out:?}").contains("private"));
    };
    for arg in [
        "../project.sqlite",
        "./project.sqlite",
        db.to_str().unwrap(),
        ".hidden/test.db",
    ] {
        fail(arg, "path");
    }
    let wal = e.project.join("project.sqlite-wal");
    std::fs::write(&wal, []).unwrap();
    fail("project.sqlite", "sidecar");
    std::fs::remove_file(wal).unwrap();
    std::fs::write(dir.join("2_duplicate.sql"), "").unwrap();
    fail("project.sqlite", "scripts");
    std::fs::remove_file(dir.join("2_duplicate.sql")).unwrap();
    let first = dir.join("1_private_description.sql");
    std::fs::write(&first, "changed").unwrap();
    fail("project.sqlite", "checksum");
    std::fs::remove_file(&first).unwrap();
    fail("project.sqlite", "missing");
    std::fs::write(first, script).unwrap();
    assert_eq!(e.trust().code(), Some(0));
    let out = e.dialog("/migrations project.sqlite\n/exit\n", &[]);
    assert!(out.stderr.contains("Ожидают применения (2)"), "{out:?}");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("UPDATE _sqlx_migrations SET success=0;")
        .unwrap();
    fail("project.sqlite", "dirty");
    conn.execute_batch("DROP TABLE _sqlx_migrations; CREATE VIEW _sqlx_migrations AS SELECT 1 AS version, 1 AS success, X'FF' AS checksum;").unwrap();
    fail("project.sqlite", "database");
    drop(conn);
    let mut invalid = before;
    invalid[18..20].fill(2);
    std::fs::write(db, invalid).unwrap();
    fail("project.sqlite", "database");
}

#[test]
fn sqlx_preview_rejects_indirect_files_and_ambiguous_migrations() {
    let e = env("sqlx-tree");
    let dir = e.project.join("migrations");
    std::fs::create_dir(&dir).unwrap();
    let db = e.project.join("data.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE data(id)")
        .unwrap();
    let check = |file: &str, state: &str| {
        let out = e.run(&["migrations", file, "--project", e.project_arg(), "--json"]);
        let value: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(value["state"], state, "{out:?}");
    };
    check("data.db", "ok");
    let rollback = dir.join("9_other.down.sql");
    std::fs::write(&rollback, "SELECT 1;").unwrap();
    check("data.db", "scripts");
    std::fs::remove_file(rollback).unwrap();
    let large = dir.join("1_x.sql");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    check("data.db", "scripts");
    std::fs::write(&large, [0xff]).unwrap();
    check("data.db", "scripts");
    std::fs::remove_file(large).unwrap();
    let actual = e.project.join("actual");
    std::fs::create_dir(&actual).unwrap();
    std::fs::copy(&db, actual.join("inner.db")).unwrap();
    support::process::dir_link(&e.project.join("via"), &actual);
    check("via/inner.db", "path");
    std::fs::remove_dir(&dir).unwrap();
    support::process::dir_link(&dir, &actual);
    check("data.db", "scripts");
    assert!(!e.journal_dir().exists());
}

#[test]
fn offline_doctor_fixes_only_known_journals_after_a_verified_backup() {
    let e = env("doctor-fix");
    let args = [
        "doctor",
        "--journal",
        "--fix",
        "--project",
        e.project_arg(),
        "--json",
    ];
    let dir = e.journal_dir();
    let db = dir.join("journal.db");
    assert_ne!(e.run(&["doctor", "--fix"]).code(), Some(0));
    let run = |code| {
        let out = e.run(&args);
        assert_eq!(out.code(), Some(code), "{out:?}");
        serde_json::from_str::<Value>(&out.stdout).unwrap()
    };
    assert!(run(0)["schema"]["current"].is_null());
    assert!(!dir.exists());
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../za-agent/tests/golden/r1b1_v1/mid_step/store/journal.db");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&fixture, &db).unwrap();
    let lock = std::fs::File::create(dir.join("journal.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(run(1)["journal"]["status"], "fail");
    drop(lock);
    assert!(za_store::backup::list(&dir).unwrap().is_empty());
    assert_eq!(
        std::fs::read(&fixture).unwrap(),
        std::fs::read(&db).unwrap()
    );
    let read_events = |path: &std::path::Path| {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let mut stmt = conn.prepare("SELECT * FROM events ORDER BY seq").unwrap();
        let cols = stmt.column_count();
        stmt.query_map([], |row| {
            (0..cols)
                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = read_events(&db);
    assert!(!before.is_empty());
    let report = run(0);
    assert_eq!(report["journal"]["status"], "ok");
    assert_eq!(report["schema"]["current"], report["schema"]["supported"]);
    assert_eq!(report["repair"]["from"], 2);
    assert_eq!(report["repair"]["applied"], json!([3, 4, 5]));
    let name = report["repair"]["backup"].as_str().unwrap();
    assert!(name.starts_with("backup-v2-"));
    let dest = dir.join("verified");
    za_store::backup::restore(&dir, name, &dest).unwrap();
    assert_eq!(
        za_store::backup::schema_plan(&dest).unwrap().current,
        Some(2)
    );
    for path in [db, dest.join("journal.db")] {
        assert_eq!(read_events(&path), before);
    }
    assert!(run(0).get("repair").is_none());
    assert_eq!(za_store::backup::list(&dir).unwrap(), [name]);
}

#[test]
fn offline_doctor_fix_rejects_unknown_schemas_or_invalid_blobs_without_writes() {
    for (name, sql) in [
        ("unversioned", "PRAGMA user_version=0"),
        ("newer", "PRAGMA user_version=99"),
        ("foreign", "CREATE TABLE audit(unrelated TEXT)"),
        ("broken-blob", "UPDATE blobs SET path_or_data=x'010203'"),
    ] {
        let e = env(name);
        let dir = e.journal_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("journal.db");
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../za-agent/tests/golden/r1b1_v1/mid_step/store/journal.db");
        std::fs::copy(fixture, &db).unwrap();
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(sql).unwrap();
        if name == "broken-blob" {
            assert!(conn.changes() > 0)
        }
        drop(conn);
        let before = std::fs::read(&db).unwrap();
        let out = e.run(&[
            "doctor",
            "--journal",
            "--fix",
            "--project",
            e.project_arg(),
            "--json",
        ]);
        assert_eq!(out.code(), Some(1), "{out:?}");
        let report: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(report["journal"]["status"], "fail");
        assert!(report.get("repair").is_none());
        assert!(za_store::backup::list(&dir).unwrap().is_empty());
        assert_eq!(std::fs::read(db).unwrap(), before);
    }
}

#[test]
fn offline_doctor_localizes_human_output_and_keeps_json_stable() {
    let e = env("doctor-language");
    let plain = ["doctor", "--journal", "--project", e.project_arg()];
    let english = e.run_env(&plain, &[], &["ZA_LANG"]);
    let russian = e.run_with(&plain, &[("ZA_LANG", "ru")]);
    assert_eq!(english.code(), Some(0), "{english:?}");
    assert_eq!(russian.code(), Some(0), "{russian:?}");
    assert!(
        english.stdout.contains("journal has not been created yet"),
        "{english:?}"
    );
    assert!(
        russian.stdout.contains("журнал ещё не создан"),
        "{russian:?}"
    );
    let mut args = plain.to_vec();
    args.push("--json");
    let default_json = e.run_env(&args, &[], &["ZA_LANG"]);
    let russian_json = e.run_with(&args, &[("ZA_LANG", "ru")]);
    assert_eq!(default_json.code(), Some(0));
    assert_eq!(default_json.stdout, russian_json.stdout);
    let parsed: Value = serde_json::from_str(&default_json.stdout).unwrap();
    assert_eq!(parsed["journal"]["status"], "ok");
    assert!(!e.journal_dir().exists());
}

#[test]
fn offline_doctor_previews_migrations_without_opening_a_writer() {
    let e = env("doctor-schema");
    let args = [
        "doctor",
        "--journal",
        "--project",
        e.project_arg(),
        "--json",
    ];
    let dir = e.journal_dir();
    let path = dir.join("journal.db");
    let first = e.run(&args);
    assert_eq!(first.code(), Some(0), "{first:?}");
    let fresh: Value = serde_json::from_str(&first.stdout).unwrap();
    assert_eq!(fresh["journal"]["status"], "ok");
    assert!(fresh["schema"]["current"].is_null());
    assert!(!dir.exists());
    assert!(fresh.get("models").is_none());
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../za-agent/tests/golden/r1b1_v1/mid_step/store/journal.db");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&fixture, &path).unwrap();
    let old = e.run(&args);
    assert_eq!(old.code(), Some(0), "{old:?}");
    let preview: Value = serde_json::from_str(&old.stdout).unwrap();
    assert_eq!(preview["journal"]["status"], "warn");
    assert_eq!(preview["schema"]["current"], 2);
    assert_eq!(preview["schema"]["pending"], json!([3, 4, 5]));
    assert_eq!(preview["schema"]["backup_required"], true);
    assert_eq!(
        std::fs::read(&fixture).unwrap(),
        std::fs::read(&path).unwrap()
    );
    assert!(!dir.join("journal.lock").exists());
    assert!(za_store::backup::list(&dir).unwrap().is_empty());
    std::fs::write(&path, b"not a database").unwrap();
    let corrupt = e.run(&args);
    assert_eq!(corrupt.code(), Some(1), "{corrupt:?}");
    let failed: Value = serde_json::from_str(&corrupt.stdout).unwrap();
    assert_eq!(failed["journal"]["status"], "fail");
    assert_eq!(std::fs::read(path).unwrap(), b"not a database");
}

#[test]
fn memory_activity_only_exposes_closed_refusal_codes_on_refused_tools() {
    let e = env("memory-refusal");
    with_run(&e, async |s, id| {
        for body in [
            json!({"op":"read","outcome":"refused","refusal":"access_or_reference","message":"private-doc"}),
            json!({"op":"read","outcome":"refused","refusal":"private-explanation"}),
            json!({"op":"read","outcome":"refused","refusal":{"arguments":null}}),
            json!({"op":"read","outcome":"refused"}),
            json!({"op":"read","outcome":"read","refusal":"timeout"}),
        ] {
            let mut item = event(id, body);
            item.actor = Actor::Tool;
            item.kind = EventKind::MemoryTool;
            s.append(item).await.unwrap();
        }
    });
    let report = e.run(&["memory", "activity", "--project", e.project_arg(), "--json"]);
    assert_eq!(report.code(), Some(0), "{report:?}");
    assert!(!report.stdout.contains("private-"));
    let data: Value = serde_json::from_str(&report.stdout).unwrap();
    let rows = data["items"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["refusal"], "access_or_reference");
    assert!(rows[1..].iter().all(|row| row.get("refusal").is_none()));
}

#[test]
fn memory_activity_is_local_bounded_and_exposes_only_protocol_fields() {
    let e = env("memory-report");
    let report = || e.run(&["memory", "activity", "--project", e.project_arg(), "--json"]);
    assert_eq!(report().stdout.trim(), "null");
    assert!(!e.journal_dir().exists());
    let (run, ()) = with_run(&e, async |s, id| {
        for i in 0..103 {
            let mut item = event(
                id,
                json!({"event":"prompt","state":"hits","tokens":i,
                "warnings":["private-warning"],"text":"private-text"}),
            );
            item.kind = EventKind::MemoryRecall;
            s.append(item).await.unwrap();
        }
        for (kind, body) in [
            (
                EventKind::MemoryWrite,
                json!({"op":"checkpoint","kind":"task","outcome":"written","rev":8,"reference":"private-id"}),
            ),
            (
                EventKind::MemorySnapshotSent,
                json!({"trigger":"session_end","sent":false,"warnings":["private-error"]}),
            ),
            (
                EventKind::MemoryTool,
                json!({"op":"private-op","outcome":"private-outcome","tokens":"private-count"}),
            ),
        ] {
            let mut item = event(id, body);
            if kind == EventKind::MemoryTool {
                item.actor = Actor::Tool;
            }
            item.kind = kind;
            s.append(item).await.unwrap();
        }
    });
    let first = report();
    assert_eq!(first.code(), Some(0), "{first:?}");
    assert!(!first.stdout.contains("private-"));
    let data: Value = serde_json::from_str(&first.stdout).unwrap();
    assert_eq!(data["root"], json!(run));
    let entries = data["items"].as_array().unwrap();
    assert_eq!(entries.len(), 100);
    assert_eq!(entries[96]["tokens"], 102);
    assert_eq!(entries[96]["warnings"], 1);
    assert_eq!(entries[97]["outcome"], "written");
    assert_eq!(entries[97]["rev"], 8);
    assert_eq!(entries[98]["outcome"], "not_confirmed");
    assert_eq!(entries[99]["outcome"], "unknown");
    let before = data["before"].as_u64().unwrap().to_string();
    let second = e.run(&[
        "memory",
        "activity",
        "--project",
        e.project_arg(),
        "--run",
        &run.to_string(),
        "--before",
        &before,
        "--json",
    ]);
    let tail: Value = serde_json::from_str(&second.stdout).unwrap();
    assert_eq!(tail["items"].as_array().unwrap().len(), 6);
    assert_eq!(
        tail["items"][5]["seq"].as_u64().unwrap() + 1,
        entries[0]["seq"].as_u64().unwrap()
    );
    assert!(tail["before"].is_null());
}

#[test]
fn next_journal_only_allows_compatible_reports() {
    let e = env("doctor-next-schema");
    let (run, ()) = with_run(&e, async |_, _| ());
    let dir = e.journal_dir();
    let next = za_store::backup::schema_plan(&dir).unwrap().supported + 1;
    rusqlite_exec(
        &e,
        &format!("ALTER TABLE runs ADD COLUMN future TEXT; PRAGMA user_version={next}"),
    );
    let path = dir.join("journal.db");
    let original = std::fs::read(&path).unwrap();
    let doctor = || {
        let out = e.run(&[
            "doctor",
            "--journal",
            "--project",
            e.project_arg(),
            "--json",
        ]);
        assert_eq!(out.code(), Some(1), "{out:?}");
        serde_json::from_str::<Value>(&out.stdout).unwrap()
    };
    let preview = doctor();
    assert_eq!(preview["schema"]["next_schema_reports"], true);
    assert!(
        preview["journal"]["detail"]
            .as_str()
            .unwrap()
            .contains("bfg cost")
    );
    for cmd in ["progress", "cost"] {
        let out = e.run(&[cmd, "--project", e.project_arg(), "--json"]);
        assert_eq!(out.code(), Some(0), "{out:?}");
        assert_eq!(
            serde_json::from_str::<Value>(&out.stdout).unwrap()["root"],
            json!(run)
        );
    }
    assert_eq!(original, std::fs::read(&path).unwrap());
    assert!(za_store::backup::list(&dir).unwrap().is_empty());
    rusqlite_exec(&e, "ALTER TABLE usage RENAME COLUMN cached TO lost");
    assert_eq!(doctor()["schema"]["next_schema_reports"], false);
    for cmd in ["progress", "cost"] {
        assert_ne!(
            e.run(&[cmd, "--project", e.project_arg(), "--json"]).code(),
            Some(0)
        );
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

/// Журнал проекта `e` с одним run; `f` дописывает в него, пока хранилище открыто.
fn with_run<T>(e: &Env, f: impl AsyncFnOnce(&ProjectStore, RunId) -> T) -> (RunId, T) {
    let rt = rt();
    let store = ProjectStore::open(&e.journal_dir()).unwrap();
    let run = RunId::new();
    rt.block_on(async {
        store
            .create_run(NewRun {
                id: run,
                project_id: "p".into(),
                parent_id: None,
                role: RunRole::Top,
                model_profile: None,
            })
            .await
            .unwrap();
        let out = f(&store, run).await;
        (run, out)
    })
}

#[test]
fn peer_control_replays_after_restart_and_rejects_reuse() {
    use za_protocol::{RunStatus, audit_action};
    use za_store::StopAction::{Cancel, Pause};
    let e = env("peer-control");
    let id = uuid::Uuid::now_v7();
    let (run, first) = with_run(&e, async |store, run| {
        store.set_status(run, RunStatus::Running, 0).await.unwrap();
        let req = store
            .request_peer_stop("alpha", id, run, 1, Pause)
            .await
            .unwrap();
        store.set_status(run, RunStatus::Pausing, 1).await.unwrap();
        req
    });
    let store = ProjectStore::open(&e.journal_dir()).unwrap();
    rt().block_on(async {
        assert_eq!(
            store
                .request_peer_stop("alpha", id, run, 1, Pause)
                .await
                .unwrap(),
            first
        );
        for (peer, generation, action) in [
            ("alpha", 2, Pause),
            ("alpha", 1, Cancel),
            ("beta", 1, Pause),
        ] {
            assert!(
                store
                    .request_peer_stop(peer, id, run, generation, action)
                    .await
                    .is_err()
            );
        }
        let old = uuid::Uuid::from_u128(0x7000_8000_0000_0000_0001);
        assert!(
            store
                .request_peer_stop("alpha", old, run, 2, Pause)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .audit_by(audit_action::PEER_CONTROL, &id.to_string())
                .await
                .unwrap()
                .len(),
            1
        );
        store.verify_audit().await.unwrap().unwrap();
    });
}

fn event(run: RunId, payload: Value) -> NewEvent {
    NewEvent {
        run_id: run,
        parent_seq: None,
        actor: Actor::Runtime,
        kind: EventKind::TurnStarted,
        payload,
        tainted: false,
    }
}

fn answer(e: &Env, interrupt: &str, flag: &str) -> support::process::Out {
    e.run(&[
        "answer",
        "--project",
        e.project_arg(),
        "--interrupt",
        interrupt,
        flag,
    ])
}

/// Отдельный процесс держит настоящий журнал открытым. Ровно в указанной
/// точке передаёт родителю номер запуска и команду, затем ждёт убийства.
/// Если тест-родитель исчезнет, чтение stdin вернёт EOF.
fn stop_writer(stage: &str) {
    use za_protocol::RunStatus;
    use za_store::StopAction;
    let project = std::env::current_dir().unwrap();
    let e = Env {
        home: project.parent().unwrap().join("home"),
        project,
    };
    let (action, stage): (StopAction, u8) = serde_json::from_str(stage).unwrap();
    with_run(&e, async |store, id| {
        store.set_status(id, RunStatus::Running, 0).await.unwrap();
        let req = store.request_stop(id, 1, action).await.unwrap();
        if stage >= 1 {
            let status = match action {
                StopAction::Pause => RunStatus::Pausing,
                StopAction::Cancel => RunStatus::Cancelling,
                StopAction::Resume | StopAction::Correct => {
                    unreachable!("отдельное продолжение доступно только исполнителю")
                }
            };
            store.set_status(id, status, 1).await.unwrap();
        }
        if stage == 2 {
            let mut applied = event(id, json!(req));
            applied.kind = EventKind::ControlApplied;
            store.append_durable(applied).await.unwrap();
        }
        assert_eq!(store.pending_stops().await.unwrap(), vec![(id, action)]);
        std::fs::write("receipt.tmp", json!([id, req.command]).to_string()).unwrap();
        std::fs::rename("receipt.tmp", "receipt.json").unwrap();
        std::io::stdin().read_line(&mut String::new()).unwrap();
    });
}

fn kill_after_receipt(e: &Env, action: za_store::StopAction, stage: u8) -> (RunId, String) {
    use std::process::{Command, Stdio};
    let mut child = support::process::strip_private_env(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "resume_settles_pending_operator_command_without_model_config",
            ])
            .current_dir(&e.project)
            .env("BFG_TEST_STOP_WRITER", json!([action, stage]).to_string())
            .stdin(Stdio::piped()),
    )
    .spawn()
    .unwrap();
    let receipt = e.project.join("receipt.json");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !receipt.exists() {
        if let Some(exit) = child.try_wait().unwrap() {
            panic!("процесс записи завершился до квитанции: {exit}");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("нет квитанции {action:?} на этапе {stage}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap()
}

#[test]
fn resume_settles_pending_operator_command_without_model_config() {
    use za_protocol::RunStatus;
    use za_store::StopAction;
    if let Ok(stage) = std::env::var("BFG_TEST_STOP_WRITER") {
        return stop_writer(&stage);
    }
    for (action, code, expected) in [
        (StopAction::Cancel, 6, RunStatus::Cancelled),
        (StopAction::Pause, 4, RunStatus::Paused),
    ] {
        for stage in 0..=2 {
            let e = env("offline-control");
            let (run, command) = kill_after_receipt(&e, action, stage);
            let out = e.run(&[
                "run",
                "--project",
                e.project_arg(),
                "--resume",
                &run.to_string(),
            ]);
            assert_eq!(out.code(), Some(code), "{out:?}");
            let store = e.store();
            rt().block_on(async {
                assert_eq!(store.get_run(run).await.unwrap().unwrap().status, expected);
                assert!(store.pending_stops().await.unwrap().is_empty());
                let events = store.read_run(run, Seq(0), usize::MAX).await.unwrap();
                let controls: Vec<_> = events
                    .iter()
                    .filter(|e| {
                        matches!(
                            e.kind,
                            EventKind::ControlRequested
                                | EventKind::ControlAck
                                | EventKind::ControlApplied
                        )
                    })
                    .collect();
                assert_eq!(
                    controls.iter().map(|e| &e.kind).collect::<Vec<_>>(),
                    [
                        &EventKind::ControlRequested,
                        &EventKind::ControlAck,
                        &EventKind::ControlApplied,
                        &EventKind::ControlAck
                    ]
                );
                for entry in &controls {
                    assert_eq!(entry.payload["command"], command);
                    assert_eq!(entry.payload["action"], json!(action));
                    assert_eq!(entry.payload["generation"], 1);
                }
                assert_eq!(controls[1].payload["status"], "pending_safe_point");
                assert_eq!(controls[3].payload["status"], "applied");
                let report = za_store::progress::read(&e.journal_dir(), Some(run), None, 1)
                    .unwrap()
                    .unwrap();
                assert_eq!(report.stops.len(), 1);
                assert_eq!(report.stops[0].request.command, command);
                assert_eq!(report.stops[0].request.action, action);
                assert_eq!(report.stops[0].status, za_store::StopStatus::Applied);
                assert!(
                    store
                        .latest_event(run, EventKind::ModelRequest)
                        .await
                        .unwrap()
                        .is_none()
                );
            });
        }
    }
}

#[test]
fn open_waits_for_lock_release() {
    let d = dir("released");
    let held = ProjectStore::open(&d).unwrap();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        drop(held);
    });
    let s = open_retrying(&d);
    t.join().unwrap();
    assert!(s.is_ok(), "{s:?}");
}

#[test]
fn open_gives_up_after_bounded_retries() {
    let d = dir("held");
    let _held = ProjectStore::open(&d).unwrap();
    let start = Instant::now();
    assert!(matches!(open_retrying(&d), Err(StoreError::Locked)));
    let spent = start.elapsed();
    assert!(spent >= Duration::from_millis(2900), "{spent:?}");
    assert!(spent < Duration::from_secs(20), "{spent:?}");
}

/// Токен памяти в событии, записанном мимо маски run, — выгрузка маскирует его шаблоном
/// `zam_` (R1-M D144: `journal export` маскирует только шаблонами — журнал маскировался при
/// записи, известных значений у выгрузки нет). Тело — из частей (GitHub push protection).
fn token() -> String {
    ["zam", "_", "Qe4Rt8Yu2Io6Pa1Sd5Fg", "9Hj3Kl7Zx0Cv4Bn8Mq2W"].concat()
}

#[test]
fn journal_export_atif_keeps_nested_metrics_and_masks_all_text() {
    let e = env("atif");
    let secret = token();
    let masked = secret.clone();
    let (run, child) = with_run(&e, async move |store, id| {
        let child = RunId::new();
        store
            .create_run(NewRun {
                id: child,
                project_id: "p".into(),
                parent_id: Some(id),
                role: RunRole::Worker,
                model_profile: Some("local".into()),
            })
            .await
            .unwrap();
        store
            .append(NewEvent {
                kind: EventKind::ReviewPlanned,
                ..event(id, json!({"audit":true, "child":child,"worker_steps":2}))
            })
            .await
            .unwrap();
        for (run, input) in [(id, 50), (child, 10)] {
            let seq = store.read_run(run, Seq(0), 1).await.unwrap()[0].seq;
            store
                .save_snapshot(
                    run,
                    seq,
                    json!({"task":format!("check {masked}"),"memory":{"text":"hidden-context"}}),
                )
                .await
                .unwrap();
            for (kind, payload) in [
                (
                    EventKind::ModelRequest,
                    json!({"effect_key":"m","endpoint":"local","messages":["hidden-input"]}),
                ),
                (
                    EventKind::ModelUsage,
                    json!({"effect_key":"m","usage":{"input":input,"output":4,"cached":3}}),
                ),
                (
                    EventKind::EffectReceipt,
                    json!({"key":"m","result":{"outcome":"ok","value":{"message":{"parts":[{"reasoning":{"text":"hidden-reasoning"}},{"text":"ok"}]}}}}),
                ),
                (
                    EventKind::ToolStarted,
                    json!({"effect_key":"t","name":"read","call_id":"read-1","arguments":{"path":masked}}),
                ),
                (
                    EventKind::EffectReceipt,
                    json!({"key":"t","result":{"outcome":"ok","value":{"content":masked,"is_error":false}}}),
                ),
            ] {
                store
                    .append(NewEvent {
                        kind,
                        ..event(run, payload)
                    })
                    .await
                    .unwrap();
            }
        }
        child
    });
    let report = za_store::progress::read(&e.journal_dir(), Some(child), None, 1)
        .unwrap()
        .unwrap();
    let summary = report.agents[0].review.as_ref().unwrap();
    assert_eq!(summary.selected, 1);
    assert!(summary.requests.is_none());
    assert!(
        serde_json::to_value(summary)
            .unwrap()
            .get("recommended")
            .is_none()
    );
    let export = |id: RunId| {
        e.run(&[
            "journal",
            "export",
            "--project",
            e.project_arg(),
            "--run",
            &id.to_string(),
            "--format",
            "atif",
        ])
    };
    let out = export(run);
    assert_eq!(out.code(), Some(0), "{:?}", out.stderr);
    assert!(!out.stdout.contains(&secret[4..]));
    assert!(!out.stdout.contains("hidden-"));
    let doc: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(doc["schema_version"], "ATIF-v1.8");
    assert_eq!(doc["trajectory_id"], run.to_string());
    assert_eq!(doc["session_id"], run.to_string());
    assert_eq!(doc["final_metrics"]["total_prompt_tokens"], 50);
    assert_eq!(doc["final_metrics"]["total_cached_tokens"], 3);
    assert_eq!(doc["final_metrics"]["total_completion_tokens"], 4);
    assert!(doc["final_metrics"].get("total_cost_usd").is_none());
    let nested = &doc["subagent_trajectories"][0];
    assert_eq!(nested["trajectory_id"], child.to_string());
    assert_eq!(nested["session_id"], run.to_string());
    assert_eq!(nested["final_metrics"]["total_prompt_tokens"], 10);
    for trajectory in [&doc, nested] {
        let steps = trajectory["steps"].as_array().unwrap();
        assert_eq!(trajectory["final_metrics"]["total_steps"], steps.len());
        for (i, s) in steps.iter().enumerate() {
            assert_eq!(s["step_id"], i + 1);
        }
        let agent = steps.iter().find(|s| s["source"] == "agent").unwrap();
        assert_eq!(agent["message"], "ok");
        assert_eq!(agent["tool_calls"][0]["function_name"], "read");
        assert_eq!(
            agent["observation"]["results"][0]["source_call_id"],
            "read-1"
        );
        assert_eq!(
            agent["observation"]["results"][0]["content"],
            "[secret masked: zam_token]"
        );
    }
    assert!(doc["steps"].as_array().unwrap().iter().any(
        |s| s["observation"]["results"][0]["subagent_trajectory_ref"][0]["trajectory_id"]
            == child.to_string()
    ));
    let sub: Value = serde_json::from_str(&export(child).stdout).unwrap();
    assert_eq!(sub["trajectory_id"], child.to_string());
    assert!(sub.get("subagent_trajectories").is_none());
    assert_eq!(export(run).stdout, out.stdout);
}

#[test]
fn journal_atif_separates_boundary_and_incomplete_usage() {
    let e = env("atif-missing");
    let (run, ()) = with_run(&e, async |s, id| {
        for (kind, payload) in [
            (
                EventKind::ReviewPlanned,
                json!({"decision":{"recommended":2,"selected":1}}),
            ),
            (
                EventKind::ReviewMeasured,
                json!({"requests":8,"elapsed_ms":500}),
            ),
            (
                EventKind::ReviewPlanned,
                json!({"audit":true,"child":RunId::new()}),
            ),
            (EventKind::ModelRequest, json!({"effect_key":"a"})),
            (
                EventKind::ModelUsage,
                json!({"effect_key":"a","usage":{"input":100,"output":2,"cached":0}}),
            ),
            (
                EventKind::InterruptOpened,
                json!({"payload":{"name":"request_grant","reasons":["outside_project"],"paths":[{"inside":false}]}}),
            ),
            (
                EventKind::InterruptOpened,
                json!({"payload":{"name":"read","reasons":["outside_project"],"paths":[{"inside":false}]}}),
            ),
            (
                EventKind::InterruptOpened,
                json!({"payload":{"name":"read","reasons":["outside_project"],"paths":[]}}),
            ),
            (
                EventKind::BoundaryOutside,
                json!({"paths":[{"granted":true}]}),
            ),
            (
                EventKind::BoundaryOutside,
                json!({"paths":[{"granted":true},{"granted":false}]}),
            ),
            (
                EventKind::ToolStarted,
                json!({"effect_key":"f","name":"read","call_id":"read1","arguments":{}}),
            ),
            (
                EventKind::ToolStarted,
                json!({"effect_key":"g","name":"read","call_id":"read2","arguments":{}}),
            ),
            (
                EventKind::EffectReceipt,
                json!({"key":"g","result":{"outcome":"ok","value":{"content":"second"}}}),
            ),
            (EventKind::ModelRequest, json!({"effect_key":"b"})),
            (
                EventKind::EffectReceipt,
                json!({"key":"b","result":{"outcome":"ok","value":{"message":{"parts":[{"tool_call":{"id":"a1","name":"ask_user","arguments":{"question":"yes?"},"raw_arguments":"hidden-raw"}}]}}}}),
            ),
            (
                EventKind::ToolStarted,
                json!({"effect_key":"h","name":"ask_user","call_id":"a1"}),
            ),
            (
                EventKind::EffectReceipt,
                json!({"key":"h","result":{"outcome":"ok","value":{"content":"yes"}}}),
            ),
        ] {
            s.append(NewEvent {
                kind,
                ..event(id, payload)
            })
            .await
            .unwrap();
        }
    });
    let r = za_store::progress::read(&e.journal_dir(), Some(run), None, 1)
        .unwrap()
        .unwrap();
    let review = r.agents[0].review.as_ref().unwrap();
    assert!(review.requests.is_none() && review.elapsed_ms.is_none());
    let out = e.run(&[
        "journal",
        "export",
        "--project",
        e.project_arg(),
        "--run",
        &run.to_string(),
        "--format",
        "atif",
    ]);
    assert_eq!(out.code(), Some(0), "{:?}", out.stderr);
    let doc: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        doc["extra"]["boundary"],
        json!({"direct":1,"unresolved":1,"outside":2,"ungranted":1})
    );
    assert_eq!(doc["extra"]["pending_tool_receipts"], 1);
    let results = &doc["steps"][1]["observation"]["results"];
    assert_eq!(results[0]["extra"]["receipt"], false);
    assert_eq!(results[1]["content"], "second");
    assert_eq!(
        doc["steps"][2]["tool_calls"][0]["arguments"],
        json!({"question":"yes?"})
    );
    assert!(!out.stdout.contains("hidden-raw"));
    assert_eq!(doc["steps"][1]["metrics"]["cached_tokens"], 0);
    assert_eq!(
        doc["final_metrics"],
        json!({"total_steps":3,"extra":{"requests":2,"metered":1}})
    );
}

#[test]
fn atif_parallel_reads_keep_model_order_and_original_journal_numbers() {
    let e = env("atif-read-order");
    let (run, ()) = with_run(&e, async |s, id| {
        for (kind, payload) in [
            (EventKind::ModelRequest, json!({"effect_key":"model"})),
            (
                EventKind::EffectReceipt,
                json!({"key":"model","result":{"outcome":"ok","value":{"message":{"parts":[
                    {"tool_call":{"id":"z","name":"glob"}}, {"tool_call":{"id":"a","name":"read"}}
                ]}}}}),
            ),
            (
                EventKind::ToolStarted,
                json!({"effect_key":"r","name":"read","call_id":"a","arguments":{"path":"a.txt"}}),
            ),
            (
                EventKind::ToolStarted,
                json!({"effect_key":"g","name":"glob","call_id":"z","arguments":{"pattern":"*.txt"}}),
            ),
            (
                EventKind::EffectReceipt,
                json!({"key":"r","result":{"outcome":"ok","value":{"content":"read result"}}}),
            ),
            (
                EventKind::EffectReceipt,
                json!({"key":"g","result":{"outcome":"ok","value":{"content":"glob result"}}}),
            ),
        ] {
            s.append(NewEvent {
                kind,
                ..event(id, payload)
            })
            .await
            .unwrap();
        }
    });
    let out = e.run(&[
        "journal",
        "export",
        "--project",
        e.project_arg(),
        "--run",
        &run.to_string(),
        "--format",
        "atif",
    ]);
    assert_eq!(out.code(), Some(0), "{:?}", out.stderr);
    let doc: Value = serde_json::from_str(&out.stdout).unwrap();
    let step = &doc["steps"][1];
    let calls = &step["tool_calls"];
    let results = &step["observation"]["results"];
    for (i, call, content) in [(0, "z", "glob result"), (1, "a", "read result")] {
        assert_eq!(calls[i]["tool_call_id"], call);
        assert_eq!(results[i]["source_call_id"], call);
        assert_eq!(results[i]["content"], content);
    }
    assert_eq!(calls[0]["arguments"]["pattern"], "*.txt");
    for rows in [calls, results] {
        assert!(
            rows[0]["extra"]["seq"].as_u64().unwrap() > rows[1]["extra"]["seq"].as_u64().unwrap()
        );
    }
}

#[test]
fn journal_atif_rejects_impossible_cache_count_and_duplicate_usage() {
    for usage in [json!({"input":2,"cached":3}), json!({"input":2,"cached":1})] {
        let e = env("atif-bad");
        let (run, ()) = with_run(&e, async move |s, id| {
            s.append(NewEvent {
                kind: EventKind::ModelRequest,
                ..event(id, json!({"effect_key":"a"}))
            })
            .await
            .unwrap();
            let copies = if usage["cached"] == 3 { 1 } else { 2 };
            for _ in 0..copies {
                s.append(NewEvent {
                    kind: EventKind::ModelUsage,
                    ..event(id, json!({"effect_key":"a","usage":usage}))
                })
                .await
                .unwrap();
            }
        });
        let out = e.run(&[
            "journal",
            "export",
            "--project",
            e.project_arg(),
            "--run",
            &run.to_string(),
            "--format",
            "atif",
        ]);
        assert_eq!(out.code(), Some(1));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn journal_export_prints_masked_jsonl() {
    let e = env("export");
    let secret = token();
    let s2 = secret.clone();
    let (run, n_events) = with_run(&e, async move |s, run| {
        s.append(event(run, json!({"text": format!("token {s2} end")})))
            .await
            .unwrap();
        s.append(event(run, json!({"args": {"key": s2}})))
            .await
            .unwrap();
        // Событие другого run в выгрузку не попадает.
        let other = RunId::new();
        s.append(event(other, json!({"x": 1}))).await.unwrap();
        s.read_run(run, Seq(0), usize::MAX).await.unwrap().len()
    });
    let o = e.run(&[
        "journal",
        "export",
        "--project",
        e.project_arg(),
        "--run",
        &run.to_string(),
    ]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), n_events, "{}", o.stdout);
    for l in &lines {
        let v: Value = serde_json::from_str(l).unwrap_or_else(|err| panic!("{err}: {l}"));
        assert_eq!(v["run_id"], json!(run.to_string()), "{l}");
    }
    let tail = &secret[4..];
    assert!(!o.stdout.contains(tail), "{}", o.stdout);
    assert!(!o.stderr.contains(tail), "{}", o.stderr);
    assert_eq!(
        o.stdout.matches("[secret masked: zam_token]").count(),
        2,
        "{}",
        o.stdout
    );
    // Порядок — по `seq`.
    let seqs: Vec<u64> = lines
        .iter()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
}

/// Выгрузка маскирует шаблоны ключей D90 и без переменных `ZA_SECRET_*` в окружении
/// (ревью задачи 4, m4): токен в тексте, аргументы вызова, ключ PEM, пароль в URL.
#[test]
fn journal_export_masks_patterns_without_env() {
    // Фиктивные значения собираются из частей: цельная строка формата токена или ключа
    // в исходнике блокируется защитой push от секретов.
    let token = ["gh", "p_0123456789abcdefghijklmnopqrstuvwxyz"].concat();
    let pem = [
        "-----BEGIN OPENSSH PRIVATE",
        " KEY-----\nb3BlbnNzaFAKEexample0000\n",
        "-----END OPENSSH PRIVATE",
        " KEY-----",
    ]
    .concat();
    let (token, pem) = (token.as_str(), pem.as_str());
    let e = env("export-patterns");
    let (run, _) = with_run(&e, async |s, run| {
        s.append(event(run, json!({"text": format!("token {token}")})))
            .await
            .unwrap();
        // `raw_arguments` — текст JSON: токен после экранирования `\n` (ревью задачи 10, I2).
        s.append(event(
            run,
            json!({"arguments": {"cmd": format!("cat key\n{pem}")},
                   "raw_arguments": format!("{{\"url\":\"postgres://u:FakePass123@db/x\",\"cmd\":\"cd x\\n{token}\"}}")}),
        ))
        .await
        .unwrap();
    });
    let o = e.run(&[
        "journal",
        "export",
        "--project",
        e.project_arg(),
        "--run",
        &run.to_string(),
    ]);
    assert_eq!(o.code(), Some(0), "{o:?}");
    for leak in [token, "b3BlbnNzaFAKEexample0000", "FakePass123"] {
        assert!(!o.stdout.contains(leak), "{leak}: {}", o.stdout);
    }
    for label in [
        "[secret masked: github_token]",
        "[secret masked: private_key]",
        "[secret masked: url_password]",
    ] {
        assert!(o.stdout.contains(label), "{label}: {}", o.stdout);
    }
    // Каждая строка — по-прежнему JSON.
    for l in o.stdout.lines() {
        serde_json::from_str::<Value>(l).unwrap_or_else(|err| panic!("{err}: {l}"));
    }
}

#[test]
fn journal_export_unknown_run_fails() {
    let e = env("export-unknown");
    with_run(&e, async |_, _| ());
    let other = RunId::new().to_string();
    let o = e.run(&[
        "journal",
        "export",
        "--project",
        e.project_arg(),
        "--run",
        &other,
    ]);
    assert_eq!(o.code(), Some(1), "{o:?}");
    assert!(o.stderr.contains("не найден"), "{o:?}");
}

#[test]
fn answer_writes_approval_audit() {
    let e = env("answer-audit");
    let (run, ()) = with_run(&e, async |s, run| {
        s.open_interrupt("appr-test", run, "approval", json!({"tool": "bash"}))
            .await
            .unwrap();
    });
    let o = answer(&e, "appr-test", "--approve");
    assert_eq!(o.code(), Some(0), "{o:?}");
    let s = e.store();
    let rt = rt();
    let a = rt
        .block_on(s.last_audit("approval."))
        .unwrap()
        .expect("нет записи approval.resolved");
    assert_eq!(a.target, "appr-test");
    assert_eq!(
        (a.actor.as_str(), a.action.as_str()),
        ("user", "approval.resolved")
    );
    assert_eq!(a.payload["run"], json!(run.to_string()));
    assert_eq!(a.payload["approved"], json!(true));
    let row = rt.block_on(s.interrupt("appr-test")).unwrap().unwrap();
    assert_eq!(row.status, INTERRUPT_RESOLVED);
    drop(s);
    // Повторный ответ не меняет решения и не пишет аудит.
    let again = answer(&e, "appr-test", "--deny");
    assert_eq!(again.code(), Some(1), "{again:?}");
    let s = e.store();
    assert_eq!(rt.block_on(s.audit_entries(0, 10)).unwrap().len(), 1);
    drop(s);
    // `audit`: проверка цепочки и выгрузка записей.
    let v = e.run(&["audit", "--project", e.project_arg(), "--verify"]);
    assert_eq!(v.code(), Some(0), "{v:?}");
    assert!(v.stdout.contains("цепочка аудита цела"), "{v:?}");
    let j = e.run(&["audit", "--project", e.project_arg(), "--json"]);
    assert_eq!(j.code(), Some(0), "{j:?}");
    let entries: Vec<AuditEntry> = j
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].target, "appr-test");
    let t = e.run(&["audit", "--project", e.project_arg()]);
    assert_eq!(t.code(), Some(0), "{t:?}");
    assert!(t.stdout.contains("approval.resolved appr-test"), "{t:?}");
}

/// Решение заказчика (б), D83: ответ на прерывание доверия из CLI. `--approve` пишет
/// `approval.resolved` и `trust.granted` с набором доверенных файлов на момент ответа;
/// `--deny` — только `approval.resolved`, доверия нет.
#[test]
fn answer_trust_records_trust_in_audit() {
    let e = env("answer-trust");
    std::fs::write(e.project.join("AGENTS.md"), "правила проекта").unwrap();
    // Показанный набор — текущий: хэш набора в payload прерывания (m2).
    let shown = zero_agent::trust::trust_set(&e.project).unwrap();
    with_run(&e, async |s, run| {
        for id in ["trust-a", "trust-b"] {
            let p = json!({"files": shown.files, "set_hash": shown.hash()});
            s.open_interrupt(id, run, "trust", p).await.unwrap();
        }
    });
    let wrong = e.run(&[
        "answer",
        "--project",
        e.project_arg(),
        "--interrupt",
        "trust-a",
        "--text",
        "да",
    ]);
    assert_eq!(wrong.code(), Some(1), "{wrong:?}");
    assert!(wrong.stderr.contains("--approve или --deny"), "{wrong:?}");

    let o = answer(&e, "trust-a", "--approve");
    assert_eq!(o.code(), Some(0), "{o:?}");
    let rt = rt();
    let s = e.store();
    let row = rt.block_on(s.interrupt("trust-a")).unwrap().unwrap();
    assert_eq!(row.response, Some(json!({"trusted": true})));
    let all = rt.block_on(s.audit_entries(0, 10)).unwrap();
    let actions: Vec<&str> = all.iter().map(|a| a.action.as_str()).collect();
    assert_eq!(actions, ["approval.resolved", "trust.granted"]);
    assert_eq!(all[0].target, "trust-a");
    let granted = &all[1];
    let project = std::fs::canonicalize(&e.project).unwrap();
    assert_eq!(
        granted.target,
        zero_agent::run::display_path(&project),
        "{granted:?}"
    );
    let hash = blake3::hash("правила проекта".as_bytes())
        .to_hex()
        .to_string();
    assert_eq!(granted.payload, json!({"files": {"AGENTS.md": hash}}));
    assert_eq!(
        rt.block_on(s.last_audit("trust.")).unwrap().as_ref(),
        Some(granted)
    );
    drop(s);

    // Отказ с заметкой: заметка и в ответе, и в аудите (m7).
    let d = e.run(&[
        "answer",
        "--project",
        e.project_arg(),
        "--interrupt",
        "trust-b",
        "--deny",
        "--note",
        "чужой репозиторий",
    ]);
    assert_eq!(d.code(), Some(0), "{d:?}");
    let s = e.store();
    let row = rt.block_on(s.interrupt("trust-b")).unwrap().unwrap();
    assert_eq!(
        row.response,
        Some(json!({"trusted": false, "note": "чужой репозиторий"}))
    );
    let all = rt.block_on(s.audit_entries(0, 10)).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(
        (all[2].action.as_str(), all[2].target.as_str()),
        ("approval.resolved", "trust-b")
    );
    assert_eq!(all[2].payload["approved"], json!(false));
    assert_eq!(all[2].payload["note"], json!("чужой репозиторий"));
    assert_eq!(rt.block_on(s.verify_audit()).unwrap(), Ok(()));
}

/// m2: набор доверенных файлов изменился между вопросом и ответом — доверие не
/// записывается, открывается новое прерывание с текущим набором (код 3), старое закрыто
/// ссылкой на новое. Ответ на новое записывает доверие.
#[test]
fn trust_set_changed_after_question_asks_again() {
    let e = env("trust-changed");
    std::fs::write(e.project.join("AGENTS.md"), "до вопроса").unwrap();
    let shown = zero_agent::trust::trust_set(&e.project).unwrap();
    with_run(&e, async |s, run| {
        let p = json!({"files": shown.files, "set_hash": shown.hash()});
        s.open_interrupt("trust-c", run, "trust", p).await.unwrap();
    });
    std::fs::write(e.project.join("AGENTS.md"), "после вопроса").unwrap();
    let o = answer(&e, "trust-c", "--approve");
    assert_eq!(o.code(), Some(3), "{o:?}");
    assert!(o.stderr.contains("изменились"), "{o:?}");
    let now = zero_agent::trust::trust_set(&e.project).unwrap();
    let new_id = format!("trust-c-set{}", &now.hash()[..16]);
    assert!(o.stderr.contains(&new_id), "{o:?}");
    let rt = rt();
    let s = e.store();
    assert_eq!(rt.block_on(s.last_audit("trust.")).unwrap(), None);
    let old = rt.block_on(s.interrupt("trust-c")).unwrap().unwrap();
    assert_eq!(old.response, Some(json!({"superseded_by": new_id})));
    let fresh = rt.block_on(s.interrupt(&new_id)).unwrap().unwrap();
    assert_eq!(fresh.kind, "trust");
    assert_eq!(
        fresh.payload.as_ref().unwrap()["set_hash"],
        json!(now.hash())
    );
    drop(s);
    let ok = answer(&e, &new_id, "--approve");
    assert_eq!(ok.code(), Some(0), "{ok:?}");
    let s = e.store();
    let g = rt.block_on(s.last_audit("trust.")).unwrap().unwrap();
    assert_eq!(g.payload, json!({"files": now.files}));
}

/// m3: `audit` на журнале с `NULL` или не-JSON в записи — текст разрыва D91 и код 1;
/// список печатает записи до разрыва.
#[test]
fn audit_verify_reports_break_on_null_and_garbage() {
    for (name, sql, at) in [
        (
            "audit-null",
            "UPDATE audit SET actor = NULL WHERE seq = 2",
            2,
        ),
        (
            "audit-garbage",
            "UPDATE audit SET payload = 'not json' WHERE seq = 2",
            2,
        ),
    ] {
        let e = env(name);
        with_run(&e, async |s, _| {
            for i in 0..3 {
                s.append_audit(za_store::AuditNew {
                    actor: "user".into(),
                    action: "grant.added".into(),
                    target: format!("/x/{i}"),
                    payload: json!({"i": i}),
                })
                .await
                .unwrap();
            }
        });
        rusqlite_exec(&e, sql);
        let text = format!("разрыв цепочки аудита на записи {at}");
        let v = e.run(&["audit", "--project", e.project_arg(), "--verify"]);
        assert_eq!(v.code(), Some(1), "{v:?}");
        assert!(v.stderr.contains(&text), "{v:?}");
        let l = e.run(&["audit", "--project", e.project_arg()]);
        assert_eq!(l.code(), Some(1), "{l:?}");
        assert!(l.stderr.contains(&text), "{l:?}");
        assert_eq!(l.stdout.lines().count(), 1, "{l:?}");
        assert!(l.stdout.contains("/x/0"), "{l:?}");
    }
}

/// SQL в журнал проекта мимо хранилища (подделка записи); хранилище закрыто.
fn rusqlite_exec(e: &Env, sql: &str) {
    rusqlite::Connection::open(e.journal_dir().join("journal.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}
