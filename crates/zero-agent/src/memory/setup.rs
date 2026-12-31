//! Explicit setup and diagnostics for the current project. No model or Vault keys are needed.
use super::{ProjectAccess, SOLUTION_FILE, project_access, trust_check};
use crate::interactive::{copy, message, notice};
use crate::{
    config::{load_config, memory_token_from_env},
    run::{RunError, canonical_project, open_existing},
};
use serde_json::json;
use za_core::memory::{MemoryPort, SessionNote};
use za_protocol::{Actor, EventKind, NewEvent, RunId, snapshot_trigger};

pub(super) async fn catch_up(
    store: &za_store::ProjectStore,
    port: &za_memory::ZamMemory,
    run: RunId,
    scope: &str,
) -> Result<(), RunError> {
    if !port.link().has("snapshot") || !port.link().available().await {
        return Ok(());
    }
    let Some((id, taken_at, ended)) = store.memory_gap(run, scope.to_string()).await? else {
        return Ok(());
    };
    let Some((_, saved)) = store.latest_snapshot(id).await? else {
        return Ok(());
    };
    let private = saved["exposure"]["private"] == true;
    if saved["trusted"] != true
        || (private && !ended)
        || saved["memory"]["recall_scope"] != scope
        || !port.previous_session(id).await
    {
        return Ok(());
    }
    let event = |kind, payload| NewEvent {
        run_id: id,
        parent_seq: None,
        actor: Actor::Runtime,
        kind,
        payload,
        tainted: false,
    };
    // A previous close may have failed while offline. A private run
    // must not enter the snapshot path even when retrying finalization.
    if private {
        if port.end_session(id, true).await {
            store
                .append(event(EventKind::MemorySessionEnded, json!({"ended":true})))
                .await?;
        }
        return Ok(());
    }
    let m = &saved["memory"];
    let mut summary = m["compact_summary"].as_str().map(str::to_owned);
    if let Some(work) = m["work"].as_object() {
        let mut lines = summary.into_iter().collect::<Vec<_>>();
        if let Some(history) = work.get("history").and_then(|v| v.as_array()) {
            for row in history
                .iter()
                .rev()
                .take(6)
                .rev()
                .filter_map(|v| v.as_str())
            {
                lines.push(row.to_owned());
            }
        }
        if let Some(card) = work.get("task_context").and_then(|v| v.as_str()) {
            lines.push(format!("Selected memory task {card}"));
        }
        if let Some(goal) = work.get("goal").and_then(|v| v.as_str()) {
            lines.push(za_agent::work_subject(goal));
        }
        if !ended || saved["counters"]["operator_unresolved"] == true {
            lines.push("Interrupted or unconfirmed. Verify live state and job receipts. Do not retry changes.".into());
        }
        summary = Some(lines.join("\n"));
    }
    let note = SessionNote {
        trigger: snapshot_trigger::CATCH_UP,
        status: if ended { "complete" } else { "partial" },
        taken_at: Some(taken_at),
        summary,
        prompts: saved["task"]
            .as_str()
            .map(str::to_owned)
            .into_iter()
            .collect(),
        files: serde_json::from_value(m["touched"].clone()).unwrap_or_default(),
        commands: serde_json::from_value(m["commands"].clone()).unwrap_or_default(),
        task_step: None,
    };
    let status = note.status;
    let result = port.session_note(id, note).await;
    if result.sent {
        store.append(event(EventKind::MemorySnapshotSent,json!({"trigger":snapshot_trigger::CATCH_UP,"sent":true,"status":status,"warnings":result.warnings}))).await?;
        if ended && port.end_session(id, true).await {
            store
                .append(event(EventKind::MemorySessionEnded, json!({"ended":true})))
                .await?;
        }
    }
    Ok(())
}
use std::{io::Write, path::Path};
use za_memory::{Ctx, Method, SolutionState, TokenState, VaultState, ZamClient};

pub(super) fn client(home: &Path) -> Result<ZamClient, RunError> {
    let cfg = load_config(home).map_err(crate::models::CommandError::from)?;
    let memory = cfg.memory.filter(|c| c.enabled).ok_or_else(|| {
        super::connection_error(copy(
            "configure [memory] in ZA_HOME/config.toml",
            "настройте [memory] в ZA_HOME/config.toml",
        ))
    })?;
    ZamClient::new(&memory, memory_token_from_env()).map_err(|_| {
        RunError::Recall(copy(
            "check your [memory] settings",
            "проверьте настройки [memory]",
        ))
    })
}

pub async fn init(home: &Path, project: &Path, name: Option<String>) -> Result<(), RunError> {
    connect(home, project, name, None).await.map(|_| ())
}

pub(crate) async fn link_existing(
    home: &Path,
    project: &Path,
    id: uuid::Uuid,
) -> Result<bool, RunError> {
    connect(home, project, None, Some(id)).await
}

/// Only display the name and GUID. Do not copy owners or server-supplied TOML into the project.
pub(crate) fn solution_item(
    v: &serde_json::Value,
    mask: &za_secrets::SecretMasker,
) -> Option<(uuid::Uuid, String)> {
    let id = uuid::Uuid::parse_str(v.get("agent_solution_id")?.as_str()?).ok()?;
    let name = v.get("name")?.as_str()?.trim();
    if name.is_empty()
        || name.len() > 512
        || name.chars().any(|c| {
            c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    let guid = id.to_string();
    if mask.mask(name) != name || mask.mask(&guid) != guid {
        return None;
    }
    Some((id, name.to_owned()))
}

async fn connect(
    home: &Path,
    project: &Path,
    name: Option<String>,
    existing: Option<uuid::Uuid>,
) -> Result<bool, RunError> {
    let trust_error = copy(
        "project is untrusted. Confirm trust in this folder first",
        "проект не доверен. Сначала подтвердите доверие к папке",
    );
    let project = canonical_project(project)?;
    let store = open_existing(home, &project).await.map_err(|e| {
        if matches!(e, RunError::Store(_)) {
            e
        } else {
            RunError::Recall(trust_error)
        }
    })?;
    let check = trust_check(&store, &project).await?;
    if !check.trusted {
        return Err(RunError::Recall(trust_error));
    }
    let mut expected = check.set;
    if !matches!(project_access(&project, &expected)?, ProjectAccess::Enabled) {
        return Err(RunError::Recall(copy(
            "memory is disabled by the project",
            "память выключена проектом",
        )));
    }
    if expected.files.contains_key(SOLUTION_FILE) {
        return Err(RunError::Recall(copy(
            "solution.toml already exists or the path contains a link. Check /memory status",
            "solution.toml уже существует или путь содержит ссылку. Проверьте /memory status",
        )));
    }
    let c = client(home)?;
    let Some(token) = memory_token_from_env() else {
        return Err(super::connection_error(copy(
            "ZA_MEMORY_TOKEN is missing",
            "не задан ZA_MEMORY_TOKEN агента",
        )));
    };
    let (id, name) = if let Some(id) = existing {
        let response = c
            .get_json(
                &format!("/api/v1/solutions/{id}"),
                &Ctx::default(),
                za_memory::transport::STATUS_LIMIT,
            )
            .await
            .map_err(|_| {
                RunError::Recall(copy(
                    "check solution access and your connection to the server",
                    "проверьте доступ к решению и подключение к серверу",
                ))
            })?;
        let mask = za_memory::process_mask(Some(&token)).current();
        let (_, name) = solution_item(&response, &mask)
            .filter(|(found, _)| *found == id)
            .ok_or(RunError::Recall(copy(
                "the server did not confirm the solution ID and name",
                "сервер не подтвердил идентификатор и имя решения",
            )))?;
        if crate::interactive::confirm(&message!(
            "Link this project to “{name}” ({id}) and create {SOLUTION_FILE}?",
            "Привязать проект к решению «{name}» ({id}) и создать {SOLUTION_FILE}?"
        ))? != Some(true)
        {
            return Ok(false);
        }
        (id.to_string(), name)
    } else {
        let name = name
            .or_else(|| project.file_name()?.to_str().map(str::to_owned))
            .filter(|n| !n.trim().is_empty() && !n.chars().any(char::is_control))
            .ok_or(RunError::Recall(copy(
                "provide a project name with --name",
                "укажите имя проекта через --name",
            )))?;
        let id = uuid::Uuid::now_v7().to_string();
        let (status, v) = c
            .send_json(
                Method::POST,
                "/api/v1/solutions",
                &json!({"agent_solution_id":id,"name":name}),
                &Ctx::default(),
                None,
                None,
                za_memory::session::SESSION_LIMIT,
            )
            .await
            .map_err(|e| {
                RunError::Recall(if e.kind == za_memory::ErrorKind::Forbidden {
                    copy(
                        "the server refused to create the solution",
                        "сервер отказал в создании решения",
                    )
                } else {
                    copy(
                        "could not register the solution. Check the server and token",
                        "не удалось зарегистрировать решение. Проверьте сервер и токен",
                    )
                })
            })?;
        if status == 202 {
            notice!(
                "Request for {id} is waiting for approval from the solution owner. No file was created.",
                "Запрос для {id} ждёт одобрения владельца решения. Файл не создан."
            );
            return Ok(false);
        }
        if !matches!(status, 200 | 201) || v["agent_solution_id"] != id {
            return Err(RunError::Recall(copy(
                "check the solution ID on the server",
                "проверьте идентификатор решения на сервере",
            )));
        }
        (id, name)
    };
    notice!(
        "ZeroAIMemory solution · {id}",
        "Решение ZeroAIMemory · {id}"
    );
    // У zam code sync имя обязательно, в том числе для уже созданного решения.
    // У имени нет управляющих символов. Кавычки и обратная косая у JSON и TOML экранируются одинаково.
    let text = format!("agent_solution_id = \"{id}\"\nname = {}\n", json!(name));
    if crate::trust::current_set(&project).await? != expected {
        return Err(RunError::Recall(trust_error));
    }
    let path = project.join(SOLUTION_FILE);
    let save = || -> std::io::Result<()> {
        za_core::paths::home_dir(&project, ".zeroaimemory")?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    save().map_err(|source| RunError::Io {
        what: copy("writing the solution binding", "запись привязки решения"),
        path,
        source,
    })?;
    expected.files.insert(
        SOLUTION_FILE.into(),
        blake3::hash(text.as_bytes()).to_hex().to_string(),
    );
    if crate::trust::current_set(&project).await? != expected {
        return Err(RunError::Recall(trust_error));
    }
    crate::trust::grant_set(&store, &project, &expected).await?;
    if crate::ui::dialog::connected() {
        notice!(
            "Binding saved to {SOLUTION_FILE}. See the bottom of the window for access mode.",
            "Привязка сохранена в {SOLUTION_FILE}. Режим доступа показан внизу окна."
        );
    } else {
        notice!(
            "Binding saved to {SOLUTION_FILE}. Use /memory full for full access.",
            "Привязка сохранена в {SOLUTION_FILE}. Введите /memory full для работы с памятью."
        );
    }
    Ok(true)
}

pub async fn status(home: &Path, project: &Path, as_json: bool) -> Result<(), RunError> {
    report(home, project, as_json, None).await
}

pub(crate) async fn ui_status(
    home: &Path,
    project: &Path,
    mode: &mut super::MemoryMode,
    saved: super::MemoryMode,
) -> Result<(), RunError> {
    report(home, project, false, Some((mode, saved))).await
}

pub(super) fn access_failure(code: &str) -> &'static str {
    match code {
        "forbidden" => copy(
            "HTTP 403. Check project permissions and token scope in ZeroAIMemory.",
            "HTTP 403. Проверьте права на проект и доступ токена к нему в ZeroAIMemory.",
        ),
        "missing" => copy(
            "HTTP 404. This project is absent from the token's project list. Check the account and project access in ZeroAIMemory → Account → My tokens. Keep the existing link.",
            "HTTP 404. Проекта нет в списке этого токена. Сверьте учётную запись и доступ в ZeroAIMemory → Аккаунт → Мои токены. Сохраните привязку.",
        ),
        "listing_unavailable" => copy(
            "HTTP 404 for the project. Could not verify the project list. Retry the check without changing the link.",
            "HTTP 404 при проверке проекта. Список проектов проверить не удалось. Повторите проверку, сохранив привязку.",
        ),
        "listed_but_missing" => copy(
            "Project listed, but GET /api/v1/solutions/{id} returned HTTP 404. Check proxy routing and server consistency. Keep the existing link.",
            "Проект есть в списке, но GET /api/v1/solutions/{id} вернул HTTP 404. Проверьте маршрут прокси и совпадение серверов. Сохраните привязку.",
        ),
        "unexpected_response" => copy(
            "Unexpected response at /api/v1/solutions/{id}. Check the server URL and proxy route.",
            "Ответ по /api/v1/solutions/{id} не соответствует API памяти. Проверьте адрес сервера и маршрут прокси.",
        ),
        "timeout" => copy(
            "Project check timed out. Retry /memory status.",
            "Время проверки проекта истекло. Повторите /memory status.",
        ),
        "network" => copy(
            "Project check lost the connection. Check the network and TLS certificate.",
            "Нет связи при проверке проекта. Проверьте сеть и сертификат TLS.",
        ),
        "busy" => copy(
            "The server is busy or rate limited. Retry /memory status later.",
            "Сервер занят или ограничил частоту запросов. Повторите /memory status позже.",
        ),
        "token_rejected" => copy(
            "The project endpoint rejected the token (HTTP 401). Check the connection.",
            "При проверке проекта сервер отклонил токен (HTTP 401). Проверьте подключение.",
        ),
        "server_error" => copy(
            "The server failed to check the project (HTTP 5xx). Retry /memory status later.",
            "Ошибка сервера при проверке проекта (HTTP 5xx). Повторите /memory status позже.",
        ),
        _ => copy(
            "The server did not confirm the project ID and permissions. Check /memory status.",
            "Сервер не подтвердил ID проекта и права. Проверьте /memory status.",
        ),
    }
}

fn ui_access(row: &serde_json::Value, disabled: bool, mode: super::MemoryMode) -> &'static str {
    if disabled {
        return copy(
            "Check memory permissions in .zero-agent/config.toml and folder trust.",
            "Проверьте разрешение на память в .zero-agent/config.toml и доверие к папке.",
        );
    }
    if row["level"] == "off" || row["token"] == "missing" {
        return copy(
            "Connect a server under Settings → Memory.",
            "Подключите сервер в «Настройки → Память».",
        );
    }
    if row["token"] == "rejected" {
        return copy(
            "The server rejected the token. Replace it under Settings → Memory.",
            "Сервер отклонил токен. Замените его в «Настройки → Память».",
        );
    }
    if row["token"] != "accepted" {
        return copy(
            "Could not verify the server or token. Select Test under Settings → Memory.",
            "Не удалось проверить сервер или токен. Нажмите «Проверить» в «Настройки → Память».",
        );
    }
    if row["trusted"] != true {
        return copy(
            "Review the folder and confirm trust under Project → Trust.",
            "Проверьте папку и подтвердите доверие в меню «Проект → Доверие».",
        );
    }
    match row["solution"].as_str() {
        Some(code @ ("forbidden" | "missing")) => access_failure(code),
        Some("unchecked") if row["solution_issue"].is_string() => {
            access_failure(row["solution_issue"].as_str().unwrap_or_default())
        }
        Some("invalid") => copy(
            "Check agent_solution_id in .zeroaimemory/solution.toml.",
            "Проверьте agent_solution_id в .zeroaimemory/solution.toml.",
        ),
        Some("not_bound") => copy(
            "Choose or create a solution under Settings → Project solution.",
            "Выберите или создайте решение в «Настройки → Решение проекта».",
        ),
        _ if !row["solution"].is_object() => copy(
            "Could not verify the binding. Open Settings → Project solution.",
            "Не удалось проверить привязку. Откройте «Настройки → Решение проекта».",
        ),
        _ if row["solution"]["access"] == "ro" && mode == super::MemoryMode::Off => copy(
            "This solution is read-only. Choose Read only or Hints. For writes, check token and member permissions in ZeroAIMemory.",
            "Решение доступно только для чтения. Выберите «Только чтение» или «Подсказки». Для записи проверьте права токена и участника в ZeroAIMemory.",
        ),
        _ if row["solution"]["access"] == "ro" => copy(
            "This solution is read-only. For writes, check token and member permissions in ZeroAIMemory.",
            "Решение доступно только для чтения. Для записи проверьте права токена и участника в ZeroAIMemory.",
        ),
        _ if mode == super::MemoryMode::Off => copy(
            "Solution available. Choose Read only, Hints or Full access in settings and confirm.",
            "Решение доступно. Выберите «Только чтение», «Подсказки» или «Полный доступ» в настройках и подтвердите выбор.",
        ),
        _ => copy(
            "Solution available. The selected mode applies to new tasks in this window.",
            "Решение доступно. Выбранный режим действует для новых задач в этом окне.",
        ),
    }
}

async fn report(
    home: &Path,
    project: &Path,
    as_json: bool,
    mode: Option<(&mut super::MemoryMode, super::MemoryMode)>,
) -> Result<(), RunError> {
    let project = canonical_project(project)?;
    let (binding, set) =
        super::checked_binding(home, &project, super::JournalAccess::ReadOnly, None).await?;
    let enabled = set
        .as_ref()
        .map(|s| project_access(&project, s))
        .transpose()?;
    let disabled = matches!(
        enabled,
        Some(ProjectAccess::Disabled | ProjectAccess::Unbound)
    );
    let unverified = !binding.trusted || disabled;
    let mut row = json!({
        "trusted":binding.trusted, "level":"L0", "solution":"unchecked",
        "token":if memory_token_from_env().is_some() {"unchecked"} else {"missing"},
        "vault":"unchecked", "ideas":"unchecked", "hooks_off":[], "hooks_checked":false,
        "version":null, "features":[], "pending":0, "failed":0, "overdue":0, "warning":false
    });
    let mut queue_warning = String::new();
    if disabled {
        row["level"] = json!("off");
    } else if let Ok(c) = client(home) {
        let s = za_memory::status(&c, binding.binding.solution.as_deref()).await;
        row["level"] = json!(format!("{:?}", s.discovery.level));
        if let Some(i) = s.discovery.info {
            row["features"] = json!(i.features);
            row["version"] = json!(i.version);
            row["ideas"] = json!(za_memory::ideas_mode(&i.features, None).as_str());
        }
        row["token"] = json!(match s.token {
            TokenState::Accepted => "accepted",
            TokenState::Rejected => "rejected",
            TokenState::NotSet => "missing",
            _ => "unchecked",
        });
        row["vault"] = json!(match s.vault {
            VaultState::Unlocked => "open",
            VaultState::Locked(_) => "locked",
            _ => "unchecked",
        });
        row["solution"] = match s.solution {
            SolutionState::Bound { role, access, .. } => {
                json!({"id":binding.binding.solution,"role":role,"access":access})
            }
            SolutionState::NotBound if unverified => json!("unchecked"),
            SolutionState::NotBound
                if set
                    .as_ref()
                    .is_some_and(|s| s.files.contains_key(SOLUTION_FILE)) =>
            {
                json!("invalid")
            }
            SolutionState::NotBound => json!("not_bound"),
            SolutionState::Forbidden(_) => json!("forbidden"),
            SolutionState::NotFound => json!("missing"),
            SolutionState::Unavailable(issue) => {
                row["solution_issue"] = json!(issue.code());
                json!("unchecked")
            }
            _ => json!("unchecked"),
        };
        row["hooks_off"] = json!(s.hooks_off);
        row["hooks_checked"] = json!(s.hooks_unchecked.is_none());
    } else {
        row["level"] = json!("off");
    }
    if !unverified
        && row["token"] == "accepted"
        && !row["solution"].is_object()
        && let Some(id) = binding
            .binding
            .solution
            .as_deref()
            .and_then(|v| uuid::Uuid::parse_str(v).ok())
    {
        row["checked_solution_id"] = json!(id);
    }
    row["code_sync_auto"] = json!(false);
    if let Ok(dir) = crate::home::journal_dir(home, &project)
        && dir.join(crate::run::JOURNAL_FILE).is_file()
    {
        let store = crate::journal::open_read_only_async(&dir).await?;
        if !unverified
            && row["hooks_checked"] == true
            && !row["hooks_off"]
                .as_array()
                .is_some_and(|off| off.iter().any(|k| k == "code_map"))
            && let Ok(client) = client(home)
        {
            row["code_sync_auto"] = json!(
                super::sync::allowed(&store, &project, &client)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
            );
        }
        let stats = store.outbox_stats().await?;
        row["pending"] = json!(stats.pending);
        row["failed"] = json!(stats.failed);
        row["warning"] = json!(stats.warn);
        row["overdue"] = json!(stats.overdue);
        queue_warning = super::queue_warning(&stats);
    }
    if as_json {
        println!("{row}");
    } else {
        let interactive = mode.is_some();
        if let Some((mode, saved)) = mode {
            if *mode == super::MemoryMode::Off
                && saved != super::MemoryMode::Off
                && row["token"] == "accepted"
                && row["trusted"] == true
                && !disabled
                && (row["solution"]["access"] == "rw"
                    || (row["solution"]["access"] == "ro" && saved != super::MemoryMode::Full))
            {
                *mode = saved;
            }
            if row["token"] == "accepted" {
                notice!(
                    "ZeroAIMemory server configured. Token accepted.",
                    "Сервер ZeroAIMemory настроен. Токен принят."
                );
            }
            if *mode != super::MemoryMode::Off
                && (disabled
                    || !binding.trusted
                    || row["token"] == "rejected"
                    || matches!(
                        row["solution_issue"].as_str(),
                        Some("listed_but_missing" | "listing_unavailable" | "unexpected_response")
                    )
                    || matches!(
                        row["solution"].as_str(),
                        Some("forbidden" | "missing" | "not_bound" | "invalid")
                    )
                    || (*mode == super::MemoryMode::Full && row["solution"]["access"] == "ro"))
            {
                *mode = super::MemoryMode::Off;
                if row["solution_issue"].is_string() {
                    notice!(
                        "Project access could not be verified. Your saved mode will be checked again before the next task.",
                        "Доступ к проекту не подтверждён. Перед следующей задачей сохранённый режим будет проверен ещё раз."
                    );
                } else {
                    notice!(
                        "Access changed. Memory disabled for new tasks.",
                        "Доступ изменился. Память выключена для новых задач."
                    );
                }
            }
            if *mode != super::MemoryMode::Off {
                notice!(
                    "Memory mode · {}",
                    "Режим памяти · {}",
                    copy(crate::ui::labels::english(mode.label()), mode.label())
                );
            }
            eprintln!("{}", ui_access(&row, disabled, *mode));
        }
        if let Some(id) = row["checked_solution_id"].as_str() {
            notice!("Checked project ID · {id}", "Проверен ID проекта · {id}");
        }
        let field = |k: &str| row[k].as_str().unwrap_or("—");
        notice!(
            "ZeroAIMemory · {} {} · token {} · Vault {} · ideas {}",
            "ZeroAIMemory · {} {} · токен {} · Vault {} · идеи {}",
            field("level"),
            field("version"),
            field("token"),
            field("vault"),
            field("ideas")
        );
        notice!(
            "Solution {} · trust {} · disabled hints {}",
            "Решение {} · доверие {} · выключенные подсказки {}",
            row["solution"],
            row["trusted"],
            row["hooks_off"]
        );
        notice!(
            "Queue · pending {} · errors {}{} · automatic map updates {}",
            "Очередь · ожидают {} · ошибки {}{} · фоновое обновление карты {}",
            row["pending"],
            row["failed"],
            queue_warning,
            if row["code_sync_auto"] == true {
                copy("on", "включено")
            } else {
                copy("off", "выключено")
            }
        );
        if interactive {
            return Ok(());
        }
        if disabled {
            notice!(
                "Check the [memory] section in the project configuration.",
                "Проверьте раздел [memory] в конфигурации проекта."
            );
        } else if row["level"] == "off" {
            notice!(
                "Check [memory], enabled and url in {}.",
                "Проверьте [memory], enabled и url в {}.",
                home.join("config.toml").display()
            );
        }
        if !disabled && row["token"] == "missing" {
            notice!(
                "Set ZA_MEMORY_TOKEN for the agent process.",
                "Задайте ZA_MEMORY_TOKEN для процесса агента."
            );
        }
        if !binding.trusted {
            notice!(
                "Binding not checked. Review the folder and confirm trust with /trust or bfg trust --project .",
                "Привязка не проверялась. Проверьте папку и подтвердите доверие через /trust или bfg trust --project ."
            );
        } else if row["solution"] == "invalid" {
            notice!(
                "Check agent_solution_id and the path {SOLUTION_FILE}.",
                "Проверьте agent_solution_id и путь {SOLUTION_FILE}."
            );
        } else if row["solution"] == "not_bound" {
            notice!(
                "Enter /memory init for a new project. For an existing solution, set its ID in {SOLUTION_FILE}.",
                "Для нового проекта введите /memory init. Для существующего задайте его идентификатор в {SOLUTION_FILE}."
            );
        }
    }
    Ok(())
}
