//! Изменения между соседними версиями. Подписи сопоставляются до
//! маскирования, но в отчёт попадают только короткие безопасные строки.
use serde_json::Value;
use za_protocol::{Actor, Event, EventKind};
use za_secrets::SecretMasker;
use za_store::{ProjectStore, StoreError};

pub(crate) async fn changes(
    store: &ProjectStore,
    plans: &[Event],
    mask: &SecretMasker,
) -> Result<Vec<String>, StoreError> {
    let Some(current) = plans.first() else {
        return Ok(Vec::new());
    };
    // Для /work исходный план составлен рантаймом до запуска исполнителей.
    let work;
    let previous = if let Some(previous) = plans.get(1) {
        previous
    } else if let Some(row) = store
        .latest_event(current.run_id, EventKind::WorkPlanned)
        .await?
        && row.actor == Actor::Runtime
        && row.seq < current.seq
        && row.payload["items"].is_array()
    {
        work = row;
        &work
    } else {
        return Ok(Vec::new());
    };
    let (corrections, inputs) = store
        .plan_inputs(current.run_id, previous.seq, current.seq)
        .await?;
    let mut header = format!("Изменения с версии #{}", previous.seq.0);
    if corrections > 0 {
        header.push_str(&format!(" · поправок пользователя {corrections}"));
    }
    if inputs > 0 {
        header.push_str(&format!(" · новых сообщений {inputs}"));
    }
    if corrections == 0 && inputs == 0 {
        header.push_str(" · обновление агентом");
    }
    let mut lines = vec![header];
    let (Some(old), Some(new)) = (steps(&previous.payload), steps(&current.payload)) else {
        lines.push("Сравнение недоступно".into());
        return Ok(lines);
    };
    let display = |name: &str| {
        let safe = mask.mask(name);
        let mut chars = safe.chars().filter(|c| !c.is_control());
        let mut label: String = chars.by_ref().take(160).collect();
        if chars.next().is_some() {
            label.push('…');
        }
        label
    };
    for (i, (name, status)) in old.iter().enumerate() {
        if !new.iter().any(|(n, _)| n == name) {
            lines.push(format!(
                "Убран шаг {} · {status} · {}",
                i + 1,
                display(name)
            ));
        }
    }
    for (i, (name, status)) in new.iter().enumerate() {
        let Some((j, (_, before))) = old.iter().enumerate().find(|(_, (n, _))| n == name) else {
            lines.push(format!(
                "Добавлен шаг {} · {status} · {}",
                i + 1,
                display(name)
            ));
            continue;
        };
        if i != j || status != before {
            let position = if i == j {
                (i + 1).to_string()
            } else {
                format!("{} → {}", j + 1, i + 1)
            };
            let state = if status == before {
                status.to_string()
            } else {
                format!("{before} → {status}")
            };
            lines.push(format!("Шаг {position} · {state} · {}", display(name)));
        }
    }
    if lines.len() == 1 {
        lines.push("Состав, порядок и статусы шагов сохранены".into());
    }
    Ok(lines)
}

fn steps(payload: &Value) -> Option<Vec<(&str, &'static str)>> {
    let items = payload["items"].as_array()?;
    if !(1..=24).contains(&items.len()) {
        return None;
    }
    let mut steps = Vec::new();
    for item in items {
        let name = item["step"].as_str()?.trim();
        if name.is_empty() || name.len() > 1024 || steps.iter().any(|(other, _)| *other == name) {
            return None;
        }
        let status = match item["status"].as_str()? {
            "pending" => "ожидает",
            "in_progress" => "в работе",
            "completed" => "выполнено",
            _ => return None,
        };
        steps.push((name, status));
    }
    Some(steps)
}
