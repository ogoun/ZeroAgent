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
use za_protocol::{EventKind, run::pause_reason as reason};
use za_store::StopAction;

#[derive(Serialize)]
struct Preview {
    title: String,
    at: Option<i64>,
    status: String,
    task: String,
    detail: String,
    run: String,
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
        }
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

fn choose(rows: &[Preview], history: bool) -> std::io::Result<Option<usize>> {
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
        let index = preview
            .unwrap_or(&s)
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&i| i < rows.len());
        if preview.is_none() {
            return Ok(index);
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
            row
        })
        .collect::<Vec<_>>();
    Ok(choose(&rows, true)?.map(|i| options[i].ids.clone()))
}

pub(super) async fn pick_pause(home: &Path, project: &Path) -> Result<Option<RunId>, RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Ok(None);
    }
    let store = run::inspect_resume(home, project, None).await?;
    let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
    let mut rows = Vec::new();
    let mut ids = Vec::new();
    let pending = store.pending_stops().await?;
    let paused = store.paused_runs().await?;
    for (id, action) in pending
        .into_iter()
        .map(|(id, a)| (id, Some(a)))
        .chain(paused.into_iter().map(|id| (id, None)))
    {
        if ids.contains(&id) {
            continue;
        }
        let snapshot = store.latest_snapshot(id).await?;
        if snapshot.is_none() && action.is_none() {
            continue;
        }
        let snap = snapshot.as_ref().map_or(&Value::Null, |(_, s)| s);
        let kind = if action.is_some() {
            EventKind::ControlAck
        } else {
            EventKind::RunStatus
        };
        let status = store.latest_event(id, kind).await?;
        let label = status_label(action, status.as_ref().map_or(&Value::Null, |e| &e.payload));
        let mut row = Preview::new(
            id,
            snap["task"].as_str().unwrap_or_default(),
            status.map(|e| e.ts),
            label,
            &mask,
        );
        if let Some(step) = snap["step"].as_u64() {
            row.progress(
                &mask,
                snap["setup"]["endpoint"].as_str().unwrap_or_default(),
                step,
                MemoryMode::from_scope(
                    snap.pointer("/memory/recall_scope").and_then(Value::as_str),
                ),
            );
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
        ids.push(id);
        if ids.len() == 10 {
            break;
        }
    }
    drop(store);
    Ok(choose(&rows, false)?.map(|i| ids[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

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
