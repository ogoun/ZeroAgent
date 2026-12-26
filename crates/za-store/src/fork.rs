//! Explicit recovery after a user cancelled a model stream. The original
//! remains terminal. No approvals, effect receipts or pending jobs are cloned.
use crate::events::{self, corrupt, seq_from, seq_sql, uuid};
use crate::runs::{id_sql, runtime_event};
use crate::{ProjectStore, StoreError, run_status_payload};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use za_protocol::{EventKind, RunId, RunStatus, Seq, canonical_json, run::pause_reason};

// A crash between terminal status and final snapshot must NOT leave an
// earlier snapshot eligible. Require the exact applied cancellation and
// interrupted turn. Reject ambiguous work even when its model was stopped.
const CANDIDATES: &str = "
    SELECT r.id, s.seq FROM runs r
    JOIN snapshots s ON s.run_id=r.id AND s.seq=(
        SELECT max(seq) FROM snapshots WHERE run_id=r.id)
    JOIN events stop ON stop.run_id=r.id AND stop.seq=s.seq
    JOIN events turn ON turn.seq=(
        SELECT max(seq) FROM events WHERE run_id=r.id AND kind='turn.finished')
    WHERE r.parent_id IS NULL AND r.role='top' AND r.status='cancelled'
      AND stop.kind='control.applied' AND stop.actor='runtime'
      AND json_extract(stop.payload,'$.action')='cancel'
      AND turn.actor='runtime' AND turn.seq<stop.seq
      AND json_extract(turn.payload,'$.outcome')='interrupted'
      AND json_extract(turn.payload,'$.step')=json_extract(s.state,'$.step')
      AND json_extract(s.state,'$.next')='boundary'
      AND json_extract(s.state,'$.exit') IS NULL
      AND json_extract(s.state,'$.setup.project_id')=r.project_id
      AND r.id NOT IN (SELECT fork_of FROM runs WHERE fork_of IS NOT NULL)
      AND NOT EXISTS (SELECT 1 FROM runs WHERE parent_id=r.id)
      AND NOT EXISTS (SELECT 1 FROM effects WHERE run_id=r.id AND receipt_seq IS NULL)
      AND NOT EXISTS (SELECT 1 FROM interrupts WHERE run_id=r.id AND status!='resolved')
      AND NOT EXISTS (SELECT 1 FROM events WHERE run_id=r.id AND seq>turn.seq
                      AND kind IN ('turn.started','effect.intent','tool.started'))
    ORDER BY r.updated_at DESC, r.id DESC LIMIT 10";

fn candidates(c: &Connection) -> Result<Vec<(RunId, Seq)>, StoreError> {
    let mut stmt = c.prepare(CANDIDATES)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))?;
    rows.map(|row| {
        let (id, seq) = row?;
        Ok((RunId(uuid(&id)?), seq_from(seq)?))
    })
    .collect()
}

impl ProjectStore {
    pub async fn interrupted_cancellations(&self) -> Result<Vec<(RunId, Seq)>, StoreError> {
        self.read(candidates).await
    }

    pub async fn fork_source(&self, run: RunId) -> Result<Option<RunId>, StoreError> {
        self.read(move |c| {
            let from: Option<Vec<u8>> = c
                .query_row(
                    "SELECT fork_of FROM runs WHERE id=?1 AND fork_of IS NOT NULL",
                    [id_sql(run)],
                    |r| r.get(0),
                )
                .optional()?;
            from.map(|bytes| uuid(&bytes).map(RunId)).transpose()
        })
        .await
    }

    /// The caller validates the selected snapshot, trust, and application scope.
    /// Recheck both the selection and its contents under the writer lock.
    /// One child per source, even on reconnect. A crash leaves a paused copy.
    pub async fn fork_cancelled(
        &self,
        source: RunId,
        seq: Seq,
        mut snapshot: Value,
    ) -> Result<Option<RunId>, StoreError> {
        let dir = self.dir();
        self.submit(move |c| {
            if !candidates(c)?.contains(&(source,seq)) {
                return Ok(None);
            }
            let state: String = c.query_row(
                "SELECT state FROM snapshots WHERE run_id=?1 AND seq=?2",
                params![id_sql(source),seq_sql(seq)], |r| r.get(0)
            )?;
            if canonical_json(&snapshot) != state {
                return Ok(None);
            }
            let project = snapshot["setup"]["project_id"].as_str().ok_or_else(|| corrupt("project_id"))?;
            let endpoint = snapshot["setup"]["endpoint"].as_str().ok_or_else(|| corrupt("endpoint"))?;
            let id = RunId::new();
            let now = Timestamp::now().to_string();
            c.execute(
                "INSERT INTO runs (id,project_id,root_id,role,status,fork_of,fork_seq,model_profile,created_at,updated_at,generation)
                 VALUES (?1,?2,?1,'top','paused',?3,?4,?5,?6,?6,2)",
                params![id_sql(id),project,id_sql(source),seq_sql(seq),endpoint,now],
            )?;
            let event = runtime_event(id,EventKind::RunCreated,json!({
                "project_id":project, "parent_id":null, "root_id":id.to_string(),
                "role":"top", "status":"queued", "model_profile":endpoint,
                "fork_of":source.to_string(), "fork_seq":seq
            }));
            events::insert(c,&dir,&event)?;
            let status = |from,to,generation,reason| runtime_event(id,EventKind::RunStatus,
                run_status_payload(from,to,generation,reason));
            use RunStatus::{Queued, Running, Paused};
            events::insert(c,&dir,&status(Queued,Running,1,None))?;
            let at = events::insert(c,&dir,&status(Running,Paused,2,Some(pause_reason::COMMAND)))?;
            if snapshot["setup"]["run_mode"] == "unattended" {
                snapshot["setup"]["run_mode"] = json!("ask");
            }
            snapshot["grants"] = json!([]);
            snapshot["inbox_after"] = json!(0);
            c.execute("INSERT INTO snapshots(run_id,seq,state) VALUES (?1,?2,?3)",
                params![id_sql(id),seq_sql(at),canonical_json(&snapshot)])?;
            Ok(Some(id))
        }, crate::writer::Commit::Durable).await
    }
}
