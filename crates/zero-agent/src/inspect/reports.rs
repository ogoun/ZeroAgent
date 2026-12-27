//! Keep the model's assessment separate from verified tool outcomes.
use crate::interactive::copy;
use std::fmt::Write as _;
use za_protocol::{Actor, Event};
use za_secrets::SecretMasker;

fn note<'a>(e: &'a Event, key: &str) -> Option<&'a str> {
    (e.actor == Actor::Model).then_some(())?;
    e.payload[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// The newest report can summarize a decision and omit its original grounds.
// Only walk back through consecutive blockers. A cleared blocker stays closed.
pub(super) fn render(
    text: &mut String,
    reports: &[Event],
    status: Option<&Event>,
    mask: &SecretMasker,
) -> String {
    let status = status.filter(|s| s.actor == Actor::Runtime && !s.tainted);
    let mut reason = String::new();
    if let Some(s) = status
        && let Some(message) = cause(s)
    {
        let _ = writeln!(
            reason,
            "{} #{} · {message}",
            copy("Run status", "Состояние запуска"),
            s.seq.0
        );
    }
    let Some(update) = reports.first().filter(|e| e.actor == Actor::Model) else {
        return reason;
    };
    let safe = |s: &str| za_core::text::escape_untrusted(&mask.mask(s)).replace(['\n', '\r'], " ");
    let blocker = note(update, "blocked");
    let stopped = status.is_some_and(|s| {
        s.payload["to"] == "blocked"
            && (s.payload["reason"].is_null() || s.payload["reason"] == "progress_blocker")
            && s.seq > update.seq
    });
    if stopped && let Some(problem) = blocker {
        let title = if status.is_some_and(|s| s.payload["reason"] == "progress_blocker") {
            copy(
                "Why work stopped · Model assessment after review",
                "Причина остановки · Модель сообщила после повторной проверки",
            )
        } else {
            copy(
                "Task stopped. Blocker reported by the model",
                "Задача остановлена. Препятствие по оценке модели",
            )
        };
        let _ = writeln!(reason, "{title} #{} · {}", update.seq.0, safe(problem));
        let mut seen = vec![problem];
        for report in reports.iter().skip(1) {
            let Some(prior) = note(report, "blocked") else {
                break;
            };
            if !seen.contains(&prior) {
                let _ = writeln!(
                    reason,
                    "  {} #{} · {}",
                    copy("Earlier model assessment", "Ранее модель указала"),
                    report.seq.0,
                    safe(prior)
                );
                seen.push(prior);
            }
        }
        if let Some(next) = note(update, "next") {
            let _ = writeln!(
                reason,
                "  {} · {}",
                copy("Next step proposed by the model", "Предложение модели"),
                safe(next)
            );
        }
    }
    let _ = writeln!(
        text,
        "{} · #{}",
        copy("Model report", "Отчёт модели"),
        update.seq.0
    );
    for (field, title) in [
        ("done", copy("Done", "Сделано")),
        ("blocked", copy("Blocker", "Препятствие")),
        ("next", copy("Next", "Далее")),
    ] {
        if (!stopped || blocker.is_none() || field == "done")
            && let Some(value) = note(update, field)
        {
            let _ = writeln!(text, "  {title} · {}", safe(value));
        }
    }
    reason
}

// Derive the diagnosis only from a runtime event. Unknown codes and user
// text never become a reason. Older journals also have loop detector events.
fn cause(status: &Event) -> Option<&'static str> {
    let code = status.payload["reason"].as_str().unwrap_or("");
    Some(match status.payload["to"].as_str()? {
        "blocked_on_budget" => copy("Run budget exhausted.", "Исчерпан бюджет запуска."),
        "cancelled" => copy("Run cancelled.", "Запуск отменён."),
        "failed" => copy(
            "Run failed. Check the last recorded operation.",
            "Сбой запуска. Проверьте последнюю записанную операцию.",
        ),
        "paused" => match code {
            "needs_approval" => copy("Awaiting approval.", "Ожидается разрешение на действие."),
            "needs_input" => copy("Awaiting your answer.", "Ожидается ответ на вопрос."),
            "needs_trust" => copy(
                "Awaiting the project trust decision.",
                "Ожидается решение о доверии к проекту.",
            ),
            "needs_decision" => copy(
                "The previous action has an unknown outcome. Check it before retrying.",
                "Исход предыдущего действия неизвестен. Проверьте его перед повтором.",
            ),
            "privacy" => copy(
                "The local privacy check stopped the next cloud request. Check outstanding operations.",
                "Локальная проверка остановила следующий запрос в облако. Проверьте уже отправленные задания.",
            ),
            "provider" => copy(
                "The model provider did not respond successfully after retries.",
                "После повторных попыток ответ от поставщика модели не получен.",
            ),
            "resource" => copy(
                "Insufficient resources.",
                "Недостаточно ресурсов для выполнения.",
            ),
            "context" => copy(
                "Model context limit reached.",
                "Исчерпано окно контекста модели.",
            ),
            "command" => copy("Paused by user.", "Пауза по команде пользователя."),
            "budget" => copy("Provider budget exhausted.", "Исчерпан бюджет поставщика."),
            "refusal" => copy("Model declined this request.", "Модель отклонила запрос."),
            "queue" => copy(
                "Timed out in the model queue.",
                "Превышено время ожидания модели в очереди.",
            ),
            "model_loop" => copy(
                "Repeated responses or malformed calls.",
                "Повторяющиеся ответы или некорректные вызовы модели.",
            ),
            "tool_errors" => copy(
                "Several tool errors in a row.",
                "Несколько ошибок инструментов подряд.",
            ),
            "waiting" => copy(
                "Waiting for a result or timer.",
                "Ожидание результата или таймера.",
            ),
            "replay_mismatch" => copy(
                "Previous and current actions differ. Verify the journal before continuing.",
                "Действие расходится с журналом. Сверьте результат перед продолжением.",
            ),
            "store" => copy(
                "The run journal is unavailable.",
                "Журнал запуска недоступен.",
            ),
            _ => copy(
                "Paused. Review the most recent event.",
                "Пауза. Проверьте последнее событие.",
            ),
        },
        "blocked" => match code {
            "unexpected_action" => copy(
                "The model attempted another action during an answer-only turn.",
                "Модель попыталась выполнить действие на шаге, где ожидался только ответ.",
            ),
            "replan" => copy(
                "The revised plan could not be saved after a change to the task.",
                "После уточнения задачи обновлённый план не был сохранён.",
            ),
            "lost_answer" => copy(
                "The original answer was lost during context compression.",
                "После сжатия контекста исходный ответ недоступен.",
            ),
            "node_access" => copy(
                "The model confused local access with node access. Check node receipts.",
                "Модель повторно сослалась на локальные права при работе с узлом. Сверьте результаты заданий узла.",
            ),
            "protected_goal" => copy(
                "The protected goal check rejected this operation.",
                "Условия защиты цели не допускают это действие.",
            ),
            "audit" => copy(
                "The independent check did not confirm the requested outcome.",
                "Независимая проверка не подтвердила результат.",
            ),
            "pending_results" => copy(
                "Operator results are outstanding. Check Nodes → Tasks before retrying.",
                "Нет подтверждения всех результатов Оператора. Перед повтором проверьте «Узлы → Задания».",
            ),
            "actions_unavailable" => copy(
                "Actions are unavailable in this run. Check the active mode and task state.",
                "В этом запуске действия недоступны. Проверьте режим и состояние задачи.",
            ),
            "goal_unverified" => copy(
                "The acceptance criteria were not confirmed. Check the plan and command results.",
                "Критерии приёмки не подтверждены. Сверьте план и результаты команд.",
            ),
            "plan_revision" => copy(
                "A plan update omitted unfinished steps. Check the last revision.",
                "При изменении плана пропущены незавершённые шаги. Сверьте последнюю версию.",
            ),
            "plan_stalled" => copy(
                "No confirmed progress after a reminder. Check the open steps.",
                "После напоминания нет подтверждённого продвижения. Сверьте открытые шаги.",
            ),
            "model_finish" => copy(
                "The model explicitly ended the run as blocked.",
                "Модель явно завершила запуск со статусом «Заблокировано».",
            ),
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use za_protocol::{EventKind, RunId, Seq};
    #[test]
    fn legacy_assessments_end_at_a_resolution_and_never_override_runtime_stops() {
        crate::ui::dialog::with_language(false, || {
            let run_id = RunId::new();
            let event = |seq, actor, kind, payload| Event {
                run_id,
                seq: Seq(seq),
                actor,
                kind,
                payload,
                schema_v: za_protocol::SCHEMA_V,
                id: za_protocol::EventId::new(),
                ts: jiff::Timestamp::now(),
                parent_seq: None,
                blob_ref: None,
                tainted: false,
            };
            let report = |n, p| event(n, Actor::Model, EventKind::ProgressReported, p);
            let rows = [
                report(6, json!({"blocked":"Missing footage"})),
                report(5, json!({"blocked":"Source absent"})),
                report(4, json!({"done":"License verified"})),
                report(3, json!({"blocked":"Missing license"})),
            ];
            let show = |rows: &[Event], s: &Event| {
                render(&mut String::new(), rows, Some(s), &SecretMasker::default())
            };
            let mut s = event(
                7,
                Actor::Runtime,
                EventKind::RunStatus,
                json!({"to":"blocked"}),
            );
            let old = show(&rows, &s);
            assert!(old.contains("Missing footage") && old.contains("Source absent"));
            assert!(!old.contains("Missing license") && !old.contains("after review"));
            assert!(show(&rows[2..], &s).is_empty());
            s.payload["reason"] = json!("pending_results");
            let pending = show(&rows, &s);
            assert!(pending.contains("Operator") && !pending.contains("footage"));
            s.payload = json!({"to":"paused","reason":"needs_input"});
            assert!(show(&[], &s).contains("Awaiting your answer"));
            s.tainted = true;
            assert!(show(&rows, &s).is_empty());
            s.tainted = false;
            s.payload = json!({"to":"done"});
            assert!(show(&rows, &s).is_empty());
        })
    }
}
