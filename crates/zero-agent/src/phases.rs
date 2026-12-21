//! Утверждение фаз без нового протокола инструментов. Имя фазы и название шага
//! вместе входят в существующую подпись плана. Статусы могут меняться отдельно.
use std::io;

use serde_json::Value;
use za_agent::quality::{Goal, plan_sha256};

use crate::interactive::{confirm, form_line};

const SEP: &str = " › ";

pub(crate) const REJECTED: &str =
    "Отклонена смена утверждённого плана. Шаг в памяти оставлен без изменений.";

pub(crate) fn rejected(p: &Value) -> bool {
    p["tool"] == "plan_update"
        && p["op"] == "plan_link"
        && p["outcome"] == "refused"
        && p["warnings"]
            .as_array()
            .is_some_and(|codes| codes.iter().any(|c| c == "plan_changed"))
}

fn visible(s: &str) -> bool {
    !s.chars()
        .any(|c| za_core::text::hidden_char(c) || matches!(c, '\u{061c}' | '\u{2028}' | '\u{2029}'))
}

fn labels(name: &str, steps: &str, left: usize) -> Option<Vec<String>> {
    let mut list = Vec::new();
    if name.is_empty() || name.contains(['›', '|']) || !visible(name) {
        return None;
    }
    for step in steps.split('|').map(str::trim) {
        let label = format!("{name}{SEP}{step}");
        if list.len() >= left
            || step.is_empty()
            || step.contains('›')
            || !visible(step)
            || label.chars().count() > 320
            || label.len() > 1024
            || list.contains(&label)
        {
            return None;
        }
        list.push(label);
    }
    Some(list)
}

pub(crate) fn compose() -> io::Result<Option<String>> {
    let cancelled = || {
        eprintln!("План отменён. Задача не запущена.");
        Ok(None)
    };
    let Some(goal) = form_line("Цель задачи [Enter — отмена] > ")? else {
        return cancelled();
    };
    if goal.is_empty() || goal == "/cancel" || !visible(&goal) {
        return cancelled();
    }
    let Some(cmd) = form_line("Команда проверки из корня проекта [Enter — отмена] > ")?
    else {
        return cancelled();
    };
    if cmd.is_empty() || cmd == "/cancel" {
        return cancelled();
    }
    if cmd.contains(" :: ") || !visible(&cmd) || cmd.starts_with("--") || cmd.len() > 1024 {
        eprintln!("Укажите однострочную команду без разделителя « :: » размером до 1024 байт.");
        return cancelled();
    }
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    loop {
        let n = groups.len() + 1;
        let left = 24 - groups.iter().map(|(_, steps)| steps.len()).sum::<usize>();
        let prompt = if groups.is_empty() {
            "Название фазы 1 [Enter — отмена] > ".to_owned()
        } else {
            format!(
                "Название фазы {n} [Enter — к утверждению, /back — убрать последнюю фазу, /cancel — отмена] > "
            )
        };
        let Some(name) = form_line(&prompt)? else {
            return cancelled();
        };
        match name.as_str() {
            "/cancel" => return cancelled(),
            "/back" => {
                groups.pop();
                continue;
            }
            "" if groups.is_empty() => return cancelled(),
            "" => break,
            _ => {}
        }
        if groups.iter().any(|(title, _)| title == &name) {
            eprintln!("Фаза с таким названием уже есть.");
            continue;
        }
        let Some(raw) = form_line(&format!(
            "Шаги фазы через | (осталось до {left}, Enter — вернуться) > "
        ))?
        else {
            return cancelled();
        };
        if raw == "/cancel" {
            return cancelled();
        }
        if raw.is_empty() || raw == "/back" {
            continue;
        }
        let Some(steps) = labels(&name, &raw, left) else {
            eprintln!(
                "Нужны разные непустые шаги без знака ›. До 320 символов вместе с фазой и до 24 шагов всего."
            );
            continue;
        };
        let full = steps.len() == left;
        groups.push((name, steps));
        if full {
            break;
        }
    }
    let steps: Vec<_> = groups.into_iter().flat_map(|(_, steps)| steps).collect();
    let task = format!("/goal --plan {} {cmd} :: {goal}", serde_json::json!(&steps));
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    if task.len() > 32768 || !matches!(Goal::parse(&task), Ok(Some(_))) || mask.mask(&task) != task
    {
        eprintln!("Невозможно показать план целиком. Сократите текст или уберите секреты.");
        return cancelled();
    }
    eprintln!("Цель · {goal}");
    for (i, label) in steps.iter().enumerate() {
        eprintln!("  {}. {label}", i + 1);
    }
    eprintln!("Проверка · {cmd}");
    eprintln!("Состав плана · SHA-256 {}", plan_sha256(&steps));
    if confirm("Утвердить план и начать задачу?")? == Some(true) {
        Ok(Some(task))
    } else {
        cancelled()
    }
}

// Объединяем только соседние шаги и только при совпадении с утверждённым составом.
// Вход берётся из уже отфильтрованных для вывода подписей.
pub(crate) fn headings(items: &[Value]) -> Vec<(usize, String)> {
    let mut headings = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let Some((name, _)) = items[start]["step"]
            .as_str()
            .and_then(|s| s.split_once(SEP))
        else {
            return Vec::new();
        };
        if name.is_empty() || !visible(name) {
            return Vec::new();
        }
        let mut total = 0;
        let mut done = 0;
        let mut active = false;
        for row in &items[start..] {
            if row["step"]
                .as_str()
                .and_then(|s| s.split_once(SEP))
                .is_none_or(|(phase, _)| phase != name)
            {
                break;
            }
            total += 1;
            done += usize::from(row["status"] == "completed");
            active |= row["status"] == "in_progress";
        }
        let status = if done == total {
            "Выполнено"
        } else if active || done > 0 {
            "В работе"
        } else {
            "Ожидает"
        };
        let n = headings.len() + 1;
        headings.push((
            start,
            format!("Фаза {n} · {name} · {status} · {done}/{total}"),
        ));
        start += total;
    }
    headings
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ambiguous_steps_and_limits() {
        for list in ["a| a", "a|", "|a", "a›b", "a\nb", "a\u{202e}b"] {
            assert!(labels("Фаза", list, 24).is_none());
        }
        assert!(labels("A", "b|c", 1).is_none());
        assert!(labels("A", "b|c", 2).is_some());
        assert!(labels("A", &"x".repeat(320), 24).is_none());
        assert!(labels("x›y", "a", 24).is_none());
    }

    #[test]
    fn ordered_counts_do_not_change_labels() {
        let mut items = json!([{"step":"A › x","status":"completed"},{"step":"A › y","status":"pending"},{"step":"B › x","status":"pending"}]);
        assert_eq!(
            headings(items.as_array().unwrap()),
            [
                (0, "Фаза 1 · A · В работе · 1/2".into()),
                (2, "Фаза 2 · B · Ожидает · 0/1".into())
            ]
        );
        items[2]["step"] = json!("B");
        assert!(headings(items.as_array().unwrap()).is_empty());
    }
}
