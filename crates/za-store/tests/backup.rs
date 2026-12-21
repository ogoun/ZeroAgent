use std::fs;

use rusqlite::Connection;
use za_store::{ProjectStore, backup};

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;
use unique_dir::unique_dir;

fn old_journal(ver: u32) -> std::path::PathBuf {
    let dir = unique_dir("za-store", "repair");
    fs::create_dir_all(&dir).unwrap();
    let db = Connection::open(dir.join("journal.db")).unwrap();
    for sql in [
        include_str!("../migrations/0001_init.sql"),
        include_str!("../migrations/0002_usage.sql"),
        include_str!("../migrations/0003_audit.sql"),
        include_str!("../migrations/0004_memory_outbox.sql"),
    ]
    .into_iter()
    .take(ver as usize)
    {
        db.execute_batch(sql).unwrap();
    }
    db.pragma_update(None, "user_version", ver).unwrap();
    dir
}

#[test]
fn upgrade_checks_expected_version_and_lock_before_writing() {
    for v in 1..=4 {
        let dir = old_journal(v);
        let file = dir.join("journal.db");
        let db = Connection::open(&file).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; BEGIN IMMEDIATE;")
            .unwrap();
        assert!(backup::upgrade(&dir, v).is_err());
        db.execute_batch("ROLLBACK").unwrap();
        assert!(backup::upgrade(&dir, if v == 1 { 2 } else { 1 }).is_err());
        assert!(backup::list(&dir).unwrap().is_empty());
        assert_eq!(backup::schema_plan(&dir).unwrap().current, Some(v));
        let receipt = backup::upgrade(&dir, v).unwrap();
        assert_eq!(receipt.from, v);
        assert_eq!(receipt.applied, (v + 1..=5).collect::<Vec<_>>());
        assert_eq!(backup::schema_plan(&dir).unwrap().current, Some(5));
        assert_eq!(
            backup::schema_plan(&dir.join(&receipt.backup))
                .unwrap()
                .current,
            Some(v)
        );
        assert!(backup::upgrade(&dir, v).is_err());
        assert_eq!(backup::list(&dir).unwrap(), [receipt.backup]);
    }
}

#[test]
fn blocked_commit_reverts_all_pending_steps_and_keeps_the_snapshot() {
    let dir = old_journal(1);
    let db = Connection::open(dir.join("journal.db")).unwrap();
    db.execute_batch("PRAGMA journal_mode=DELETE; BEGIN; SELECT * FROM events;")
        .unwrap();
    assert!(backup::upgrade(&dir, 1).is_err());
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(backup::list(&dir).unwrap().len(), 1);
    assert_eq!(backup::schema_plan(&dir).unwrap().current, Some(1));
    assert!(
        !db.prepare("SELECT 1 FROM sqlite_schema WHERE name IN ('usage','audit','bus_messages')")
            .unwrap()
            .exists([])
            .unwrap()
    );
    assert_eq!(backup::upgrade(&dir, 1).unwrap().applied, [2, 3, 4, 5]);
}

#[test]
fn report_allows_absent_sidecars_but_rejects_non_files() {
    let dir = unique_dir("za-store", "report-sidecars");
    fs::create_dir_all(&dir).unwrap();
    Connection::open(dir.join("journal.db"))
        .unwrap()
        .pragma_update(None, "user_version", 1)
        .unwrap();
    for name in ["journal.db-wal", "journal.db-shm", "journal.db-journal"] {
        let side = dir.join(name);
        fs::create_dir(&side).unwrap();
        assert!(matches!(
            backup::schema_plan(&dir),
            Err(za_store::StoreError::Corrupt(_))
        ));
        fs::remove_dir(&side).unwrap();
        assert_eq!(backup::schema_plan(&dir).unwrap().current, Some(1));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("missing-file", &side).unwrap();
            assert!(matches!(
                backup::schema_plan(&dir),
                Err(za_store::StoreError::Corrupt(_))
            ));
            fs::remove_file(side).unwrap();
        }
    }
}

#[tokio::test]
async fn backup_reopens_without_original_or_later_writes() {
    let dir = unique_dir("za-store", "snapshot");
    let store = ProjectStore::open(&dir).unwrap();
    assert!(backup::list(&dir).unwrap().is_empty());
    let bytes = vec![42; 1_100_000];
    let inline = store.put_blob(b"first").await.unwrap();
    let external = store.put_blob(&bytes).await.unwrap();
    let snapshot = store.backup().await.unwrap();
    let later = store.put_blob(b"later").await.unwrap();
    drop(store);
    fs::remove_file(dir.join("blobs").join(&external.0)).unwrap();
    let names = backup::list(&dir).unwrap();
    assert_eq!(names.len(), 1);
    let name = &names[0];
    assert_eq!(snapshot, dir.join(name));
    let dest = dir.join("restored");
    assert!(backup::restore(&dir, &format!("../{name}"), &dest).is_err());
    backup::restore(&dir, name, &dest).unwrap();
    assert_eq!(
        fs::read(dest.join("journal.db")).unwrap(),
        fs::read(snapshot.join("journal.db")).unwrap()
    );
    assert!(!dest.join("journal.blake3").exists());
    let side = snapshot.join("journal.db-wal");
    fs::write(&side, b"unexpected").unwrap();
    assert!(backup::restore(&dir, name, &dir.join("with-wal")).is_err());
    fs::remove_file(side).unwrap();
    assert!(backup::restore(&dir, name, &dest).is_err());
    let restored = ProjectStore::open_read_only(&dest).unwrap();
    assert_eq!(restored.get_blob(&inline).await.unwrap().unwrap(), b"first");
    assert_eq!(restored.get_blob(&external).await.unwrap().unwrap(), bytes);
    assert_eq!(restored.get_blob(&later).await.unwrap(), None);
    let bad = dir.join("corrupt");
    let blob = snapshot.join("blobs").join(&external.0);
    fs::write(&blob, b"wrong").unwrap();
    assert!(backup::restore(&dir, name, &bad).is_err());
    assert!(!bad.exists());
    fs::write(&blob, bytes).unwrap();
    fs::write(snapshot.join("journal.blake3"), "c".repeat(64)).unwrap();
    assert!(backup::restore(&dir, name, &bad).is_err());
    assert!(!bad.exists());
}

#[tokio::test]
async fn missing_blob_blocks_migration_and_partial_copy_is_not_listed() {
    let dir = unique_dir("za-store", "failed-backup");
    let s = ProjectStore::open(&dir).unwrap();
    let external = s.put_blob(&vec![1; 1_100_000]).await.unwrap();
    drop(s);
    fs::remove_file(dir.join("blobs").join(external.0)).unwrap();
    let open = || Connection::open(dir.join("journal.db")).unwrap();
    open().pragma_update(None, "user_version", 4).unwrap();
    assert!(ProjectStore::open(&dir).is_err());
    assert!(backup::list(&dir).unwrap().is_empty());
    assert_eq!(
        open()
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        4
    );
}
