//! Actions specific to explicit full memory. Read-only runs keep the old effect sequence.
use crate::{
    conversation::HistoryError,
    driver::{LoopDeps, append},
    state::{LoopState, NoteReview},
    tools::ToolsOutcome,
    turn::{CallVerdict, PlannedCall},
};
use serde_json::json;
use za_core::memory::{MemoryLevel, SessionNote, TaskStep};
use za_llm::{Message, Part, Role, normalize::CallSource};
use za_protocol::{Actor, EventKind, Seq, Tier, snapshot_trigger};

mod work;
pub(crate) use work::reuse_task;

fn active(st: &LoopState) -> bool {
    st.trusted && st.memory.full() && !st.memory.legacy(st.ctx.step())
}

pub(crate) fn observe(deps: &LoopDeps, st: &mut LoopState, out: &ToolsOutcome) {
    // В режиме чтения остаются зависимости от версий прочитанных задач.
    // Команды и правки для снимка собираются только в полном режиме.
    if st.trusted
        && st
            .memory
            .recall_scope
            .as_deref()
            .is_some_and(|s| s.starts_with("read:"))
    {
        for e in &out.memory {
            if !e.write && e.outcome == "read" {
                st.memory.effect(e);
            }
        }
        return;
    }
    if !active(st) {
        return;
    }
    let m = &mut st.memory;
    for e in &out.memory {
        m.effect(e);
    }
    // Наблюдение не меняет список сделанных правок. При конкурирующих
    // чтениях разных версий нет надёжного порядка наблюдений.
    for (target, name, hash) in &out.index_changes {
        if (m.hashes.len() < 256 || m.hashes.contains_key(name))
            && out.read_stamps.iter().filter(|(t, _)| t == target).count() == 1
        {
            m.hashes.insert(name.clone(), hash.clone());
        }
    }
    for (p, h) in &out.changed {
        let path = p.strip_prefix(&st.setup.project_dir).unwrap_or(p);
        if path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let Some(s) = path.to_str() else { continue };
        let s = s.replace('\\', "/");
        if s.is_empty()
            || s.contains(':')
            || s.chars().any(char::is_control)
            || deps.masker.as_ref().is_some_and(|mask| mask.mask(&s) != s)
        {
            continue;
        }
        m.touched.retain(|v| v != &s);
        m.touched.push(s.clone());
        m.written_versions.insert(s.clone(), h.clone());
        if m.touched.len() > 6 {
            m.written_versions.remove(&m.touched[m.touched.len() - 7]);
        }
        if m.hashes.len() >= 256
            && !m.hashes.contains_key(&s)
            && let Some(known) = m.hashes.keys().find(|p| !m.touched.contains(p)).cloned()
        {
            m.hashes.remove(&known);
        }
        m.hashes.insert(s, h.clone());
        if m.touched.len() > 256 {
            m.hashes.remove(&m.touched.remove(0));
        }
    }
    let remote = out
        .operator_actions
        .iter()
        .filter_map(|(action, failed, unresolved)| {
            // Use the advertised enum, never an arbitrary model argument. A
            // queue acknowledgement is not proof of completion.
            let schema = st.frozen.tools.iter().find(|t| t.name == "operator_task")?;
            let known = schema.parameters["properties"]["action"]["enum"].as_array()?;
            if !known.iter().any(|a| a == action) {
                return None;
            }
            let suffix = if *unresolved { " (unconfirmed)" } else { "" };
            Some(za_core::memory::CommandNote {
                cmd: format!("operator_task {action}{suffix}"),
                failed: *failed,
            })
        });
    for c in out.commands.iter().cloned().chain(remote) {
        let cmd = deps
            .masker
            .as_ref()
            .map(|mask| mask.mask(&c.cmd).into_owned())
            .unwrap_or_else(|| c.cmd.clone());
        m.commands.push(za_core::memory::CommandNote {
            cmd: cmd.lines().next().unwrap_or("").chars().take(200).collect(),
            failed: c.failed,
        });
        if m.commands.len() > 10 {
            m.commands.remove(0);
        }
    }
}

// A draft may be replaced by a memory reminder. Decide before the first
// model delta, using the same state and step budget as at finalization.
pub(crate) fn may_nudge(st: &LoopState) -> bool {
    let m = &st.memory;
    active(st)
        && !m.nudged
        && !crate::select_task::end_retries(st)
        && !m.work_version_conflict
        // Запись и новый ответ требуют ещё двух ходов. Сохраняем готовый ответ.
        && st.budget.steps.is_none_or(|limit| limit.saturating_sub(st.counters.tree_steps()) >= 2)
        && !m.outcomes
        && !st.counters.operator_offline
        && (!m.touched.is_empty() || m.commands.iter().any(|c| c.failed
            || (c.cmd.starts_with("operator_task ") && !matches!(c.cmd.as_str(),
                "operator_task inventory" | "operator_task report"))))
}

pub(crate) const NUDGE: &str = "If useful and allowed, save one reusable result now with memory_log (kind changelog for changes or insight for decisions and pitfalls). Skip routine details. Then give the final answer in the originally requested format. Do not describe this reminder or change task status.";
pub(crate) const NUDGE_SMALL: &str = "If useful and allowed, save one result with memory action=log (kind changelog or insight). Then give the final answer in the original format. Omit bookkeeping.";

pub(crate) fn nudge(deps: &LoopDeps, st: &mut LoopState) -> Result<bool, HistoryError> {
    if !may_nudge(st) || !deps.memory.can_write() || deps.memory.level() == MemoryLevel::L0 {
        return Ok(false);
    }
    let reminder = if st.setup.tier == Tier::Small {
        NUDGE_SMALL
    } else {
        NUDGE
    };
    st.conv.push_user(reminder.to_owned())?;
    st.memory.nudged = true;
    Ok(true)
}

impl NoteReview {
    pub(crate) fn new(text: &str) -> Self {
        Self::MayLog(blake3::hash(text.as_bytes()).to_hex().to_string())
    }

    // Напоминание не даёт прав на изменение задач, запуск команд или правки.
    // Весь пакет отклоняется до исполнения, даже если его первый вызов допустим.
    pub(crate) fn take_log(&mut self, calls: &[PlannedCall]) -> bool {
        let Self::MayLog(hash) = self else {
            return false;
        };
        let [planned] = calls else { return false };
        let call = &planned.call;
        if planned.verdict != CallVerdict::Run
            || planned.source != CallSource::Native
            || !(call.name == "memory_log"
                || (call.name == "memory" && call.arguments["action"] == "log"))
            || !matches!(
                call.arguments["kind"].as_str(),
                Some("insight" | "changelog")
            )
        {
            return false;
        }
        *self = Self::AnswerOnly(std::mem::take(hash));
        true
    }

    /// Только квитанция одной успешной записи после служебной подсказки.
    /// Постановка в очередь или предупреждение требуют обычного ответа.
    pub(crate) fn record(&mut self, effects: &[za_core::memory::MemoryEffect]) {
        let Self::AnswerOnly(hash) = self else { return };
        let [effect] = effects else { return };
        let prefix = match effect.kind.as_deref() {
            Some("insight") => "i:",
            Some("changelog") => "c:",
            _ => return,
        };
        if effect.write
            && effect.op == "log"
            && effect.outcome == "written"
            && effect.rev.is_some_and(|rev| rev > 0)
            && effect.warnings.is_empty()
            && effect.reference.as_deref().is_some_and(|id| {
                id.starts_with(prefix) && za_core::memory::refs_in(id).first().copied() == Some(id)
            })
        {
            *self = Self::Recorded(std::mem::take(hash));
        }
    }

    pub(crate) fn take_recorded(&mut self, history: &[Message], quiet: bool) -> Option<String> {
        let Self::Recorded(hash) = self else {
            return None;
        };
        *self = Self::AnswerOnly(std::mem::take(hash));
        if quiet { self.original(history) } else { None }
    }

    pub(crate) fn original(&self, history: &[Message]) -> Option<String> {
        let (Self::MayLog(hash) | Self::AnswerOnly(hash) | Self::Recorded(hash)) = self;
        history
            .iter()
            .rev()
            .filter(|m| m.role == Role::Assistant)
            .flat_map(|m| &m.parts)
            .find_map(|part| match part {
                Part::Text(text) if blake3::hash(text.as_bytes()).to_hex().as_str() == hash => {
                    Some(text.clone())
                }
                _ => None,
            })
    }
}

struct Candidate {
    step: TaskStep,
    source: Option<Seq>,
    plan: Option<Seq>,
}

async fn candidate(deps: &LoopDeps, st: &LoopState, trigger: &str) -> Option<Candidate> {
    let m = &st.memory;
    let [task] = m.claimed.as_slice() else {
        return None;
    };
    if !matches!(
        trigger,
        snapshot_trigger::MANUAL | snapshot_trigger::PRE_COMPACT | snapshot_trigger::POST_COMPACT
    ) || m.work_version_conflict
        || !st.policy.permits_plan_sync()
        || !deps.policy.permits_plan_sync()
    {
        return None;
    }
    let rev = *m.task_revs.get(task)?;
    let store = deps.journal.store();
    let plan = store
        .latest_event(st.run, EventKind::PlanUpdated)
        .await
        .ok()?;
    let linked = plan.as_ref().filter(|p| p.payload.get("task").is_some());
    if linked.is_some_and(|p| {
        p.payload["task"] != task.as_str()
            || p.payload["rev"] != rev
            || st
                .counters
                .goal
                .as_ref()
                .is_some_and(|goal| !goal.allows_plan_sync(&p.payload))
    }) {
        return None;
    }
    if trigger == snapshot_trigger::POST_COMPACT {
        // Сводка не вытесняет следующий шаг явно связанного плана.
        if linked.is_some() {
            return None;
        }
        let next = st.last_next_step.trim();
        return (!next.is_empty()).then(|| Candidate {
            step: TaskStep {
                task: task.clone(),
                rev,
                next: next.into(),
            },
            source: None,
            plan: None,
        });
    }
    let report = store
        .latest_event(st.run, EventKind::ProgressReported)
        .await
        .ok()?;
    let recent = plan.iter().chain(report.iter()).max_by_key(|e| e.seq)?;
    if m.checkpoint_source.is_some_and(|seq| seq >= recent.seq)
        || store
            .latest_event(st.run, EventKind::MemoryWrite)
            .await
            .ok()?
            .is_some_and(|w| w.seq >= recent.seq)
    {
        return None;
    }
    let next = if recent.kind == EventKind::ProgressReported {
        recent.payload["next"].as_str()?
    } else {
        // Локальный план не является согласием на передачу текста его шагов.
        linked?;
        let items = recent.payload["items"].as_array()?;
        let current = items
            .iter()
            .find(|i| i["status"] == "in_progress")
            .or_else(|| items.iter().find(|i| i["status"] == "pending"))?;
        current["step"].as_str()?
    };
    let next = next.trim();
    (!next.is_empty()).then(|| Candidate {
        step: TaskStep {
            task: task.clone(),
            rev,
            next: next.into(),
        },
        source: Some(recent.seq),
        plan: linked.map(|p| p.seq),
    })
}

fn result_label(name: &str, failed: bool, unknown: bool) -> String {
    let status = if unknown {
        "unconfirmed, check receipt before any change"
    } else if failed {
        "failed"
    } else {
        "tool returned"
    };
    format!("{name} ({status})")
}

/// Record only model-visible text and observed outcomes. Never serialize the raw
/// conversation, raw argument objects, grants, tool output, provider replay data or reasoning.
pub(crate) async fn record(
    deps: &LoopDeps,
    st: &mut LoopState,
    msg: &Message,
    out: Option<&ToolsOutcome>,
) {
    if !active(st) {
        return;
    }
    let publish = deps.memory.can_write() && !st.exposure.private;
    let share_plan = publish && st.policy.permits_plan_sync() && deps.policy.permits_plan_sync();
    let Some(w) = &mut st.memory.work else { return };
    let mut prompts = Vec::new();
    if publish && st.turn == 1 {
        prompts.push(st.task.clone());
    }
    for input in st
        .user_inputs
        .iter()
        .skip(w.archived_inputs)
        .filter(|_| publish)
    {
        if let Ok(Some(bytes)) = deps.journal.store().get_blob(&input.text).await {
            let tag = if input.correct {
                "[correction]"
            } else {
                "[follow-up]"
            };
            prompts.push(format!("{tag} {}", String::from_utf8_lossy(&bytes)));
        }
    }
    w.archived_inputs = st.user_inputs.len();
    let mut answer = String::new();
    let mut calls = Vec::new();
    let mut partial = false;
    for part in &msg.parts {
        match part {
            Part::Text(text) if !st.exposure.private => answer.push_str(text),
            Part::ToolCall(c) => {
                let status = out.and_then(|o| {
                    o.results.iter().find_map(|r| match r {
                        Part::ToolResult {
                            call_id, is_error, ..
                        } if call_id == &c.id => Some(*is_error),
                        _ => None,
                    })
                });
                let unknown = status.is_none()
                    || out.is_some_and(|o| c.name == "operator_task" && o.operator_unresolved);
                partial |= unknown;
                let failed = status == Some(true);
                // A rejected tool name may itself contain untrusted text.
                let known = st.frozen.tools.iter().find(|t| t.name == c.name);
                let name = known.map_or("unknown_tool", |t| t.name.as_str());
                let label = if name == "operator_task" {
                    c.arguments["action"]
                        .as_str()
                        .filter(|a| {
                            known
                                .and_then(|t| {
                                    t.parameters["properties"]["action"]["enum"].as_array()
                                })
                                .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(*a)))
                        })
                        .map(|a| format!("operator_task {a}"))
                        .unwrap_or_else(|| name.to_owned())
                } else {
                    name.to_owned()
                };
                let summary = result_label(&label, failed, unknown);
                if publish && !failed && !unknown {
                    // Only the answer to an explicit question is user data.
                    // Keep all user and model text out of the controller reminder.
                    if c.name == "ask_user"
                        && let Some(reply) = out.and_then(|o| {
                            o.results.iter().find_map(|r| match r {
                                Part::ToolResult {
                                    call_id,
                                    content,
                                    is_error: false,
                                } if call_id == &c.id => Some(content),
                                _ => None,
                            })
                        })
                    {
                        if let Some(question) = c.arguments["question"].as_str() {
                            answer.push_str(&format!("\n[answered question] {question}"));
                        }
                        prompts.push(format!("[answer to question] {reply}"));
                    } else if share_plan
                        && c.name == "plan_update"
                        && let Some(items) = c.arguments["items"].as_array()
                    {
                        for item in items {
                            if let (Some(status), Some(step)) =
                                (item["status"].as_str(), item["step"].as_str())
                            {
                                answer.push_str(&format!("\n[plan · {status}] {step}"));
                            }
                        }
                    } else if share_plan && c.name == "report_progress" {
                        for key in ["done", "next", "blocked"] {
                            if let Some(text) = c.arguments[key].as_str() {
                                answer.push_str(&format!("\n[progress · {key}] {text}"));
                            }
                        }
                    }
                }
                calls.push((name.to_owned(), summary.clone(), failed));
                w.history.push(format!("{} {summary}", st.turn));
            }
            _ => {}
        }
    }
    if w.history.len() > 32 {
        w.history.drain(..w.history.len() - 32);
    }
    if !publish {
        return;
    }
    if let Some(out) = out
        && let Some(f) = &out.finish
        && !st.exposure.private
    {
        answer.clone_from(&f.result)
    }
    let turn = za_core::memory::JournalTurn {
        run: st.run,
        root: w.root,
        scope: st.memory.recall_scope.clone().unwrap_or_default(),
        prompt: (!prompts.is_empty()).then(|| prompts.join("\n")),
        answer: (!answer.trim().is_empty()).then_some(answer),
        calls,
        partial,
    };
    deps.memory.journal_turn(turn).await;
    if let Some(out) = out {
        work::observe(deps, st, msg, out).await;
    }
}

/// The snapshot transport keeps the tail. Put source-bound facts near the
/// end, after free-form reports. Never reopen paths or promote model text to
/// a user correction. A file receipt is historical, not a deployment receipt.
pub(crate) async fn handoff_facts(deps: &LoopDeps, st: &LoopState, lines: &mut Vec<String>) {
    let m = &st.memory;
    for path in m.touched.iter().rev().take(6).rev() {
        if let Some(hash) = m.written_versions.get(path)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && path.len() <= 240
        {
            lines.push(format!("Local project write {} BLAKE3 {hash} · recheck current version, no node deployment implied", serde_json::json!(path)));
        }
    }
    let mut corrections = Vec::new();
    for input in st.user_inputs.iter().rev().filter(|u| u.correct).take(3) {
        if let Ok(Some(bytes)) = deps.journal.store().get_blob(&input.text).await {
            let text = String::from_utf8_lossy(&bytes);
            let text = deps
                .masker
                .as_ref()
                .map_or_else(|| text.clone(), |mask| mask.mask(&text));
            let quoted = if text.len() <= 480 {
                serde_json::json!(text).to_string()
            } else {
                "long correction · consult the original user message before acting".into()
            };
            corrections.push(format!("User correction in this task · {quoted}"));
        }
    }
    lines.extend(corrections.into_iter().rev());
}

async fn handoff(deps: &LoopDeps, st: &LoopState, trigger: &str) -> Option<String> {
    let Some(work) = st.memory.work.as_ref() else {
        return st.memory.compact_summary.clone();
    };
    let mut lines = Vec::new();
    if let Some(text) = &st.memory.compact_summary {
        lines.push(
            text.chars()
                .rev()
                .take(1100)
                .collect::<String>()
                .chars()
                .rev()
                .collect(),
        );
    }
    if trigger == snapshot_trigger::SESSION_END
        && let Some(text) = &st.answer
        && !st.exposure.private
    {
        lines.push(text.clone());
    }
    let store = deps.journal.store();
    let share_plan = st.policy.permits_plan_sync() && deps.policy.permits_plan_sync();
    if share_plan
        && let Some(plan) = &st.counters.open_plan
        && let Ok(Some(row)) = store.latest_event(st.run, EventKind::PlanUpdated).await
        && row.actor == Actor::Model
        && row.seq <= st.last_seq
        && let Some(labels) = plan.pending_labels(&row.payload)
    {
        lines.push(format!(
            "Open steps {}",
            labels.join(" · ").chars().take(480).collect::<String>()
        ));
    }
    if share_plan && !st.last_next_step.is_empty() {
        lines.push(format!(
            "Next {}",
            st.last_next_step.chars().take(300).collect::<String>()
        ));
    }
    if !work.history.is_empty() {
        lines.push(work.history[work.history.len().saturating_sub(6)..].join(" · "));
    }
    if share_plan && let Some(summary) = st.counters.continuation.outstanding() {
        lines.push(summary);
    } else if st.counters.operator_unresolved {
        lines.push("Unconfirmed operation. Reconcile job receipts before any further changes. Do not retry.".into());
    }
    let status = store
        .latest_event(st.run, EventKind::RunStatus)
        .await
        .ok()
        .flatten();
    let field = |k: &str| {
        status
            .as_ref()
            .and_then(|e| e.payload[k].as_str())
            .unwrap_or_default()
    };
    let previous = work
        .previous
        .map(|r| format!(" previous s:za-{}-{r}", st.setup.project_id))
        .unwrap_or_default();
    lines.push(format!(
        "Work {}{previous} · {} {} · turn {}",
        work.root,
        field("to"),
        field("reason"),
        st.turn
    ));
    if let Some((id, rev, _)) = &st.memory.managed_task {
        let revision = st.memory.task_revs.get(id).unwrap_or(rev);
        lines.push(format!("Work task {id} · observed revision {revision}"));
    }
    if !st.memory.task_revs.is_empty() {
        lines.push(format!(
            "Tasks {}",
            st.memory
                .task_revs
                .keys()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(card) = work.task_context.as_deref() {
        lines.push(format!("Selected memory task {card}"));
    }
    if share_plan && !st.exposure.private {
        handoff_facts(deps, st, &mut lines).await;
    }
    lines.push(work_subject(&work.goal));
    Some(lines.join("\n"))
}

/// Use the same labels in live snapshots and delayed delivery after a restart.
/// The selected card stays separate from the user's own text.
pub fn work_subject(goal: &str) -> String {
    let label = if crate::select_task::refers_to_work(goal) {
        "Follow-up"
    } else {
        "Goal"
    };
    format!("{label} {}", goal.chars().take(500).collect::<String>())
}

pub(crate) async fn send(deps: &LoopDeps, st: &mut LoopState, trigger: &'static str) {
    send_status(deps, st, trigger, false).await;
}

pub(crate) async fn send_status(
    deps: &LoopDeps,
    st: &mut LoopState,
    trigger: &'static str,
    complete: bool,
) {
    if !active(st) || !deps.memory.can_write() {
        return;
    }
    // A project session may already exist when a later tool reads private
    // material. Close it without sending a note, file hashes or a task patch.
    if st.exposure.private {
        if trigger == snapshot_trigger::SESSION_END {
            close(deps, st.run).await;
        }
        return;
    }
    if matches!(
        trigger,
        snapshot_trigger::STOP | snapshot_trigger::SESSION_END
    ) {
        work::finish(deps, st, trigger, complete).await;
    }
    let candidate = candidate(deps, st, trigger).await;
    if trigger == snapshot_trigger::MANUAL && candidate.is_none() {
        return;
    }
    let plan = candidate.as_ref().and_then(|c| c.plan);
    if let Some(seq) = candidate.as_ref().and_then(|c| c.source) {
        st.memory.checkpoint_source = Some(seq);
    }
    let end = trigger == snapshot_trigger::SESSION_END;
    let status = if end && complete {
        "complete"
    } else {
        "partial"
    };
    let mut prompts = vec![st.task.clone()];
    for u in st.user_inputs.iter().rev().take(5).rev() {
        if let Ok(Some(bytes)) = deps.journal.store().get_blob(&u.text).await {
            prompts.push(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    let summary = if st.memory.work.is_some() {
        handoff(deps, st, trigger).await
    } else if end {
        st.answer
            .clone()
            .or_else(|| st.memory.compact_summary.clone())
    } else {
        st.memory.compact_summary.clone()
    };
    let m = &mut st.memory;
    let note = SessionNote {
        trigger,
        status,
        summary,
        prompts,
        files: m.touched.clone(),
        commands: m.commands.clone(),
        task_step: candidate.map(|c| c.step),
        taken_at: Some(jiff::Timestamp::now()),
    };
    let reply = deps.memory.session_note(st.run, note).await;
    for (task, rev) in reply.revisions {
        if let Some(seq) = plan {
            let _ = append(
                &deps.journal,
                st.run,
                Actor::Runtime,
                EventKind::PlanSynced,
                json!({"task":task,"plan_seq":seq.0,"rev":rev}),
            )
            .await;
        }
        m.task_revs.insert(task.clone(), rev);
        let _ = append(
            &deps.journal,
            st.run,
            Actor::Runtime,
            EventKind::MemoryWrite,
            json!({"op":"checkpoint","kind":"task","reference":task,"rev":rev,"outcome":"written"}),
        )
        .await;
    }
    if reply.sent || !reply.warnings.is_empty() || !reply.patched.is_empty() {
        let _=append(&deps.journal,st.run,Actor::Runtime,EventKind::MemorySnapshotSent,
            json!({"trigger":trigger,"status":status,"sent":reply.sent,"warnings":reply.warnings,"patched":reply.patched.len()})).await;
    }
    if !m.hashes.is_empty()
        && deps
            .memory
            .files_changed(st.run, m.hashes.clone().into_iter().collect())
            .await
    {
        // Список путей нужен для сводки. Повтор старых хешей мог бы
        // отменить более позднюю перепроверку из другой сессии.
        m.hashes.clear();
    }
    if end {
        close(deps, st.run).await;
    }
}

async fn close(deps: &LoopDeps, run: za_protocol::RunId) {
    if deps.memory.end_session(run, true).await {
        let _ = append(
            &deps.journal,
            run,
            Actor::Runtime,
            EventKind::MemorySessionEnded,
            json!({"ended":true}),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arguments: serde_json::Value) -> PlannedCall {
        PlannedCall {
            call: za_llm::ToolCall {
                name: name.into(),
                arguments,
                id: "n1".into(),
                raw_arguments: None,
            },
            source: CallSource::Native,
            verdict: CallVerdict::Run,
        }
    }

    #[test]
    fn note_review_implicit_resume_guards_both_tool_tiers() {
        use crate::select_task::guard_resume;
        let mut memory = crate::MemoryState::default();
        let mut status = [call("memory_update_entry", json!({"action":"status"}))];
        assert_eq!(guard_resume(&mut memory, &mut status), 0);
        assert_eq!(status[0].verdict, CallVerdict::Run);
        memory.resume_rejections = Some(0);
        assert_eq!(guard_resume(&mut memory, &mut status), 1);
        assert!(matches!(status[0].verdict, CallVerdict::Reject(_)));
        let mut claim = [call("memory", json!({"action":"claim"}))];
        assert_eq!(guard_resume(&mut memory, &mut claim), 1);
        assert_eq!(memory.resume_rejections, Some(2));
        let mut mixed = [
            call("memory", json!({"action":"log","kind":"task"})),
            call("memory", json!({"action":"log","kind":"insight"})),
            call("read", json!({})),
        ];
        assert_eq!(guard_resume(&mut memory, &mut mixed), 1);
        assert_eq!(memory.resume_rejections, Some(0));
        assert_eq!(mixed[1].verdict, CallVerdict::Run);
        assert_eq!(mixed[2].verdict, CallVerdict::Run);
    }

    #[test]
    fn note_review_permits_one_outcome_across_resume() {
        for allowed in [
            call("memory_log", json!({"kind":"changelog"})),
            call("memory", json!({"action":"log","kind":"insight"})),
        ] {
            let mut review = NoteReview::new("one");
            let calls = std::slice::from_ref(&allowed);
            assert!(review.take_log(calls));
            let mut restored: NoteReview = serde_json::from_value(json!(review)).unwrap();
            assert!(!restored.take_log(calls));
            assert!(matches!(restored, NoteReview::AnswerOnly(_)));
        }
    }

    #[test]
    fn note_review_rejects_unrelated_or_mixed_calls() {
        let log = call("memory_log", json!({"kind":"insight"}));
        let mut rejected = log.clone();
        rejected.verdict = CallVerdict::Reject("invalid".into());
        for batch in [
            vec![call("memory_update_entry", json!({"action":"status"}))],
            vec![call("memory", json!({"action":"claim","kind":"insight"}))],
            vec![call("memory_log", json!({"kind":"task"}))],
            vec![log.clone(), call("edit", json!({}))],
            vec![log.clone(), log],
            vec![rejected],
        ] {
            assert!(!NoteReview::new("one").take_log(&batch));
        }
    }

    #[test]
    fn note_delivery_requires_a_written_receipt_and_a_quiet_boundary() {
        let effect = za_core::memory::MemoryEffect {
            op: "log".into(),
            kind: Some("insight".into()),
            reference: Some("i:01MA2FN2G7EEYTT67VQ2MEXCFQ".into()),
            rev: Some(1),
            outcome: "written".into(),
            write: true,
            ..Default::default()
        };
        let mut allowed = NoteReview::new("one");
        let history = [Message {
            role: Role::Assistant,
            parts: vec![Part::Text("one".into())],
        }];
        allowed.record(std::slice::from_ref(&effect));
        assert!(matches!(allowed, NoteReview::MayLog(_)));
        assert!(allowed.take_log(&[call("memory_log", json!({"kind":"insight"}))]));
        for invalid in [
            za_core::memory::MemoryEffect {
                write: false,
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                rev: None,
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                reference: None,
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                kind: Some("task".into()),
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                warnings: vec!["check".into()],
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                outcome: "queued".into(),
                ..effect.clone()
            },
            za_core::memory::MemoryEffect {
                outcome: "refused".into(),
                ..effect.clone()
            },
        ] {
            let mut denied = allowed.clone();
            denied.record(&[invalid]);
            assert!(denied.take_recorded(&history, true).is_none());
        }
        allowed.record(&[effect.clone(), effect.clone()]);
        assert!(allowed.take_recorded(&history, true).is_none());
        allowed.record(&[effect]);
        let mut saved: NoteReview = serde_json::from_value(json!(allowed)).unwrap();
        assert!(saved.clone().take_recorded(&[], true).is_none());
        assert!(saved.take_recorded(&history, false).is_none());
        assert!(saved.take_recorded(&history, true).is_none());
        assert_eq!(
            allowed.take_recorded(&history, true).as_deref(),
            Some("one")
        );
        assert!(allowed.take_recorded(&history, true).is_none());
    }

    #[test]
    fn note_review_only_restores_exact_assistant_text() {
        let review = NoteReview::new("one");
        let mut history = vec![
            Message {
                role: Role::User,
                parts: vec![Part::Text("one".into())],
            },
            Message {
                role: Role::Assistant,
                parts: vec![Part::Text("one!".into())],
            },
        ];
        assert_eq!(review.original(&history), None);
        history.push(Message {
            role: Role::Assistant,
            parts: vec![Part::Text("one".into())],
        });
        assert_eq!(review.original(&history).as_deref(), Some("one"));
    }

    #[test]
    fn a_follow_up_never_becomes_its_own_card_even_without_a_managed_task() {
        let m = crate::MemoryState {
            recall_scope: Some("full:project".into()),
            ..Default::default()
        };
        let mut batch = [
            call("memory_log", json!({"kind":"task","title":"Доделывай!"})),
            call(
                "memory",
                json!({"action":"log","kind":"task","title":"Продолжай"}),
            ),
            call(
                "memory_log",
                json!({"kind":"task","title":"Доделай экспорт таблиц"}),
            ),
            call("memory_log", json!({"kind":"insight","title":"Продолжай"})),
            call("memory_update_entry", json!({"action":"status"})),
        ];
        reuse_task("Доделывай", &m, &mut batch);
        assert!(
            batch[..2]
                .iter()
                .all(|c| matches!(c.verdict, CallVerdict::Reject(_)))
        );
        assert!(batch[2..].iter().all(|c| c.verdict == CallVerdict::Run));
        assert_eq!(work_subject("Доделывай"), "Follow-up Доделывай");
        assert_eq!(
            work_subject("Доделай экспорт таблиц"),
            "Goal Доделай экспорт таблиц"
        );
    }

    #[test]
    fn reuse_only_this_runs_own_assignment() {
        let task = "Test  Project";
        let mut m = crate::MemoryState {
            recall_scope: Some("full:project".into()),
            managed_task: Some(("k:parent".into(), 2, "step".into())),
            ..Default::default()
        };
        let mut batch = [
            call("memory_log", json!({"kind":"task","title":"Test Project"})),
            call(
                "memory",
                json!({"action":"log","kind":"task","title":"Test Project"}),
            ),
            call("memory_log", json!({"kind":"task","title":"Test project"})),
            call(
                "memory_log",
                json!({"kind":"task","title":"Test Project","scope":"global"}),
            ),
            call(
                "memory_log",
                json!({"kind":"insight","title":"Test Project"}),
            ),
            call(
                "memory_log",
                json!({"kind":"task","title":"Test Project suite"}),
            ),
            call("memory_log", json!({"kind":"task","title":"Test Project"})),
        ];
        batch[6].verdict = CallVerdict::Reject("policy".into());
        reuse_task(task, &m, &mut batch);
        assert!(
            batch[..2]
                .iter()
                .all(|c| matches!(&c.verdict, CallVerdict::Reuse(s) if s.contains("k:parent")))
        );
        assert!(batch[2..6].iter().all(|c| c.verdict == CallVerdict::Run));
        assert!(matches!(batch[6].verdict, CallVerdict::Reject(_)));
        let mut e = za_core::memory::MemoryEffect {
            write: true,
            op: "log".into(),
            kind: Some("task".into()),
            reference: Some("k:other".into()),
            outcome: "written".into(),
            ..Default::default()
        };
        let mut another = crate::MemoryState::default();
        another.effect(&e);
        assert!(another.explicit_task);
        m.effect(&e);
        assert!(!m.explicit_task);
        e.reference = Some("k:parent".into());
        m.effect(&e);
        assert!(m.explicit_task);
    }

    #[test]
    fn receipts_track_own_updates_and_outcomes() {
        let mut m = crate::state::MemoryState::default();
        let mut e = za_core::memory::MemoryEffect {
            write: true,
            op: "claim".into(),
            kind: Some("task".into()),
            reference: Some("k:test".into()),
            rev: Some(2),
            outcome: "written".into(),
            ..Default::default()
        };
        m.effect(&e);
        assert_eq!(m.claimed, ["k:test"]);
        e.op = "release".into();
        e.rev = Some(3);
        m.effect(&e);
        assert!(m.claimed.is_empty() && !m.outcomes);
        assert_eq!(m.task_revs["k:test"], 3);
        e.kind = Some("insight".into());
        e.outcome = "refused".into();
        m.effect(&e);
        assert!(!m.outcomes);
        e.outcome = "queued".into();
        m.effect(&e);
        assert!(m.outcomes);
    }
}
