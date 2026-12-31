//! Read-only inventory. File labels can only come from the compiled bundle.
//! Never start an MCP process. Only a separate, explicit diff can return lines.
mod diff;
use super::{Profile, base, trusted_files};
use crate::{skills, trust::TrustSet};
pub(super) use diff::diff;
use serde_json::{Value, json};
use std::path::Path;
use za_skills::{TreeListing, managed};

const PAGE: usize = 32;

fn changes(tree: &TreeListing, name: &str, project: Option<&Path>) -> Option<Value> {
    let prefix = format!("{name}/");
    let mut actual = tree
        .files
        .iter()
        .filter_map(|(path, hash)| Some((path.strip_prefix(&prefix)?, hash)))
        .collect::<std::collections::BTreeMap<_, _>>();
    if actual.is_empty() {
        return None;
    }
    let pack = managed::package(name)?;
    let (mut missing, mut changed, mut unchecked) = (0, 0, 0);
    let mut files = Vec::new();
    let mut available = Vec::new();
    for (&path, data) in &pack.files {
        let state = match actual.remove(path) {
            None => {
                missing += 1;
                "отсутствует"
            }
            Some(hash) if hash == blake3::hash(data).to_hex().as_str() => "совпадает",
            Some(hash) if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => {
                changed += 1;
                available.push(files.len());
                "изменён"
            }
            Some(hash) => {
                unchecked += 1;
                if hash.starts_with(za_skills::TOO_LARGE_PREFIX) {
                    "превышен размер"
                } else {
                    "не проверен"
                }
            }
        };
        files.push(format!("{path} · {state}"));
    }
    let mut summary = if actual.is_empty() && changed == 0 && missing == 0 && unchecked == 0 {
        "Совпадает с поставкой".to_owned()
    } else {
        format!(
            "Изменено {changed} · отсутствует {missing} · добавлено {}",
            actual.len()
        )
    };
    if unchecked > 0 {
        summary.push_str(&format!(" · не проверено {unchecked}"));
    }
    let update = changed > 0
        && unchecked == 0
        && actual.is_empty()
        && project.is_some_and(|root| {
            managed::update_candidate(&root.join(&tree.rel).join(name), &pack).is_some()
        });
    Some(json!([
        name,
        "Сравнение папки",
        summary,
        false,
        files,
        available,
        update
    ]))
}

fn comparisons(project: &Path, set: &TrustSet) -> Option<Vec<Value>> {
    let (skills, omitted) = skills::project_skills(project, set).ok()?;
    let mut rows = vec![];
    if !omitted.is_empty() {
        rows.push(json!([
            "Проверка пакетов",
            "Есть пропуски",
            "Проверьте доверие и ссылки"
        ]));
    }
    if let Some(tree) = skills
        .as_ref()
        .and_then(|p| p.trees.iter().find(|t| t.rel == ".zero-agent/skills"))
    {
        for name in managed::NAMES {
            if let Some(diff) = changes(tree, name, Some(project)) {
                rows.push(diff);
            }
        }
    }
    Some(rows)
}

pub(super) async fn read(
    home: &Path,
    project: &Path,
    prefs: &Profile,
    token: Option<za_memory::Token>,
    page: u16,
    filter: &str,
    active: Option<&za_store::ProjectStore>,
) -> Option<Value> {
    let (mut cfg, _, _) = base(home)?;
    prefs.apply(&mut cfg).ok()?;
    let set = trusted_files(home, project, active).await.ok()?;
    let mut items = vec![];
    let mask = za_memory::process_mask(token.as_ref()).current();
    let safe = |name: &str| {
        if name.to_ascii_lowercase().contains("zam_") {
            "Имя скрыто".to_owned()
        } else {
            mask.mask(name).to_string()
        }
    };
    if let Some(trust) = set.clone() {
        let path = project.to_owned();
        items.extend(
            tokio::task::spawn_blocking(move || comparisons(&path, &trust))
                .await
                .ok()??,
        );
        let bindings: Vec<_> = cfg.mcp.iter().filter(|b| b.project == project).collect();
        items.push(json!([
            "MCP проекта",
            bindings.len(),
            "В основной задаче с правом команд. Каждый вызов требует подтверждения."
        ]));
        for b in bindings {
            items.push(json!([
                safe(&format!("mcp_{}", b.alias)),
                "MCP",
                format!("До {} байт аргументов · [y/N]", b.max_argument_bytes)
            ]));
        }
    } else {
        items.push(json!([
            "Проект",
            "Нужно доверие",
            "Пакеты и операции MCP проекта скрыты"
        ]));
    }
    if cfg.skills.enabled {
        let cat = skills::catalog(home, &cfg.skills, set.as_ref().map(|t| (project, t)))
            .await
            .ok()?;
        items.push(json!([
            "Навыки",
            cat.skills.len(),
            format!(
                "Пропущено {}. Навык не выдаёт разрешений.",
                cat.skipped.len()
            )
        ]));
        for skill in cat.skills {
            let from = match skill.source {
                za_protocol::skill_source::PROJECT => "Проект",
                za_protocol::skill_source::BUNDLED => "Встроенный",
                za_protocol::skill_source::USER => "Пользователь",
                za_protocol::skill_source::EXTRA => "Дополнительный",
                _ => "Другой",
            };
            let name = safe(&skill.name);
            let selectable = name == skill.name && za_skills::valid_name(&name);
            items.push(json!([
                name,
                from,
                format!(
                    "Ресурсов {} · подсказок о правах {}",
                    skill.files.len(),
                    skill.allowed_tools.len()
                ),
                selectable
            ]));
        }
    } else {
        items.push(json!(["Навыки", "Выключены", "Настройки → Навыки и MCP"]));
    }
    if trusted_files(home, project, active).await.ok()? != set {
        return None;
    }
    // Match only visible text. Filtering instructions or paths here would
    // reveal their contents through the presence of a result.
    let query = filter.trim().to_lowercase();
    if !query.is_empty() {
        items.retain(|row| {
            (0..3).any(|i| {
                row[i]
                    .as_str()
                    .is_some_and(|s| s.to_lowercase().contains(&query))
            })
        });
    }
    let start = usize::from(page) * PAGE;
    let more = items.len() > start + PAGE;
    Some(json!({"items":items.get(start..items.len().min(start+PAGE))?,"more":more}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_only_labels_files_from_the_embedded_package() {
        let name = "docs-office";
        let mut tree = TreeListing::default();
        assert!(changes(&tree, name, None).is_none());
        for (file, bytes) in managed::package(name).unwrap().files {
            tree.files.insert(
                format!("{name}/{file}"),
                blake3::hash(&bytes).to_hex().to_string(),
            );
        }
        assert_eq!(
            changes(&tree, name, None).unwrap()[2],
            "Совпадает с поставкой"
        );
        tree.files.remove("docs-office/scripts/office.py");
        for (file, value) in [
            ("SKILL.md", "link:private"),
            ("skills.lock", "too-large:12345678"),
            ("private-name", "private-value"),
        ] {
            tree.files
                .insert(format!("{name}/{file}"), value.to_string());
        }
        let item = changes(&tree, name, None).unwrap();
        assert_eq!(
            item[2],
            "Изменено 0 · отсутствует 1 · добавлено 1 · не проверено 2"
        );
        let diff = item[4].to_string();
        assert!(!item.to_string().contains("private"));
        assert!(!diff.contains("12345678"));
        assert!(diff.contains("SKILL.md · не проверен"));
        assert!(diff.contains("skills.lock · превышен размер"));
        assert!(diff.contains("scripts/office.py · отсутствует"));
    }
}
