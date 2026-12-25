//! Project wiki. Read the stored graph for the locally trusted solution only.
//! No session, model request, local source file or background synchronization.
use super::{Profile, trusted_solution};
use crate::memory::{ProjectAccess, project_access};
use crate::ui::settings::trusted_files;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use za_memory::{Ctx, SolutionState, ZamClient, transport::STATUS_LIMIT};
use za_secrets::SecretMasker;

const TRUST: &str = "Проверьте доверие к папке и привязку решения.";
const ACCESS: &str = "Проверьте подключение и доступ к решению в «Состоянии памяти».";
const MAP: &str = "Не удалось получить карту кода. Проверьте доступность карты на сервере.";
const EMPTY: &str =
    "В памяти ещё нет карты кода. Для её создания выберите «Обновить карту» с полным доступом.";

async fn binding(
    profile: &Profile,
    project: &Path,
    active: Option<&za_store::ProjectStore>,
) -> Result<(uuid::Uuid, String), &'static str> {
    let set = trusted_files(&profile.home, project, active)
        .await
        .ok()
        .flatten()
        .ok_or(TRUST)?;
    match project_access(project, &set) {
        Ok(ProjectAccess::Enabled) => trusted_solution(profile, project, &set).ok_or(TRUST),
        Ok(ProjectAccess::Disabled) => {
            Err("Память запрещена в .zero-agent/config.toml этого проекта.")
        }
        _ => Err(TRUST),
    }
}

pub(super) fn clean(raw: &str, mask: &SecretMasker, limit: usize) -> bool {
    !raw.trim().is_empty()
        && raw.len() <= limit
        && !raw.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && mask.mask(raw) == raw
}

fn relative(raw: &str, mask: &SecretMasker) -> bool {
    clean(raw, mask, 1024)
        && !raw.contains(['\\', ':'])
        && raw.split('/').all(|s| !matches!(s, "" | "." | ".."))
}

fn outline(map: &Value, mask: &SecretMasker) -> Result<Value, &'static str> {
    if map["format"] != "json" {
        return Err(MAP);
    }
    let mut files = Vec::new();
    let mut indices = BTreeMap::new();
    let mut symbols_left = 640;
    let label = |v: &Value, limit| {
        v.as_str()
            .filter(|s| clean(s, mask, limit))
            .map(str::to_owned)
    };
    for f in map["files"].as_array().ok_or(MAP)?.iter().take(40) {
        let Some(id) = f["id"].as_i64() else { continue };
        let Some(path) = f["path"].as_str().filter(|p| relative(p, mask)) else {
            continue;
        };
        if indices.insert(id, files.len()).is_some() {
            return Err(MAP);
        }
        let mut symbols = Vec::new();
        for sym in f["symbols"]
            .as_array()
            .ok_or(MAP)?
            .iter()
            .take(64.min(symbols_left))
        {
            let Some(name) = label(&sym["qual"], 320) else {
                continue;
            };
            symbols.push(json!({
                "name": name, "kind": label(&sym["kind"], 48), "line": sym["line"].as_u64(),
                "signature": label(&sym["sig"], 512)
            }));
        }
        symbols_left -= symbols.len();
        files.push(json!({"path":path, "lang":label(&f["lang"], 48), "symbols":symbols}));
    }
    let mut edges = Vec::new();
    for e in map["edges"].as_array().ok_or(MAP)?.iter().take(800) {
        let index = |v: &Value| indices.get(&v.as_i64()?);
        if let (Some(a), Some(b)) = (index(&e["src"]), index(&e["dst"]))
            && a != b
        {
            edges.push([*a, *b]);
        }
    }
    Ok(json!({"files":files, "edges":edges}))
}

pub(super) async fn read(
    profile: &Profile,
    project: &Path,
    area: Option<&str>,
    active: Option<&za_store::ProjectStore>,
) -> Result<Value, &'static str> {
    let initial = binding(profile, project, active).await?;
    let solution = initial.0.to_string();
    let cfg = profile
        .state()
        .cfg
        .clone()
        .filter(|c| c.enabled)
        .ok_or(ACCESS)?;
    let token = profile.token().ok_or(ACCESS)?;
    let mask = za_memory::process_mask(Some(&token)).current();
    let mut path = "/api/v1/code/map?format=json&files=40&budget_tokens=12000".to_owned();
    if let Some(area) = area {
        if !relative(area, &mask) {
            return Err("Укажите путь папки от корня проекта через /.");
        }
        url::form_urlencoded::Serializer::for_suffix(&mut path, "/api/v1/code/map?".len())
            .append_pair("area", area)
            .finish();
    }
    let client = ZamClient::new(&cfg, Some(token)).map_err(|_| ACCESS)?;
    if !matches!(
        za_memory::discovery::check_solution(&client, Some(&solution)).await,
        SolutionState::Bound { .. }
    ) {
        return Err(ACCESS);
    }
    let cx = Ctx {
        solution: Some(&solution),
        ..Ctx::default()
    };
    let status = client
        .get_json("/api/v1/code/status", &cx, STATUS_LIMIT)
        .await
        .map_err(|_| MAP)?;
    if !status["solution"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(&solution))
    {
        return Err(ACCESS);
    }
    let total = status["files"].as_u64().ok_or(MAP)?;
    if status["exists"] != true || total == 0 {
        return Err(EMPTY);
    }
    let map = client
        .get_json(&path, &cx, STATUS_LIMIT)
        .await
        .map_err(|_| MAP)?;
    if binding(profile, project, active).await? != initial {
        return Err(TRUST);
    }
    let mut view = outline(&map, &mask)?;
    view["name"] = json!(initial.1);
    view["total"] = json!(total);
    view["symbols"] = json!(status["symbols"].as_u64());
    view["age"] = json!(status["age_s"].as_u64());
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_display_fields_and_edges_between_visible_files() {
        let token = za_memory::Token::new(["zam", "private_value_in_fixture"].join("_"));
        let mask = za_memory::process_mask(Some(&token)).current();
        let hidden = ["zam", "private_value_in_fixture"].join("_");
        let map = json!({"format":"json","files":[
            {"id":5,"path":"src/one.rs","symbols":[{"qual":"run","sig":hidden,"line":9}]},
            {"id":2,"path":"../outside","symbols":[]},
            {"id":3,"path":"lib/two.rs","symbols":[{"qual":hidden}]}
        ],"edges":[{"src":5,"dst":3},{"src":2,"dst":5}],"header":hidden});
        let view = outline(&map, &mask).unwrap();
        assert_eq!(view["edges"], json!([[0, 1]]));
        assert_eq!(view["files"][0]["symbols"][0]["name"], "run");
        assert_eq!(view["files"][1]["symbols"], json!([]));
        assert!(!view.to_string().contains(&hidden));
        for raw in [
            "/tmp",
            "a\\b",
            "a//b",
            "x/./b",
            "C:/dir",
            "aa\u{202e}bb",
            "x\nb",
        ] {
            assert!(!relative(raw, &mask));
        }
        assert!(relative("каталог/узел & тест", &mask));
        assert!(outline(&json!({"format":"md","text":"html"}), &mask).is_err());
    }
}
