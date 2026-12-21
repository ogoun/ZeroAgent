//! Measure the first durable write after a large, checkpointed WAL.
//! Run with cargo run -p za-store --example wal_commit. Each condition gets
//! its own database. Checkpoint and reopen to verify both transactions.
//! With --restart compare the same three writes in two orders. The extra
//! NORMAL write before or after the pair is timed and included in total_us.
//! With --truncate measure a TRUNCATE on the fully backfilled WAL before
//! FULL. Include both checkpoint durations in total_us. Verify on reopen.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

const LIMIT: i64 = 64 * 1024 * 1024;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn frames(db: &Connection) -> Result<(i64, i64)> {
    let (busy, log, copied): (i64, i64, i64) =
        db.query_row("PRAGMA wal_checkpoint(NOOP)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    assert_eq!(busy, 0);
    Ok((log, copied))
}

fn truncate(db: &Connection, wal: &Path) -> Result<std::time::Duration> {
    let maintenance = Instant::now();
    let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    let elapsed = maintenance.elapsed();
    assert_eq!(busy, 0);
    assert_eq!(std::fs::metadata(wal)?.len(), 0);
    Ok(elapsed)
}

fn sample(root: &Path, alternate: bool, mode: &str) -> Result<Value> {
    let restart = mode == "--restart";
    let measure = restart || mode == "--truncate";
    let trim = alternate && mode == "--truncate";
    let defer = alternate && !measure;
    let prime = alternate && restart;
    let dir = unique_dir::unique_dir_in(root, "first");
    let file = dir.join("journal.db");
    let wal = dir.join("journal.db-wal");
    let writer = Connection::open(&file)?;
    writer.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
        CREATE TABLE history(page BLOB);
        CREATE TABLE control(id INTEGER PRIMARY KEY);",
    )?;
    writer.pragma_update(None, "journal_size_limit", LIMIT)?;
    {
        let bulk = Connection::open(&file)?;
        bulk.execute_batch(
            "PRAGMA synchronous=FULL;
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<40960)
            INSERT INTO history SELECT zeroblob(3600) FROM n;",
        )?;
    }
    let before = std::fs::metadata(&wal)?.len() as i64;
    assert!(before > 2 * LIMIT);
    let ordinary = "INSERT INTO control VALUES(3)";
    let initial = measure.then(|| frames(&writer)).transpose()?;
    let early = if trim {
        truncate(&writer, &wal)?
    } else {
        std::time::Duration::ZERO
    };
    let other = Instant::now();
    if prime {
        writer.execute_batch(ordinary)?;
    }
    let mut additional = other.elapsed();
    let prior = measure.then(|| frames(&writer)).transpose()?;
    if let Some((log, copied)) = initial {
        assert!(log > 1000 && log == copied);
        assert_eq!(prior.unwrap().0 < 1000, prime || trim);
        if trim {
            assert_eq!(prior, Some((0, 0)));
        }
    }
    let start = Instant::now();
    if defer {
        writer.pragma_update(None, "journal_size_limit", before)?;
    }
    writer.execute_batch(
        "PRAGMA synchronous=FULL; BEGIN IMMEDIATE; INSERT INTO control VALUES(1);",
    )?;
    let committing = Instant::now();
    writer.execute_batch("COMMIT")?;
    let commit = committing.elapsed();
    if defer {
        writer.pragma_update(None, "journal_size_limit", LIMIT)?;
    }
    let after = std::fs::metadata(&wal)?.len() as i64;
    if trim {
        assert!((1..LIMIT).contains(&after));
    } else {
        assert_eq!(after, if defer { before } else { LIMIT });
    }
    writer.execute_batch("PRAGMA synchronous=NORMAL; INSERT INTO control VALUES(2);")?;
    let total = start.elapsed();
    let finished = measure.then(|| frames(&writer)).transpose()?;
    if restart && !prime {
        let other = Instant::now();
        writer.execute_batch(ordinary)?;
        additional = other.elapsed();
    }
    let next = std::fs::metadata(&wal)?.len() as i64;
    let checkpoint = truncate(&writer, &wal)?;
    drop(writer);
    let check = Connection::open(&file)?;
    let counts: (i64, i64) = check.query_row(
        "SELECT (SELECT count(*) FROM history), (SELECT sum(id) FROM control)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(counts, (40960, if restart { 6 } else { 3 }));
    assert_eq!(
        check.query_row("SELECT count(*) FROM control", [], |r| r.get::<_, i64>(0))?,
        if restart { 3 } else { 2 }
    );
    drop(check);
    std::fs::remove_file(file)?;
    std::fs::remove_dir(dir)?;
    if mode == "--truncate" {
        return Ok(json!({
            "early_truncate":trim,"before":before,"after":after,"next":next,
            "initial":initial,"prior":prior,"finished":finished,
            "commit_us":commit.as_micros(),"control_us":total.as_micros(),
            "early_us":early.as_micros(),"checkpoint_us":checkpoint.as_micros(),
            "total_us":(early+total+checkpoint).as_micros()
        }));
    }
    if restart {
        return Ok(
            json!({"ordinary_first":prime,"before":before,"initial":initial,"prior":prior,"finished":finished,
        "commit_us":commit.as_micros(),"control_us":total.as_micros(),"ordinary_us":additional.as_micros(),
        "checkpoint_us":checkpoint.as_micros(),"total_us":(additional+total+checkpoint).as_micros()}),
        );
    }
    Ok(
        json!({"defer":defer,"before":before,"after":after,"next":next,"commit_us":commit.as_micros(),"control_us":total.as_micros(),"checkpoint_us":checkpoint.as_micros()}),
    )
}

fn main() -> Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if matches!(mode.as_str(), "--restart" | "--truncate") {
        // Earlier SQLite versions may silently interpret NOOP as PASSIVE.
        assert!(rusqlite::version_number() >= 3_054_001);
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/za-store-wal");
    let mut samples = Vec::new();
    for pair in 0..4 {
        for alternate in [pair % 2 != 0, pair % 2 == 0] {
            samples.push(sample(&dir, alternate, &mode)?);
        }
    }
    println!(
        "{}",
        json!({"sqlite":rusqlite::version(),"samples":samples})
    );
    Ok(())
}
