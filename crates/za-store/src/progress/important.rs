//! QLT-014. A single read snapshot for the whole run tree. No free text,
//! tool arguments, response bodies, user input or file names leave the store.
use super::{Cost, Counters, RunId, Serialize, StoreError, counters, id_sql, snapshot, uuid};
use crate::events::IMPORTANT;
use std::path::Path;

#[derive(Debug, Default, Serialize)]
struct Actions {
    edits: u64,
    commands: u64,
    errors: u64,
    approvals: u64,
    grants: u64,
    limits: u64,
    outside: u64,
    checkpoints: u64,
    writes: u64,
    web: u64,
    incomplete: bool,
}

#[derive(Debug, Serialize)]
pub struct Important {
    pub cost: Cost,
    pub memory: super::memory::MemoryUse,
    #[serde(flatten)]
    actions: Actions,
}

impl Actions {
    fn record(&mut self, kind: &str, actor: &str, flag: Option<&str>, missing: bool) {
        match (kind, actor) {
            ("boundary.outside", "runtime") => self.outside += 1,
            ("grant.added", "runtime") => self.grants += 1,
            ("checkpoint.created", "runtime") => self.checkpoints += 1,
            ("budget.exceeded", "runtime") => self.limits += 1,
            ("memory.write", "tool" | "runtime") => self.writes += 1,
            ("web.request", "runtime") => self.web += 1,
            ("interrupt.resolved", "user") if !missing => {
                self.approvals += u64::from(flag == Some("approved"))
            }
            ("tool.started", "runtime") if !missing => {
                self.commands += u64::from(flag == Some("bash"));
            }
            ("tool.finished", "tool") if !missing => match flag {
                Some("failed") => self.errors += 1,
                Some("edit" | "write" | "multi_edit") => self.edits += 1,
                None => self.incomplete = true,
                _ => {}
            },
            _ => self.incomplete = true,
        }
    }
}

/// Only fixed facts used in the final answer card. Skip large payloads instead
/// of expanding blobs or guessing the outcome of an unconfirmed operation.
pub fn important(dir: &Path, run: RunId) -> Result<Option<Important>, StoreError> {
    snapshot(dir, Some(run), |tx, root, _| {
        let mut totals = Counters::default();
        let mut memory = super::memory::MemoryUse::default();
        let mut activity = super::memory::MemoryUse::statement(tx)?;
        let mut actions = Actions::default();
        let mut runs = tx.prepare("SELECT id FROM runs WHERE root_id=?1")?;
        let mut events=tx.prepare(&format!("SELECT kind,actor,
          CASE
            WHEN blob_ref IS NOT NULL OR tainted!=0 THEN NULL
            WHEN kind='interrupt.resolved' AND json_type(payload,'$.response.approved')='true' THEN 'approved'
            WHEN kind='tool.finished' AND (json_type(payload,'$.is_error') IS NOT 'false'
                OR json_type(payload,'$.command_ok')='false') THEN 'failed'
            WHEN kind IN ('tool.started','tool.finished') THEN json_extract(payload,'$.name')
          END, blob_ref IS NOT NULL OR tainted!=0
          FROM events WHERE run_id=?1 AND {IMPORTANT}"))?;
        for id in runs.query_map([id_sql(root)], |r| r.get::<_, Vec<u8>>(0))? {
            let id = RunId(uuid(&id?)?);
            totals.add(&counters(tx, id)?);
            memory.include(&mut activity, id, id == root)?;
            let mut rows = events.query([id_sql(id)])?;
            while let Some(row) = rows.next()? {
                let flag = row.get::<_, Option<String>>(2)?;
                actions.record(
                    &row.get::<_, String>(0)?,
                    &row.get::<_, String>(1)?,
                    flag.as_deref(),
                    row.get(3)?,
                );
            }
        }
        Ok(Important {
            cost: Cost::checked(&totals)?,
            memory,
            actions,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirmed_edits_count_and_missing_is_visible() {
        let mut a = Actions::default();
        a.record("tool.finished", "runtime", Some("write"), false);
        a.record("tool.finished", "tool", Some("edit"), true);
        a.record("tool.finished", "tool", Some("failed"), false);
        a.record("tool.finished", "tool", Some("edit"), false);
        a.record("interrupt.resolved", "user", Some("approved"), false);
        a.record("interrupt.resolved", "user", None, false);
        assert!(a.incomplete);
        assert_eq!((a.errors, a.edits, a.approvals), (1, 1, 1));
    }
}
