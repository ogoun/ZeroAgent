use super::*;
use std::collections::BTreeSet;

impl Mailbox {
    /// Правка утверждённого плана чтения целиком. Менять область доступа,
    /// выдавать новые права или приглашать произвольные задания нельзя.
    /// Изъятые задания остаются без разрешения до закрытия владельца.
    pub async fn revise_read_plan(
        &self,
        expected: Vec<Work>,
        removed: BTreeSet<Seq>,
        previous: blake3::Hash,
        next: blake3::Hash,
        revision: u32,
    ) -> Result<Seq, StoreError> {
        if expected.is_empty()
            || expected.len() > 200
            || !expected.windows(2).all(|p| p[0].id < p[1].id)
            || (previous == next && removed.is_empty())
            || !(1..u32::MAX).contains(&revision)
        {
            return Err(DENIED);
        }
        let run = self.run;
        let dir = self.store.dir();
        self.store.write_durable(move |c| {
            let actor = member(c, run)?;
            if actor.role == RunRole::Worker || actor.root != run
                || !crate::control::can_dispatch(c,run)? {
                return Err(DENIED);
            }
            let count:i64 = c.query_row("SELECT count(*) FROM work_items WHERE owner=?1",
                [id_sql(run)], |r| r.get(0))?;
            if count != expected.len() as i64 {
                return Err(STALE);
            }
            let mut kept = vec![];
            let mut pending = vec![];
            let mut cancelled = vec![];
            let mut scope = c.prepare(
                "SELECT count(*),max(writable) FROM work_scope WHERE item=?1"
            )?;
            for item in &expected {
                if work(c,item.id,run)? != *item {
                    return Err(STALE);
                }
                let (paths,writable):(i64,Option<i64>) = scope.query_row([seq_sql(item.id)],
                    |r| Ok((r.get(0)?,r.get(1)?)))?;
                if paths == 0 || writable != Some(0) {
                    return Err(DENIED);
                }
                match item.state {
                    WorkState::Done => kept.push(item.id),
                    WorkState::Ready if removed.contains(&item.id) => cancelled.push(item.id),
                    WorkState::Ready => pending.push(item.id),
                    _ => return Err(STALE),
                }
            }
            if cancelled.len() != removed.len() || pending.len()+cancelled.len()==0 {
                return Err(STALE);
            }
            // Записываем полное разбиение по ID и обе версии в той же
            // транзакции, что отзыв старых разрешений и выдача новых.
            let seq = events::insert(c,&dir,&NewEvent{
                run_id:run,parent_seq:None,actor:Actor::User,kind:EventKind::TurnInput,
                tainted:false,payload:json!({
                    "mode":"interrupt","text":"revise read plan",
                    "previous":previous.to_hex().to_string(),"next":next.to_hex().to_string(),
                    "read_plan":{"from":revision,"to":revision+1,"kept":kept,
                        "pending":pending,"cancelled":cancelled}
                })
            })?;
            withdraw_pending(c,&dir,run)?;
            let now = jiff::Timestamp::now().as_millisecond();
            for id in pending {
                let draft = work(c,id,run)?;
                Self::apply_work(c,&dir,run,id,Action::Approve{version:draft.version},now)?;
            }
            Ok(seq)
        }).await
    }
}
