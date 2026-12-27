//! Build a smaller active request from a durable conversation. The old
//! request blobs stay in the local journal. Never decide what to drop from a
//! network response, a wall clock or a model-generated summary.
use crate::{
    conversation::{Conversation, HistoryError, cut_points},
    state::LoopState,
};
use std::collections::BTreeSet;
use za_llm::{Message, Part, Role};

const INTERVAL: u32 = 12;
const RECENT: usize = 6;

fn called(msg: &Message, name: &str) -> bool {
    msg.parts
        .iter()
        .any(|p| matches!(p,Part::ToolCall(c) if c.name==name))
}

// Use only queries from successful searches, never raw diagnostics, chat
// answers, reasoning or tool errors as the source for an automatic search.
fn search_queries(messages: &[Message]) -> impl Iterator<Item = &str> {
    messages.windows(2).rev().filter_map(|pair| {
        let [request, result] = pair else { return None };
        if request.role != Role::Assistant || result.role != Role::Tool {
            return None;
        }
        request.parts.iter().rev().find_map(|part| {
            let Part::ToolCall(c) = part else { return None };
            if !(c.name == "memory_search"
                || (c.name == "memory" && c.arguments["action"] == "search"))
                || c.arguments.get("filters").is_some()
                || c.arguments.get("kind").is_some()
                || c.arguments.get("kinds").is_some()
            {
                return None;
            }
            let query = c.arguments["query"].as_str()?;
            result
                .parts
                .iter()
                .any(|p| matches!(p, Part::ToolResult{call_id,is_error:false,..} if call_id==&c.id))
                .then_some(query)
        })
    })
}

fn terms(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 3 && s.chars().any(char::is_alphabetic))
        .take(128)
}

// Pick an existing topic, never send a draft or new tool output to memory.
// Prefer a relevant older query over a recent search on another subject.
pub(crate) fn history_topic<'a>(
    st: &'a LoopState,
    question: &str,
    input: Option<&'a str>,
) -> Option<&'a str> {
    let work = st.memory.work.as_ref()?;
    let title = work
        .task_context
        .as_deref()
        .and_then(|s| s.split_once("] "))
        .and_then(|(_, s)| s.rsplit_once(" — k:"))
        .map(|(text, _)| text);
    let words = |s: &str| terms(s).map(str::to_lowercase).collect::<BTreeSet<_>>();
    let terms = words(question);
    search_queries(st.conv.messages())
        .chain(
            [
                input,
                Some(st.task.as_str()),
                title,
                Some(work.goal.as_str()),
            ]
            .into_iter()
            .flatten(),
        )
        .filter(|s| !s.trim().is_empty() && !crate::select_task::continuation(s))
        .enumerate()
        .max_by_key(|(i, s)| (words(s).intersection(&terms).count(), std::cmp::Reverse(*i)))
        .map(|(_, s)| s)
}

// Exact keyword retrieval may only match the plan when its verb differs
// from the outcome. Use the shared subject from the already masked input.
// The draft can select words but cannot supply new ones.
pub(crate) fn focus(masked: &str, question: &str) -> String {
    let wanted = terms(question)
        .map(str::to_lowercase)
        .collect::<BTreeSet<_>>();
    let mut used = BTreeSet::new();
    let shared = terms(masked)
        .filter(|word| {
            let term = word.to_lowercase();
            wanted.contains(&term) && used.insert(term)
        })
        .collect::<Vec<_>>();
    if shared.len() >= 2 {
        shared.join(" ")
    } else {
        masked.to_owned()
    }
}

// Keep complete recent evidence pairs alongside the plan. A later task
// read is not a replacement for the search and record that justified it.
fn evidence_blocks(old: &[Message], cuts: &[usize], n_ctx: u32) -> BTreeSet<usize> {
    let mut keep = BTreeSet::new();
    let mut left = (n_ctx as usize / 4).min(12 * 1024);
    let (mut reads, mut searches) = (0, 0);
    for pair in cuts.windows(2).rev() {
        let block = &old[pair[0]..pair[1]];
        let search = block.iter().any(|m| called(m, "memory_search"));
        let read = block.iter().any(|m| called(m, "memory_read"));
        if !(search && searches < 2 || read && reads < 2) || !replaceable(block) {
            continue;
        }
        let size = serde_json::to_vec(block).map_or(usize::MAX, |m| m.len());
        if size <= left {
            keep.insert(pair[0]);
            left -= size;
            searches += usize::from(search);
            reads += usize::from(read);
        }
    }
    keep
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
    let evidence = evidence_blocks(old, &cuts, st.setup.n_ctx);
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
            && !evidence.contains(&range.start)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_can_only_select_existing_subject_words() {
        let task = "Проверь архив Juno [masked]";
        assert_eq!(focus(task, "Архив JUNO и посторонний текст?"), "архив Juno");
        assert_eq!(focus(task, "Juno Juno Juno"), task);
        assert_eq!(focus(task, "Что дальше?"), task);
    }

    #[test]
    fn a_small_context_keeps_the_last_successful_pair_within_budget() {
        let mut messages = vec![];
        for i in 0..5 {
            messages.push(Message {
                role: Role::Assistant,
                parts: vec![Part::ToolCall(za_llm::ToolCall {
                    id: i.to_string(),
                    name: "memory_search".into(),
                    arguments: serde_json::json!({"query":format!("subject {i}")}),
                    raw_arguments: None,
                })],
            });
            messages.push(Message {
                role: Role::Tool,
                parts: vec![Part::ToolResult {
                    call_id: i.to_string(),
                    is_error: i == 4,
                    content: "x".repeat(if i == 3 { 2048 } else { 1100 }),
                }],
            });
        }
        let cuts = [0, 2, 4, 6, 8, 10];
        assert_eq!(evidence_blocks(&messages, &cuts, 8192), BTreeSet::from([4]));
        assert_eq!(
            evidence_blocks(&messages, &cuts, 65536),
            BTreeSet::from([4, 6])
        );
        assert_eq!(search_queries(&messages).next(), Some("subject 3"));
    }
}
