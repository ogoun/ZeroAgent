//! Related records in the local file viewer. No model context, memory session
//! or transmission of the file path. Resolve the ID from the index on every read.
use super::{Profile, trusted_solution, wiki::clean};
use crate::{
    memory::{MemoryMode, ProjectAccess, project_access},
    trust::TrustSet,
};
use serde_json::{Value, json};
use std::path::Path;
use za_memory::{
    Ctx, SolutionState, ZamClient,
    transport::{Method, STATUS_LIMIT},
};
use za_secrets::SecretMasker;

const ACCESS: &str = "Проверьте подключение памяти и доступ к решению в настройках.";
const STALE: &str = "Ссылка изменилась или запись недоступна. Откройте список заново.";
const INDEX: &str = "Не удалось загрузить список связанных записей.";

fn cards(index: &Value, path: &str, mask: &SecretMasker) -> Result<Vec<Value>, &'static str> {
    let mut list = Vec::new();
    let mut matches = index["refs"]
        .as_array()
        .ok_or(INDEX)?
        .iter()
        .filter(|row| row["path"] == path);
    let Some(row) = matches.next() else {
        return Ok(list);
    };
    if matches.next().is_some() {
        return Err(INDEX);
    }
    for item in row["items"].as_array().ok_or(INDEX)?.iter().take(5) {
        let Some(id) = item["id"].as_str().filter(|id| {
            // Only explicit note and agent-visible journal references. No
            // vault, human reports or untyped entries.
            id.as_bytes()
                .first()
                .is_some_and(|c| b"nicrtkqw".contains(c))
                && za_memory::fit::refs_in(id) == [*id]
                && clean(id, mask, 28)
        }) else {
            continue;
        };
        let Some(title) = item["title"].as_str().filter(|s| clean(s, mask, 512)) else {
            continue;
        };
        let symbol = item["symbol"].as_str().filter(|s| clean(s, mask, 512));
        let state = match item["state"].as_str() {
            Some("ok") => "ok",
            Some("stale") => "stale",
            _ => "unknown",
        };
        list.push(json!({"id":id,"title":title,"symbol":symbol,"state":state}));
    }
    Ok(list)
}

fn body(data: &Value, id: &str, mask: &SecretMasker) -> Result<Value, &'static str> {
    let [item] = data["items"].as_array().ok_or(STALE)?.as_slice() else {
        return Err(STALE);
    };
    if item["id"] != id || item.get("error").is_some() {
        return Err(STALE);
    }
    let rev = item["rev"].as_u64().filter(|n| *n > 0).ok_or(STALE)?;
    let raw = item["text"]
        .as_str()
        .filter(|s| s.len() <= 65536)
        .ok_or(STALE)?;
    Ok(json!({"text":mask.mask(raw),"rev":rev,"truncated":item["truncated"]==true}))
}

pub(in crate::ui) async fn file_references(
    profile: &Profile,
    project: &Path,
    trust: &TrustSet,
    mode: MemoryMode,
    path: &str,
    reference: Option<&str>,
) -> Result<Value, &'static str> {
    if !matches!(mode, MemoryMode::Read | MemoryMode::Full) {
        return Err("В настройках памяти выберите «Только чтение» или «Полный доступ».");
    }
    let _guard = profile
        .probe
        .try_lock()
        .map_err(|_| "Память занята. Попробуйте ещё раз.")?;
    if !matches!(project_access(project, trust), Ok(ProjectAccess::Enabled)) {
        return Err("Проверьте разрешение на использование памяти в этом проекте.");
    }
    let (binding, _) = trusted_solution(profile, project, trust)
        .ok_or("Сначала свяжите проект с решением в настройках памяти.")?;
    let solution = binding.to_string();
    let cfg = profile
        .state()
        .cfg
        .clone()
        .filter(|c| c.enabled)
        .ok_or(ACCESS)?;
    let token = profile.token().ok_or(ACCESS)?;
    let mask = za_memory::process_mask(Some(&token)).current();
    if !clean(path, &mask, 4096) {
        return Err(INDEX);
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
    let index = client
        .get_json(
            &format!("/api/v1/file-refs?solution={solution}"),
            &cx,
            STATUS_LIMIT,
        )
        .await
        .map_err(|_| INDEX)?;
    let list = cards(&index, path, &mask)?;
    let Some(id) = reference else {
        return Ok(json!({"rows":list}));
    };
    if !list.iter().any(|row| row["id"] == id) {
        return Err(STALE);
    }
    let request =
        json!({"items":[{"id":id,"max_tokens":4096}],"format":"json","budget_tokens":4096});
    let (_, response) = client
        .send_json(
            Method::POST,
            "/api/v1/read",
            &request,
            &cx,
            None,
            None,
            STATUS_LIMIT,
        )
        .await
        .map_err(|_| STALE)?;
    body(&response, id, &mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "n:01M7G9JPKZE8QT4Q88V1KS937R";

    #[test]
    fn restrict_cards_to_exact_path_and_known_ids() {
        let hidden = ["zam", "hidden_fixture_321654987"].join("_");
        let token = za_memory::Token::new(hidden.clone());
        let mask = za_memory::process_mask(Some(&token)).current();
        let data = json!({"refs":[
        {"path":"lib/mod.rs","items":[{"id":ID,"title":"other folder"}]},
        {"path":"mod.rs","items":[
            {"id":ID,"title":"Title","state":"stale","symbol":"build","body":hidden},
                {"id":ID.replace("n:","v:"),"title":"private"},
                {"id":ID.replace("n:","p:"),"title":"report"},
                {"id":ID.replace("n:","e:"),"title":"generic"},
            {"id":ID,"title":hidden},
            {"id":format!("{ID}/extra"),"title":"extra"}
        ]}]});
        assert_eq!(
            cards(&data, "mod.rs", &mask).unwrap(),
            vec![json!({"id":ID,"title":"Title","state":"stale","symbol":"build"})]
        );
        assert!(cards(&data, "MOD.rs", &mask).unwrap().is_empty());
        assert!(cards(&json!({}), "mod.rs", &mask).is_err());
    }

    #[test]
    fn read_requires_one_matching_id_with_revision_and_masks_secrets() {
        let hidden = ["zam", "long_private_fixture_671298"].join("_");
        let token = za_memory::Token::new(hidden.clone());
        let mask = za_memory::process_mask(Some(&token)).current();
        let row = json!({"id":ID,"text":format!("Test {hidden}"),"rev":2,"truncated":true,"other":"secret"});
        let data = json!({"items":[row]});
        let answer = body(&data, ID, &mask).unwrap();
        assert_eq!(answer["rev"], 2);
        assert_eq!(answer["truncated"], true);
        assert!(!answer.to_string().contains(&hidden));
        assert!(answer.get("other").is_none());
        assert!(body(&data, "different", &mask).is_err());
        assert!(body(&json!({"items":[row,row]}), ID, &mask).is_err());
    }
}
