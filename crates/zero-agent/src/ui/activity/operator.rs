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
    if let Some(id) = za_llm::http::operator_batch(&args["batch"]) {
        parts.push(format!("{} #{id}", copy("Batch", "Группа заданий")));
    }
    if let Some(offset) = args["offset"].as_u64().filter(|&n| n != 0) {
        parts.push(format!("{} {offset}", copy("Offset", "Смещение")));
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

pub(super) struct Page {
    pub partial: bool,
    pub summary: String,
    pub details: Vec<String>,
}

pub(super) fn page(mask: &SecretMasker, p: &Value) -> Option<Page> {
    if p["name"] != "operator_task" {
        return None;
    }
    let result = &p["operator_summary"];
    let count = result["received"].as_u64()?;
    let total = result["total"].as_u64()?;
    let issues = result["issues"].as_array()?;
    if count == 0 || count > 80 || count > total || issues.len() as u64 > count {
        return None;
    }
    let ok = count - issues.len() as u64;
    let mut parts = Vec::new();
    if total > 1 {
        parts.push(format!("{} {ok}/{count}", copy("Successful", "Успешно")));
    }
    if total > count {
        parts.push(format!(
            "{} {total}",
            copy("Nodes in selection", "Всего в выборке")
        ));
    }
    let mut details = Vec::new();
    for issue in issues {
        let name = field(mask, &issue["node"], 48);
        let code = issue["code"].as_str()?;
        let message = super::operator_message(Some(code), code != "pending")?;
        let mut line = format!("{name} · {message}");
        if total > 1
            && let Some(n) = issue["exit"].as_i64()
        {
            line.push_str(&format!(" {} {n}", copy("Exit code", "Код выхода")));
        }
        details.push(line);
    }
    if details.len() == 1 {
        parts.append(&mut details);
    } else if details.len() > 1 {
        let names = issues
            .iter()
            .take(3)
            .map(|i| field(mask, &i["node"], 48))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(if details.len() > 3 {
            format!("{names} …")
        } else {
            names
        });
    }
    Some(Page {
        partial: ok > 0 && ok < count,
        summary: parts.join(" · "),
        details,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn package_page_names_the_exception_and_preserves_every_other_issue() {
        let mask = SecretMasker::default();
        let mut receipt = json!({"name":"operator_task","operator_summary":{
            "received":18,"total":18,"issues":[{"node":"demo","code":"apt_prerequisites"}]
        }});
        let single = page(&mask, &receipt).unwrap();
        assert!(single.partial);
        for field in ["17/18", "demo", "python3-apt", "VERSION_CODENAME"] {
            assert!(single.summary.contains(field));
        }
        receipt["operator_summary"]["issues"]
            .as_array_mut()
            .unwrap()
            .push(json!({"node":"lab","code":"exit","exit":7}));
        let many = page(&mask, &receipt).unwrap();
        assert!(many.summary.contains("16/18"));
        assert_eq!(many.details.len(), 2);
        assert!(
            many.details[0].contains("demo")
                && many.details[1].contains("lab")
                && many.details[1].ends_with(" 7")
        );
        receipt["operator_summary"]["received"] = json!(1);
        assert!(page(&mask, &receipt).is_none());
    }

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
