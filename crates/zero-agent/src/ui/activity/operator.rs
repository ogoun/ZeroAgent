//! Owner-visible fields of a tool request. Do not copy raw arguments, worker
//! output, controller bindings or network metadata into the browser feed.
use super::{SecretMasker, Value, field};
use crate::{interactive::copy, operator::fleet::Action};

pub(super) fn script(mask: &SecretMasker, args: &Value) -> String {
    let Some(text) = args["command"].as_str() else {
        return String::new();
    };
    let text = if let Ok(plan) =
        serde_json::from_value::<za_operator::Maintenance>(args["maintenance"].clone())
    {
        crate::operator::fleet::maintenance_text(&plan, text, crate::ui::dialog::russian())
    } else {
        text.to_owned()
    };
    let masked = mask.mask(&text);
    // Console requests are at most 4096 bytes. Keep lines intact for shell
    // scripts and here documents. Show an ellipsis for malformed longer input.
    let mut chars = masked.chars().filter(|&c| c == '\n' || (!c.is_control()
        && !matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')));
    let mut shown: String = chars
        .by_ref()
        .take(if args["maintenance"].is_object() {
            16384
        } else {
            4096
        })
        .collect();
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
        Download => copy(
            "Download node file to project",
            "Скачивание файла с узла в проект",
        ),
        Upload => copy(
            "Stage project file on node",
            "Передача файла проекта на узел",
        ),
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
        Download => parts.push(format!(
            "{} → {}",
            field(mask, &args["remote_path"], 512),
            field(mask, &args["path"], 512)
        )),
        Upload => parts.push(field(mask, &args["path"], 512)),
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
    let ok = count
        - issues
            .iter()
            .filter(|issue| {
                issue["code"] != "apt_prerequisites" || !issue["apt"]["cached_upgradable"].is_u64()
            })
            .count() as u64;
    let mut parts = Vec::new();
    let none_queued = result["none_queued"] == true;
    if none_queued && total > 1 {
        parts.push(crate::interactive::message!(
            "Command queued on 0/{total} nodes",
            "Команда не отправлена ни на один из {total} узлов"
        ));
    } else if total > count {
        parts.push(format!(
            "{} {ok}/{count}",
            copy("Successful on this page", "Успешно на странице")
        ));
    } else if total > 1 {
        parts.push(format!("{} {ok}/{count}", copy("Successful", "Успешно")));
    }
    if total > count && !none_queued {
        parts.push(format!(
            "{} {total}",
            copy("Nodes in selection", "Всего в выборке")
        ));
    }
    let mut details = Vec::new();
    for issue in issues {
        let name = field(mask, &issue["node"], 48);
        let code = issue["code"].as_str()?;
        let message = if matches!(code, "offline" | "busy")
            && let Some(age) = issue["contact_age_s"].as_u64()
        {
            let reason = if code == "busy" {
                copy(
                    "A previous job is still awaiting a result.",
                    "Ещё нет результата предыдущего задания.",
                )
            } else {
                copy("No recent contact.", "Нет свежего ответа.")
            };
            crate::interactive::message!(
                "{reason} Last Operator contact was {age} s before this request. No job was queued.",
                "{reason} На момент запроса последний сеанс Оператора был {age} с назад. Задание не отправлено."
            )
        } else if code == "apt_prerequisites" && !issue["apt"].is_null() {
            apt_message(serde_json::from_value(issue["apt"].clone()).ok()?)
        } else {
            super::operator_message(Some(code), code != "pending")?.to_owned()
        };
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
        partial: !none_queued && ok > 0 && ok < total,
        summary: parts.join(" · "),
        details,
    })
}

fn apt_message(facts: za_core::OperatorApt) -> String {
    let mut parts = Vec::new();
    if !facts.os_id {
        parts.push(copy(
            "ID is not Debian or Ubuntu",
            "ID не соответствует Debian или Ubuntu",
        ));
    }
    if !facts.codename {
        parts.push(copy(
            "VERSION_CODENAME is missing",
            "Отсутствует VERSION_CODENAME",
        ));
    }
    if !facts.python3_apt {
        parts.push(copy(
            "Cannot import python3-apt modules",
            "Не удалось загрузить модули python3-apt",
        ));
    }
    if parts.is_empty() {
        parts.push(copy(
            "Built-in check failed despite available prerequisites",
            "Встроенная проверка не сработала, хотя все зависимости доступны",
        ));
    }
    let count = match facts.cached_upgradable {
        Some(n) => format!(
            "{} · {n}",
            copy(
                "Cached APT candidates",
                "Обновлений по локальному индексу APT"
            )
        ),
        None => copy("Upgrade count unknown", "Число обновлений неизвестно").to_owned(),
    };
    format!("{} · {count}", parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_full_page_is_not_a_complete_fleet() {
        let receipt = json!({"name":"operator_task","operator_summary":{
            "received":8,"total":20,"issues":[]
        }});
        for ru in [true, false] {
            let result = crate::ui::dialog::with_language(ru, || {
                page(&SecretMasker::default(), &receipt).unwrap()
            });
            assert!(
                result.partial && result.summary.contains("8/8") && result.summary.contains("20")
            );
        }
    }

    #[test]
    fn last_contact_belongs_to_the_request_and_a_rolled_back_command_has_no_successes() {
        let mask = SecretMasker::default();
        let mut receipt = json!({"name":"operator_task","operator_summary":{
            "received":2,"total":2,"issues":[{"node":"delayed","code":"offline","contact_age_s":137}]
        }});
        let render = |ru, value: &Value| {
            crate::ui::dialog::with_language(ru, || page(&mask, value).unwrap())
        };
        let checks = render(true, &receipt);
        assert!(checks.partial && checks.summary.contains("1/2"));
        assert!(checks.summary.contains("delayed") && checks.summary.contains("137 с"));
        receipt["operator_summary"]["received"] = json!(1);
        receipt["operator_summary"]["none_queued"] = json!(true);
        receipt["operator_summary"]["issues"][0]["code"] = json!("busy");
        let command = render(false, &receipt);
        assert!(!command.partial && command.summary.contains("0/2"));
        assert!(command.summary.contains("previous job") && command.summary.contains("137 s"));
        assert!(!command.summary.contains("Successful"));
        // Old journal events have no historical timestamp. Never fill it in
        // from the current registry when the conversation is reopened.
        receipt["operator_summary"]["issues"][0] = json!({"node":"delayed","code":"offline"});
        let old = render(false, &receipt);
        assert!(!old.summary.contains("before this request"));
        assert!(old.summary.contains("No recent Operator contact"));
    }

    #[test]
    fn diagnosed_package_check_shows_the_cause_and_counts_only_known_results() {
        let mask = SecretMasker::default();
        let mut receipt = json!({"name":"operator_task","operator_summary":{
            "received":18,"total":18,"issues":[{"node":"demo","code":"apt_prerequisites",
                "apt":{"os_id":true,"codename":true,"python3_apt":false,"cached_upgradable":7}}]
        }});
        let page1 = page(&mask, &receipt).unwrap();
        assert!(!page1.partial);
        for field in ["18/18", "demo", "python3-apt", "· 7"] {
            assert!(page1.summary.contains(field));
        }
        receipt["operator_summary"]["issues"][0]["apt"]["cached_upgradable"] = Value::Null;
        let unknown = page(&mask, &receipt).unwrap();
        assert!(unknown.partial && unknown.summary.contains("17/18"));
    }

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
