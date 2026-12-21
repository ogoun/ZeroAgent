//! UI-040, UI-042. A consistent view of one task tree. No query strings,
//! tool arguments, redirect targets or free-form diagnostic text leave SQLite's reader.
use super::{CostReport, RunId, Serialize, StoreError, cost_in, id_sql, snapshot};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct TaskDetails {
    #[serde(flatten)]
    cost: CostReport,
    network: Vec<Request>,
    more: bool,
}

#[derive(Debug, Serialize)]
struct Request {
    seq: String,
    host: Option<String>,
    tool: &'static str,
    outcome: &'static str,
    status: Option<u64>,
    bytes: Option<u64>,
    ms: Option<u64>,
}

fn host(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let h = url.host_str()?;
    (h.len() <= 253
        && h.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c)))
    .then(|| h.to_owned())
}

fn request(seq: i64, data: &Value) -> Request {
    Request {
        seq: seq.to_string(),
        host: data["url"].as_str().and_then(host),
        tool: match data["tool"].as_str() {
            Some("web_search") => "search",
            Some("web_fetch") => "fetch",
            _ => "unknown",
        },
        outcome: match data["outcome"].as_str() {
            Some("ok") => "ok",
            Some("blocked") => "blocked",
            Some("error") => "error",
            _ => "unknown",
        },
        status: data["status"].as_u64().filter(|n| (100..=599).contains(n)),
        bytes: data["bytes"].as_u64(),
        ms: data["ms"].as_u64(),
    }
}

pub fn task_details(dir: &Path, run: Option<RunId>) -> Result<Option<TaskDetails>, StoreError> {
    snapshot(dir, run, |tx, root, _| {
        let cost = cost_in(tx, root, true)?;
        let mut stmt=tx.prepare(
            "SELECT e.seq,CASE WHEN e.blob_ref IS NULL AND length(CAST(e.payload AS BLOB))<=16384 THEN e.payload END
             FROM runs r JOIN events e ON e.run_id=r.id
             WHERE r.root_id=?1 AND e.kind COLLATE BINARY='web.request'
             AND e.actor COLLATE BINARY='runtime' AND e.tainted=0 AND e.schema_v=?2
             ORDER BY e.seq DESC LIMIT 101")?;
        let mut rows = stmt.query(rusqlite::params![id_sql(root), za_protocol::SCHEMA_V])?;
        let mut network = vec![];
        let mut more = false;
        while let Some(row) = rows.next()? {
            if network.len() == 100 {
                more = true;
                break;
            }
            let data = row
                .get::<_, Option<String>>(1)?
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default();
            network.push(request(row.get(0)?, &data));
        }
        Ok(TaskDetails {
            cost,
            network,
            more,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_normalized_web_host_and_known_fields_are_visible() {
        let item = request(
            i64::MAX,
            &serde_json::json!({"url":"https://EXAMPLE.test:443/private?q=private#private",
            "final_url":"https://private.test", "tool":"private", "outcome":"private","reason":"private", "status":999,"ms":"private"}),
        );
        assert_eq!(item.host.as_deref(), Some("example.test"));
        assert_eq!(item.seq, i64::MAX.to_string());
        assert_eq!(item.status, None);
        assert!(!serde_json::to_string(&item).unwrap().contains("private"));
        for url in [
            "file:///private",
            "https://private@example.test",
            "https://bad_name.test",
            "private",
        ] {
            assert_eq!(host(url), None);
        }
    }
}
