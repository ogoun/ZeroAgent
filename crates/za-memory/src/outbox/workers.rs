//! A stop may be recovered before the memory client is configured. The
//! queue stores only a pair of run IDs. Derive and verify both sessions
//! again at delivery, without creating sessions or following stored URLs.
use super::{Outbox, Reply, error};
use crate::{
    Ctx, ErrorKind, Method, ZamError,
    session::{AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding, matches_scope},
    session_id,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Instant;
use za_protocol::{RunId, RunRole};
use za_store::{ProjectStore, StoreError, outbox::Row};

pub(super) const PREFIX: &str = "end-worker-";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    parent: RunId,
    worker: RunId,
}

impl End {
    fn key(&self, scope: &str) -> String {
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(format!("{scope}/{}/{}", self.parent, self.worker).as_bytes());
        format!("{PREFIX}{hash:x}")
    }

    async fn local(
        &self,
        store: &ProjectStore,
        scope: &str,
    ) -> Result<Option<za_protocol::RunStatus>, StoreError> {
        let Some(digest) = scope.strip_prefix("full:") else {
            return Ok(None);
        };
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let Some(child) = store.get_run(self.worker).await? else {
            return Ok(None);
        };
        if child.role != RunRole::Worker
            || child.parent_id != Some(self.parent)
            || child.root_id != self.parent
        {
            return Ok(None);
        }
        Ok(store
            .latest_snapshot(self.parent)
            .await?
            .is_some_and(|(_, snap)| {
                snap.pointer("/memory/recall_scope")
                    .and_then(|v| v.as_str())
                    == Some(scope)
            })
            .then_some(child.status))
    }
}

/// Persist cleanup before finishing the local stop. Delivery requires
/// the same full-memory grant and a locally terminated worker.
pub async fn queue_worker_end(
    store: &ProjectStore,
    parent: RunId,
    worker: RunId,
    scope: &str,
) -> Result<bool, StoreError> {
    let end = End { parent, worker };
    if end.local(store, scope).await?.is_none() {
        return Ok(false);
    }
    let bytes = serde_json::to_vec(&end).map_err(|e| StoreError::Serde(e.to_string()))?;
    let row = store
        .outbox_put(scope.to_owned(), end.key(scope), bytes)
        .await?;
    Ok(row.state == "pending")
}

enum Cleanup {
    Closed,
    AlreadyClosed,
    Mismatch,
}

impl Outbox {
    async fn close_worker(&self, end: &End) -> Result<Cleanup, ZamError> {
        let b = &self.binding;
        if !b.writable || b.solution.is_none() {
            return Ok(Cleanup::Mismatch);
        }
        let client = self.link.client();
        let parent = session_id(&b.project_id, end.parent);
        let worker = format!("{parent}:{}", end.worker);
        let path = format!("{SESSIONS_PATH}/{worker}");
        let cx = Ctx {
            session: None,
            solution: b.solution.as_deref(),
            area: b.area.as_deref(),
        };
        let child = match client.get_json(&path, &cx, SESSION_LIMIT).await {
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(Cleanup::AlreadyClosed),
            other => other?,
        };
        if !matches_scope(&child, &worker, b)
            || child["parent_id"] != parent
            || child["agent_type"] != "worker"
        {
            return Ok(Cleanup::Mismatch);
        }
        if !child["ended_at"].is_null() {
            return Ok(Cleanup::AlreadyClosed);
        }
        let root = client
            .get_json(&format!("{SESSIONS_PATH}/{parent}"), &cx, SESSION_LIMIT)
            .await?;
        if !matches_binding(&root, &parent, b) || root["agent_type"] != AGENT_TYPE_TOP {
            return Ok(Cleanup::Mismatch);
        }
        client
            .send_json(
                Method::PATCH,
                &path,
                &json!({"ended":true}),
                &Ctx {
                    session: Some(&worker),
                    ..cx
                },
                None,
                None,
                SESSION_LIMIT,
            )
            .await?;
        Ok(Cleanup::Closed)
    }

    pub(super) async fn deliver_worker_end(
        &self,
        row: &Row,
        deadline: Instant,
    ) -> Result<Option<Reply>, ZamError> {
        let result = if let Ok(end) = serde_json::from_slice::<End>(&row.request)
            && row.key == end.key(&self.scope)
            && let Some(status) = end
                .local(&self.store, &self.scope)
                .await
                .map_err(|_| error())?
        {
            // A second crash may have left the local stop half-finished.
            if !status.is_terminal() || !self.link.available().await {
                return Ok(None);
            }
            let time = deadline.saturating_duration_since(self.link.clock().now());
            if time.is_zero() {
                return Ok(None);
            }
            match tokio::time::timeout(time, self.close_worker(&end)).await {
                Ok(Ok(outcome)) => outcome,
                other => {
                    let why = other
                        .ok()
                        .and_then(Result::err)
                        .map_or("timeout", |e| e.kind.as_str());
                    self.store
                        .outbox_mark(row.id, "pending", Some(why.to_owned()), None)
                        .await
                        .map_err(|_| error())?;
                    return Ok(None);
                }
            }
        } else {
            Cleanup::Mismatch
        };
        let (state, why, reply) = match result {
            Cleanup::Closed | Cleanup::AlreadyClosed => ("sent", None, Ok((200, json!({})))),
            Cleanup::Mismatch => ("failed", Some("worker_scope".to_owned()), Err(error())),
        };
        if !self
            .store
            .outbox_mark(row.id, state, why, None)
            .await
            .map_err(|_| error())?
        {
            return Err(error());
        }
        Ok(Some(reply))
    }
}
