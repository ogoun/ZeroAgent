//! Durable delivery after gateway validation. Only matching trust and server scopes drain.
use crate::gateway::{BUSY_RETRY_MAX, RETRY_PAUSES, WRITE_TIMEOUT};
use crate::session::{AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding, register};
use crate::{
    Ctx, ErrorKind, Link, Method, QueuedWrite, RunBinding, Submit, WriteQueue, ZamError, ZamMemory,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use za_core::BoxFuture;
use za_protocol::RunId;
use za_store::{ProjectStore, outbox::Row};

mod workers;
pub use workers::queue_worker_end;

pub struct Outbox {
    store: ProjectStore,
    link: Arc<Link>,
    binding: RunBinding,
    scope: String,
    sender: tokio::sync::Mutex<()>,
}

#[derive(Serialize, Deserialize)]
struct Request {
    session: String,
    solution: Option<String>,
    area: Option<String>,
    method: String,
    path: String,
    if_match: Option<i64>,
    body: Value,
    // Keep the original bytes for existing online rows and replay of their keys.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deferred: bool,
}

fn error() -> ZamError {
    ZamError::new(ErrorKind::Protocol, "cannot verify memory outbox record")
}
type Reply = Result<(u16, Value), ZamError>;

impl Outbox {
    pub fn new(store: ProjectStore, port: &ZamMemory, scope: String) -> Self {
        Self {
            store,
            link: port.link(),
            binding: port.parts().binding.clone(),
            scope,
            sender: tokio::sync::Mutex::new(()),
        }
    }

    /// The caller holds the project lock and rechecks the grant before opening the queue.
    pub async fn drain(&self, limit: Duration) -> Result<u32, ZamError> {
        let _turn = self.sender.lock().await;
        let mut sent = 0;
        let deadline = self.link.clock().now() + limit;
        while let Some(row) = self.first().await? {
            match self.deliver(&row, deadline, false).await? {
                Some(Ok(_)) => sent += 1,
                Some(Err(_)) => continue,
                None => break,
            }
        }
        Ok(sent)
    }

    async fn first(&self) -> Result<Option<Row>, ZamError> {
        self.store
            .outbox_first(self.scope.clone())
            .await
            .map_err(|_| error())
    }

    // A disconnected run could not register its session. Never POST over
    // an existing session: registration would replace its metadata.
    async fn bind_deferred(&self, req: &Request) -> Result<RunId, ZamError> {
        let b = &self.binding;
        let solution = b.solution.as_deref().ok_or_else(error)?;
        let raw = req
            .session
            .strip_prefix(&format!("za-{}-", b.project_id))
            .ok_or_else(error)?;
        let run = RunId(raw.parse().map_err(|_| error())?);
        if !b.writable
            || req.session != crate::session_id(&b.project_id, run)
            || req.solution != b.solution
            || req.area != b.area
            || req.method != "POST"
            || req.path != format!("/api/v1/spaces/{solution}/entries")
        {
            return Err(error());
        }
        let client = self.link.client();
        let cx = Ctx {
            session: None,
            solution: Some(solution),
            area: b.area.as_deref(),
        };
        let path = format!("{SESSIONS_PATH}/{}", req.session);
        let get = || client.get_json(&path, &cx, SESSION_LIMIT);
        let session = match get().await {
            Err(e) if e.kind == ErrorKind::NotFound => {
                register(client, &req.session, b, &cx).await?;
                get().await?
            }
            other => other?,
        };
        if !matches_binding(&session, &req.session, b) || session["agent_type"] != AGENT_TYPE_TOP {
            return Err(error());
        }
        Ok(run)
    }

    async fn close_deferred(&self, run: RunId, cx: &Ctx<'_>, deadline: Instant) {
        if self
            .store
            .get_run(run)
            .await
            .ok()
            .flatten()
            .is_some_and(|r| r.status.is_terminal())
        {
            let sid = crate::session_id(&self.binding.project_id, run);
            let remaining = deadline.saturating_duration_since(self.link.clock().now());
            if !remaining.is_zero() {
                let _ = self
                    .link
                    .client()
                    .send_json(
                        Method::PATCH,
                        &format!("{SESSIONS_PATH}/{sid}"),
                        &json!({"ended":true}),
                        cx,
                        None,
                        None,
                        remaining.min(SESSION_LIMIT),
                    )
                    .await;
            }
        }
    }

    async fn deliver(
        &self,
        row: &Row,
        deadline: Instant,
        retry: bool,
    ) -> Result<Option<Reply>, ZamError> {
        if row.key.starts_with(workers::PREFIX) {
            return self.deliver_worker_end(row, deadline).await;
        }
        let req: Request = serde_json::from_slice(&row.request).map_err(|_| error())?;
        let method = Method::from_bytes(req.method.as_bytes()).map_err(|_| error())?;
        if !matches!(method, Method::POST | Method::PUT | Method::PATCH)
            || !req.path.starts_with("/api/v1/")
            || req.path.contains("..")
            || req.path.contains(['?', '#', '\\'])
        {
            return Err(error());
        }
        let cx = Ctx {
            session: Some(&req.session),
            solution: req.solution.as_deref(),
            area: req.area.as_deref(),
        };
        let mut pauses = RETRY_PAUSES.into_iter();
        if !self.link.available().await {
            return Ok(None);
        }
        let deferred_run = if req.deferred {
            let remaining = deadline.saturating_duration_since(self.link.clock().now());
            if remaining.is_zero() {
                return Ok(None);
            }
            match tokio::time::timeout(remaining, self.bind_deferred(&req)).await {
                Ok(Ok(run)) => Some(run),
                _ => return Ok(None),
            }
        } else {
            None
        };
        loop {
            let time = deadline.saturating_duration_since(self.link.clock().now());
            if time.is_zero() {
                return Ok(None);
            }
            let result = self
                .link
                .client()
                .send_json(
                    method.clone(),
                    &req.path,
                    &req.body,
                    &cx,
                    Some(&row.key),
                    req.if_match,
                    time.min(WRITE_TIMEOUT),
                )
                .await;
            self.link.note_outcome(result.as_ref().err());
            let (state, why, receipt) = match &result {
                Ok((status, v)) => {
                    // Do not save an echoed document, warning text or credentials in the receipt.
                    let entry = v.get("entry").filter(|e| e.is_object()).unwrap_or(v);
                    let mut summary = json!({});
                    for key in ["id", "rev", "current_rev", "kind", "ref"] {
                        if let Some(val) = entry.get(key).filter(|x| {
                            x.is_i64()
                                || x.as_str().is_some_and(|s| {
                                    s.len() <= 96
                                        && s.bytes().all(|b| {
                                            b.is_ascii_alphanumeric() || b"-_:".contains(&b)
                                        })
                                })
                        }) {
                            summary[key] = val.clone();
                        }
                    }
                    (
                        "sent",
                        None,
                        Some(serde_json::to_vec(&(*status, summary)).map_err(|_| error())?),
                    )
                }
                Err(e)
                    if e.status.is_some_and(|s| {
                        (400..500).contains(&s) && !matches!(s, 401 | 403 | 408 | 429)
                    }) =>
                {
                    ("failed", Some(e.kind.as_str().to_owned()), None)
                }
                Err(e) => ("pending", Some(e.kind.as_str().to_owned()), None),
            };
            if !self
                .store
                .outbox_mark(row.id, state, why, receipt)
                .await
                .map_err(|_| error())?
            {
                return Err(error());
            }
            if state != "pending" {
                if let Some(run) = deferred_run {
                    self.close_deferred(run, &cx, deadline).await;
                }
                return Ok(Some(result));
            }
            let Err(e) = result else { return Err(error()) };
            let wait = pauses.next().map(|pause| e.retry_after.unwrap_or(pause));
            if retry
                && matches!(
                    e.kind,
                    ErrorKind::Interrupted
                        | ErrorKind::Offline
                        | ErrorKind::Timeout
                        | ErrorKind::Busy
                        | ErrorKind::RateLimited
                        | ErrorKind::RequestTimeout
                        | ErrorKind::Server
                )
                && let Some(d) = wait
                && (e.retry_after.is_none() || d <= BUSY_RETRY_MAX)
                && self.link.clock().now() + d < deadline
            {
                self.link.clock().sleep(d).await;
                continue;
            }
            if matches!(
                e.kind,
                ErrorKind::Offline | ErrorKind::NotZam | ErrorKind::Interrupted
            ) {
                self.link.drop_to_l0(&e);
            }
            return Ok(None);
        }
    }

    async fn enqueue(&self, q: QueuedWrite, deadline: Instant) -> Result<Submit, ZamError> {
        let _turn = self.sender.lock().await;
        let req = Request {
            deferred: self.link.deferred(),
            session: q.session,
            solution: q.solution,
            area: q.area,
            method: q.method,
            path: q.path,
            if_match: q.if_match,
            body: q.body,
        };
        let row = self
            .store
            .outbox_put(
                self.scope.clone(),
                q.key,
                serde_json::to_vec(&req).map_err(|_| error())?,
            )
            .await
            .map_err(|_| error())?;
        match row.state.as_str() {
            "sent" => {
                return Ok(Submit::Sent(Ok(serde_json::from_slice(
                    row.receipt.as_deref().ok_or_else(error)?,
                )
                .map_err(|_| error())?)));
            }
            "pending" => {}
            _ => return Err(error()),
        }
        if req.deferred {
            return Ok(Submit::Queued { outbox: row.id });
        }
        while let Some(first) = self.first().await? {
            match self.deliver(&first, deadline, true).await? {
                Some(reply) if first.id == row.id => return Ok(Submit::Sent(reply)),
                Some(_) => continue,
                None => return Ok(Submit::Queued { outbox: row.id }),
            }
        }
        Err(error())
    }
}

impl WriteQueue for Outbox {
    fn submit(&self, row: QueuedWrite, deadline: Option<Instant>) -> BoxFuture<'_, Submit> {
        Box::pin(async move {
            let end = deadline.unwrap_or_else(|| self.link.clock().now() + WRITE_TIMEOUT);
            self.enqueue(row, end)
                .await
                .unwrap_or_else(|e| Submit::Sent(Err(e)))
        })
    }
}
