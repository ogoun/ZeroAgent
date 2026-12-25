//! Project opt-in to a named loopback helper. Only the owner can change
//! the selection. A different endpoint, destination or trust epoch invalidates it.
use crate::{
    config::AgentConfig,
    interactive::notice,
    run::{self, RunError},
    trust::trust_check,
};
use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};
use za_llm::{EndpointId, Gateway, PoolKind, config::EndpointConfig};
use za_protocol::{RunId, audit_action};
use za_store::{AuditNew, ProjectStore};
mod analysis;
pub(crate) use analysis::NAME;
pub(crate) use analysis::register;

const ACTION: &str = "terminal.split";

#[cfg(test)]
mod tests;

pub(crate) fn eligible(ep: &EndpointConfig) -> bool {
    ep.pool() == PoolKind::Local
        && crate::config::local_router(ep)
        && !ep.id.0.to_ascii_lowercase().contains("zam_")
}

fn fingerprint(ep: &EndpointConfig) -> String {
    blake3::hash(
        json!([ep.id, ep.backend, ep.effective_base_url(), ep.model])
            .to_string()
            .as_bytes(),
    )
    .to_hex()
    .to_string()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Choice {
    pub id: EndpointId,
    key: String,
    // A compact binding for the frozen tool schema. The profile fingerprint
    // itself stays in the local journal. A later selection invalidates old runs.
    revision: u64,
}

impl Choice {
    fn new(cfg: &AgentConfig, id: &str) -> Option<Self> {
        let ep = cfg
            .models
            .as_ref()?
            .endpoints
            .iter()
            .find(|e| e.id.0 == id && eligible(e))?;
        Some(Self {
            id: ep.id.clone(),
            key: fingerprint(ep),
            revision: 0,
        })
    }

    pub fn applies(&self, cfg: &AgentConfig, primary: &str) -> bool {
        let Some(models) = &cfg.models else {
            return false;
        };
        let Some(top) = models
            .endpoints
            .iter()
            .find(|e| e.id.0 == primary && e.pool() == PoolKind::Cloud)
        else {
            return false;
        };
        let Some(aux) = models
            .endpoint(&self.id)
            .filter(|e| eligible(e) && fingerprint(e) == self.key)
        else {
            return false;
        };
        let Ok(url) = url::Url::parse(&top.effective_base_url()) else {
            return false;
        };
        let Ok(local) = url::Url::parse(&aux.effective_base_url()) else {
            return false;
        };
        !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            || url.port_or_known_default() != local.port_or_known_default()
    }

    async fn current(&self, store: &ProjectStore) -> Result<bool, RunError> {
        let Some(row) = store.last_audit(ACTION).await? else {
            return Ok(false);
        };
        if row.actor != "user"
            || row.action != ACTION
            || row.seq != self.revision
            || row.payload["profile"] != self.key
        {
            return Ok(false);
        }
        Ok(store
            .last_audit("trust.")
            .await?
            .is_some_and(|t| t.action == audit_action::TRUST_GRANTED && t.seq < row.seq))
    }
}

pub(crate) async fn load(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
) -> Result<Option<Choice>, RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Ok(None);
    }
    let store = run::open_existing(home, project).await?;
    let Some(row) = store.last_audit(ACTION).await? else {
        return Ok(None);
    };
    let selected = cfg
        .models
        .iter()
        .flat_map(|m| &m.endpoints)
        .find(|e| eligible(e) && row.payload["profile"] == fingerprint(e));
    let Some(mut c) = selected.and_then(|ep| Choice::new(cfg, &ep.id.0)) else {
        return Ok(None);
    };
    c.revision = row.seq;
    if c.current(&store).await? && trust_check(&store, project).await?.trusted {
        return Ok(Some(c));
    }
    Ok(None)
}

pub(crate) async fn save(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    primary: Option<&str>,
    id: Option<&str>,
) -> Result<Option<Choice>, RunError> {
    let mut selected = if let Some(id) = id {
        Some(
            Choice::new(cfg, id)
                .filter(|c| primary.is_some_and(|p| c.applies(cfg, p)))
                .ok_or(RunError::Dialogue(crate::interactive::copy(
                    "Select a cloud model and a separate local llama.cpp profile.",
                    "Выберите облачную модель и отдельный локальный профиль llama.cpp.",
                )))?,
        )
    } else {
        None
    };
    let store = run::open_existing(home, project).await?;
    if selected.is_some() && !trust_check(&store, project).await?.trusted {
        return Err(RunError::Dialogue(crate::interactive::copy(
            "Trust the project first.",
            "Сначала подтвердите доверие проекту.",
        )));
    }
    let entry = store
        .append_audit(AuditNew {
            actor: "user".into(),
            action: ACTION.into(),
            target: run::display_path(project),
            payload: json!({"profile":selected.as_ref().map(|s|&s.key)}),
        })
        .await?;
    if let Some(c) = &mut selected {
        c.revision = entry.seq;
    }
    Ok(selected)
}

pub(crate) async fn ready<'a>(
    choice: Option<&'a Choice>,
    cfg: &AgentConfig,
    primary: Option<&EndpointId>,
    store: &ProjectStore,
    gateway: &Arc<Gateway>,
) -> Option<&'a Choice> {
    let c = choice?;
    if !c.applies(cfg, &primary?.0) || !matches!(c.current(store).await, Ok(true)) {
        return None;
    }
    if crate::models::wait_endpoint(gateway, &c.id, Duration::from_secs(2))
        .await
        .is_some_and(|v| v.state == "ready")
        && gateway.review_capacity(&c.id) != Some(0)
    {
        return Some(c);
    }
    notice!(
        "Local helper {} unavailable. The main model will continue alone.",
        "Локальный помощник {} недоступен. Основная модель продолжит сама.",
        c.id
    );
    None
}

pub(crate) async fn report(
    store: &ProjectStore,
    run: RunId,
    choice: &Choice,
    primary: &EndpointId,
) {
    for (id, label) in [
        (
            &choice.id,
            crate::interactive::copy("Local helper", "Локальный помощник"),
        ),
        (
            primary,
            crate::interactive::copy("Main model", "Основная модель"),
        ),
    ] {
        if let Ok((calls, input, output, missing)) = store
            .endpoint_usage(run, za_agent::reviewer_ids(run), id.0.clone())
            .await
        {
            if calls == 0 {
                if id == &choice.id {
                    notice!(
                        "Local helper {} · 0 calls. The main model did not delegate analysis.",
                        "Локальный помощник {} · запросов 0. Основная модель не передавала ему анализ.",
                        id
                    );
                }
                continue;
            }
            notice!(
                "{} {} · calls {} · input {} · output {} · unmetered {}",
                "{} {} · запросов {} · вход {} · выход {} · без замера {}",
                label,
                id,
                calls,
                input,
                output,
                missing
            );
        }
    }
}
