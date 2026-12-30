//! Project-local, read-only choices. Freeze the numbers before the first
//! question, and drop the store before waiting for a terminal or browser.
use super::{
    MemoryMode, RunError, RunId, SecretMasker, copy, form_line, memory_token_from_env, plain, run,
};
use crate::{dialogue::ConversationChoice, ui::dialog};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use za_core::text::{Clean, clean_invisible};
use za_protocol::{EventKind, Seq, audit_action, run::pause_reason as reason};
use za_store::StopAction;

#[derive(Serialize)]
struct Preview {
    title: String,
    at: Option<i64>,
    status: String,
    task: String,
    detail: String,
    run: String,
    source: Option<String>,
    action: Option<String>,
    alternate: Option<String>,
}

// Mask the entire value before clipping either representation. Only user-facing
// text belongs here, never a serialized snapshot, tool arguments or a reply.
fn visible(mask: &SecretMasker, text: &str, limit: usize) -> String {
    let (clean, _) = clean_invisible(text, Clean::Input);
    let masked = mask.mask(&clean);
    let mut chars = masked.trim().chars();
    let mut s: String = chars
        .by_ref()
        .take(limit)
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        s.push('…');
    }
    s
}

fn status_label(action: Option<StopAction>, status: &Value) -> &'static str {
    if let Some(action) = action {
        return match action {
            StopAction::Pause => copy("Apply saved pause", "Применить сохранённую паузу"),
            StopAction::Resume => copy("Resume worker", "Продолжить исполнителя"),
            StopAction::Correct => copy("Clarify the task", "Уточнить задание"),
            StopAction::Cancel => copy("Finish cancelling", "Завершить отмену"),
        };
    }
    if status["to"] == "blocked_on_budget" {
        return copy("Limit reached", "Достигнут лимит");
    }
    if status["to"] == "running" {
        return copy("Interrupted before completion", "Прервано до завершения");
    }
    match status["reason"].as_str().unwrap_or_default() {
        reason::COMMAND => copy("Paused by user", "Остановлено пользователем"),
        reason::NEEDS_APPROVAL => copy("Awaiting approval", "Нужно разрешение"),
        reason::NEEDS_INPUT => copy("Awaiting reply", "Нужен ответ"),
        reason::NEEDS_DECISION => copy("Check the outcome", "Нужно проверить результат"),
        reason::NEEDS_TRUST => copy("Folder trust required", "Нужно доверие к папке"),
        reason::PRIVACY => copy("Privacy check", "Проверка конфиденциальности"),
        reason::BUDGET => copy("Budget exhausted", "Исчерпан бюджет"),
        reason::PROVIDER => copy("Model unavailable", "Модель недоступна"),
        reason::QUEUE => copy("Queue timeout", "Истекло время ожидания в очереди"),
        reason::RESOURCE => copy("Insufficient resources", "Не хватает ресурсов"),
        reason::CONTEXT => copy("Context full", "Контекст заполнен"),
        reason::TOOL_ERRORS => copy("Tool errors", "Ошибки инструментов"),
        reason::MODEL_LOOP => copy("Repeated actions", "Повтор действий"),
        reason::REFUSAL => copy("Model refusal", "Отказ модели"),
        reason::WAITING => copy("Waiting", "Ожидание"),
        reason::INTERNAL => copy("Internal error", "Внутренняя ошибка"),
        reason::STORE => copy("Journal error", "Ошибка журнала"),
        reason::REPLAY_MISMATCH => copy("Replay mismatch", "Расхождение с журналом"),
        _ => copy("Paused", "На паузе"),
    }
}

impl Preview {
    fn new(
        id: RunId,
        task: &str,
        at: Option<jiff::Timestamp>,
        label: &str,
        mask: &SecretMasker,
    ) -> Self {
        let task = visible(mask, task, 32768);
        let title = if task.is_empty() {
            copy("No saved description", "Описание не сохранено").to_owned()
        } else {
            visible(
                mask,
                &task.split_whitespace().collect::<Vec<_>>().join(" "),
                100,
            )
        };
        let status = match at {
            Some(ts) if !dialog::connected() => format!(
                "{} · {label}",
                ts.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M:%S %:z")
            ),
            _ => label.to_owned(),
        };
        Self {
            title,
            at: at.map(|ts| ts.as_millisecond()),
            status,
            task,
            detail: String::new(),
            run: id.to_string(),
            source: None,
            action: None,
            alternate: None,
        }
    }

    fn identify(&mut self, source: Option<RunId>) {
        let short = |id: &str| id[id.len().saturating_sub(8)..].to_string();
        let id = short(&self.run);
        self.source = source.map(|s| s.to_string());
        let label = if let Some(from) = &self.source {
            let original = short(from);
            message!("Copy …{id} of …{original}", "Копия …{id} из …{original}")
        } else {
            format!("ID …{id}")
        };
        self.status = format!("{label} · {}", self.status);
    }

    fn progress(&mut self, mask: &SecretMasker, model: &str, step: u64, mode: MemoryMode) {
        let model = plain(&visible(mask, model, 128));
        let memory = match mode {
            MemoryMode::Full => copy("Full memory", "Полная память"),
            MemoryMode::Read => copy("Read-only memory", "Чтение памяти"),
            MemoryMode::Hints => copy("Memory hints", "Подсказки памяти"),
            MemoryMode::Off => copy("Memory off", "Память выключена"),
        };
        self.detail = message!("Step {step}", "Шаг {step}");
        if !model.is_empty() {
            self.detail.push_str(&format!(" · {model}"));
        }
        self.detail.push_str(&format!(" · {memory}"));
    }
}

fn choose(rows: &[Preview], history: bool) -> std::io::Result<Option<(usize, bool)>> {
    if rows.is_empty() {
        return Ok(None);
    }
    let prompt = if history {
        copy("Conversation number", "Номер разговора")
    } else {
        copy("Task number", "Номер задачи")
    };
    let web = dialog::connected();
    if !web {
        for (i, row) in rows.iter().enumerate() {
            eprintln!("  {}  {} · {}", i + 1, row.status, row.title);
            if let Some(other) = &row.alternate {
                eprintln!("  {}+  {other}", i + 1);
            }
        }
    }
    let prompt = if web {
        if history {
            copy(
                "Conversation number or expand a row",
                "Номер разговора или выбор из списка",
            )
        } else {
            copy(
                "Task number or expand a row",
                "Номер задачи или выбор из списка",
            )
        }
        .to_owned()
    } else {
        let hint = copy(
            "?1 to preview the first, Enter to cancel",
            "?1 — посмотреть первую, Enter — отмена",
        );
        format!("{prompt} [{hint}] > ")
    };
    loop {
        if web {
            let action = if history {
                copy("Open conversation", "Открыть разговор")
            } else {
                copy("Continue", "Продолжить")
            };
            let data = json!({"labels":[],"numbered":true,"previews":rows,"action":action});
            dialog::output("choices", format_args!("{data}"));
        }
        let Some(s) = form_line(&prompt)? else {
            return Ok(None);
        };
        let preview = s.strip_prefix('?');
        let raw = preview.unwrap_or(&s).trim();
        let switch = raw.strip_suffix('+');
        let index = switch
            .unwrap_or(raw)
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&i| i < rows.len());
        if preview.is_none() {
            return Ok(index
                .filter(|&i| switch.is_none() || rows[i].alternate.is_some())
                .map(|i| (i, switch.is_some())));
        }
        if let Some(i) = index {
            let row = &rows[i];
            eprintln!(
                "  {}  {}\n  {}\n  {}\n  {}",
                i + 1,
                row.status,
                row.detail,
                row.task.replace('\n', "\n  "),
                row.run
            );
        } else {
            notice!("No such number.", "Такого номера нет.");
        }
    }
}

pub(super) fn pick_history(
    options: Vec<ConversationChoice>,
    mode: MemoryMode,
) -> Result<Option<Vec<RunId>>, RunError> {
    let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
    let rows = options
        .iter()
        .map(|option| {
            let id = *option
                .ids
                .last()
                .expect("lineage includes the selected run");
            let mut row = Preview::new(
                id,
                &option.task,
                option.at,
                copy("Completed", "Завершено"),
                &mask,
            );
            row.progress(&mask, &option.model, option.step, mode);
            // Link short follow-ups only to other conversations already admitted
            // by the same scope, trust and exposure checks.
            if let Some(prev) = options
                .iter()
                .find(|p| p.ids.last() == option.ids.iter().rev().nth(1))
            {
                let earlier = visible(&mask, &prev.task, 1024);
                row.task.push_str(&message!(
                    "\n\nPrevious request\n{earlier}",
                    "\n\nПредыдущий запрос\n{earlier}"
                ));
            }
            row.identify(None);
            row
        })
        .collect::<Vec<_>>();
    Ok(choose(&rows, true)?.map(|(i, _)| options[i].ids.clone()))
}

pub(super) fn recoverable(snap: &Value) -> bool {
    snap["v"] == za_agent::SNAPSHOT_V
        && snap["setup"]["role"] == "top"
        && snap["setup"]["run_mode"] != "bypass"
        && snap["audit_head"].is_object()
        && snap["memory"]["claimed"]
            .as_array()
            .is_none_or(Vec::is_empty)
        && snap["memory"]["unsent_hashes"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty)
}

async fn recover_copy(home: &Path, project: &Path, id: RunId, seq: Seq) -> Result<RunId, RunError> {
    let changed = || {
        RunError::Dialogue(copy(
            "The task, history or folder trust changed. Reopen /resume.",
            "Изменились задача, журнал или доверие к папке. Откройте /resume заново.",
        ))
    };
    let store = run::open_existing(home, project).await?;
    let (at, raw) = store.latest_snapshot(id).await?.ok_or_else(changed)?;
    if seq != at || !recoverable(&raw) {
        return Err(changed());
    }
    for action in [audit_action::PEER_RESULT, audit_action::PEER_TASK] {
        if !store.audit_by(action, &id.to_string()).await?.is_empty() {
            return Err(changed());
        }
    }
    let snap: za_agent::Snapshot = serde_json::from_value(raw.clone()).map_err(|_| changed())?;
    let anchor = snap.audit_head.as_ref().ok_or_else(changed)?;
    run::verify_head(&store, anchor).await?;
    let check = super::trust_check(&store, project).await?;
    if snap.setup.project_dir != project
        || check.chain_broken
        || check.diff.is_some()
        || check.trusted != snap.trusted
        || store
            .last_audit("trust.")
            .await?
            .is_some_and(|e| e.seq > anchor.seq)
        || store.get_blob(&snap.frozen_ref).await?.is_none()
        || za_agent::Conversation::load(&store, &snap.messages)
            .await
            .is_err()
    {
        return Err(changed());
    }
    store
        .fork_cancelled(id, seq, raw)
        .await?
        .ok_or_else(changed)
}

type Versions = std::collections::BTreeMap<String, u64>;

/// Only a routing hint and memory revisions, never pending messages,
/// responses to prompts, grants, or command results from an old checkpoint.
pub(crate) struct Refresh {
    pub anchors: Vec<(RunId, Seq)>,
    pub scope: String,
    pub tasks: Versions,
    pub operator: Option<(crate::operator::direct::Route, String)>,
}

#[derive(Default)]
struct Saved {
    anchor: Option<(RunId, Seq)>,
    scope: String,
    versions: Versions,
    safe: bool,
    operator: Option<(crate::operator::direct::Route, String)>,
}

impl Saved {
    fn from_snapshot(
        snap: &Value,
        status: Option<&Value>,
        anchor: Option<(RunId, Seq)>,
    ) -> Result<Self, RunError> {
        let versions = match snap.pointer("/memory/task_revs") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| bad_versions())?,
            None => Versions::new(),
        };
        let operator = run::snapshot_route(snap)?.map(|r| {
            (
                r,
                snap["operator_scope"].as_str().unwrap_or_default().into(),
            )
        });
        let safe = status
            .is_some_and(|s| s["to"] == "paused" && s["reason"] != reason::NEEDS_DECISION)
            && snap["counters"]["operator_unresolved"] != true
            && snap["memory"]["unsent_hashes"]
                .as_object()
                .is_none_or(serde_json::Map::is_empty)
            && snap["setup"]["run_mode"] != "bypass";
        Ok(Self {
            scope: snap["memory"]["recall_scope"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            versions,
            anchor,
            safe,
            operator,
        })
    }

    fn changed(&self, current: &Versions) -> Result<Option<Versions>, RunError> {
        let mut updated = Versions::new();
        for (key, saved) in &self.versions {
            let Some(&now) = current.get(key) else {
                return Err(bad_versions());
            };
            if now == 0 || now < *saved {
                return Err(bad_versions());
            }
            if now != *saved {
                updated.insert(key.clone(), now);
            }
        }
        Ok((!updated.is_empty()).then_some(updated))
    }
}

// Preserve journal ordering only within valid pauses. Several checkpoints
// of one task can refer to the same current step. Keep all status anchors
// so a concurrent resume cannot be mistaken for an untouched old pause.
fn reconcile(
    saved: &[Saved],
    scope: &str,
    current: &Versions,
    explicit: bool,
) -> Result<(Vec<usize>, Vec<Refresh>, usize), RunError> {
    // Explicit /resume can also list unrelated, local-only runs. Keep them
    // accessible even when a linked card or the memory service is unavailable.
    let mut withheld = 0;
    let mut keep = Vec::new();
    let mut changed = Vec::new();
    for (i, s) in saved.iter().enumerate() {
        if explicit && s.versions.is_empty() {
            keep.push(i);
        } else if s.scope != scope {
            withheld += 1;
        } else {
            match s.changed(current) {
                Ok(None) => keep.push(i),
                Ok(Some(revs)) => changed.push((s, revs)),
                Err(_) if explicit => withheld += 1,
                Err(e) => return Err(e),
            }
        }
    }
    let mut targets: Vec<Refresh> = Vec::new();
    for (s, mut tasks) in changed {
        tasks.retain(|key, _| {
            !keep
                .iter()
                .any(|&i| saved[i].operator == s.operator && saved[i].versions.contains_key(key))
        });
        if tasks.is_empty() {
            continue;
        }
        let Some(anchor) = s.anchor.filter(|_| s.safe) else {
            if explicit {
                withheld += 1;
                continue;
            }
            return Err(RunError::Dialogue(copy(
                "The task changed while work was pending. Check previous job results before starting new work.",
                "Задача изменилась во время выполнения. Сверьте результат уже выданных заданий перед новыми действиями.",
            )));
        };
        if let Some(existing) = targets
            .iter_mut()
            .find(|t| t.tasks == tasks && t.operator == s.operator)
        {
            existing.anchors.push(anchor);
        } else {
            targets.push(Refresh {
                scope: scope.to_owned(),
                tasks,
                operator: s.operator.clone(),
                anchors: vec![anchor],
            });
        }
    }
    if !explicit && keep.is_empty() && targets.is_empty() {
        return Err(bad_versions());
    }
    Ok((keep, targets, withheld))
}

fn bad_versions() -> RunError {
    RunError::Recall(copy(
        "Could not verify paused tasks. Check the memory connection and retry Continue.",
        "Не удалось сверить задачи на паузе. Проверьте связь с памятью и повторите «Продолжай».",
    ))
}

pub(super) enum Pick {
    Current(Refresh),
    Empty,
    Cancelled,
    Ready(super::ResumeArgs, Option<Seq>),
}

pub(super) struct Continue {
    pub current: Option<RunId>,
    pub mode: za_protocol::RunMode,
}

fn linked(snap: &Value) -> bool {
    snap["trusted"] == true
        && snap["exposure"]["private"] != true
        && snap["memory"]["recall_scope"].as_str().is_some_and(|s| {
            s.strip_prefix("full:")
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        })
}

pub(super) async fn pick_pause(
    home: &Path,
    project: &Path,
    cfg: &super::AgentConfig,
    selected: Option<&str>,
    intent: Option<Continue>,
    review_memory: bool,
) -> Result<Pick, RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        if intent.is_some() {
            return Ok(Pick::Empty);
        }
        notice!(
            "No saved tasks in this folder.",
            "В этой папке пока нет сохранённых задач."
        );
        return Ok(Pick::Empty);
    }
    let store = run::inspect_resume(home, project, None).await?;
    let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
    let mut rows = Vec::new();
    let mut ids = Vec::new();
    let mut anchors = Vec::new();
    let mut saved = Vec::new();
    let mut direct = false;
    let pending = store.pending_stops().await?;
    // The UI can share its exclusive journal writer across conversations.
    // Omit live runs here and recheck ownership when executing a resume.
    let resumable = store.resume_candidates().await?;
    let cancelled = store.interrupted_cancellations().await?;
    for (id, action, fork) in pending
        .into_iter()
        .map(|(id, a)| (id, Some(a), None))
        .chain(resumable.into_iter().map(|id| (id, None, None)))
        .filter(|(id, _, _)| !crate::ui::dialog::run_active(*id))
        .take(if intent.is_some() { usize::MAX } else { 10 })
        .chain(cancelled.into_iter().map(|(id, seq)| (id, None, Some(seq))))
        .filter(|(id, _, _)| !crate::ui::dialog::run_active(*id))
    {
        if ids.iter().any(|&(seen, _)| seen == id) {
            continue;
        }
        let snapshot = store.latest_snapshot(id).await?;
        if snapshot.is_none() && action.is_none() {
            continue;
        }
        let snap = snapshot.as_ref().map_or(&Value::Null, |(_, s)| s);
        if let Some(ref auto) = intent {
            if action.is_some()
                || fork.is_some()
                || auto.current.is_some_and(|r| r != id)
                || !linked(snap)
                || store.pending_stop(id).await?.is_some()
            {
                continue;
            }
            // A scheduled job or non-interactive launch may also have a full
            // memory session. Never silently take it over from chat.
            let origin = &snap["memory"]["work"]["interactive"];
            let legacy_unknown = origin.is_null()
                && store
                    .audit_by(audit_action::TERMINAL_CONTEXT, &id.to_string())
                    .await?
                    .is_empty();
            // Older operator runs had no terminal-context audit. Require an
            // explicit selection when their original owner cannot be proven.
            if origin == false || (legacy_unknown && snap["operator_scope"].is_null()) {
                continue;
            }
            direct = !legacy_unknown
                && snap["setup"]["endpoint"].as_str() == selected
                && selected.is_some()
                && snap["setup"]["run_mode"] == json!(auto.mode)
                && snap["counters"]["operator_unresolved"] != true;
        }
        if fork.is_some() && !recoverable(snap) {
            continue;
        }
        let kind = if action.is_some() {
            EventKind::ControlAck
        } else {
            EventKind::RunStatus
        };
        let status = store.latest_event(id, kind).await?;
        if intent.is_some() || (review_memory && action.is_none() && fork.is_none() && linked(snap))
        {
            let item = Saved::from_snapshot(
                snap,
                status.as_ref().map(|e| &e.payload),
                status.as_ref().map(|e| (id, e.seq)),
            );
            let mut item = match item {
                Err(_) if intent.is_none() => {
                    notice!(
                        "Cannot verify the saved task or node access for run {id}. Skipping this pause.",
                        "Не удалось сверить задачу или доступ к узлам запуска {id}. Эта пауза пропущена."
                    );
                    continue;
                }
                other => other?,
            };
            if intent.is_none() {
                item.safe &= snap["memory"]["work"]["interactive"] != false && selected.is_some();
            }
            saved.push(item);
        } else {
            saved.push(Saved::default());
        }
        anchors.push(status.as_ref().map(|e| e.seq));
        if status.is_none() {
            direct = false
        }
        let label = if fork.is_some() {
            copy(
                "Cancelled · continue in a copy",
                "Отменено · продолжение в копии",
            )
        } else {
            status_label(action, status.as_ref().map_or(&Value::Null, |e| &e.payload))
        };
        let mut row = Preview::new(
            id,
            snap["memory"]["work"]["task_context"]
                .as_str()
                .or_else(|| snap["memory"]["work"]["goal"].as_str())
                .or_else(|| snap["task"].as_str())
                .unwrap_or_default(),
            status.map(|e| e.ts),
            label,
            &mask,
        );
        row.identify(store.fork_source(id).await?);
        if snap["counters"]["operator_unresolved"] == true {
            row.task.push_str(copy(
                "\nOperator outcome unknown. Verify receipts before changes.",
                "\nРезультат Оператора неизвестен. Сначала сверьте квитанции.",
            ));
        }
        if let Some(latest) = snap["memory"]["work"]["history"]
            .as_array()
            .and_then(|v| v.last())
            .and_then(Value::as_str)
        {
            row.task
                .push_str(&format!("\n{}", visible(&mask, latest, 256)));
        }
        if let Some(step) = snap["step"].as_u64() {
            let saved = snap["setup"]["endpoint"].as_str().unwrap_or_default();
            row.progress(
                &mask,
                saved,
                step,
                MemoryMode::from_scope(
                    snap.pointer("/memory/recall_scope").and_then(Value::as_str),
                ),
            );
            if action.is_none() && !saved.is_empty() {
                let label = if fork.is_some() {
                    copy("Continue in a copy", "Продолжить в копии")
                } else {
                    copy("Continue", "Продолжить")
                };
                let model = |id: &str| {
                    let name = cfg
                        .models
                        .as_ref()
                        .and_then(|m| m.endpoints.iter().find(|e| e.id.0 == id))
                        .map_or_else(|| id.to_string(), super::model_label);
                    plain(&visible(&mask, &name, 144))
                };
                let name = model(saved);
                row.status.push_str(&format!(" · {name}"));
                row.action = Some(format!("{label} · {name}"));
                if let Some(current) = selected.filter(|id| *id != saved)
                    && snap["next"] == "boundary"
                    && !store.step_has_effects(id, step.saturating_add(1)).await?
                {
                    row.alternate = Some(format!("{label} · {}", model(current)));
                }
            }
        }
        // The snapshot contains digests. Only display matching labels from
        // a plan already committed at this snapshot, never a later revision.
        if let Some((seq, snap)) = &snapshot
            && snap["counters"]["goal"].is_null()
            && snap["counters"]["replan"] != true
            && let Some(raw) = snap.pointer("/counters/open_plan")
            && let Ok(plan) = serde_json::from_value::<za_agent::quality::OpenPlan>(raw.clone())
            && let Some(event) = store.latest_event(id, EventKind::PlanUpdated).await?
            && event.actor == za_protocol::Actor::Model
            && event.seq <= *seq
            && let Some(items) = plan.pending_labels(&event.payload)
        {
            row.task
                .push_str(copy("\n\nOpen plan items", "\n\nОткрытые пункты плана"));
            for step in items.iter().take(5) {
                row.task.push_str("\n• ");
                row.task.push_str(&visible(&mask, step, 512));
            }
            if items.len() > 5 {
                row.task.push_str("\n…");
            }
        }
        rows.push(row);
        ids.push((id, fork));
    }
    let mut refresh = Vec::new();
    let mut titles = Vec::new();
    if saved.iter().any(|s| !s.versions.is_empty()) {
        let check = async {
            let (scope, port) = crate::memory::pause_port(home, project, cfg, &store).await?;
            let requested: Versions = saved
                .iter()
                .filter(|s| s.scope == scope)
                .flat_map(|s| s.versions.iter().map(|(k, v)| (k.clone(), *v)))
                .collect();
            let current = port
                .current_task_versions(&requested)
                .await
                .ok_or_else(bad_versions)?;
            Ok::<_, RunError>((scope, current))
        }
        .await;
        let explicit = intent.is_none();
        let (scope, current) = if explicit {
            check.unwrap_or_default()
        } else {
            check?
        };
        let (keep, targets, withheld) = reconcile(&saved, &scope, &current, explicit)?;
        if explicit && withheld > 0 {
            notice!(
                "Paused runs not offered after checking memory: {withheld}. Check the connection and pending actions in /journal. No old actions were repeated.",
                "Пропущено пауз при сверке с памятью — {withheld}. Проверьте подключение и незавершённые действия в /journal. Старые действия не повторялись."
            );
            if keep.is_empty() && targets.is_empty() {
                return Ok(Pick::Cancelled);
            }
        }
        // A masked title identifies the earlier conversation without
        // presenting its timestamp or next step as current.
        for target in &targets {
            let at = saved
                .iter()
                .position(|s| s.anchor == target.anchors.first().copied())
                .ok_or_else(bad_versions)?;
            titles.push(rows[at].title.clone());
        }
        if keep.len() != rows.len() {
            direct = false;
            let mut retained = keep.into_iter().rev().peekable();
            for i in (0..rows.len()).rev() {
                if retained.next_if_eq(&i).is_none() {
                    rows.remove(i);
                    ids.remove(i);
                    anchors.remove(i);
                }
            }
        }
        refresh = targets;
    }
    drop(store);
    if intent.is_none()
        && (!rows.is_empty() || !refresh.is_empty())
        && let Ok(dir) = run::existing_journal(home, project)
        && za_store::progress::last_status(&dir).ok().flatten()
            == Some(za_protocol::RunStatus::Done)
    {
        notice!(
            "The latest run finished. /resume lists interrupted tasks. Use /history to select a completed conversation.",
            "Последний запуск завершён. В /resume показаны прерванные задачи. Завершённый диалог можно выбрать через /history."
        );
    }
    if !refresh.is_empty() {
        if intent.is_some() && rows.is_empty() && refresh.len() == 1 {
            return Ok(Pick::Current(refresh.remove(0)));
        }
        for (target, title) in refresh.iter().zip(titles) {
            let label = copy("Current step in ZeroAIMemory", "Текущий шаг в ZeroAIMemory");
            let refs = target
                .tasks
                .iter()
                .map(|(k, r)| format!("{k} · {r}"))
                .collect::<Vec<_>>()
                .join("\n");
            rows.push(Preview {
                title,
                at: None,
                status: format!("{label} · {}", refs.replace('\n', ", ")),
                task: copy(
                    "The task has changed since this pause. Check the current step in memory without replaying old actions.",
                    "После паузы задача изменилась. Сверить текущий шаг в памяти без повтора старых действий.",
                )
                .to_owned(),
                detail: String::new(),
                run: target.anchors.first().map(|(id,_)|id.to_string()).unwrap_or_default(),
                source: None,
                alternate: None,
                action: Some(copy("Continue from memory", "Продолжить из памяти").to_owned()),
            });
        }
    }
    if rows.is_empty() {
        if intent.is_some() {
            return Ok(Pick::Empty);
        }
        notice!(
            "No paused or recoverable tasks in this folder. For completed conversations use /history.",
            "В этой папке нет задач на паузе или доступных для восстановления. Завершённые диалоги доступны через /history."
        );
    }
    let (i, switch) = if direct && rows.len() == 1 {
        eprintln!("{} · {}", rows[0].title, rows[0].status);
        (0, false)
    } else if let Some(choice) = choose(&rows, false)? {
        choice
    } else {
        return Ok(Pick::Cancelled);
    };
    if i >= ids.len() {
        return Ok(Pick::Current(refresh.swap_remove(i - ids.len())));
    }
    let (id, fork) = ids[i];
    let model = selected.filter(|_| switch).map(str::to_owned);
    if let Some(ep) = cfg
        .models
        .as_ref()
        .and_then(|m| m.endpoints.iter().find(|e| Some(&e.id.0) == model.as_ref()))
        && ep.pool() == za_llm::PoolKind::Cloud
    {
        let name = super::model_label(ep);
        if super::confirm(&message!(
            "Switch to {name} and send the saved conversation, including tool results, to this endpoint?",
            "Переключиться на {name} и передать этому подключению историю задачи с результатами инструментов?"
        ))? != Some(true)
        {
            return Ok(Pick::Cancelled);
        }
    }
    let run = if let Some(seq) = fork {
        recover_copy(home, project, id, seq).await?
    } else {
        id
    };
    if let Some(action) = if switch {
        &rows[i].alternate
    } else {
        &rows[i].action
    } {
        eprintln!("{action}");
    }
    Ok(Pick::Ready(
        super::ResumeArgs {
            run,
            explicit: true,
            model,
            input: None,
        },
        intent.and(anchors[i]),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused(key: &str, rev: u64, seq: u64) -> Saved {
        let snap = json!({"memory":{"recall_scope":"here", "task_revs":{(key):rev}}});
        Saved::from_snapshot(
            &snap,
            Some(&json!({"to":"paused", "reason":"command"})),
            Some((RunId::new(), Seq(seq))),
        )
        .unwrap()
    }

    #[test]
    fn picker_isolates_local_pauses_and_unverified_or_unsafe_cards() {
        let mut unsafe_pause = paused("pending", 1, 16);
        unsafe_pause.safe = false;
        let mut other = paused("other", 1, 15);
        other.scope = "another profile".into();
        let list = [
            Saved::default(),
            paused("current", 4, 20),
            paused("missing", 1, 19),
            paused("old", 3, 18),
            paused("old", 1, 17),
            unsafe_pause,
            other,
        ];
        let current = Versions::from([
            ("current".into(), 4),
            ("pending".into(), 3),
            ("old".into(), 5),
        ]);
        let (keep, refresh, withheld) = reconcile(&list, "here", &current, true).unwrap();
        assert_eq!(keep, [0, 1]);
        assert_eq!(withheld, 3);
        assert_eq!(refresh.len(), 1);
        assert_eq!(refresh[0].tasks, Versions::from([("old".into(), 5)]));
        assert_eq!(refresh[0].anchors.len(), 2);
        let (keep, refresh, withheld) = reconcile(&list, "", &Versions::new(), true).unwrap();
        assert_eq!(keep, [0]);
        assert!(refresh.is_empty());
        assert_eq!(withheld, 6);
    }

    #[test]
    fn continue_checks_revisions_instead_of_local_timestamps() {
        let saved = [paused("a", 19, 100), paused("a", 3, 80), paused("a", 3, 70)];
        let current = Versions::from([("a".into(), 25)]);
        let (keep, targets, _) = reconcile(&saved, "here", &current, false).unwrap();
        assert!(keep.is_empty());
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].tasks, current);
        assert_eq!(targets[0].anchors.len(), 3);
        let mut saved = Vec::from(saved);
        saved.insert(1, paused("a", 25, 90));
        let (keep, targets, _) = reconcile(&saved, "here", &current, false).unwrap();
        assert_eq!(keep, [1]);
        assert!(targets.is_empty());
    }

    #[test]
    fn parallel_tasks_and_routes_remain_separate() {
        let mut saved = [
            paused("b", 4, 100),
            paused("a", 3, 80),
            paused("a", 3, 70),
            paused("c", 1, 60),
            paused("d", 2, 40),
        ];
        saved[2].operator = Some((
            crate::operator::direct::Route::Project,
            "group:other".into(),
        ));
        saved[4].scope = "other".into();
        let current = Versions::from([("a".into(), 25), ("b".into(), 4), ("c".into(), 3)]);
        let (keep, targets, _) = reconcile(&saved, "here", &current, false).unwrap();
        assert_eq!(keep, [0]);
        assert_eq!(targets.len(), 3);
        assert!(targets[0].operator.is_none() && targets[1].operator.is_some());
        assert_eq!(targets[2].tasks["c"], 3);
        saved[1].versions.insert("a".into(), 25);
        let (keep, targets, _) = reconcile(&saved, "here", &current, false).unwrap();
        assert_eq!(keep, [0, 1]);
        assert_eq!(targets.len(), 2);
        assert!(targets[0].operator.is_some());
    }

    #[test]
    fn unverifiable_or_in_flight_work_is_never_replayed() {
        let current = Versions::from([("a".into(), 25)]);
        for s in [paused("a", 26, 1), paused("missing", 2, 2)] {
            assert!(reconcile(&[s], "here", &current, false).is_err());
        }
        let mut s = paused("a", 0, 1);
        assert_eq!(s.changed(&current).unwrap(), Some(current.clone()));
        s.safe = false;
        assert!(reconcile(&[s], "here", &current, false).is_err());
        for v in [
            json!({"counters":{"operator_unresolved":true}}),
            json!({"memory":{"unsent_hashes":{"x":"y"}}}),
            json!({"setup":{"run_mode":"bypass"}}),
        ] {
            let item = Saved::from_snapshot(&v, Some(&json!({"to":"paused"})), None).unwrap();
            assert!(!item.safe);
        }
    }

    #[test]
    fn resume_requires_full_trusted_and_non_private() {
        let mut s = serde_json::json!({"trusted":true,"memory":{"recall_scope":format!("full:{}","2".repeat(64))}});
        assert!(super::linked(&s));
        s["trusted"] = false.into();
        assert!(!super::linked(&s));
        s["trusted"] = true.into();
        s["exposure"] = serde_json::json!({"private":true});
        assert!(!super::linked(&s));
        s["exposure"] = serde_json::Value::Null;
        for prefix in ["full:offline:", "read:", ""] {
            s["memory"]["recall_scope"] = format!("{prefix}{}", "3".repeat(64)).into();
            assert!(!super::linked(&s));
        }
    }

    #[test]
    fn mask_before_clipping_and_never_emit_terminal_controls() {
        let sensitive = "synthetic-password-for-resume";
        let mask = SecretMasker::new(vec![("fixture".into(), sensitive.into())]);
        let text = format!("\u{202e}\u{1b}[7m{}\n{sensitive}", "д".repeat(90));
        let shown = visible(&mask, &text, 100);
        assert!(shown.contains('\n'));
        assert!(!shown.contains("synth"));
        assert!(!shown.contains(['\u{1b}', '\u{202e}']));
        assert_eq!(visible(&mask, "ёжик", 3), "ёжи…");
    }
}
