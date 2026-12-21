//! NFR-07. Run explicitly on a quiet host with --release --ignored --nocapture.
//! Uses the real writer, SQLite indexes, event decoder and public cursor APIs.
use serde_json::json;
use std::time::{Duration, Instant};
use za_protocol::{Actor, EventKind, NewEvent, RunId, Seq};
use za_store::ProjectStore;

#[path = "../../../test-support/unique_dir.rs"]
mod unique_dir;

fn check(label: &str, mut pages: Vec<Duration>) {
    pages.sort_unstable();
    let p95 = pages[pages.len() * 95 / 100 - 1];
    println!(
        "{label}: {} pages, p95 {p95:?}, max {:?}",
        pages.len(),
        pages.last().unwrap()
    );
    assert!(p95 <= Duration::from_millis(100), "{label} p95 {p95:?}");
}

#[tokio::test]
#[ignore = "NFR-07: one million events on disk, run with --release"]
async fn million_events_paged_reads() {
    let dir = unique_dir::unique_dir("za-store", "million-events");
    let runs = [RunId::new(), RunId::new(), RunId::new(), RunId::new()];
    let store = ProjectStore::open(&dir).unwrap();
    for batch in 0..500 {
        let events = (0..2000)
            .map(|i| NewEvent {
                run_id: runs[i % 4],
                parent_seq: None,
                actor: Actor::Runtime,
                kind: EventKind::TurnStarted,
                payload: json!({"turn":batch*500 + i/4, "step":batch}),
                tainted: false,
            })
            .collect();
        let ids = store.append_batch(events).await.unwrap();
        assert_eq!(ids.len(), 2000);
    }
    drop(store);
    let store = ProjectStore::open(&dir).unwrap();
    let mut all = Vec::new();
    let mut per_run = Vec::new();
    for n in 0..200 {
        // Coprime stride. Avoid sequential readahead and include the final page.
        let after = Seq(999_600 - ((n * 137) % 200) * 5000);
        let start = Instant::now();
        let events = store.read_after(after, 100).await.unwrap();
        all.push(start.elapsed());
        assert_eq!(events.len(), 100);
        assert_eq!(events[0].seq, Seq(after.0 + 1));
        assert_eq!(events[99].seq, Seq(after.0 + 100));
        let run = runs[(n % 4) as usize];
        let start = Instant::now();
        let events = store.read_run(run, after, 100).await.unwrap();
        per_run.push(start.elapsed());
        assert_eq!(events.len(), 100);
        assert!(events.iter().all(|e| e.run_id == run));
        assert_eq!(events[99].seq, Seq(after.0 + 397 + n % 4));
    }
    check("all", all);
    check("run", per_run);
}
