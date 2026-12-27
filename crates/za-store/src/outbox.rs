//! Durable, ordered, project-local delivery of masked ZAM writes.
use crate::{ProjectStore, StoreError};
use rusqlite::{OptionalExtension, params};

pub struct Row {
    pub id: i64,
    pub key: String,
    pub request: Vec<u8>,
    pub state: String,
    pub receipt: Option<Vec<u8>>,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        key: r.get(1)?,
        request: r.get(2)?,
        state: r.get(3)?,
        receipt: r.get(4)?,
    })
}

#[derive(Default, Debug)]
pub struct Stats {
    pub pending: u64,
    pub failed: u64,
    /// Входит в pending. Возраст измерен по времени создания, а не последней попытки.
    pub overdue: u64,
    pub warn: bool,
}

impl Stats {
    pub const WARNING_COUNT: u64 = 10_000;

    pub fn high_volume(&self) -> bool {
        self.pending >= Self::WARNING_COUNT
    }
}

pub struct Summary {
    pub id: i64,
    pub created: String,
    pub state: String,
    pub attempts: u32,
    pub error: Option<String>,
}

impl ProjectStore {
    /// Locate user messages and answered prompts in the delivery journal. A step is tied to
    /// the exact model request (not just a timestamp or a turn number).
    /// Older bfg versions sent the reply but omitted the question. Recover
    /// only the question from that request's input, never a permission
    /// prompt, raw response, tool output or the next model request.
    pub async fn delivered_questions(
        &self,
        scope: String,
    ) -> Result<Vec<(Vec<u8>, String)>, StoreError> {
        self.read(move |db| {
            let mut query = db.prepare(
                "SELECT o.request,COALESCE((
                   SELECT json_extract(i.payload,'$.payload.question')
                   FROM events i WHERE instr(o.request,CAST('\"ask_user\"' AS BLOB))>0
                   AND i.run_id=e.run_id AND i.seq>e.seq
                   AND i.seq<COALESCE((SELECT min(m.seq) FROM events m WHERE m.run_id=e.run_id
                       AND m.kind='model.request' AND m.seq>e.seq),9223372036854775807)
                   AND i.kind='interrupt.opened' AND i.actor='runtime'
                   AND json_type(i.payload,'$.payload.question')='text'
                   AND json_extract(i.payload,'$.kind')='input'
                   ORDER BY i.seq LIMIT 1),'')
                 FROM memory_outbox o
                 JOIN events e ON e.seq=json_extract(CAST(o.request AS TEXT),'$[1].seq')
                 WHERE o.scope=?1 AND o.state='sent'
                   AND (json_type(CAST(o.request AS TEXT),'$[1].prompt')='text'
                        OR instr(o.request,CAST('\"ask_user\"' AS BLOB))>0)
                   AND o.idem_key='history:'||lower(hex(e.id)) AND e.kind='model.request'
                   AND replace(json_extract(CAST(o.request AS TEXT),'$[0]'),'-','')=lower(hex(e.run_id))
                 ORDER BY o.id DESC LIMIT 512",
            )?;
            Ok(query
                .query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    pub async fn outbox_put(
        &self,
        scope: String,
        key: String,
        request: Vec<u8>,
    ) -> Result<Row, StoreError> {
        self.write_durable(move |db| {
            db.execute(
                "INSERT INTO memory_outbox(scope,idem_key,request) VALUES (?1,?2,?3)
                ON CONFLICT(idem_key) DO NOTHING",
                params![scope, key, request],
            )?;
            db.query_row(
                "SELECT id,idem_key,request,state,receipt FROM memory_outbox
                WHERE idem_key=?1 AND scope=?2 AND request=?3",
                params![key, scope, request],
                row,
            )
            .optional()?
            .ok_or_else(|| StoreError::Corrupt("outbox key reused for a different request".into()))
        })
        .await
    }

    pub async fn outbox_first(&self, scope: String) -> Result<Option<Row>, StoreError> {
        self.read(move |db| {
            Ok(db
                .query_row(
                    "SELECT id,idem_key,request,state,receipt FROM memory_outbox
            WHERE scope=?1 AND state='pending' ORDER BY id LIMIT 1",
                    [scope],
                    row,
                )
                .optional()?)
        })
        .await
    }

    pub async fn outbox_mark(
        &self,
        id: i64,
        state: &'static str,
        error: Option<String>,
        receipt: Option<Vec<u8>>,
    ) -> Result<bool, StoreError> {
        self.write_durable(move |db| {
            Ok(db.execute("UPDATE memory_outbox SET state=?2,last_error=?3,receipt=?4,
                attempts=attempts+(?2!='dropped'),sent_at=CASE WHEN ?2='sent' THEN datetime('now') END
                WHERE id=?1 AND (state='pending' OR (state='failed' AND ?2='dropped'))",
                params![id,state,error,receipt])?==1)
        }).await
    }

    pub async fn outbox_stats(&self) -> Result<Stats, StoreError> {
        self.read(|db| {
            if db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? < 4 {
                return Ok(Stats::default());
            }
            Ok(db.query_row("SELECT count(*) FILTER(WHERE state='pending'),
            count(*) FILTER(WHERE state='failed'),count(*) FILTER(WHERE state='pending'
            AND created_at<=datetime('now','-30 days')) FROM memory_outbox WHERE state IN ('pending','failed')",
            [],|r| {
                let pending = r.get::<_, i64>(0)? as u64;
                let overdue = r.get::<_, i64>(2)? as u64;
                Ok(Stats {
                    pending,
                    failed: r.get::<_, i64>(1)? as u64,
                    overdue,
                    warn: pending >= Stats::WARNING_COUNT || overdue > 0,
                })
            })?)
        }).await
    }

    pub async fn outbox_list(&self) -> Result<Vec<Summary>, StoreError> {
        self.outbox_page(0, u32::MAX).await
    }

    /// Ordered by id, so delivery between pages cannot shift the next item.
    /// Never select the request, receipt, scope or idempotency key.
    pub async fn outbox_page(&self, after: i64, limit: u32) -> Result<Vec<Summary>, StoreError> {
        self.read(move |db| {
            if db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? < 4 {
                return Ok(Vec::new());
            }
            let mut query = db.prepare(
                "SELECT id,created_at,state,attempts,last_error FROM memory_outbox
                WHERE state IN ('pending','failed') AND id>?1 ORDER BY id LIMIT ?2",
            )?;
            Ok(query
                .query_map(params![after, limit], |r| {
                    Ok(Summary {
                        id: r.get(0)?,
                        created: r.get(1)?,
                        state: r.get(2)?,
                        attempts: r.get(3)?,
                        error: r.get(4)?,
                    })
                })?
                .collect::<Result<_, _>>()?)
        })
        .await
    }
}
