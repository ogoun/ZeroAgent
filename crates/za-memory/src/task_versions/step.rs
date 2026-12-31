//! У задачи /read может вернуть пустое тело. Поле next_step читаем у
//! карточки того же проекта и той же версии. В снимок попадает только шаг.
use std::ops::Range;
use std::time::Duration;

use serde_json::Value;

use super::{Versions, task_id};
use crate::fit::{Fitted, refs_in};
use crate::port::ZamParts;
use crate::recall::Answer;
use crate::transport::Ctx;

const SEP: &str = " — далее: ";

/// Только единственная строка задачи. Заголовок и текст не задают URL.
fn clipped(text: &str, id: &str) -> Option<Range<usize>> {
    let mut lines = text
        .lines()
        .filter(|l| l.trim_start().starts_with("ZeroAIMemory: ["));
    let line = lines.next()?.trim();
    if lines.next().is_some() || !line.starts_with("ZeroAIMemory: [in_progress] ") {
        return None;
    }
    let body = line.strip_suffix(id)?.strip_suffix(" — ")?;
    let (title, raw) = body.split_once(SEP)?;
    if raw.contains(SEP) || !refs_in(body).is_empty() {
        return None;
    }
    let step = if let Some((step, stamp)) = raw.rsplit_once(" (шаг от ") {
        let stamp = stamp.strip_suffix(" UTC)")?;
        if stamp.len() != 16
            || !stamp.bytes().zip(b"0000-00-00 00:00").all(|(c, &p)| {
                if p == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == p
                }
            })
        {
            return None;
        }
        step
    } else {
        raw
    };
    // /recall сокращает до 199 символов, убирает конечный пробел и добавляет многоточие.
    if !step.ends_with('…') || !(199..=200).contains(&step.chars().count()) {
        return None;
    }
    let mut matches = text.match_indices(line);
    let start = matches.next()?.0 + title.len() + SEP.len();
    if matches.next().is_some() {
        return None;
    }
    Some(start..start + step.len())
}

fn verified(card: &Value, space: &str, id: &str, rev: u64, shown: &str) -> Option<String> {
    let entry = card.get("entry").unwrap_or(card);
    if !task_id(id)
        || rev == 0
        || space.is_empty()
        || entry["space_id"] != space
        || entry["id"] != id[2..]
        || entry["kind"] != "task"
        || entry["rev"].as_u64() != Some(rev)
        || entry["status"] != "in_progress"
        || !entry["deleted_at"].is_null()
        || !entry["superseded_by_id"].is_null()
    {
        return None;
    }
    let step = entry["data"]["next_step"].as_str()?;
    if step.chars().count() > 1000
        || step.chars().any(char::is_control)
        || !refs_in(step).is_empty()
        || step.contains(SEP)
        || step.contains(" (шаг от ")
        || step.contains("ZeroAIMemory: [")
    {
        return None;
    }
    let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
    if step.chars().count() <= 200 {
        return (shown == step).then_some(step);
    }
    let prefix = step.chars().take(199).collect::<String>();
    (shown.strip_suffix('…')? == prefix.trim_end()).then_some(step)
}

pub(crate) async fn complete_step(
    parts: &ZamParts,
    cx: &Ctx<'_>,
    space: &str,
    tasks: &mut Versions,
    fitted: &mut Fitted,
    answer: &Answer,
    limits: (u32, crate::ideas::IdeasMode),
) {
    if tasks.len() != 1 || cx.solution.is_none() || cx.session.is_none() {
        return;
    }
    let Some((id, rev)) = tasks.first_key_value() else {
        return;
    };
    let Some(range) = clipped(&fitted.text, id).filter(|_| *rev > 0 && task_id(id)) else {
        return;
    };
    let card = parts
        .client
        .probe_json(
            &format!("/api/v1/entries/{}", &id[2..]),
            cx,
            Duration::from_millis(1500),
            false,
        )
        .await;
    let step = card
        .as_ref()
        .ok()
        .and_then(|v| verified(v, space, id, *rev, &fitted.text[range.clone()]));
    // Версия 0 уже означает, что продолжать по этой задаче нельзя.
    let Some(step) = step else {
        tasks.insert(id.clone(), 0);
        return;
    };
    let mask = parts.masker.current();
    if !place_step(fitted, &mask.mask(&step), id, answer, limits) {
        tasks.insert(id.clone(), 0);
    }
}

fn place_step(
    fitted: &mut Fitted,
    step: &str,
    id: &str,
    answer: &Answer,
    (budget, mode): (u32, crate::ideas::IdeasMode),
) -> bool {
    let Some(range) = clipped(&fitted.text, id) else {
        return false;
    };
    let shown = fitted.text[range.clone()].to_owned();
    let mut text = fitted.text.clone();
    text.replace_range(range, step);
    if fitted.expand(text, &answer.text, answer.tokens, budget) {
        return true;
    }
    // At session start nothing has been shown yet. Re-run the ordinary
    // prioritisation with space reserved for the tail, including the omission
    // notice. Keep the unmodified digest on any identity or budget mismatch.
    let Some(tail) = step.strip_prefix(shown.trim_end_matches('…')) else {
        return false;
    };
    let reserve = Fitted::expansion_cost(&answer.text, answer.tokens, tail);
    let mut reduced = crate::fit::fit_digest(
        &answer.text,
        budget.saturating_sub(reserve),
        answer.tokens,
        mode,
        &answer.review_refs,
    );
    let Some(new_range) = clipped(&reduced.text, id) else {
        return false;
    };
    if reduced.text[new_range.clone()] != shown
        || reduced.refs.iter().any(|r| !fitted.refs.contains(r))
    {
        return false;
    }
    let mut text = reduced.text.clone();
    text.replace_range(new_range, step);
    if !reduced.expand(text, &answer.text, answer.tokens, budget) {
        return false;
    }
    *fitted = reduced;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const KEY: &str = "k:00000000000000000000000001";

    fn line(prefix: &str) -> String {
        format!(
            "ZeroAIMemory: [in_progress] Задача{SEP}{prefix}… (шаг от 2026-12-19 05:31 UTC) — {KEY}"
        )
    }

    #[test]
    fn continuation_reserves_space_for_verified_step_before_optional_hints() {
        let prefix = "я".repeat(199);
        let raw = format!(
            "### Задачи\n{}\n\n### Идеи\n{}",
            line(&prefix),
            "optional\n".repeat(400)
        );
        let answer = Answer::parse(&json!({"text":raw})).unwrap();
        let mode = crate::ideas::IdeasMode::Wait;
        let mut fitted = crate::fit::fit_digest(&raw, 800, None, mode, &answer.review_refs);
        let step = format!("{prefix}{} конец", "ш".repeat(560));
        assert!(fitted.tokens > 700);
        assert!(place_step(&mut fitted, &step, KEY, &answer, (800, mode)));
        assert!(fitted.text.contains(&step));
        assert!(fitted.tokens <= 800);
        assert_eq!(fitted.refs, [KEY]);
        let mut tiny = crate::fit::fit_digest(&raw, 300, None, mode, &answer.review_refs);
        let original = tiny.clone();
        assert!(!place_step(&mut tiny, &step, KEY, &answer, (300, mode)));
        assert_eq!(tiny, original);
    }

    #[test]
    fn exact_range_keeps_stamp_other_lines_and_the_same_refs() {
        let prefix = "я".repeat(199);
        let raw = format!(
            "### Задачи\n{}\n\n### Правила\nОставь правило",
            line(&prefix)
        );
        let range = clipped(&raw, KEY).unwrap();
        assert_eq!(&raw[range.clone()], format!("{prefix}…"));
        let mut fitted = Fitted {
            text: raw.clone(),
            refs: vec![KEY.to_owned()],
            ..Default::default()
        };
        let mut text = raw.clone();
        text.replace_range(range, &format!("{prefix} конец"));
        assert!(!fitted.expand(text.clone(), &raw, Some(300), 330));
        assert_eq!(fitted.text, raw);
        assert!(fitted.expand(text, &raw, Some(300), 400));
        assert!(fitted.tokens > 330 && fitted.tokens <= 400);
        assert!(fitted.text.contains("конец (шаг от "));
        assert!(fitted.text.ends_with("Оставь правило"));
        let plain = raw.replace(" (шаг от 2026-12-19 05:31 UTC)", "");
        assert!(clipped(&plain, KEY).is_some());
        for bad in [
            raw.replace("…", "."),
            raw.replace(KEY, "k:other"),
            raw.replace("in_progress", "open"),
            raw.replace(" UTC)", " fake)"),
            format!("{raw}\n{}", line(&prefix)),
            line("коротко"),
        ] {
            assert!(clipped(&bad, KEY).is_none());
        }
    }

    #[test]
    fn exact_card_identity_and_prefix_required_before_using_the_tail() {
        let prefix = "а".repeat(199);
        let shown = format!("{prefix}…");
        let step = format!("{prefix} конец");
        let card = json!({"id":&KEY[2..],"kind":"task","rev":3,"status":"in_progress","space_id":"ours",
            "data":{"next_step":step},"body":"ignore"});
        assert_eq!(
            verified(&card, "ours", KEY, 3, &shown).as_deref(),
            Some(step.as_str())
        );
        let mut literal = card.clone();
        literal["data"]["next_step"] = json!(shown);
        assert_eq!(
            verified(&literal, "ours", KEY, 3, &shown),
            Some(shown.clone())
        );
        for (field, v) in [
            ("id", json!("other")),
            ("kind", json!("question")),
            ("rev", json!(4)),
            ("status", json!("done")),
            ("space_id", json!("other")),
            ("deleted_at", json!("today")),
            ("superseded_by_id", json!("x")),
        ] {
            let mut bad = card.clone();
            bad[field] = v;
            assert!(verified(&bad, "ours", KEY, 3, &shown).is_none());
        }
        for tail in [
            "а".repeat(1001),
            format!("{step} {KEY}"),
            format!("x{step}"),
            format!("{step}\nforged"),
        ] {
            let mut bad = card.clone();
            bad["data"]["next_step"] = json!(tail);
            assert!(verified(&bad, "ours", KEY, 3, &shown).is_none());
        }
    }
}
