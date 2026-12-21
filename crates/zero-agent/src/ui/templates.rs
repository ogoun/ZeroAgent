//! User-saved prompts are scoped to one project and never enter a model request here.
use super::{Code, Shared, check, profile::TEMPLATES};
use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

type Prompts = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        id: u64,
    },
    Save {
        id: u64,
        rev: String,
        name: String,
        text: String,
    },
    Remove {
        id: u64,
        rev: String,
        name: String,
    },
}

fn valid(name: &str, body: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 64
        && !name.chars().any(char::is_control)
        && !body.trim().is_empty()
        && body.len() <= 4096
        && !body.trim_start().starts_with(['/', '@'])
        && !body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

fn revision(content: Option<&[u8]>) -> String {
    blake3::hash(content.unwrap_or_default())
        .to_hex()
        .to_string()
}

fn apply(dir: &Path, request: Request) -> Result<String, Code> {
    let old = TEMPLATES.read(dir).map_err(|_| Code::CONFLICT)?;
    let mut items: Prompts = match &old {
        None => Prompts::new(),
        Some(bytes) => serde_json::from_slice(bytes).map_err(|_| Code::CONFLICT)?,
    };
    if items.len() > 16 || items.iter().any(|(name, body)| !valid(name, body)) {
        return Err(Code::CONFLICT);
    }
    let mut rev = revision(old.as_deref());
    let write = match request {
        Request::List { .. } => false,
        Request::Save {
            rev: expected,
            name,
            text,
            ..
        } => {
            if rev != expected {
                return Err(Code::CONFLICT);
            }
            if !valid(&name, &text) {
                return Err(Code::BAD_REQUEST);
            }
            items.insert(name, text);
            true
        }
        Request::Remove {
            rev: expected,
            name,
            ..
        } => {
            if rev != expected || items.remove(&name).is_none() {
                return Err(Code::CONFLICT);
            }
            true
        }
    };
    if write {
        let data = serde_json::to_vec(&items).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        if items.len() > 16 || data.len() > 32768 {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
        let bytes = (!items.is_empty()).then_some(data.as_slice());
        TEMPLATES
            .replace(dir, old.as_deref(), bytes)
            .map_err(|_| Code::CONFLICT)?;
        rev = revision(bytes);
    }
    Ok(serde_json::json!({"rev":rev, "items":items}).to_string())
}

pub(super) async fn show(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let request = serde_json::from_str::<Request>(&input).map_err(|_| Code::BAD_REQUEST)?;
    let id = match &request {
        Request::List { id } | Request::Save { id, .. } | Request::Remove { id, .. } => *id,
    };
    let (home, project) = app.session.current_project(id).ok_or(Code::CONFLICT)?;
    let result = tokio::task::spawn_blocking(move || {
        let dir = crate::home::journal_dir(&home, &project).map_err(|_| Code::CONFLICT)?;
        app.session.current_project(id).ok_or(Code::CONFLICT)?;
        apply(&dir, request)
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)??;
    Ok(([(header::CONTENT_TYPE, "application/json")], result).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_prompts_are_saved() {
        assert!(valid("Итог", "Сравни {{ветка}}.\nДай таблицу."));
        for body in ["\t", " /exit", "\n@file", "x\0y", &"ю".repeat(2049)] {
            assert!(!valid("Итог", body));
        }
        assert!(!valid("\n", "текст"));
        assert!(!valid(&"я".repeat(65), "текст"));
    }

    #[test]
    fn stale_editor_cannot_replace_or_delete_a_newer_prompt() {
        let tmp = std::env::temp_dir().join(super::super::token().unwrap());
        let dir = tmp.as_path();
        let save = |i, rev| {
            apply(
                dir,
                Request::Save {
                    id: 1,
                    rev,
                    name: format!("Задача {i}"),
                    text: "Проверь код".into(),
                },
            )
        };
        let mut rev = revision(None);
        for i in 0..16 {
            let response = save(i, rev).unwrap();
            rev = serde_json::from_str::<serde_json::Value>(&response).unwrap()["rev"]
                .as_str()
                .unwrap()
                .to_string();
        }
        assert_eq!(save(16, rev.clone()), Err(Code::PAYLOAD_TOO_LARGE));
        assert_eq!(save(0, revision(None)), Err(Code::CONFLICT));
        let remove = |rev| {
            apply(
                dir,
                Request::Remove {
                    id: 1,
                    rev,
                    name: "Задача 0".into(),
                },
            )
        };
        assert_eq!(remove(revision(None)), Err(Code::CONFLICT));
        assert!(remove(rev).is_ok());
        std::fs::write(dir.join("ui-templates.json"), b"broken").unwrap();
        assert_eq!(save(0, revision(Some(b"broken"))), Err(Code::CONFLICT));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
