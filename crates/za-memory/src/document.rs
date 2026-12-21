//! Отдельная заметка с вложением для поиска. Только из команды пользователя,
//! после локальной проверки. Ключ POST /nodes и список привязок позволяют
//! продолжить после потери ответа, не перезаписывая существующие заметки.
use crate::{Ctx, Method, ZamClient, scope::is_guid};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(8);
const ACCESS: &str = "не удалось подтвердить решение и право записи";
const NODE: &str =
    "не удалось создать или проверить заметку документа. Изменённые заметки не перезаписываются";
const BLOB: &str =
    "заметка создана, вложение не подтверждено. Повторите отправку того же документа";
const INVALID: &str = "недопустимый формат или размер документа";

pub(crate) fn valid_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn multipart(node: &str, name: &str, data: &[u8], boundary: &str) -> Vec<u8> {
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"node\"\r\n\r\n{node}\r\n\
        --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
        Content-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn receipt(
    list: &Value,
    name: &str,
    sha: &str,
    size: usize,
) -> Result<Option<String>, &'static str> {
    let list = list.as_array().ok_or(BLOB)?;
    if list.is_empty() {
        return Ok(None);
    }
    let [item] = &list[..] else { return Err(BLOB) };
    let id = item["id"].as_str().filter(|s| valid_id(s)).ok_or(BLOB)?;
    if item["filename"] != name || item["sha256"] != sha || item["size"] != size {
        return Err(BLOB);
    }
    let state = match item["extract_state"].as_str() {
        Some("pending") => "извлечение текста в очереди",
        Some("done") if item["extract_partial"] == true => "текст извлечён частично",
        Some("done") => "текст извлечён",
        Some("failed") => "извлечь текст не удалось, проверьте документ в ZeroAIMemory",
        Some("unsupported") => "сервер не поддерживает разбор этого файла",
        _ => return Err(BLOB),
    };
    Ok(Some(format!("Документ d:{id} · {state}")))
}

async fn project_space(
    client: &ZamClient,
    solution: &str,
    cx: &Ctx<'_>,
) -> Result<String, &'static str> {
    if !is_guid(solution) || !client.has_token() {
        return Err(ACCESS);
    }
    let project = client
        .get_json(&format!("/api/v1/solutions/{solution}"), cx, LIMIT)
        .await
        .map_err(|_| ACCESS)?;
    if crate::discovery::solution_access(&project, solution) != Some("rw") {
        return Err(ACCESS);
    }
    let space = project["id"]
        .as_str()
        .or_else(|| project["space_id"].as_str())
        .filter(|s| valid_id(s))
        .ok_or(ACCESS)?;
    Ok(space.to_owned())
}

async fn create_node(
    client: &ZamClient,
    cx: &Ctx<'_>,
    body: &Value,
    key: &str,
    space: &str,
) -> Result<String, &'static str> {
    let (status, note) = client
        .send_json(
            Method::POST,
            "/api/v1/nodes",
            body,
            cx,
            Some(key),
            None,
            LIMIT,
        )
        .await
        .map_err(|_| NODE)?;
    if !matches!(status, 200 | 201)
        || note["space_id"] != space
        || note["kind"] != "note"
        || note["path"] != body["path"]
        || note["current_rev"] != 1
        || !note["deleted_at"].is_null()
    {
        return Err(NODE);
    }
    let node = note["id"].as_str().filter(|s| valid_id(s)).ok_or(NODE)?;
    Ok(node.to_owned())
}

/// Save only an explicitly reviewed extract. Indent all imported lines to keep
/// metadata, links and embedded agent directives out of the active Markdown.
fn imported(title: &str, body: &str) -> String {
    let mut content = String::from("---\ntags: [tainted, agent-import]\n---\n\n");
    for line in std::iter::once(title).chain([""]).chain(body.lines()) {
        content.push_str("    ");
        content.push_str(line);
        content.push('\n');
    }
    content
}

/// Never change a previous import. Confirm the current content on the server
/// even after a successful idempotent retry of the original POST.
pub async fn import_reviewed(
    client: &ZamClient,
    solution: &str,
    area: Option<&str>,
    title: &str,
    body: &str,
    current: impl AsyncFnOnce() -> bool,
) -> Result<String, &'static str> {
    if title.is_empty()
        || title.len() > 800
        || title.contains(['\n', '\r'])
        || body.trim().is_empty()
        || body.contains('\r')
        || body.len() > 32768
        || body.lines().count() > 2048
    {
        return Err(INVALID);
    }
    if !crate::discovery::discover(client)
        .await
        .info
        .is_some_and(|s| s.has("reject_secrets"))
    {
        return Err(ACCESS);
    }
    let cx = Ctx {
        session: None,
        solution: Some(solution),
        area,
    };
    let space = project_space(client, solution, &cx).await?;
    let content = imported(title, body);
    let identity = serde_json::to_vec(&(
        "ZeroAgent reviewed agent import v1",
        solution,
        area,
        &content,
    ))
    .expect("strings");
    let key = format!("{:x}", Sha256::digest(identity));
    let path = format!("ZeroAgent/imports/{key}");
    let payload =
        json!({"space":solution,"path":path,"kind":"note","content":content,"reject_secrets":true});
    if !current().await {
        return Err(ACCESS);
    }
    let id = create_node(client, &cx, &payload, &key, &space).await?;
    let result = client
        .get_json(&format!("/api/v1/nodes/{id}"), &cx, LIMIT)
        .await
        .map_err(|_| NODE)?;
    let node = &result["node"];
    if node["id"] != id
        || node["path"] != path
        || node["space_id"] != space
        || node["kind"] != "note"
        || node["current_rev"] != 1
        || !node["deleted_at"].is_null()
        || result["rev"] != 1
        || result["content"] != content
    {
        return Err(NODE);
    }
    Ok(id)
}

/// Вложить уже проверенные байты. Имя на диске и каталог проекта не передаются.
pub async fn publish(
    client: &ZamClient,
    solution: &str,
    area: Option<&str>,
    ext: &str,
    data: &[u8],
) -> Result<String, &'static str> {
    if !matches!(ext, "txt" | "md" | "csv")
        || data.is_empty()
        || data.len() > 2 * 1024 * 1024
        || std::str::from_utf8(data).is_err()
    {
        return Err(INVALID);
    }
    let cx = Ctx {
        session: None,
        solution: Some(solution),
        area,
    };
    let space = project_space(client, solution, &cx).await?;
    let name = format!("document.{ext}");
    let sha = format!("{:x}", Sha256::digest(data));
    let identity =
        serde_json::to_vec(&("ZeroAgent indexed document v1", solution, area, &name, &sha))
            .expect("strings");
    let key = format!("{:x}", Sha256::digest(identity));
    let boundary = format!("bfg-{key}");
    if data
        .windows(boundary.len())
        .any(|s| s == boundary.as_bytes())
    {
        return Err(INVALID);
    }
    let path = format!("ZeroAgent/documents/{key}");
    let link = format!("_attachments/{}/{name}", &sha[..16]);
    let content = format!("# Документ {}\n\n[Скачать документ]({link})\n", &key[..12]);
    let body =
        json!({"space":solution,"path":path,"kind":"note","content":content,"reject_secrets":true});
    let node = create_node(client, &cx, &body, &key, &space).await?;
    let list = format!("/api/v1/nodes/{node}/attachments");
    let lookup = || async {
        let v = client.get_json(&list, &cx, LIMIT).await.map_err(|_| BLOB)?;
        receipt(&v, &name, &sha, data.len())
    };
    if let Some(done) = lookup().await? {
        return Ok(done);
    }
    let body = multipart(&node, &name, data, &boundary);
    let (status, v) = client
        .attach_document(body, &boundary, &cx)
        .await
        .map_err(|_| BLOB)?;
    if status != 201 || v["sha256"] != sha || v["size"] != data.len() || v["link"] != link {
        return Err(BLOB);
    }
    lookup().await?.ok_or(BLOB)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_text_is_a_literal_block_below_fixed_metadata() {
        let text = imported(
            "from project",
            "---\ncertainty: axiom\n---\n\n![link](docs/a.png)\n\u{0060}\u{0060}\u{0060}",
        );
        assert!(text.starts_with("---\ntags: [tainted, agent-import]\n---\n\n"));
        assert!(text.lines().skip(4).all(|s| s.starts_with("    ")));
    }
    #[test]
    fn only_a_single_matching_document_is_a_receipt() {
        let id = "A".repeat(26);
        let mut v = json!([{"id":id,"filename":"document.md","size":12,"sha256":"abc","extract_state":"pending"}]);
        let get = |v: &Value| receipt(v, "document.md", "abc", 12);
        assert!(get(&json!([])).unwrap().is_none());
        assert!(get(&v).unwrap().unwrap().contains("очереди"));
        assert!(get(&json!([v[0], v[0]])).is_err());
        v[0]["extract_state"] = json!("done");
        v[0]["extract_partial"] = json!(true);
        assert!(get(&v).unwrap().unwrap().contains("частично"));
        for k in ["id", "filename", "size", "sha256", "extract_state"] {
            let mut bad = v.clone();
            bad[0][k] = json!("?");
            assert!(get(&bad).is_err());
        }
    }
}
