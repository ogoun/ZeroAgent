//! Owner-visible fields of a tool request. Do not copy raw arguments, worker
//! output, controller bindings or network metadata into the browser feed.
use super::{SecretMasker, Value, field};
use crate::{interactive::copy, operator::fleet::Action};

pub(super) fn script(mask: &SecretMasker, args: &Value) -> String {
    let Some(text) = args["command"].as_str() else {
        return String::new();
    };
    let masked = mask.mask(text);
    // Console requests are at most 4096 bytes. Keep lines intact for shell
    // scripts and here documents. Show an ellipsis for malformed longer input.
    let mut chars = masked.chars().filter(|&c| c == '\n' || (!c.is_control()
        && !matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')));
    let mut shown: String = chars.by_ref().take(4096).collect();
    if chars.next().is_some() {
        shown.push('…');
    }
    shown
}

pub(super) fn description(mask: &SecretMasker, args: &Value) -> String {
    use Action::*;
    let Ok(action) = serde_json::from_value::<Action>(args["action"].clone()) else {
        return copy("Operator task", "Задание Оператора").into();
    };
    let title = match action {
        Command => copy("Command", "Команда"),
        Inventory => copy("Node capabilities", "Возможности узла"),
        Report => copy("Task report", "Отчёт о заданиях"),
        ServiceStatus => copy("Service status", "Состояние службы"),
        ServicePaths => copy("Service paths", "Каталоги службы"),
        PackagesCheck => copy("Check package updates", "Проверка обновлений пакетов"),
        PackagesUpdateOnce => copy("Update APT packages", "Обновление пакетов APT"),
        ListenersOnce => copy("Check listening TCP ports", "Проверка слушающих TCP-портов"),
        ListenersWeekly => copy("Weekly TCP port check", "Еженедельная проверка TCP-портов"),
        SecurityUpdatesOnce => copy(
            "Install security updates",
            "Установка обновлений безопасности",
        ),
        SecurityUpdatesDaily => copy(
            "Daily security updates",
            "Ежедневные обновления безопасности",
        ),
        RecipeOnce => copy("Run recipe once", "Разовый запуск сценария"),
        RecipeDaily => copy("Daily recipe", "Ежедневный запуск сценария"),
        RecipeWeekly => copy("Weekly recipe", "Еженедельный запуск сценария"),
        CancelBatch => copy("Cancel scheduled runs", "Отмена будущих запусков"),
    };
    let mut parts = vec![title.to_owned()];
    match action {
        ServiceStatus | ServicePaths => parts.push(field(mask, &args["service"], 128)),
        RecipeOnce | RecipeDaily | RecipeWeekly => parts.push(field(mask, &args["recipe"], 128)),
        _ => {}
    }
    let target = field(mask, &args["node"], 512);
    if target == "*" {
        parts.push(copy("All matching nodes", "Все подходящие узлы").into());
    } else if !target.is_empty() {
        parts.push(format!("{} {target}", copy("Target", "Цель")));
    }
    for (key, label) in [("group", copy("Group", "Группа")), ("os", copy("OS", "ОС"))] {
        let value = field(mask, &args[key], 48);
        if !value.is_empty() {
            parts.push(format!("{label} {value}"));
        }
    }
    if let Some(tags) = args["tags"].as_array().filter(|v| !v.is_empty()) {
        let tags = tags
            .iter()
            .take(32)
            .map(|t| field(mask, t, 48))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("{} {tags}", copy("Tags", "Метки")));
    }
    if let Some(id) = args["batch"].as_u64() {
        parts.push(format!("{} #{id}", copy("Batch", "Группа заданий")));
    }
    if let Some(offset) = args["offset"].as_u64().filter(|&n| n != 0) {
        parts.push(format!("{} {offset}", copy("Offset", "Смещение")));
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scripts_keep_newlines_and_mask_known_values_before_display() {
        let value = ["test", "known", "sample"].join("-");
        let mask = SecretMasker::new(vec![("fixture".into(), value.clone())]);
        let args = json!({"action":"command","node":"lab","command":format!("pwd\n  echo {value}\nls\u{202e}"), "binding":"private"});
        let text = script(&mask, &args);
        assert!(text.starts_with("pwd\n  echo ") && text.ends_with("\nls"));
        assert!(!text.contains(&value));
        assert_eq!(
            script(&mask, &json!({"command":"x".repeat(4096)})).len(),
            4096
        );
        assert!(description(&mask, &args).contains("lab"));
        assert!(!description(&mask, &args).contains("private"));
    }

    #[test]
    fn typed_actions_include_filters_but_not_unrelated_fields() {
        let args = json!({"action":"service_status","node":"*","service":"example.service",
            "tags":["demo","edge"],"group":"blue","os":"debian","command":"hidden","recipe":"hidden"});
        let text = description(&SecretMasker::default(), &args);
        for field in ["example.service", "demo, edge", "blue", "debian"] {
            assert!(text.contains(field));
        }
        assert!(!text.contains("hidden"));
    }
}
