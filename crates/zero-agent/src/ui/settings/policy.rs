//! Read-only projection for a new local task. Never copy match patterns into a response.
use super::{PROJECT_CONFIG, base, config, trusted_files};
use crate::trust;
use serde_json::{Value, json};
use std::path::Path;
use za_agent::{GrantMode, PolicyConfig, PolicySnapshot, RuleAction, RuleSource};

const LIMIT: usize = 100;

fn project_policy(
    project: &Path,
    set: &trust::TrustSet,
) -> Option<(PolicyConfig, Option<&'static str>)> {
    let source = trust::read_trusted(project, set, PROJECT_CONFIG).ok()?;
    let local = source
        .map(|s| config::parse_project_config(&s))
        .transpose()
        .ok()?
        .unwrap_or_default();
    let instructions = trust::project_instructions(project, set)
        .ok()?
        .map(|(name, _)| name);
    Some((local.policy, instructions))
}

// Only exact public tool names. A glob or private integration alias stays on the server.
fn subject(tool: &str) -> &'static str {
    match tool {
        "bash" => "bash",
        "read" => "read",
        "edit" => "edit",
        "write" => "write",
        "multi_edit" => "multi_edit",
        "glob" => "glob",
        "grep" => "grep",
        "memory" => "memory",
        "memory_search" => "memory_search",
        "memory_read" => "memory_read",
        "memory_log" => "memory_log",
        "memory_update_entry" => "memory_update_entry",
        "memory_code" => "memory_code",
        "web_search" => "web_search",
        "web_fetch" => "web_fetch",
        _ => "инструмент",
    }
}

fn describe(global: &PolicyConfig, local: Option<&PolicyConfig>) -> Option<Value> {
    let policy = PolicySnapshot::build(global, local).ok()?;
    let rw = global
        .grants
        .iter()
        .filter(|g| g.mode == GrantMode::Rw)
        .count();
    let rows = policy
        .rules
        .iter()
        .take(LIMIT)
        .map(|(origin, r)| {
            let action = match r.action {
                RuleAction::Deny => "Запрет",
                RuleAction::Ask => "Подтверждение",
                RuleAction::Allow if r.domain.is_some() => "Разрешение не действует",
                RuleAction::Allow => "Разрешение",
            };
            let fields = [
                r.tool.as_deref().map(subject),
                r.path.as_ref().map(|_| "путь"),
                r.command.as_ref().map(|_| "команда"),
                r.domain.as_ref().map(|_| "домен"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" + ");
            json!([
                if *origin == RuleSource::Global {
                    "Общее"
                } else {
                    "Проект"
                },
                action,
                fields
            ])
        })
        .collect::<Vec<_>>();
    Some(json!({
        "rows":rows, "count":policy.rules.len(), "trusted":local.is_some(),
        "ignored":policy.ignored.len(), "ignored_grants":local.map_or(0, |p| p.grants.len()),
        "ro":global.grants.len()-rw, "rw":rw,
        "plan_sync":policy.permits_plan_sync(),"code_sync":policy.permits_code_sync()
    }))
}

pub(super) async fn read(
    home: &Path,
    project: &Path,
    active: Option<&za_store::ProjectStore>,
) -> Option<Value> {
    let set = trusted_files(home, project, active).await.ok()?;
    let home = home.to_owned();
    let path = project.to_owned();
    tokio::task::spawn_blocking(move || {
        let global = base(&home)?.0;
        let (local, file) = if let Some(set) = set {
            let (policy, name) = project_policy(&path, &set)?;
            (Some(policy), name)
        } else {
            (None, None)
        };
        let mut view = describe(&global.policy, local.as_ref())?;
        view["file"] = json!(file);
        Some(view)
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_agent::Rule;

    #[test]
    fn policy_projects_limited_fields_and_enforces_trust_and_sync_rules() {
        let rule = Rule {
            action: RuleAction::Allow,
            tool: Some("private_alias".into()),
            path: Some("private_dir/**".into()),
            command: Some("private_cmd".into()),
            domain: Some("private.example.org".into()),
        };
        let global = PolicyConfig {
            rules: vec![rule.clone()],
            ..Default::default()
        };
        let mut local = global.clone();
        local.rules.push(Rule {
            action: RuleAction::Ask,
            tool: Some("memory_code".into()),
            path: None,
            command: None,
            domain: None,
        });
        let info = describe(&global, Some(&local)).unwrap();
        assert_eq!(info["count"], 2);
        assert_eq!(info["ignored"], 1);
        assert_eq!(info["rows"][0][1], "Разрешение не действует");
        assert_eq!(info["plan_sync"], true);
        assert_eq!(info["code_sync"], false);
        assert!(!info.to_string().contains("private"));
        let outside = describe(&global, None).unwrap();
        assert_eq!(outside["code_sync"], true);
        assert_eq!(outside["trusted"], false);
        assert_eq!(outside["count"], 1);
        local.rules = vec![
            Rule {
                action: RuleAction::Deny,
                ..rule
            };
            LIMIT + 4
        ];
        let bounded = describe(&global, Some(&local)).unwrap();
        assert_eq!(bounded["rows"].as_array().unwrap().len(), LIMIT);
        assert_eq!(bounded["count"], LIMIT + 5);
        assert!(!bounded.to_string().contains("private"));
    }
}
