//! Final checks for the exact project migration drafts offered by the UI.
//! Match the original user task only. Project files and model text are untrusted.
use crate::{state::LoopState, tools::ToolsOutcome, turn::PlannedCall};
use za_llm::Part;
use za_protocol::RunRole;

const DRAFTS: [&str; 2] = [
    include_str!("transfer.en.txt"),
    include_str!("transfer.ru.txt"),
];
const LIMIT: u8 = 5;
pub(crate) const REPORT: &str = "You have run five searches after the latest confirmed memory write. Give the user the migration report now without more tools. Include gaps, failed checks and unfinished work. Only claim confirmed results.";

fn applies(st: &LoopState) -> bool {
    st.setup.role == RunRole::Top
        && st.trusted
        && st.memory.full()
        && st.user_inputs.is_empty()
        && st.counters.goal.is_none()
        && st.counters.open_plan.is_none()
        && !st.counters.replan
        && st.memory.note_review.is_none()
        && DRAFTS.iter().any(|draft| st.task.trim() == draft.trim())
}

pub(crate) fn report_due(st: &LoopState) -> bool {
    st.counters.transfer_checks == Some(LIMIT) && applies(st)
}

// Count committed tool receipts, never text claiming that a write succeeded.
// A new write restarts verification. Reading another source ends the streak.
// Mixed batches have no reliable execution order.
pub(crate) fn observe(st: &mut LoopState, out: &ToolsOutcome, calls: &[PlannedCall]) {
    let previous = st.counters.transfer_checks.take();
    if !applies(st) {
        return;
    }
    let (
        [call],
        [
            Part::ToolResult {
                call_id,
                is_error: false,
                ..
            },
        ],
    ) = (calls, out.results.as_slice())
    else {
        return;
    };
    if call_id != &call.call.id {
        return;
    }
    let name = call.call.name.as_str();
    if out.executed.is_empty() && name == "memory_search" {
        st.counters.transfer_checks = previous;
        return;
    }
    if out.executed.as_slice() != std::slice::from_ref(call_id) {
        return;
    }
    st.counters.transfer_checks = match (name, out.memory.as_slice()) {
        ("memory_write" | "memory_log" | "memory_update_entry", [effect])
            if effect.write && matches!(effect.outcome.as_str(), "written" | "unchanged") =>
        {
            Some(0)
        }
        ("memory_search", [effect]) if !effect.write && effect.outcome == "read" => {
            previous.map(|n| n.saturating_add(1).min(LIMIT))
        }
        ("report_progress" | "plan_update", _) => previous,
        _ => None,
    };
}
