//! Small, atomic read-plan operations. Each goes through the same savepoint,
//! journal events, rate limit, control fences and leases as the single-item path.
use super::{
    Action, Address, Constraints, DENIED, Kind, Mailbox, ProjectStore, STALE, Work, member, work,
};
use crate::StoreError;
use std::sync::Arc;
use za_protocol::{EffectKey, RunId, RunRole, Seq};

pub const READ_BATCH: usize = 32;

fn bounded(len: usize) -> Result<(), StoreError> {
    if (1..=READ_BATCH).contains(&len) {
        Ok(())
    } else {
        Err(DENIED)
    }
}

impl Mailbox {
    /// Runtime supplies both capabilities and explicitly approves these read-only
    /// proposals. A failure at any point rolls back the complete group.
    pub async fn approve_reads(
        &self,
        proposals: Vec<(Mailbox, EffectKey, String)>,
        path: String,
    ) -> Result<Vec<Seq>, StoreError> {
        bounded(proposals.len())?;
        let mut scope = Constraints {
            reads: vec![path],
            ..Default::default()
        };
        scope.validate(&*self.mask)?;
        let owner = self.run;
        let mut messages = Vec::with_capacity(proposals.len());
        for (sender, key, text) in proposals {
            if !Arc::ptr_eq(&self.store.inner, &sender.store.inner) {
                return Err(DENIED);
            }
            messages.push(sender.prepare_send(key, Address::Run(owner), Kind::WorkItem, &text)?);
        }
        let dir = self.store.dir();
        let ids = self
            .store
            .write_durable(move |c| {
                let mut ids = Vec::with_capacity(messages.len());
                for message in messages {
                    let child = member(c, message.sender)?;
                    if child.role != RunRole::Worker || child.parent != Some(owner) {
                        return Err(DENIED);
                    }
                    let id = Self::publish(c, &dir, message)?;
                    ProjectStore::accept_one(c, &dir, owner, id, None)?;
                    let now = jiff::Timestamp::now().as_millisecond();
                    let draft = Self::apply_work(
                        c,
                        &dir,
                        owner,
                        id,
                        Action::Configure {
                            version: 1,
                            constraints: scope.clone(),
                        },
                        now,
                    )?;
                    Self::apply_work(
                        c,
                        &dir,
                        owner,
                        id,
                        Action::Approve {
                            version: draft.version,
                        },
                        now,
                    )?;
                    ids.push(id);
                }
                Ok(ids)
            })
            .await?;
        self.store.inner.wake.send_replace(());
        Ok(ids)
    }

    /// Check the plan position inside the transaction. No reader starts on a
    /// stale snapshot and a wrong item leaves no earlier claim behind.
    pub async fn claim_reads(&self, requests: Vec<(Seq, RunId)>) -> Result<Vec<Work>, StoreError> {
        bounded(requests.len())?;
        let owner = self.run;
        let dir = self.store.dir();
        self.store
            .write_durable(move |c| {
                let mut claimed = Vec::with_capacity(requests.len());
                for (id, worker) in requests {
                    let lease = Self::claim_one(c, &dir, owner, worker)?.ok_or(STALE)?;
                    if lease.id != id {
                        return Err(STALE);
                    }
                    claimed.push(lease);
                }
                Ok(claimed)
            })
            .await
    }

    /// Only a still-current assignment owned by this plan may be completed.
    /// Each reader supplies its own mailbox, as with a single finish.
    pub async fn finish_reads(&self, results: Vec<(Mailbox, Work)>) -> Result<(), StoreError> {
        bounded(results.len())?;
        let owner = self.run;
        let mut leases = Vec::with_capacity(results.len());
        for (worker, lease) in results {
            if !Arc::ptr_eq(&self.store.inner, &worker.store.inner)
                || lease.worker != Some(worker.run)
            {
                return Err(DENIED);
            }
            leases.push((worker.run, lease));
        }
        let dir = self.store.dir();
        self.store
            .write_durable(move |c| {
                for (worker, lease) in leases {
                    let id = lease.id;
                    let read_only: bool = c.query_row(
                        "SELECT COALESCE(MAX(writable)=0,0) FROM work_scope WHERE item=?1",
                        [super::seq_sql(id)],
                        |row| row.get(0),
                    )?;
                    if !read_only
                        || work(c, id, owner)? != lease
                        || member(c, worker)?.parent != Some(owner)
                    {
                        return Err(STALE);
                    }
                    Self::apply_work(
                        c,
                        &dir,
                        worker,
                        id,
                        Action::Finish {
                            epoch: lease.lease_epoch,
                        },
                        jiff::Timestamp::now().as_millisecond(),
                    )?;
                }
                Ok(())
            })
            .await?;
        self.store.inner.wake.send_replace(());
        Ok(())
    }
}
