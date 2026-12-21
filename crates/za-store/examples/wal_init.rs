//! Compare configuring NORMAL before and after the WAL transition on a new file.
//! Run with cargo run -p za-store --example wal_init. Both orders run the same
//! first NORMAL transaction and a FULL write. Check integrity after reopening.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

fn sample(root: &Path, normal_first: bool) -> rusqlite::Result<Value> {
    let dir = unique_dir::unique_dir_in(root, "first");
    let file = dir.join("journal.db");
    let started = Instant::now();
    let db = Connection::open(&file)?;
    let open_us = started.elapsed().as_micros();
    let start = Instant::now();
    if normal_first {
        let pages: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
        assert_eq!(pages, 0);
        db.pragma_update(None, "synchronous", "NORMAL")?;
    }
    let wal: String = db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    assert_eq!(wal, "wal");
    if !normal_first {
        db.pragma_update(None, "synchronous", "NORMAL")?;
    }
    let configure_us = start.elapsed().as_micros();
    let sync: i64 = db.pragma_query_value(None, "synchronous", |r| r.get(0))?;
    assert_eq!(sync, 1);
    let start = Instant::now();
    db.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY)")?;
    let schema_us = start.elapsed().as_micros();
    let start = Instant::now();
    db.execute_batch("PRAGMA synchronous=FULL; INSERT INTO sample VALUES(42)")?;
    let write_us = start.elapsed().as_micros();
    drop(db);
    let total_us = started.elapsed().as_micros();
    let db = Connection::open(&file)?;
    let check: String = db.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    assert_eq!(check, "ok");
    let rows: Vec<i64> = db
        .prepare("SELECT id FROM sample")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(rows, [42]);
    Ok(
        json!({ "normal_first": normal_first, "open_us": open_us, "configure_us": configure_us,
        "schema_us": schema_us, "write_us": write_us, "total_us": total_us }),
    )
}

fn main() -> rusqlite::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/za-store-init");
    let mut samples = Vec::new();
    for pair in 0..10 {
        for first in [pair % 2 != 0, pair % 2 == 0] {
            samples.push(sample(&dir, first)?);
        }
    }
    println!(
        "{}",
        json!({"sqlite":rusqlite::version(),"samples":samples})
    );
    Ok(())
}
