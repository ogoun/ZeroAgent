//! Build a smaller active request from a durable conversation. The old
//! request blobs stay in the local journal. Never decide what to drop from a
//! network response, a wall clock or a model-generated summary.
use crate::{
    conversation::{Conversation, HistoryError, cut_points},
    state::LoopState,
};
use za_llm::{Message, Part, Role};

const INTERVAL: u32 = 12;
const RECENT: usize = 6;

fn called(msg: &Message, name: &str) -> bool {
    msg.parts
        .iter()
        .any(|p| matches!(p,Part::ToolCall(c) if c.name==name))
}

// Repeated inventory polling may dominate long Operator conversations.
// Elide only identical observations from the same scope. Never elide
// commands, changed observations, failed reads or missing results.
fn observation(block: &[Message]) -> Option<[u8; 32]> {
    let [request, reply] = block else { return None };
    let [Part::ToolCall(c)] = request.parts.as_slice() else {
        return None;
    };
    if c.name != "operator_task"
        || !matches!(
            c.arguments["action"].as_str(),
            Some("inventory" | "report" | "service_status" | "service_paths" | "packages_check")
        )
    {
        return None;
    }
    let [
        Part::ToolResult {
            call_id,
            content,
            is_error: false,
        },
    ] = reply.parts.as_slice()
    else {
        return None;
    };
    if call_id != &c.id {
        return None;
    }
    let mut hash = blake3::Hasher::new();
    hash.update(&serde_json::to_vec(&c.arguments).ok()?);
    hash.update(&[0]);
    hash.update(content.as_bytes());
    Some(*hash.finalize().as_bytes())
}

fn replaceable(block: &[Message]) -> bool {
    let mut has_call = false;
    for part in block.iter().flat_map(|m| &m.parts) {
        match part {
            Part::ToolCall(c)
                if matches!(
                    c.name.as_str(),
                    "read"
                        | "glob"
                        | "search"
                        | "memory_read"
                        | "memory_search"
                        | "memory_tree"
                        | "memory_code"
                        | "plan_update"
                        | "report_progress"
                ) =>
            {
                has_call = true
            }
            Part::ToolCall(_) | Part::ToolResult { is_error: true, .. } => return false,
            _ => {}
        }
    }
    has_call
}

pub(crate) fn refresh(st: &mut LoopState) -> Result<(), HistoryError> {
    let Some(w) = &st.memory.work else {
        return Ok(());
    };
    if !st.trusted
        || !st.memory.full()
        || st.exposure.private
        || !st.memory.recall_scope.as_deref().is_some_and(|s| {
            s.strip_prefix("full:")
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        })
        || st.memory.note_review.is_some()
        || st.counters.operator_unresolved
        || st.meter.compact_pending
        || st.turn.saturating_sub(w.rotated) < INTERVAL
        || !st.conv.pending_calls().is_empty()
    {
        return Ok(());
    }
    let old = st.conv.messages();
    let mut cuts = cut_points(&st.conv);
    let Some(&tail) = cuts
        .iter()
        .rev()
        .filter(|&&i| i >= w.initial && old[i].role != Role::User)
        .nth(RECENT - 1)
    else {
        return Ok(());
    };
    if tail <= w.initial || !cuts.contains(&w.initial) {
        return Ok(());
    }
    let plan = old.iter().rposition(|m| called(m, "plan_update"));
    let progress = old.iter().rposition(|m| called(m, "report_progress"));
    let mut positions = vec![None; old.len()];
    let mut next = Vec::new();
    let mut dropped = 0;
    cuts.insert(0, 0);
    cuts.push(old.len());
    let mut latest = std::collections::BTreeMap::new();
    let mut duplicates = std::collections::BTreeSet::new();
    for pair in cuts.windows(2) {
        if let Some(key) = observation(&old[pair[0]..pair[1]])
            && let Some(prev) = latest.insert(key, pair[0])
        {
            duplicates.insert(prev);
        }
    }
    for block in cuts.windows(2) {
        let range = block[0]..block[1];
        // Never split provider preambles or tool batches. Keep all user and
        // runtime instructions, skill bodies, human answers and current plan.
        if range.start >= w.initial
            && range.start < tail
            && old[range.start].role != Role::User
            && !plan.is_some_and(|i| range.contains(&i))
            && !progress.is_some_and(|i| range.contains(&i))
            && (duplicates.contains(&range.start) || replaceable(&old[range.clone()]))
        {
            dropped += 1;
            continue;
        }
        // Replace our previous reminder instead of accumulating summaries.
        if range.start == w.initial
            && w.rotated > 0
            && old[range.start].role == Role::User
            && matches!(old[range.start].parts.as_slice(),[Part::Text(s)] if s.starts_with(&format!("[bfg journal {}]",st.run)))
            && !st.user_inputs.iter().any(|u| u.at == Some(range.start))
        {
            continue;
        }
        for i in range {
            positions[i] = Some(next.len() + usize::from(i >= w.initial));
            next.push(old[i].clone());
        }
    }
    if dropped < 3
        || st
            .user_inputs
            .iter()
            .filter_map(|u| u.at)
            .any(|i| positions.get(i).is_none_or(Option::is_none))
    {
        return Ok(());
    }
    let history = w
        .history
        .iter()
        .rev()
        .take(18)
        .rev()
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ");
    let text = format!(
        "[bfg journal {}] Work {} through turn {}. Earlier detail is in the local journal. When synced, use memory_read s:za-{}-{}@0 for the step log. Check receipts before changes. A returned tool is not proof of completion. Never repeat an uncertain change.\n{}",
        st.run, w.root, st.turn, st.setup.project_id, st.run, history
    );
    next.insert(
        w.initial,
        Message {
            role: Role::User,
            parts: vec![Part::Text(text)],
        },
    );
    let candidate = Conversation::from_messages(next)?;
    if serde_json::to_vec(candidate.messages()).map_or(usize::MAX, |m| m.len())
        >= serde_json::to_vec(old).map_or(0, |m| m.len())
    {
        return Ok(());
    }
    for u in &mut st.user_inputs {
        u.at = u.at.and_then(|i| positions[i]);
    }
    if let Some(hints) = &mut st.memory.file_hints {
        hints.remap(&positions);
    }
    st.conv = candidate;
    st.epoch += 1;
    st.meter.reset();
    st.memory.work.as_mut().unwrap().rotated = st.turn;
    Ok(())
}
