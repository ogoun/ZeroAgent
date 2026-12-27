//! Browser events contain a bounded set of masked fields. Never send raw
//! tool payloads, results, file contents or tool-provided HTML.
use serde_json::{Value, json};
use za_core::AgentEvent;
use za_protocol::{EventKind, RunId};
use za_secrets::SecretMasker;
use za_store::ProjectStore;

use super::dialog::{connected, output};
mod operator;

pub(super) fn field(masker: &SecretMasker, value: &Value, limit: usize) -> String {
    let Some(s) = value.as_str() else {
        return String::new();
    };
    let masked = masker.mask(s);
    let mut chars = masked.chars().filter(|c| !c.is_control());
    let mut shown: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        shown.push('…');
    }
    shown
}

pub(crate) async fn plan(store: &ProjectStore, run: RunId, mask: &SecretMasker) {
    if !connected() {
        return;
    }
    let Ok(rows) = store.recent_by_kind(run, EventKind::PlanUpdated, 2).await else {
        return;
    };
    let Some(row) = rows.first() else {
        return;
    };
    let Some(items) = row.payload["items"].as_array() else {
        return;
    };
    let Some(steps) = items
        .iter()
        .map(|v| v["step"].as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let hash = za_agent::quality::plan_sha256(&steps);
    let turn = store
        .latest_event(run, EventKind::TurnStarted)
        .await
        .ok()
        .flatten();
    let revisable = turn
        .as_ref()
        .is_some_and(|turn| turn.payload["goal"] != true);
    let matches_approved = turn
        .as_ref()
        .filter(|turn| turn.payload["goal"] == true && turn.payload["plan"]["approved"] == true)
        .and_then(|turn| turn.payload["plan"]["sha256"].as_str())
        .map(|value| value == hash);
    let mut items: Vec<_> = items
        .iter()
        .map(|v| {
            let label = field(mask, &v["step"], 320);
            json!({
                "revisable":revisable && v["step"] == label && v["status"] != "completed",
                "step":label,
                "status":field(mask,&v["status"],16)
            })
        })
        .collect();
    let changes = crate::inspect::plan::changes(store, &rows, mask)
        .await
        .unwrap_or_default();
    if matches_approved == Some(true)
        && items
            .iter()
            .zip(&steps)
            .all(|(item, step)| item["step"] == *step)
    {
        for (start, heading) in crate::phases::headings(&items) {
            items[start]["phase"] = json!(heading);
        }
    }
    let data = json!({"run":run,"version":row.seq.0,"items":items,"hash":hash,"changes":changes,
        "matches_approved":matches_approved});
    output("plan", format_args!("{data}"));
}

// The memory port commits recall receipts directly to the journal. Read only
// the numeric fields for this run, before the first answer reaches the feed.
async fn opening_memory(store: &ProjectStore, run: RunId) {
    let Ok(rows) = store.recent_by_kind(run, EventKind::MemoryRecall, 8).await else {
        return;
    };
    let mut total = 0u64;
    let mut failed = false;
    let mut measured = false;
    for row in rows {
        let p = &row.payload;
        if row.actor != za_protocol::Actor::Runtime
            || row.schema_v != za_protocol::SCHEMA_V
            || row.tainted
            || !matches!(
                p["event"].as_str(),
                Some("session_start" | "prompt" | "recovery")
            )
        {
            continue;
        }
        match p["state"].as_str() {
            Some("hits" | "partial") => {
                let Some(tokens) = p["tokens"].as_u64().filter(|n| u32::try_from(*n).is_ok())
                else {
                    continue;
                };
                total += tokens;
            }
            Some("empty" | "capped") => {}
            Some("timeout" | "unavailable") => failed = true,
            _ => continue,
        }
        measured = true;
    }
    if measured {
        let result = if total > 0 {
            format!("Подсказки для модели · ≈{total} токенов")
        } else if failed {
            "Не удалось получить подсказки для модели".into()
        } else {
            "Для этой задачи подсказок нет".into()
        };
        let warning = if failed && total > 0 {
            ". Часть запросов не удалась"
        } else {
            ""
        };
        output("note", format_args!("ZeroAIMemory · {result}{warning}"));
    }
}

fn operator_notice(p: &Value) -> Option<&'static str> {
    if p["name"] != "operator_task" {
        return None;
    }
    let failed = p["is_error"] == true || p["command_ok"] == false;
    operator_message(p["operator_notice"].as_str(), failed)
}

fn operator_message(code: Option<&str>, failed: bool) -> Option<&'static str> {
    let (en, ru) = match code {
        Some("pending") if !failed => (
            "Waiting for the node. No approval needed.",
            "Ждём ответ узла. Подтверждение не требуется.",
        ),
        _ if !failed => return None,
        Some("busy") => (
            "The queue already contains a conflicting task. No approval is pending.",
            "В очереди уже есть пересекающееся задание. Подтверждение не требуется.",
        ),
        Some("offline") => (
            "No recent Operator contact. No job was queued on this node. See Operator for the last contact time.",
            "Нет свежего ответа Оператора. Задание на этот узел не отправлено. Время последнего сеанса есть в разделе «Узлы».",
        ),
        Some("changed") => (
            "Node identity, permissions or available actions changed. Check Nodes → Tasks before sending a new message with the intended nodes.",
            "Узел, права или доступные действия изменились. Сверьте результаты в «Узлы → Задания» и укажите нужные узлы в новом сообщении.",
        ),
        Some("storage") => (
            "Could not read or save the Operator registry.",
            "Не удалось прочитать или сохранить реестр Оператора.",
        ),
        Some("timeout") => (
            "The task timed out. Check the report before retrying.",
            "Истекло время ожидания. Перед повтором проверьте отчёт.",
        ),
        Some("unknown") => (
            "No confirmed result. Check the task history.",
            "Результат неизвестен. Проверьте историю заданий.",
        ),
        Some("denied") => (
            "The worker rejected this operation.",
            "Оператор отклонил действие на узле.",
        ),
        Some("unsupported") => (
            "This action is unavailable on the node.",
            "Это действие на узле недоступно.",
        ),
        Some("apt_prerequisites") => (
            "The built-in APT check needs python3-apt, ID and VERSION_CODENAME. The cause was not recorded.",
            "Для встроенной проверки нужны python3-apt, ID и VERSION_CODENAME. Причина отказа не записана.",
        ),
        Some("apt_restricted") => (
            "The built-in APT check failed. The Operator does not allow additional diagnostics.",
            "Встроенная проверка APT не сработала. Оператор не разрешает дополнительную диагностику.",
        ),
        Some("apt_unknown") => (
            "The built-in APT check failed. Automatic diagnostics returned no verified result.",
            "Встроенная проверка APT не сработала. Автоматическая диагностика не дала подтверждённого результата.",
        ),
        Some("apt_unavailable") => (
            "This Operator does not advertise APT checks. The built-in check requires Debian or Ubuntu.",
            "Оператор не заявил поддержку проверки APT. Встроенная проверка рассчитана на Debian и Ubuntu.",
        ),
        Some("not_advertised") => (
            "The Operator does not advertise this check. No task was queued.",
            "Оператор не заявил поддержку этой проверки. Задание не отправлено.",
        ),
        Some("protocol") => (
            "Operator identity or protocol check failed.",
            "Не прошла проверка подлинности или протокола Оператора.",
        ),
        Some("job") => (
            "Invalid job or conflicting schedule. Check the report.",
            "Некорректное задание или конфликт расписаний. Проверьте отчёт.",
        ),
        Some("exit") => (
            "The command returned a nonzero exit code.",
            "Команда на узле вернула ненулевой код выхода.",
        ),
        _ => (
            "The Operator failed to complete the task. Check the report.",
            "Оператор не смог выполнить задание. Проверьте отчёт.",
        ),
    };
    Some(crate::interactive::copy(en, ru))
}

fn plan_notice(p: &Value) -> Option<&'static str> {
    use za_core::PlanNotice::*;
    if p["name"] != "plan_update" {
        return None;
    }
    let notice =
        serde_json::from_value::<za_core::PlanNotice>(p.get("plan_notice")?.clone()).ok()?;
    if p["is_error"].as_bool() != Some(notice != LocalTitle) {
        return None;
    }
    Some(match notice {
        LocalTitle => {
            "План сохранён локально. Агент указал название без ссылки на задачу в памяти."
        }
        InvalidLink => {
            "Для связи с задачей нужны её идентификатор и текущая версия. Агент может повторить запрос с одними шагами."
        }
        InvalidSteps => {
            "Нужны от 1 до 24 разных шагов. Для каждого нужны краткое название и статус."
        }
        InvalidStatus => "Проверьте статусы. В работе может быть только один шаг.",
        ExistingLink => "План уже связан с задачей в памяти. Привязка сохранена.",
        TaskChanged => {
            "Задача в памяти изменилась или вышла из работы. Нужно перечитать её перед обновлением."
        }
        PlanChanged => "Шаги или их порядок отличаются от утверждённого плана.",
        Unavailable => "Не удалось связать план с задачей. Проверьте доступ к записи в памяти.",
        Storage => "Не удалось прочитать или сохранить план в журнале проекта.",
    })
}

#[cfg(test)]
#[test]
fn plan_summary_accepts_only_consistent_known_codes() {
    let mut p = json!({"name":"plan_update","is_error":false,"plan_notice":"local_title"});
    assert!(plan_notice(&p).is_some());
    p["is_error"] = json!(true);
    assert!(plan_notice(&p).is_none());
    p["plan_notice"] = json!("invalid_link");
    assert!(plan_notice(&p).is_some());
    p["name"] = json!("bash");
    assert!(plan_notice(&p).is_none());
    p["name"] = json!("plan_update");
    for unknown in [
        json!("untrusted title"),
        Value::Null,
        json!({"invalid_link": "title"}),
    ] {
        p["plan_notice"] = unknown;
        assert!(plan_notice(&p).is_none());
    }
}

pub(crate) async fn observe(store: &ProjectStore, ev: &AgentEvent, mask: &SecretMasker) {
    if !connected() {
        return;
    }
    let p = &ev.event.payload;
    if ev.event.kind == EventKind::TurnStarted && p["turn"] == 1 {
        opening_memory(store, ev.event.run_id).await;
    }
    // Report the level of this run, independently of saved settings.
    // An empty recall from a connected server is not an offline run.
    if ev.event.kind == EventKind::MemoryUnavailable
        && ev.event.actor == za_protocol::Actor::Runtime
        && !ev.event.tainted
    {
        let why = crate::inspect::l0_label(p["reason"].as_str());
        output("memory_l0", format_args!("{why}"));
    }
    if ev.event.kind == EventKind::ContextAlert
        && ev.event.actor == za_protocol::Actor::Runtime
        && !ev.event.tainted
        && p["kind"] == za_protocol::alert_kind::MEMORY_CLIENT_DENIED
    {
        let next = if p["native_lookup"] == true {
            "Агенту доступны встроенные поиск и чтение."
        } else {
            "Проверьте доступ в разделе «Состояние памяти»."
        };
        output(
            "note",
            format_args!("ZeroAIMemory · Запуск zam заблокирован. {next}"),
        );
    }
    if matches!(
        ev.event.kind,
        EventKind::ToolStarted | EventKind::ToolFinished | EventKind::ModelUsage
    ) {
        super::dialog::count(|c| c.observe(&ev.event.kind, p));
    }
    if ev.event.kind == EventKind::RunStatus
        && p["to"] == "running"
        && matches!(p["from"].as_str(), Some("paused" | "blocked_on_budget"))
        && let Some(generation) = p["generation"].as_u64()
        && let Ok(rows) = store.stop_receipts(ev.event.run_id).await
        && let Some(row) = rows.iter().find(|r| {
            r.request.action == za_store::StopAction::Resume
                && r.status == za_store::StopStatus::Applied
                && r.request.generation.checked_add(1) == Some(generation)
        })
    {
        output("stop_ack", format_args!("{}", json!(row)));
    }
    if !matches!(
        ev.event.kind,
        EventKind::ToolStarted | EventKind::ToolFinished
    ) {
        return;
    }
    let Some(key) = p["effect_key"].as_str() else {
        return;
    };
    let name = field(mask, &p["name"], 100);
    let run = ev.event.run_id;
    if ev.event.kind == EventKind::ToolStarted {
        let args = &p["arguments"];
        let detail = match name.as_str() {
            "bash" => field(mask, &args["cmd"], 1024),
            "operator_task" if args["action"] == "command" => operator::script(mask, args),
            "edit" | "write" | "read" | "glob" | "search" => field(mask, &args["path"], 512),
            _ => String::new(),
        };
        let mut row =
            json!({"name":name,"key":key,"detail":detail,"run":run,"seq":ev.seq.map(|v|v.0)});
        if name == "operator_task" {
            row["operation"] = operator::description(mask, args).into();
        }
        output("tool", format_args!("{row}"));
    } else {
        let ms = p["duration_ms"].as_u64();
        let (failed, summary, issues) = outcome(mask, &name, p);
        let issues = if issues.is_empty() {
            String::new()
        } else {
            format!("\n{}", issues.join("\n"))
        };
        let row = json!({"key":key,"run":run,"error":failed,"summary":summary,"issues":issues,
            "ms":ms,"exit":p["exit_code"].as_i64(),"seq":ev.seq.map(|v|v.0)});
        output("result", format_args!("{row}"));
        if name == "plan_update" && p["is_error"] == false {
            plan(store, run, mask).await;
        }
    }
}

// Both live activity and /evidence use the same receipt and page semantics.
fn outcome(mask: &SecretMasker, name: &str, p: &Value) -> (bool, String, Vec<String>) {
    let failed = p["is_error"] != false || p["command_ok"] == false;
    let ms = p["duration_ms"].as_u64();
    let pending = name == "operator_task" && p["operator_notice"] == "pending" && !failed;
    let page = operator::page(mask, p);
    let mut summary = if page.as_ref().is_some_and(|r| r.partial) {
        crate::interactive::copy("Partial", "Частично")
    } else if pending {
        crate::interactive::copy("Pending", "Ожидание")
    } else if failed {
        crate::interactive::copy("Error", "Ошибка")
    } else {
        crate::interactive::copy("Completed", "Завершено")
    }
    .to_owned();
    if let Some(duration) = ms {
        summary.push_str(&format!(
            " · {duration} {}",
            crate::interactive::copy("ms", "мс")
        ));
    }
    let mut issues = Vec::new();
    if let Some(page) = page {
        summary.push_str(" · ");
        summary.push_str(&page.summary);
        issues = page.details;
    } else if let Some(notice) = plan_notice(p).or_else(|| operator_notice(p)) {
        summary.push_str(" · ");
        summary.push_str(notice);
    }
    (failed, summary, issues)
}

/// No command body, worker output, transport address or credentials in /evidence.
pub(crate) fn operator_evidence(
    mask: &SecretMasker,
    args: &Value,
    result: Option<&Value>,
) -> String {
    use crate::interactive::copy;
    let operation = operator::description(mask, args);
    let status = match result {
        Some(p)
            if p["is_error"].is_boolean()
                && (p["operator_summary"].is_null() || operator::page(mask, p).is_some()) =>
        {
            outcome(mask, "operator_task", p).1
        }
        _ => copy("No confirmed result", "Нет подтверждённого результата").to_owned(),
    };
    format!("{} · {operation} · {status}", copy("Operator", "Оператор"))
}

#[test]
fn operator_receipts_hide_payload_and_distinguish_partial_and_missing_results() {
    super::dialog::with_language(false, || {
        let mask = SecretMasker::default();
        let args = json!({"action":"command","node":"*","command":"hidden-script"});
        let show = |r: Option<&Value>| operator_evidence(&mask, &args, r);
        let mut receipt = json!({"name":"operator_task","is_error":false,"output":"hidden-result",
            "operator_summary":{"received":2,"total":2,"issues":[]}});
        let complete = show(Some(&receipt));
        assert!(complete.contains("2/2") && !complete.contains("hidden"));
        assert!(show(None).contains("No confirmed result"));
        receipt["operator_summary"]["issues"] = json!([{"code":"offline","node":"test"}]);
        let partial = show(Some(&receipt));
        assert!(partial.contains("Partial") && partial.contains("1/2"));
        receipt["operator_summary"]["received"] = json!(0);
        assert!(show(Some(&receipt)).contains("No confirmed result"));
        receipt["operator_summary"] = Value::Null;
        receipt["operator_notice"] = json!("pending");
        assert!(show(Some(&receipt)).contains("Pending"));
    });
}
