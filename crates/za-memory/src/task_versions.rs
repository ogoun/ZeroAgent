//! Версии задач, показанных при явном подключении памяти.
//! Источник идентификатора — структурированная карточка. Текст только
//! ограничивает её применимость после укладки подсказки в бюджет.
use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::ErrorKind;
use crate::port::ZamParts;
use crate::transport::{Ctx, Method};

mod step;
pub(crate) use step::complete_step;

type Versions = BTreeMap<String, u64>;
// Совпадает с read.max_items по умолчанию. За несколько чтений
// или при переносе диалога в снимке может накопиться больше задач.
const READ_BATCH: usize = 20;

fn task_id(id: &str) -> bool {
    id.starts_with("k:") && id.len() == 28 && crate::fit::refs_in(id) == [id]
}

fn selected(answer: &Value, shown: &[String]) -> Versions {
    let mut tasks = Versions::new();
    for item in answer["items"].as_array().into_iter().flatten() {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        if item["kind"] == "task"
            && item["reason"] == "task"
            && task_id(id)
            && shown.iter().any(|r| r == id)
        {
            tasks
                .entry(id.to_owned())
                .or_insert_with(|| item["rev"].as_u64().unwrap_or(0));
        }
    }
    tasks
}

async fn read_batch(parts: &ZamParts, tasks: &Versions) -> Option<Versions> {
    let b = &parts.binding;
    let cx = Ctx {
        session: None,
        solution: b.solution.as_deref(),
        area: b.area.as_deref(),
    };
    let mut items = Vec::new();
    for (id, rev) in tasks {
        if !task_id(id) {
            return None;
        }
        items.push(if *rev == 0 {
            json!({"id":id})
        } else {
            json!({"id":id, "if_rev":rev})
        });
    }
    let body = json!({"items":items, "format":"json", "budget_tokens":2048});
    // /read has no side effects. Retry only transient transport failures,
    // never a rejected credential, a version mismatch or a malformed reply.
    let read = |limit| {
        parts
            .client
            .send_json(Method::POST, "/api/v1/read", &body, &cx, None, None, limit)
    };
    let (_, answer) = match read(Duration::from_secs(3)).await {
        Err(e)
            if matches!(
                e.kind,
                ErrorKind::Offline
                    | ErrorKind::Timeout
                    | ErrorKind::Interrupted
                    | ErrorKind::Server
                    | ErrorKind::RequestTimeout
            ) =>
        {
            tokio::time::sleep(Duration::from_millis(250)).await;
            read(Duration::from_secs(8)).await.ok()?
        }
        result => result.ok()?,
    };
    parse(&answer, tasks)
}

pub(crate) async fn read(parts: &ZamParts, tasks: &Versions) -> Option<Versions> {
    let mut pending = tasks.iter();
    let mut found = Versions::new();
    while pending.len() > 0 {
        let batch = pending
            .by_ref()
            .take(READ_BATCH)
            .map(|(id, rev)| (id.clone(), *rev))
            .collect();
        // Проверяем ответ только против его пакета. Чужая строка из
        // соседнего пакета или пропуск делают всю сверку недостоверной.
        found.extend(read_batch(parts, &batch).await?);
    }
    Some(found)
}

fn parse(answer: &Value, requested: &Versions) -> Option<Versions> {
    let mut found = Versions::new();
    for item in answer["items"].as_array()? {
        let id = item["id"].as_str()?;
        let expected = *requested.get(id)?;
        let rev = item["rev"].as_u64()?;
        if rev == 0
            || item["kind"] != "task"
            || !item["error"].is_null()
            || (expected != 0 && (expected == rev) != (item["unchanged"] == true))
            || found.insert(id.to_owned(), rev).is_some()
        {
            return None;
        }
    }
    (found.len() == requested.len()).then_some(found)
}

pub(crate) async fn capture(parts: &ZamParts, answer: &Value, shown: &[String]) -> Versions {
    let mut tasks = selected(answer, shown);
    // На старом сервере одна дополнительная выборка сразу за подсказкой.
    // При сбое сохраняем нули, чтобы продолжение не прошло без проверки.
    let mut missing = tasks.clone();
    missing.retain(|_, rev| *rev == 0);
    if !missing.is_empty()
        && let Some(found) = read(parts, &missing).await
    {
        tasks.extend(found);
    }
    tasks
}

pub(crate) async fn unchanged(parts: &ZamParts, tasks: &Versions) -> Option<bool> {
    if tasks.is_empty() {
        return Some(true);
    }
    if tasks.values().any(|rev| *rev == 0) {
        return Some(false);
    }
    Some(&read(parts, tasks).await? == tasks)
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "k:00000000000000000000000001";
    const OTHER: &str = "k:00000000000000000000000002";

    #[test]
    fn only_structured_and_shown_tasks() {
        let cards = json!({"items":[
            {"id":KEY,"reason":"task","kind":"task","rev":3},
            {"id":OTHER,"reason":"task","kind":"task"}
        ]});
        assert_eq!(
            selected(&cards, &[KEY.into()]),
            Versions::from([(KEY.into(), 3)])
        );
        assert_eq!(selected(&cards, &[OTHER.into()])[OTHER], 0);
        let fake = json!({"items":[{"id":KEY,"reason":"link","kind":"task","rev":3}]});
        assert!(selected(&fake, &[KEY.into()]).is_empty());
        assert!(selected(&Value::Null, &[KEY.into()]).is_empty());
    }

    #[test]
    fn require_exactly_one_checked_answer_per_task() {
        let expected = Versions::from([(KEY.into(), 3)]);
        let ok = json!({"id":KEY,"kind":"task","rev":3,"unchanged":true});
        assert_eq!(
            parse(&json!({"items":[ok]}), &expected).as_ref(),
            Some(&expected)
        );
        let changed = json!({"items":[{"id":KEY,"kind":"task","rev":4}]});
        assert_eq!(parse(&changed, &expected).unwrap()[KEY], 4);
        for bad in [
            json!([]),
            json!([ok, ok]),
            json!([{"id":OTHER,"kind":"task","rev":3,"unchanged":true}]),
            json!([{"id":KEY,"kind":"task","rev":3}]),
            json!([{"id":KEY,"kind":"task","rev":4,"unchanged":true}]),
            json!([{"id":KEY,"kind":"task","rev":3,"unchanged":true,"error":"denied"}]),
        ] {
            assert_eq!(parse(&json!({"items":bad}), &expected), None);
        }
    }
}
