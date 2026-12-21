//! Measure the two journal lookups made before resuming a task in the UI.
//! cargo run --locked -p za-store --example resume_lookup
//! Alternate order on the same paused journal. Include closing connections.

use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;
use za_protocol::{RunId, RunRole, RunStatus, Seq};
use za_store::{NewRun, ProjectStore, StoreError};

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

async fn sample(dir: &Path, id: RunId, read_only: bool) -> Result<Value, StoreError> {
    let open = if read_only {
        ProjectStore::open_read_only
    } else {
        ProjectStore::open
    };
    let start = Instant::now();
    let mut phases = Vec::new();
    for list in [true, false] {
        let t = Instant::now();
        let db = open(dir)?;
        let open_us = t.elapsed().as_micros();
        let t = Instant::now();
        if list {
            assert!(db.pending_stops().await?.is_empty());
            assert_eq!(db.paused_runs().await?, [id]);
        }
        let (seq, snapshot) = db.latest_snapshot(id).await?.expect("saved snapshot");
        assert_eq!(seq, Seq(1));
        assert_eq!(snapshot["task"], "check");
        let read_us = t.elapsed().as_micros();
        let t = Instant::now();
        drop(db);
        let close_us = t.elapsed().as_micros();
        phases.push(json!({"open_us":open_us, "read_us":read_us, "close_us":close_us}));
    }
    Ok(json!({"read_only":read_only, "total_us":start.elapsed().as_micros(), "phases":phases}))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), StoreError> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/za-store-resume");
    let dir = unique_dir::unique_dir_in(&root, "paused");
    let db = ProjectStore::open(&dir)?;
    let id = RunId::new();
    db.create_run(NewRun {
        id,
        project_id: "lookup".into(),
        parent_id: None,
        role: RunRole::Top,
        model_profile: None,
    })
    .await?;
    db.set_status(id, RunStatus::Running, 0).await?;
    db.set_status(id, RunStatus::Paused, 1).await?;
    db.save_snapshot(id, Seq(1), json!({"task":"check"}))
        .await?;
    drop(db);
    let mut samples = Vec::new();
    for pair in 0..10 {
        for read in [pair % 2 != 0, pair % 2 == 0] {
            samples.push(sample(&dir, id, read).await?);
        }
    }
    let db = ProjectStore::open(&dir)?;
    assert_eq!(db.paused_runs().await?, [id]);
    println!(
        "{}",
        json!({"sqlite":rusqlite::version(),"samples":samples})
    );
    Ok(())
}
