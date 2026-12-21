//! Explicit local project command discovery and operator-approved publication.
use super::{MemoryMode, step, sync};
use crate::{
    config::{load_config, memory_token_from_env},
    interactive::{confirm, files},
    journal::open_read_only_async,
    run::{RunError, existing_journal, verify_head},
    secret::StoreSecrets,
    trust::trust_check,
};
use std::{path::Path, sync::Arc};
use za_agent::{SNAPSHOT_V, Snapshot};
use za_core::{
    checks::{self, Check, ProjectStamp},
    paths::Roots,
};
use za_memory::{
    DirectQueue, GatewayParts, Link, TokioClock, WriteGateway, WriteOutcome,
    gateway::VerifiedCheck, process_mask,
};
use za_protocol::{RunMode, Seq};
type Result<T> = std::result::Result<T, RunError>;

const CHANGED: RunError = RunError::Recall("Изменились условия проверки. Повторите /checks.");
const HELP: RunError = RunError::Recall("Введите /checks или /checks save НОМЕР.");
const ACCESS: RunError =
    RunError::Recall("Для записи выберите /memory full и режим с правом записи.");
const UNCONFIRMED: RunError = RunError::Recall(
    "Не удалось подтвердить запись в ZeroAIMemory. Можно повторить сохранение с тем же номером.",
);

fn known(manifest: &str, text: &str) -> Vec<Check> {
    let list = checks::CHECKS
        .iter()
        .copied()
        .filter(|c| c.manifest == manifest);
    let text = text.trim_start_matches('\u{feff}');
    match manifest {
        "Cargo.toml" => {
            if let Ok(t) = toml::from_str::<toml::Table>(text)
                && ["package", "workspace"]
                    .iter()
                    .any(|k| t.get(*k).is_some_and(toml::Value::is_table))
            {
                return list.collect();
            }
        }
        "package.json" => {
            if let Ok(t) = serde_json::from_str::<serde_json::Value>(text) {
                return list
                    .filter(|c| {
                        let script = c.command.split_whitespace().next_back().unwrap_or("");
                        t["scripts"][script]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                    })
                    .collect();
            }
        }
        "pyproject.toml" => {
            if let Ok(t) = toml::from_str::<toml::Table>(text)
                && let Some(tool) = t.get("tool").and_then(toml::Value::as_table)
            {
                return list
                    .filter(|c| {
                        let name = if c.command.ends_with("pytest") {
                            "pytest"
                        } else {
                            "ruff"
                        };
                        tool.get(name).is_some_and(toml::Value::is_table)
                    })
                    .collect();
            }
        }
        "go.mod"
            if text.lines().any(|line| {
                let mut words = line.split_whitespace();
                words.next() == Some("module") && words.next().is_some()
            }) =>
        {
            return list.collect();
        }
        _ => {}
    }
    Vec::new()
}

fn discover(roots: &Roots, secrets: &StoreSecrets) -> Vec<(Check, ProjectStamp)> {
    let mut list = Vec::new();
    for file in ["Cargo.toml", "package.json", "pyproject.toml", "go.mod"] {
        let Ok(text) = files::read_text(roots, file, secrets, 256 * 1024) else {
            continue;
        };
        let items = known(file, &text);
        if let Some(first) = items.first()
            && let Some(stamp) = checks::stamp(roots, *first)
            && blake3::hash(text.as_bytes()).to_hex().as_str() == stamp.manifest_hash
        {
            list.extend(items.into_iter().map(|c| (c, stamp.clone())));
        }
    }
    list
}

async fn inspect(
    home: &Path,
    project: &Path,
    secrets: &StoreSecrets,
) -> Result<Vec<(Check, Option<VerifiedCheck>)>> {
    let store = open_read_only_async(&existing_journal(home, project)?).await?;
    if !trust_check(&store, project).await?.trusted {
        return Err(CHANGED);
    }
    inspect_trusted(home, project, secrets, &store).await
}

pub(crate) async fn inspect_trusted(
    home: &Path,
    project: &Path,
    secrets: &StoreSecrets,
    store: &za_store::ProjectStore,
) -> Result<Vec<(Check, Option<VerifiedCheck>)>> {
    let roots = Roots::canonical(project, home).map_err(|_| CHANGED)?;
    let roots = crate::home::with_user_home(roots).map_err(|_| CHANGED)?;
    let secrets = secrets.clone();
    let items = tokio::task::spawn_blocking(move || discover(&roots, &secrets))
        .await
        .map_err(|_| CHANGED)?;
    let recent = VerifiedCheck::recent(store).await?;
    Ok(items
        .into_iter()
        .map(|(check, stamp)| {
            let proof = recent
                .iter()
                .find(|r| r.check() == check && r.stamp() == &stamp)
                .cloned();
            (check, proof)
        })
        .collect())
}

fn report(items: &[(Check, Option<VerifiedCheck>)]) -> String {
    if items.is_empty() {
        return "В корне проекта не найдены подходящие команды Cargo, npm, pytest, Ruff или Go."
            .into();
    }
    let mut lines = vec!["Команды проекта. Поиск ничего не запускает.".to_owned()];
    for (check, proof) in items {
        let status = match proof {
            Some(p) => format!("код 0 от {} · /checks save {}", p.date(), p.seq().0),
            None => "нет подтверждённого запуска".to_owned(),
        };
        lines.push(format!(
            "{} · {} · {} · {status}",
            check.purpose, check.command, check.manifest
        ));
    }
    lines.push("Учитываются последние 100 вызовов инструментов bfg. Для проверки попросите агента выполнить точную команду в корне проекта.".into());
    lines.join("\n")
}

async fn select(
    home: &Path,
    project: &Path,
    secrets: &StoreSecrets,
    seq: Seq,
) -> Result<VerifiedCheck> {
    inspect(home, project, secrets)
        .await?
        .into_iter()
        .filter_map(|(_, p)| p)
        .find(|p| p.seq() == seq)
        .ok_or(CHANGED)
}

async fn authorized(
    home: &Path,
    project: &Path,
    proof: &VerifiedCheck,
) -> Result<(za_memory::RunBinding, crate::trust::TrustSet)> {
    let (b, set) = sync::writable(home, project).await?;
    if !b.solution.as_deref().is_some_and(za_memory::scope::is_guid) {
        return Err(CHANGED);
    }
    let store = open_read_only_async(&existing_journal(home, project)?).await?;
    let (_, raw) = store.latest_snapshot(proof.run()).await?.ok_or(CHANGED)?;
    let snap: Snapshot = serde_json::from_value(raw).map_err(|_| CHANGED)?;
    let anchor = snap.audit_head.as_ref().ok_or(CHANGED)?;
    if snap.v != SNAPSHOT_V
        || !snap.trusted
        || snap.setup.project_id != b.project_id
        || snap.setup.project_dir != project
        || !step::same_grant(&store, &set, anchor.seq).await
    {
        return Err(CHANGED);
    }
    verify_head(&store, anchor).await?;
    Ok((b, set))
}

pub(crate) async fn execute(
    home: &Path,
    project: &Path,
    arg: &str,
    memory: MemoryMode,
    mode: RunMode,
    secrets: StoreSecrets,
) -> Result<String> {
    if arg.is_empty() {
        return Ok(report(&inspect(home, project, &secrets).await?));
    }
    let seq = Seq(arg
        .strip_prefix("save ")
        .and_then(|s| s.trim().parse().ok())
        .ok_or(HELP)?);
    if memory != MemoryMode::Full || matches!(mode, RunMode::ReadOnly | RunMode::Plan) {
        return Err(ACCESS);
    }
    let proof = select(home, project, &secrets, seq).await?;
    let target = authorized(home, project, &proof).await?;
    let id = target.0.solution.as_deref().ok_or(CHANGED)?;
    let cfg = load_config(home).map_err(crate::models::CommandError::from)?;
    let prompt = format!(
        "Сохранить в решении {id} команду «{}», ссылку на {}, дату {} и номер запуска? Git HEAD · {}. Вывод команды в заметку не попадёт.",
        proof.check().command,
        proof.check().manifest,
        proof.date(),
        proof.stamp().commit.as_deref().unwrap_or("нет данных")
    );
    if confirm(&prompt)? != Some(true) {
        return Ok("Запись отменена.".into());
    }
    let same_config = || matches!(load_config(home),Ok(current) if current.memory==cfg.memory);
    if !same_config() {
        return Err(CHANGED);
    }
    let client = Arc::new(sync::checked_client(home, id).await?);
    let discovery = za_memory::discover(&client).await;
    let link = Arc::new(Link::new(client, &discovery, Arc::new(TokioClock)));
    if select(home, project, &secrets, seq).await? != proof
        || authorized(home, project, &proof).await? != target
        || !same_config()
    {
        return Err(CHANGED);
    }
    let gateway = WriteGateway::new(GatewayParts {
        queue: Arc::new(DirectQueue::new(link.clone())),
        link,
        binding: target.0,
        masker: Arc::new(process_mask(memory_token_from_env().as_ref())),
        store: None,
    });
    let outcome = gateway.save_check(&proof).await.map_err(|_| UNCONFIRMED)?;
    let (verb, repeated, warnings) = match outcome {
        WriteOutcome::Written { warnings, .. } => ("Сохранено", false, warnings),
        WriteOutcome::Unchanged { warnings, .. } => ("Уже сохранено", true, warnings),
        _ => return Err(UNCONFIRMED),
    };
    let mut result = format!(
        "{verb} в ZeroAIMemory · {} · {} · Команды/{}-{}",
        proof.check().command,
        proof.date(),
        proof.run(),
        seq.0
    );
    if !warnings.is_empty() {
        result.push_str(&format!("\nПредупреждений при записи · {}", warnings.len()));
    }
    // Keep only known warning categories. Free text from a server can quote
    // secrets or contain instructions. A failed local audit cannot undo a write.
    let categories: Vec<_> = warnings
        .iter()
        .take(32)
        .map(|w| match w.split(':').next().unwrap_or("").trim() {
            code @ ("secrets_detected"
            | "secrets_scan_depth"
            | "term_alias"
            | "decision_near_axiom"
            | "certainty_not_recognized"
            | "verified_at_invalid"
            | "invalid_ref"
            | "refs_truncated") => code,
            _ => "other",
        })
        .collect();
    let audit = za_store::AuditNew {
        action: "memory.check_saved".into(),
        actor: "user".into(),
        target: format!("{}-{}", proof.run(), seq.0),
        payload: serde_json::json!({"command":proof.check().command,"verified_at":proof.date().to_string(),
            "repeated":repeated,"warnings":categories,"warning_count":warnings.len()}),
    };
    if !matches!(crate::run::open_existing(home,project).await, Ok(store) if store.append_audit(audit).await.is_ok())
    {
        result.push_str("\nНе удалось сохранить подтверждение в локальном журнале.");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_enabled_scripts_and_tools() {
        let items = known(
            "package.json",
            r#"{"scripts":{"test":"echo hidden","lint":" ","build":false,"prepare":"echo other"}}"#,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].command, "npm test");
        assert!(!report(&[(items[0], None)]).contains("hidden"));
        assert_eq!(
            known("pyproject.toml", "[tool.pytest.ini_options]\n").len(),
            1
        );
        assert_eq!(known("pyproject.toml", "[tool.ruff]\n").len(), 1);
        assert_eq!(known("go.mod", "module example.org/svc").len(), 3);
        assert_eq!(known("Cargo.toml", "[workspace]").len(), 4);
        assert!(known("Cargo.toml", "# [package]").is_empty());
        assert!(known("package.json", "{").is_empty());
    }
}
