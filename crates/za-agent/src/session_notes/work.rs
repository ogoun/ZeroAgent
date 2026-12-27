//! One card per concrete assignment. Explicit work and claims keep their own lifecycle.
use super::{LoopDeps, LoopState, Message, Part, ToolsOutcome, append};
use crate::{
    state::MemoryState,
    turn::{CallVerdict, PlannedCall},
};
use serde_json::{Value, json};
use za_core::memory::WorkTask;
use za_protocol::{Actor, EventKind, RunMode, snapshot_trigger};

/// Only a receipt from this run can stand in for the same assignment.
/// Never search the project by title. Parallel runs may share a prompt.
pub(crate) fn reuse_task(task: &str, m: &MemoryState, calls: &mut [PlannedCall]) {
    if !m.full() {
        return;
    }
    for planned in calls {
        let c = &planned.call;
        let args = &c.arguments;
        if planned.verdict == CallVerdict::Run
            && (c.name == "memory_log" || (c.name == "memory" && args["action"] == "log"))
            && args["kind"] == "task"
            && args.get("scope").is_none()
            && args.get("space").is_none()
            && let Some(title) = args["title"].as_str()
        {
            if crate::select_task::refers_to_work(task) && crate::select_task::refers_to_work(title)
            {
                planned.verdict = CallVerdict::Reject(
                    "A follow-up is not a task title. No card created. Use the existing work and check its next step.".into()
                );
            } else if !m.explicit_task
                && !m.work_version_conflict
                && let Some((id, _, _)) = &m.managed_task
                && title.split_whitespace().eq(task.split_whitespace())
            {
                planned.verdict = CallVerdict::Reuse(format!(
                    "Already tracked in this run as {id}. No new task or additional fields saved. Continue the work. Save any distinct findings separately."
                ));
            }
        }
    }
}

fn step(items: &Value) -> Option<&str> {
    let rows = items.as_array()?;
    ["in_progress", "pending"].iter().find_map(|s| {
        rows.iter()
            .find(|row| row["status"] == *s)?
            .get("step")?
            .as_str()
    })
}

pub(super) async fn observe(
    deps: &LoopDeps,
    st: &mut LoopState,
    msg: &Message,
    out: &ToolsOutcome,
) {
    let mut started = false;
    let mut next = None;
    for part in &msg.parts {
        let Part::ToolCall(c) = part else { continue };
        if !out
            .results
            .iter()
            .any(|r| matches!(r,Part::ToolResult{call_id,is_error:false,..} if call_id==&c.id))
        {
            continue;
        }
        match c.name.as_str() {
            "plan_update" if c.arguments.get("task").is_some() => {
                st.memory.explicit_task = true;
                return;
            }
            "plan_update" => {
                started = true;
                next = step(&c.arguments["items"]);
            }
            "report_progress" => next = c.arguments["next"].as_str(),
            "ask_user" | "finish" | "memory" => continue,
            name if name.starts_with("memory_") => continue,
            _ if out.executed.contains(&c.id) => started = true,
            _ => {}
        }
    }
    if next.is_some() || (started && st.memory.managed_task.is_none()) {
        sync(deps, st, "in_progress", next.unwrap_or(&st.task).to_owned()).await;
    }
}

pub(super) async fn finish(deps: &LoopDeps, st: &mut LoopState, trigger: &str, complete: bool) {
    let next = if let Some((_, _, text)) = &st.memory.managed_task {
        if trigger == snapshot_trigger::STOP {
            return;
        }
        text.clone()
    } else {
        // A paused pre-upgrade run may already have an accepted local plan.
        let Some(plan) = &st.counters.open_plan else {
            return;
        };
        let Ok(Some(row)) = deps
            .journal
            .store()
            .latest_event(st.run, EventKind::PlanUpdated)
            .await
        else {
            return;
        };
        if row.actor != Actor::Model || row.seq > st.last_seq || row.payload.get("task").is_some() {
            return;
        }
        let Some(labels) = plan.pending_labels(&row.payload) else {
            return;
        };
        let Some(label) = labels.first() else { return };
        label.to_string()
    };
    let (status, next) = if trigger == snapshot_trigger::STOP {
        ("in_progress", next)
    } else if complete
        && !st.counters.operator_unresolved
        && st
            .counters
            .open_plan
            .as_ref()
            .is_none_or(|plan| plan.completed())
    {
        ("done", String::new())
    } else {
        ("blocked", next)
    };
    sync(deps, st, status, next).await;
}

async fn sync(deps: &LoopDeps, st: &mut LoopState, status: &'static str, next: String) {
    let m = &st.memory;
    let Some(work) = &m.work else { return };
    if st.exposure.private
        || m.answer_only
        || m.explicit_task
        || (m.managed_task.is_none() && !m.claimed.is_empty())
        || m.work_version_conflict
        || work.task_context.is_some()
        || matches!(st.setup.run_mode, RunMode::ReadOnly | RunMode::Plan)
        || !st.policy.permits_task_sync()
        || !deps.policy.permits_task_sync()
        || (m.managed_task.is_none() && crate::select_task::refers_to_work(&st.task))
    {
        return;
    }
    let current = m
        .managed_task
        .as_ref()
        .map(|(id, rev, _)| (id.clone(), *rev));
    let next = next.trim().chars().take(500).collect::<String>();
    if status == "in_progress"
        && m.managed_task
            .as_ref()
            .is_some_and(|(_, _, old)| old == &next)
    {
        return;
    }
    let ack = deps
        .memory
        .sync_work(WorkTask {
            run: st.run,
            title: st.task.clone(),
            current,
            next: next.clone(),
            status,
        })
        .await;
    if let Some((id, rev)) = ack.revisions.into_iter().next() {
        if st.memory.task_revs.contains_key(&id) {
            st.memory.task_revs.insert(id.clone(), rev);
        }
        st.memory.managed_task = Some((id.clone(), rev, next));
        let _=append(&deps.journal,st.run,Actor::Runtime,EventKind::MemoryWrite,json!({"op":"work_task","kind":"task","reference":id,"rev":rev,"outcome":"written","status":status})).await;
    } else if !ack.warnings.is_empty() {
        let _ = append(
            &deps.journal,
            st.run,
            Actor::Runtime,
            EventKind::MemoryWrite,
            json!({"op":"work_task","kind":"task","outcome":"failed","warnings":ack.warnings}),
        )
        .await;
    }
}
