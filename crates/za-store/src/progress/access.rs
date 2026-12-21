//! UI-040. Only public kinds and scalar decisions leave the project audit.
//! A requested chain check and the page it describes share the same reader snapshot.
use super::{Serialize, StoreError, read_only};
use std::path::Path;
use za_protocol::audit_action::*;

#[derive(Debug, Serialize)]
pub struct AccessPage {
    rows: Vec<AccessRow>,
    before: Option<String>,
    verified: Option<bool>,
    broken_at: Option<String>,
}

#[derive(Debug, Serialize)]
struct AccessRow {
    seq: String,
    ts: Option<i64>,
    actor: &'static str,
    action: &'static str,
    approved: Option<bool>,
}

fn action(value: &str) -> &'static str {
    [
        PEER_ACCESS,
        PEER_CONTROL,
        PEER_TASK,
        PEER_RESULT,
        PEER_UPLOAD,
        APPROVAL_RESOLVED,
        GRANT_ADDED,
        TRUST_GRANTED,
        TRUST_REVOKED,
        TERMINAL_MODE,
        CODE_SYNC,
        TERMINAL_CONTEXT,
        POLICY_LOADED,
        CHECKPOINT_RESTORED,
        RULE_OF_TWO,
        SECRET_REVEALED,
    ]
    .into_iter()
    .find(|&s| s == value)
    .unwrap_or("unknown")
}

fn approval(action: &str, data: Option<String>) -> Option<bool> {
    if action != APPROVAL_RESOLVED {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&data?).ok()?;
    match v["kind"].as_str()? {
        "trust" | "approval" => v["approved"].as_bool(),
        _ => None,
    }
}

pub fn access_page(
    dir: &Path,
    before: Option<i64>,
    check: bool,
) -> Result<Option<AccessPage>, StoreError> {
    read_only(dir, |tx, version| {
        if version < 3 {
            return Ok(None);
        }
        let upper = before.map_or(i64::MAX, |seq| seq.saturating_sub(1));
        let mut stmt=tx.prepare(
            "SELECT seq,ts,
                CASE WHEN length(CAST(actor AS BLOB))<=16 THEN actor END,
                CASE WHEN length(CAST(action AS BLOB))<=64 THEN action END,
                CASE WHEN action COLLATE BINARY=?2 AND length(CAST(payload AS BLOB))<=16384 THEN payload END
             FROM audit WHERE seq<=?1 ORDER BY seq DESC LIMIT 51")?;
        let mut items = stmt.query(rusqlite::params![upper, APPROVAL_RESOLVED])?;
        let mut rows: Vec<AccessRow> = vec![];
        let mut before = None;
        while let Some(row) = items.next()? {
            if rows.len() == 50 {
                before = rows.last().map(|last| last.seq.clone());
                break;
            }
            let action = action(&row.get::<_, Option<String>>(3)?.unwrap_or_default());
            rows.push(AccessRow {
                seq: row.get::<_, i64>(0)?.to_string(),
                ts: row
                    .get::<_, Option<i64>>(1)?
                    .filter(|t| (0..=253402300799999).contains(t)),
                actor: match row.get::<_, Option<String>>(2)?.as_deref() {
                    Some("runtime") => "runtime",
                    Some("user") => "user",
                    _ => "unknown",
                },
                action,
                approved: approval(action, row.get(4)?),
            });
        }
        let result = check.then(|| crate::audit::verify(tx)).transpose()?;
        Ok(Some(AccessPage {
            rows,
            before,
            verified: result.as_ref().map(Result::is_ok),
            broken_at: result.and_then(Result::err).map(|b| b.seq.to_string()),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_known_approval_has_a_verdict() {
        let value = Some(r#"{"kind":"approval","approved":false,"note":"private"}"#.to_owned());
        assert_eq!(action("private"), "unknown");
        assert_eq!(approval(APPROVAL_RESOLVED, value.clone()), Some(false));
        assert_eq!(approval(TRUST_GRANTED, value), None);
        for raw in [
            r#"{"kind":"question","approved":false}"#,
            r#"{"kind":"trust","approved":"true"}"#,
            "{",
        ] {
            assert_eq!(approval(APPROVAL_RESOLVED, Some(raw.into())), None);
        }
    }
}
