//! Only the accepting machine chooses the model, tools and project. A task has one hop.
use super::{
    AuditNew, Duration, Failure, Path, ProjectStore, Reply, Request, RunId, Share, Tunnel, Uuid,
    Verb, ask, audit_action, run, settings,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use za_protocol::{RunMode, RunStatus};
use za_store::StoreError;

static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

pub(super) fn available() -> bool {
    SLOT.available_permits() != 0
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskMode {
    Chat,
    Read,
}
impl TaskMode {
    pub(super) fn verb(self) -> Verb {
        match self {
            Self::Chat => Verb::Chat,
            Self::Read => Verb::Run,
        }
    }
    pub(crate) fn restrict(self, deps: &mut za_agent::LoopDeps) {
        deps.tools = Default::default();
        deps.skills = None;
        deps.checkpointer = None;
        for cap in &mut deps.capabilities {
            cap.tools.retain(|t| self.permits(&t.spec().schema.name));
        }
        deps.capabilities.retain(|c| !c.tools.is_empty());
    }
    fn permits(self, name: &str) -> bool {
        self == Self::Read && matches!(name, "read" | "glob" | "search")
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Job {
    pub command_id: Uuid,
    pub mode: TaskMode,
    pub goal: String,
    pub done_when: String,
    pub budget: u64,
}

pub(super) fn fresh(id: Uuid) -> bool {
    let age = jiff::Timestamp::now().as_millisecond() - ((id.as_u128() >> 80) as i64);
    id.get_version_num() == 7
        && id.get_variant() == uuid::Variant::RFC4122
        && (-300_000..86_400_000).contains(&age)
}
impl Job {
    pub(super) fn validate(&self) -> Result<(), Failure> {
        let mask =
            za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
        if !fresh(self.command_id)
            || !(512..=32768).contains(&self.budget)
            || [&self.goal, &self.done_when].iter().any(|s| {
                s.trim().is_empty()
                    || s.len() > 4096
                    || s.chars()
                        .any(|c| c.is_control() && c != '\n' || za_core::text::hidden_char(c))
                    || mask.mask(s).as_ref() != s.as_str()
            })
        {
            return Err(Failure::Refused);
        }
        Ok(())
    }
    fn args(&self, project: &Path, model: &str) -> run::RunArgs {
        let prompt = format!(
            "Вопрос другого узла. Ответьте по существу. Не делегируйте работу.\n{}\nКритерий готовности\n{}",
            self.goal, self.done_when
        );
        run::RunArgs {
            project: project.to_path_buf(),
            action: run::RunAction::New(run::NewRunArgs {
                task: prompt,
                model: Some(model.to_owned()),
                run_mode: RunMode::ReadOnly,
                max_wait: Some(Duration::from_secs(30)),
                attachment: None,
                work: None,
                review: None,
                work_mode: None,
                tier: None,
            }),
            memory_mode: crate::memory::MemoryMode::Off,
            budget: run::BudgetFlags {
                steps: Some(6),
                tokens: Some(self.budget),
                duration_secs: Some(180),
                ..Default::default()
            },
            grants: vec![],
            final_only: false,
            crash: None,
            checkpoint_timeout: None,
            hooks: Default::default(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    tainted: bool,
    command_id: Uuid,
    run: RunId,
    status: RunStatus,
    generation: u64,
    tokens: Option<u64>,
    answer: Option<String>,
    truncated: bool,
}
impl Receipt {
    fn queued(id: Uuid) -> Self {
        Self {
            tainted: true,
            command_id: id,
            run: RunId(id),
            status: RunStatus::Queued,
            generation: 0,
            tokens: None,
            answer: None,
            truncated: false,
        }
    }
    pub(super) fn ongoing(&self) -> bool {
        matches!(
            self.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::Pausing | RunStatus::Cancelling
        )
    }
}

pub(super) struct Target<'a> {
    pub home: &'a Path,
    pub source: &'a str,
    pub project: &'a str,
    pub share: &'a Share,
    pub path: &'a Path,
    pub store: &'a ProjectStore,
    pub trust: String,
}

impl Target<'_> {
    pub(super) async fn submit(&self, job: Job, occupied: bool) -> Result<Reply, Failure> {
        job.validate()?;
        let model = self.share.worker_model.as_deref().ok_or(Failure::Refused)?;
        if job.mode == TaskMode::Read && !self.share.allows(Verb::Read) {
            return Err(Failure::Refused);
        }
        let id = job.command_id;
        let key = id.to_string();
        let data = serde_json::to_vec(&(self.project, &job)).map_err(|_| Failure::Refused)?;
        let digest = blake3::hash(&data).to_hex().to_string();
        let prev = self
            .store
            .audit_by(audit_action::PEER_TASK, &key)
            .await
            .map_err(|_| Failure::Refused)?;
        if let Some(record) = prev.first() {
            if record.payload["digest"] != digest {
                return Err(Failure::Refused);
            }
            return progress(self.store, self.source, self.project, id, job.mode).await;
        }
        let run = RunId(id);
        if occupied
            || self
                .store
                .get_run(run)
                .await
                .map_err(|_| Failure::Refused)?
                .is_some()
        {
            return Err(Failure::Refused);
        }
        let slot = SLOT.try_acquire().map_err(|_| Failure::Busy)?;
        let mandate = crate::schedule::Mandate::for_peer(
            self.home,
            self.path,
            model,
            self.trust.clone(),
            job.mode,
            job.budget,
        )
        .map_err(|_| Failure::Refused)?;
        let reserved=self.store.append_audit_once(AuditNew{
            action:audit_action::PEER_TASK.into(),target:key,actor:"peer".into(),
            payload:json!({"peer":self.source,"project":self.project,"mode":job.mode,"budget":job.budget,"digest":digest,"tainted":true}),
        },"reserved").await.map_err(|_|Failure::Refused)?;
        if reserved.is_none() {
            return Err(Failure::Refused);
        }
        let args = job.args(self.path, model);
        let home = self.home.to_owned();
        let project = self.project.to_owned();
        let model = model.to_owned();
        // Keep a single slot across reconnects. A second request can only read the receipt.
        std::thread::Builder::new()
            .name("peer-task".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let _slot = slot;
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    let path = args.project.clone();
                    let permitted = settings(&home).is_ok_and(|s| {
                        s.projects.get(&project).is_some_and(|p| {
                            p.allows(job.mode.verb())
                                && (job.mode != TaskMode::Read || p.allows(Verb::Read))
                                && p.worker_model.as_ref() == Some(&model)
                                && run::canonical_project(&p.path).ok().as_ref() == Some(&path)
                        })
                    });
                    if permitted
                        && Box::pin(run::run_checked(&home, args, None, Some((run, &mandate))))
                            .await
                            .is_ok()
                        && let Ok(store) = run::open_existing(&home, &path).await
                        && store.get_run(run).await.ok().flatten().is_some()
                    {
                        return;
                    }
                    if let Ok(store) = run::open_existing(&home, &path).await {
                        let _ = record_result(&store, run, None).await;
                    }
                });
            })
            .map_err(|_| Failure::Refused)?;
        Ok(Reply::Task {
            receipt: Receipt::queued(id),
        })
    }
}

// Store a masked, bounded answer as a verified blob. The audit contains only its digest.
pub(crate) async fn record_result(
    store: &ProjectStore,
    run: RunId,
    answer: Option<&str>,
) -> Result<(), StoreError> {
    let mut truncated = false;
    let hash = if let Some(value) = answer {
        let mut end = value.len().min(4096);
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        truncated = end < value.len();
        Some(store.put_blob(&value.as_bytes()[..end]).await?)
    } else {
        None
    };
    store
        .append_audit_once(
            AuditNew {
                action: audit_action::PEER_RESULT.into(),
                target: run.to_string(),
                actor: "agent".into(),
                payload: json!({"hash":hash,"truncated":truncated,"tainted":true}),
            },
            "completed",
        )
        .await?;
    Ok(())
}

pub(super) async fn progress(
    store: &ProjectStore,
    source: &str,
    project: &str,
    id: Uuid,
    mode: TaskMode,
) -> Result<Reply, Failure> {
    if !fresh(id) {
        return Err(Failure::Refused);
    }
    let key = id.to_string();
    let entries = store
        .audit_by(audit_action::PEER_TASK, &key)
        .await
        .map_err(|_| Failure::Refused)?;
    if entries.len() != 1
        || entries[0].payload["peer"] != source
        || entries[0].payload["project"] != project
        || entries[0].payload["mode"] != json!(mode)
    {
        return Err(Failure::Refused);
    }
    let mut receipt = Receipt::queued(id);
    let result = store
        .audit_by(audit_action::PEER_RESULT, &key)
        .await
        .map_err(|_| Failure::Refused)?;
    if let Some(row) = store
        .get_run(receipt.run)
        .await
        .map_err(|_| Failure::Refused)?
    {
        receipt.status = row.status;
        receipt.generation = row.generation;
        receipt.tokens = store.verified_tokens(row.id).await.ok().flatten();
        if matches!(
            row.status,
            RunStatus::Done | RunStatus::Partial | RunStatus::Blocked
        ) {
            if let Some(record) = result.first() {
                if !record.payload["hash"].is_null() {
                    let hash = serde_json::from_value(record.payload["hash"].clone())
                        .map_err(|_| Failure::Refused)?;
                    let bytes = store
                        .get_blob(&hash)
                        .await
                        .map_err(|_| Failure::Refused)?
                        .ok_or(Failure::Refused)?;
                    receipt.answer = Some(String::from_utf8(bytes).map_err(|_| Failure::Refused)?);
                    receipt.truncated = record.payload["truncated"] == true;
                }
            } else {
                receipt.status = RunStatus::Running;
            }
        }
    } else if !result.is_empty() {
        receipt.status = RunStatus::Failed;
    }
    Ok(Reply::Task { receipt })
}

pub(super) async fn send(
    tunnel: &Tunnel,
    peer: &str,
    project: &str,
    id: Uuid,
    mode: TaskMode,
    job: Option<Job>,
) -> Result<Receipt, Failure> {
    let project = project.to_owned();
    let request = if let Some(job) = job {
        job.validate()?;
        Request::Task {
            project,
            job,
            tainted: true,
        }
    } else {
        Request::TaskStatus {
            project,
            command_id: id,
            mode,
            beat: jiff::Timestamp::now().as_millisecond().max(0) as u64,
        }
    };
    let Reply::Task { receipt } = ask(tunnel, peer, request).await? else {
        return Err(Failure::Protocol);
    };
    if !receipt.tainted
        || receipt.command_id != id
        || receipt.run != RunId(id)
        || receipt.answer.as_ref().is_some_and(|s| s.len() > 4096)
    {
        return Err(Failure::Protocol);
    }
    Ok(receipt)
}

pub(super) async fn client(
    tunnel: &Tunnel,
    peer: &str,
    project: &str,
    job: Job,
) -> Result<(), Failure> {
    let id = job.command_id;
    eprintln!("command_id={id}");
    let mut start = Some(job);
    let mut last = String::new();
    for _ in 0..240 {
        let receipt = send(tunnel, peer, project, id, TaskMode::Read, start.take()).await?;
        // Provenance is assigned by the caller, never copied from the answer.
        let mut row = serde_json::to_value(&receipt).map_err(|_| Failure::Protocol)?;
        row["peer"] = json!(peer);
        row["project"] = json!(project);
        let row = row.to_string();
        if row != last {
            println!("{row}");
            last = row;
        }
        if !receipt.ongoing() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(Failure::Connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_hop_and_input_budgets() {
        for tool in [
            "bash",
            "edit",
            "request_grant",
            "peer_task",
            "web_search",
            "memory_read",
            "ask_user",
        ] {
            assert!(!TaskMode::Read.permits(tool));
        }
        assert!(TaskMode::Read.permits("read"));
        assert!(!TaskMode::Chat.permits("read"));
        let mut j = Job {
            mode: TaskMode::Read,
            command_id: Uuid::now_v7(),
            goal: "test".into(),
            done_when: "answer".into(),
            budget: 4096,
        };
        assert!(j.validate().is_ok());
        j.budget = 32769;
        assert!(j.validate().is_err());
        j.budget = 512;
        j.command_id = Uuid::nil();
        assert!(j.validate().is_err());
    }
}
