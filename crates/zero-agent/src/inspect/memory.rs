use super::{InspectCmdError, Path, RunError, RunId, StoreError};
use crate::interactive::copy;
use std::fmt::Write as _;
use za_protocol::run::MemoryRefusal;

/// Показывает адрес по явному запросу, без обращения к сети и без токена.
pub async fn memory_session(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
) -> Result<String, InspectCmdError> {
    let project = crate::run::canonical_project(project)?;
    let dir = crate::run::existing_journal(home, &project)?;
    let config = crate::interactive::config(home)?;
    let base = config
        .memory
        .filter(|m| m.enabled)
        .ok_or(InspectCmdError::NoSessionLink)?
        .url;
    let (root, hash, project_id) = tokio::task::spawn_blocking(move || {
        let (root, hash) =
            za_store::progress::memory_session(&dir, run)?.ok_or(InspectCmdError::NoSessionLink)?;
        let project_id =
            crate::home::project_id(&project).map_err(|_| InspectCmdError::NoSessionLink)?;
        Ok::<_, InspectCmdError>((root, hash, project_id))
    })
    .await
    .map_err(|_| StoreError::Closed)??;
    za_memory::session::web_session(&base, &project_id, root)
        .filter(|(_, expected)| *expected == hash)
        .map(|(link, _)| link)
        .ok_or(InspectCmdError::NoSessionLink)
}

pub(crate) fn l0_label(reason: Option<&str>) -> &'static str {
    use za_protocol::run::memory_l0;
    match reason {
        Some(memory_l0::DISABLED) => copy(
            "reading was disabled for this task",
            "чтение не включено для задачи",
        ),
        Some(memory_l0::DEFERRED) => {
            copy("offline, writes queued", "автономно, запись через очередь")
        }
        Some(memory_l0::UNAVAILABLE) => copy(
            "reading was requested but unavailable",
            "чтение было запрошено, но недоступно",
        ),
        _ => copy("no reads for this task", "без чтения в этой задаче"),
    }
}

fn label(code: &str) -> &'static str {
    match code {
        "session_start" => copy("Session start", "Начало сеанса"),
        "prompt" => copy("User request", "Запрос пользователя"),
        "post_tool" => copy("After tool call", "После инструмента"),
        "question_history" => copy("History before clarification", "История перед уточнением"),
        "recovery" => copy("Recovery", "Восстановление"),
        "brief" => copy("Worker hints", "Подсказки исполнителю"),
        "hits" => copy("Hints received", "Получены подсказки"),
        "partial" => copy("Partial result", "Частичный ответ"),
        "empty" => copy("No hints", "Нет подсказок"),
        "capped" => copy("Limit reached", "Достигнут лимит"),
        "timeout" => copy("Timed out", "Истекло время ожидания"),
        "unavailable" => copy("Memory unavailable", "Память недоступна"),
        "search" => copy("Search", "Поиск"),
        "read" => copy("Read", "Чтение"),
        "tree" => copy("Tree", "Дерево"),
        "code" => copy("Code map", "Карта кода"),
        "log" => copy("New entry", "Новая запись"),
        "write" => copy("Save note", "Сохранение заметки"),
        "update_entry" => copy("Update entry", "Изменение записи"),
        "claim" => copy("Claim task", "Занять задачу"),
        "release" => copy("Release task", "Освободить задачу"),
        "cache_put" => copy("Cache", "Кэш"),
        "plan_link" => copy("Link plan", "Связь с планом"),
        "checkpoint" => copy("Checkpoint", "Контрольная точка"),
        "written" => copy("Saved", "Записано"),
        "queued" => copy("Queued for delivery", "В очереди на отправку"),
        "refused" => copy("Declined", "Отклонено"),
        "unchanged" => copy("Unchanged", "Без изменений"),
        "manual" => copy("Manual snapshot", "Ручной снимок"),
        "pre_compact" => copy("Before compaction", "Снимок до сжатия"),
        "post_compact" => copy("After compaction", "Снимок после сжатия"),
        "stop" => copy("Snapshot at stop", "Снимок при остановке"),
        "session_end" => copy("Final snapshot", "Итоговый снимок"),
        "catch_up" => copy("Deferred snapshot", "Отложенный снимок"),
        "confirmed" => copy("Confirmed", "Подтверждено"),
        "not_confirmed" => copy("Unconfirmed", "Нет подтверждения"),
        "end" => copy("End session", "Завершение сеанса"),
        "connection" => copy("Direct access", "Прямой доступ"),
        "client_denied" => copy("Running zam was blocked", "Запуск zam заблокирован"),
        "native_available" => copy(
            "Built-in search and read were available",
            "Встроенные поиск и чтение были доступны",
        ),
        "check_access" => copy(
            "Check access in Memory status",
            "Проверьте доступ в разделе «Состояние памяти»",
        ),
        "L0" => copy("No direct connection (L0)", "Без прямого подключения (L0)"),
        "L1" => copy("Connected (L1)", "Подключено (L1)"),
        "L2" => copy("Connected (L2)", "Подключено (L2)"),
        _ => copy("No data", "Нет данных"),
    }
}

fn refusal_label(code: MemoryRefusal) -> &'static str {
    match code {
        MemoryRefusal::Arguments => copy(
            "Check the tool arguments",
            "Проверьте параметры инструмента",
        ),
        MemoryRefusal::AccessOrReference => copy(
            "No access or invalid reference",
            "Нет доступа или неверная ссылка",
        ),
        MemoryRefusal::SearchRequired => copy(
            "Search project attachments first",
            "Сначала нужен поиск по вложениям проекта",
        ),
        MemoryRefusal::Unavailable => {
            copy("Memory service unavailable", "Сервис памяти недоступен")
        }
        MemoryRefusal::Timeout => copy("Request timed out", "Истекло время ожидания"),
        MemoryRefusal::Busy => copy(
            "Server busy or rate limit reached",
            "Сервер занят или достигнут лимит запросов",
        ),
        MemoryRefusal::Authentication => copy("Check the memory token", "Проверьте токен памяти"),
        MemoryRefusal::Request => copy("The server rejected the request", "Сервер отклонил запрос"),
        MemoryRefusal::Response => copy(
            "Could not use the server response",
            "Не удалось обработать ответ сервера",
        ),
        MemoryRefusal::Write => copy("Write declined", "Запись отклонена"),
    }
}

/// История обращений в пределах дерева по локальному журналу.
pub async fn memory_activity(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
    before: Option<u64>,
    json: bool,
) -> Result<String, InspectCmdError> {
    let report = memory_page(home, project, run, before).await?;
    if json {
        return Ok(format!("{}\n", serde_json::to_string_pretty(&report)?));
    }
    let Some(page) = report else {
        return Ok(copy(
            "No runs in this project yet.\n",
            "В проекте ещё нет запусков.\n",
        )
        .into());
    };
    let mut out = format!(
        "{} {}\n",
        copy("Memory history · run", "История памяти · запуск"),
        page.root
    );
    if page.items.is_empty() {
        out.push_str(copy(
            "No memory activity in this range.\n",
            "В этом диапазоне нет событий памяти.\n",
        ));
    }
    for row in page.items {
        let entry = describe(page.root, &row);
        let _ = writeln!(
            out,
            "#{}  {} · {} · {}{}",
            row.seq, entry.who, entry.action, entry.outcome, entry.suffix
        );
    }
    if let Some(cursor) = page.before {
        let _ = writeln!(
            out,
            "{}  /memory activity {} {cursor}",
            copy("Previous page", "Предыдущая страница"),
            page.root
        );
    }
    Ok(out)
}

pub(crate) async fn memory_page(
    home: &Path,
    project: &Path,
    run: Option<RunId>,
    before: Option<u64>,
) -> Result<Option<za_store::progress::MemoryPage>, InspectCmdError> {
    let project = crate::run::canonical_project(project)?;
    let report = match crate::run::existing_journal(home, &project) {
        Ok(dir) => tokio::task::spawn_blocking(move || {
            za_store::progress::memory_activity(&dir, run, before)
        })
        .await
        .map_err(|_| StoreError::Closed)??,
        Err(RunError::NoJournal(_)) if run.is_none() => None,
        Err(e) => return Err(e.into()),
    };
    Ok(report)
}

// Shared representation deliberately has no place for prompts, URLs or server text.
#[derive(serde::Serialize)]
pub(crate) struct MemoryLine {
    seq: String,
    who: String,
    action: String,
    outcome: &'static str,
    suffix: String,
    category: &'static str,
}

pub(crate) fn describe(root: RunId, row: &za_store::progress::MemoryActivity) -> MemoryLine {
    let who = if row.agent == root {
        copy("Main", "Основной").to_string()
    } else {
        format!(
            "{} {:.8}",
            copy("Worker", "Исполнитель"),
            row.agent.to_string()
        )
    };
    let source = match row.kind.as_str() {
        "memory.write" => copy("Write · ", "Запись · "),
        "memory.tool" => copy("Tool · ", "Инструмент · "),
        _ => "",
    };
    let outcome = if row.outcome == "read" {
        copy("Read complete", "Прочитано")
    } else {
        label(row.outcome)
    };
    let mut out = String::new();
    if row.reason.is_some() {
        let _ = write!(out, " · {}", l0_label(row.reason));
    }
    if let Some(reason) = row.refusal {
        let _ = write!(out, " · {}", refusal_label(reason));
    }
    if let Some(n) = row.tokens {
        let _ = write!(out, " · {n} {}", copy("tokens", "ток."));
    }
    if let Some(n) = row.ms {
        let _ = write!(out, " · {n} {}", copy("ms", "мс"));
    }
    if let Some(n) = row.rev {
        let _ = write!(out, " · {} {n}", copy("revision", "версия"));
    }
    if row.warnings > 0 {
        let _ = write!(
            out,
            " · {} {}",
            copy("warnings", "предупреждений"),
            row.warnings
        );
    }

    let category = match row.kind.as_str() {
        "memory.recall" => "recall",
        "memory.tool"
            if matches!(row.operation, "search" | "read" | "tree" | "code")
                || row.outcome == "read" =>
        {
            "read"
        }
        "memory.tool" if row.operation == "unknown" => "unknown",
        "memory.tool" | "memory.write" | "memory.snapshot_sent" | "memory.session_ended" => "write",
        _ => "connection",
    };
    MemoryLine {
        seq: row.seq.to_string(),
        who,
        action: format!("{source}{}", label(row.operation)),
        outcome,
        suffix: out,
        category,
    }
}
