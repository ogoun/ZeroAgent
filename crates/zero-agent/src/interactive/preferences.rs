//! Choices made in the UI belong to this folder's journal, outside the project.
//! Remembering a choice never creates trust, authenticates a token or changes
//! the default for CLI jobs, scheduled jobs or another folder.
use super::*;
use serde_json::json;
use za_llm::config::EndpointConfig;

const MODEL: &str = "ui.primary";
const MEMORY: &str = "ui.memory_access";
const CHAT: &str = "ui.conversation";

fn chat_key() -> String {
    crate::ui::dialog::thread_id().map_or_else(|| CHAT.into(), |key| format!("ui.thread.{key}"))
}

pub(super) async fn remember_chat(
    home: &Path,
    project: &Path,
    id: Option<RunId>,
) -> Result<(), RunError> {
    save(home, project, &chat_key(), json!({"last":id})).await
}

pub(super) async fn reopen_chat(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    model: Option<&str>,
    mode: MemoryMode,
    history: &mut crate::dialogue::History,
) -> Result<(), RunError> {
    let Some(ep) = cfg
        .models
        .iter()
        .flat_map(|m| &m.endpoints)
        .find(|e| Some(e.id.0.as_str()) == model)
    else {
        return Ok(());
    };
    let Ok(dir) = run::existing_journal(home, project) else {
        return Ok(());
    };
    let store = run::open_existing(home, project).await?;
    let key = chat_key();
    let id = match store.last_audit(&key).await? {
        Some(row) if row.actor == "user" && row.action == key => {
            serde_json::from_value::<Option<RunId>>(row.payload["last"].clone()).unwrap_or_default()
        }
        // A project from an earlier version has no cursor. Only consider
        // the latest task, never fall back to an older, unrelated one.
        None if key == CHAT && store.last_audit("ui.thread.").await?.is_none() => {
            za_store::progress::task_root(&dir, None)?
        }
        _ => None,
    };
    if let Some(id) = id {
        let turns = history.reopen(&store, project, ep, mode, id).await?;
        if !turns.is_empty() {
            crate::ui::dialog::output("history_reopened", format_args!(""));
        }
        let thread = crate::ui::dialog::thread_id().unwrap_or_default();
        let results =
            crate::ui::results::placements(home, project, &thread, &turns).unwrap_or_default();
        for (run, user, answer) in turns {
            crate::ui::dialog::output("accepted", format_args!("{user}"));
            let Some(answer) = answer else {
                crate::ui::dialog::output("history_outside", format_args!(""));
                continue;
            };
            for id in results.get(&run.to_string()).into_iter().flatten() {
                let event = json!({"id":id,"run":run});
                crate::ui::dialog::output("artifact", format_args!("{event}"));
            }
            crate::ui::dialog::output("delta", format_args!("{answer}"));
        }
    }
    Ok(())
}

fn profile(ep: &EndpointConfig) -> String {
    let identity = json!([
        ep.id,
        ep.backend,
        ep.effective_base_url(),
        ep.model,
        ep.key_ref,
        ep.zam_proxy.as_ref().map(|p| (p.port, &p.key_ref)),
        ep.pool() == za_llm::PoolKind::Cloud
    ]);
    blake3::hash(identity.to_string().as_bytes())
        .to_hex()
        .to_string()
}

async fn save(home: &Path, project: &Path, action: &str, payload: Value) -> Result<(), RunError> {
    let dir = run::journal_dir(home, project)?;
    let store = crate::journal::open_retrying_async(&dir).await?;
    if store
        .last_audit(action)
        .await?
        .is_some_and(|r| r.actor == "user" && r.action == action && r.payload == payload)
    {
        return Ok(());
    }
    store
        .append_audit(AuditNew {
            action: action.into(),
            actor: "user".into(),
            target: run::display_path(project),
            payload,
        })
        .await?;
    Ok(())
}

pub(super) async fn remember_model(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    id: Option<&str>,
) {
    if crate::ui::dialog::connected()
        && let Some(ep) = cfg
            .models
            .iter()
            .flat_map(|m| &m.endpoints)
            .find(|ep| Some(ep.id.0.as_str()) == id)
        && save(home, project, MODEL, json!({"profile":profile(ep)}))
            .await
            .is_err()
    {
        notice!(
            "Could not remember the model for this folder.",
            "Не удалось запомнить модель для этой папки."
        );
    }
}

pub(super) async fn restore_model(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    model: &mut Option<String>,
) -> Result<(), RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Ok(());
    }
    let store = run::open_existing(home, project).await?;
    if let Some(row) = store.last_audit(MODEL).await? {
        // Removing a local profile must not silently route its tasks to a cloud default.
        *model = cfg
            .models
            .iter()
            .flat_map(|m| &m.endpoints)
            .find(|ep| {
                row.actor == "user" && row.action == MODEL && row.payload["profile"] == profile(ep)
            })
            .map(|ep| ep.id.0.clone());
    }
    Ok(())
}

async fn binding(
    store: &ProjectStore,
    project: &Path,
    cfg: &AgentConfig,
) -> Result<Option<String>, RunError> {
    let Some(server) = cfg.memory.as_ref().filter(|s| s.enabled) else {
        return Ok(None);
    };
    let Some(token) = memory_token_from_env() else {
        return Ok(None);
    };
    let Some(grant) = store
        .last_audit("trust.")
        .await?
        .filter(|g| g.action == audit_action::TRUST_GRANTED)
    else {
        return Ok(None);
    };
    // The verified trust set covers the solution file and project configuration.
    let check = trust_check(store, project).await?;
    if !check.trusted
        || !check.set.files.contains_key(crate::memory::SOLUTION_FILE)
        || !matches!(
            crate::memory::project_access(project, &check.set)?,
            crate::memory::ProjectAccess::Enabled
        )
    {
        return Ok(None);
    }
    let identity = json!([server.url, server.machine, grant.hash, check.set.files]);
    Ok(Some(
        token.consent_fingerprint(identity.to_string().as_bytes()),
    ))
}

pub(super) async fn fingerprint(home: &Path, project: &Path) -> Result<String, RunError> {
    let cfg = config(home)?;
    let store = run::open_existing(home, project).await?;
    binding(&store, project, &cfg)
        .await?
        .ok_or(RunError::Recall("проверьте доверие и привязку к памяти"))
}

pub(super) async fn remember_memory(
    home: &Path,
    project: &Path,
    mode: MemoryMode,
    key: &str,
) -> Result<(), RunError> {
    let access = match mode {
        MemoryMode::Read => "read",
        MemoryMode::Full => "full",
        MemoryMode::Hints => "hints",
        MemoryMode::Off => "off",
    };
    save(home, project, MEMORY, json!({"access":access,"scope":key})).await
}

/// Adopt an existing, verified link once. An explicit setting (including
/// "off") or any change to an earlier grant takes precedence. Do not copy
/// consent between servers, accounts or versions of the trusted files.
pub(super) async fn linked_memory(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
) -> Result<MemoryMode, RunError> {
    let current = restore_memory(home, project, cfg).await?;
    if current != MemoryMode::Off
        || !project.join(crate::memory::SOLUTION_FILE).is_file()
        || projects::disconnected(home, project).unwrap_or(true)
        || !run::journal_dir(home, project)?
            .join(run::JOURNAL_FILE)
            .is_file()
    {
        return Ok(current);
    }
    let store = run::open_existing(home, project).await?;
    if store.last_audit(MEMORY).await?.is_some() {
        return Ok(current);
    }
    let Some(key) = binding(&store, project, cfg).await? else {
        return Ok(current);
    };
    // The access check uses a read-only journal. Release the writer first.
    drop(store);
    let access = match crate::memory::project_access_for_ui(home, project).await {
        Ok(crate::memory::UiAccess::Writable) => "full",
        Ok(crate::memory::UiAccess::ReadOnly) => "read",
        _ => return Ok(current),
    };
    let store = run::open_existing(home, project).await?;
    if projects::disconnected(home, project).unwrap_or(true)
        || binding(&store, project, &config(home)?).await?.as_ref() != Some(&key)
        || store.last_audit(MEMORY).await?.is_some()
    {
        return Ok(current);
    }
    store
        .append_audit(AuditNew {
            action: MEMORY.into(),
            actor: "bfg".into(),
            target: run::display_path(project),
            payload: json!({"access":access,"scope":key,"source":"existing_solution"}),
        })
        .await?;
    drop(store);
    restore_memory(home, project, cfg).await
}

pub(super) enum Recheck {
    Restored(MemoryMode),
    Blocked(&'static str, uuid::Uuid),
    Choose,
}

/// Recheck the exact folder grant without adopting a new link or overriding Off.
pub(super) async fn recheck_memory(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
) -> Result<Recheck, RunError> {
    use crate::memory::UiAccess;
    let mode = restore_memory(home, project, cfg).await?;
    if mode == MemoryMode::Off || projects::disconnected(home, project).unwrap_or(true) {
        return Ok(Recheck::Choose);
    }
    let probe = crate::memory::project_access_for_ui(home, project).await;
    if projects::disconnected(home, project).unwrap_or(true)
        || restore_memory(home, project, &config(home)?).await? != mode
    {
        return Ok(Recheck::Choose);
    }
    Ok(match probe {
        Ok(UiAccess::Writable) => Recheck::Restored(mode),
        Ok(UiAccess::ReadOnly) if mode != MemoryMode::Full => Recheck::Restored(mode),
        Ok(UiAccess::Blocked(reason, Some(id))) => Recheck::Blocked(reason, id),
        _ => Recheck::Choose,
    })
}

pub(super) async fn restore_memory(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
) -> Result<MemoryMode, RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Ok(MemoryMode::Off);
    }
    let store = run::open_existing(home, project).await?;
    let Some(row) = store.last_audit(MEMORY).await? else {
        return Ok(MemoryMode::Off);
    };
    let adopted = row.actor == "bfg" && row.payload["source"] == "existing_solution";
    if (row.actor != "user" && !adopted)
        || row.action != MEMORY
        || row.payload["access"] == "off"
        || !binding(&store, project, cfg)
            .await?
            .is_some_and(|key| row.payload["scope"] == key)
    {
        return Ok(MemoryMode::Off);
    }
    Ok(match row.payload["access"].as_str() {
        Some("full") => MemoryMode::Full,
        Some("read") => MemoryMode::Read,
        Some("hints") => MemoryMode::Hints,
        _ => MemoryMode::Off,
    })
}
