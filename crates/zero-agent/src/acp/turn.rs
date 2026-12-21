//! Bridge ACP requests to the same read-only run, trust and history used by /project.
use super::Options;
use crate::{
    dialogue::History,
    interactive::Dialog,
    journal::open_read_only_async,
    memory::MemoryMode,
    run::{self, NewRunArgs, RunAction, RunArgs, RunError},
    trust::{TrustSet, trust_check},
};
use std::process::ExitCode;
use tokio::sync::watch;
use za_agent::LoopOutcome;
use za_protocol::{BudgetKind, RunId, RunMode, RunStatus};
use za_secrets::SecretMasker;
use za_store::ProjectStore;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Grant {
    set: TrustSet,
    seq: u64,
}

impl Options {
    pub(super) async fn grant(&self) -> Option<Grant> {
        let path = run::existing_journal(&self.home, &self.project).ok()?;
        let store = open_read_only_async(&path).await.ok()?;
        let state = trust_check(&store, &self.project).await.ok()?;
        let seq = store.last_audit("trust.").await.ok()??.seq;
        state.trusted.then_some(Grant {
            set: state.set,
            seq,
        })
    }
}

pub(super) struct Session {
    grant: Grant,
    dialog: Box<Dialog>,
}

pub(crate) struct Turn {
    grant: Grant,
    pub(crate) stop: watch::Receiver<bool>,
    reply: Option<Reply>,
}

pub(super) struct Reply {
    pub reason: &'static str,
    pub text: Option<String>,
}

impl Reply {
    pub(super) fn stopped(reason: &'static str) -> Self {
        Self { reason, text: None }
    }
}

impl Session {
    pub(super) fn new(grant: Grant) -> Self {
        Self {
            grant,
            dialog: Box::new(Dialog::for_editor()),
        }
    }

    pub(super) async fn prompt(
        &mut self,
        cfg: &Options,
        task: String,
        stop: watch::Receiver<bool>,
    ) -> Option<Reply> {
        if cfg.grant().await.as_ref() != Some(&self.grant) || *stop.borrow() {
            return None;
        }
        let args = RunArgs {
            project: cfg.project.clone(),
            memory_mode: if cfg.read {
                MemoryMode::Read
            } else {
                MemoryMode::Off
            },
            action: RunAction::New(NewRunArgs {
                task,
                run_mode: RunMode::ReadOnly,
                model: cfg.model.clone(),
                attachment: None,
                work: None,
                review: None,
                work_mode: None,
                tier: None,
                max_wait: None,
            }),
            grants: vec![],
            budget: Default::default(),
            final_only: false,
            crash: None,
            checkpoint_timeout: None,
            hooks: Default::default(),
        };
        self.dialog.editor = Some(Turn {
            grant: self.grant.clone(),
            stop,
            reply: None,
        });
        let result = run::run_once(&cfg.home, args, Some(&mut self.dialog)).await;
        let turn = self.dialog.editor.take()?;
        if result.ok()? != ExitCode::SUCCESS || cfg.grant().await.as_ref() != Some(&self.grant) {
            return None;
        }
        turn.reply
    }
}

impl Turn {
    pub(crate) async fn check(
        &self,
        store: &ProjectStore,
        set: &TrustSet,
        mode: RunMode,
    ) -> Result<(), RunError> {
        if mode != RunMode::ReadOnly
            || *self.stop.borrow()
            || *set != self.grant.set
            || store.last_audit("trust.").await?.map(|row| row.seq) != Some(self.grant.seq)
        {
            return Err(RunError::Dialogue(
                "Запрос редактора отменён или доверие к проекту изменилось",
            ));
        }
        Ok(())
    }

    pub(crate) async fn report(
        &mut self,
        history: &mut History,
        store: &ProjectStore,
        run: RunId,
        outcome: LoopOutcome,
        masker: &SecretMasker,
    ) -> Result<ExitCode, RunError> {
        let reply = match outcome {
            LoopOutcome::Finished {
                status: RunStatus::Done,
                answer: Some(answer),
                ..
            } => {
                let text = run::report_sources(store, run, &answer).await;
                let text: String = masker
                    .mask(&text)
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .collect();
                if text.is_empty() || text.len() > 1024 * 1024 || *self.stop.borrow() {
                    return Ok(ExitCode::FAILURE);
                }
                history.completed(store, run).await?;
                Reply {
                    reason: "end_turn",
                    text: Some(text),
                }
            }
            LoopOutcome::Cancelled => Reply::stopped("cancelled"),
            LoopOutcome::BlockedOnBudget {
                kind: BudgetKind::Tokens,
            } => Reply::stopped("max_tokens"),
            LoopOutcome::BlockedOnBudget { .. } => Reply::stopped("max_turn_requests"),
            LoopOutcome::Paused { .. } => Reply::stopped("refusal"),
            _ => return Ok(ExitCode::FAILURE),
        };
        self.reply = Some(reply);
        Ok(ExitCode::SUCCESS)
    }
}

pub(crate) async fn cancelled(stop: &mut Option<watch::Receiver<bool>>) {
    if let Some(rx) = stop {
        let _ = rx.wait_for(|b| *b).await;
    }
}
