//! Resolve a missing destination before starting a model run. The list and
//! the owner's reply stay in the local UI. Only the chosen name enters chat.
use super::{Error, LazyLock, Path, Regex, Registry, Route, resolve, route};
use crate::{
    interactive::{copy, form_line, notice},
    ui::dialog,
};

pub(crate) fn replacement(task: &str) -> bool {
    static NEW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?ix)\b(?:
            (?:нов(?:ый|ом|ому|ым)|друг(?:ой|ом|ому|им))\s+уз(?:ел|ле|лу|лом)
            |узел\s+(?:(?:уже|был|снова|теперь)\s+)*(?:переустановлен|переподключ[её]н|добавлен|зарегистрирован|замен[её]н)
            |(?:переустановил|переподключил|добавил|подключил|заменил)\s+узел
            |(?:new|another|different|replacement)\s+node
            |node\s+(?:(?:was|is|has|been|now|just)\s+)*(?:reinstalled|reconnected|registered|replaced)
        )\b").unwrap()
    });
    NEW.is_match(task)
}

pub(super) fn implicit(task: &str) -> bool {
    // Keep programming questions about a tree, Node.js or project files local.
    // An application mentioned in an update request is not a node selector.
    static MISSING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?ix)\b(?:
            (?:на|об)\s+(?:(?:этом|том|том\s+же|выбранном|подключ[её]нном)\s+)?узле
            |к\s+(?:(?:этому|выбранному)\s+)?узлу|с\s+(?:(?:этим|выбранным)\s+)?узлом
            |(?:этот|тот|выбранный|подключ[её]нный)\s+узел
            |узел\s+(?:(?:уже|был|снова|теперь)\s+)*(?:подключ[её]н|перезагружен|доступен|онлайн|недоступен|не\s+отвечает)
            |(?:перезагрузи|обнови|проверь|перезапусти)\s+узел
            |(?:on|to|of|with)\s+(?:this|that|the\s+(?:selected|same|connected))\s+node
            |(?:this|that|the\s+selected)\s+node
            |node\s+(?:(?:was|is|has|been|now|just)\s+)*(?:rebooted|online|offline|connected)
        )\b").unwrap()
    });
    MISSING.is_match(task) || replacement(task)
}

fn enrolled(home: &Path) -> Result<Vec<za_operator::Status>, Error> {
    if !super::super::CONTROLLER.exists(home) {
        return Err(Error::Offline);
    }
    let mut list = Registry::open(home, false)?.list()?;
    list.retain(|s| s.last_seen.is_some());
    Ok(list)
}

pub(crate) fn choose(home: &Path, task: &str) -> std::io::Result<Option<String>> {
    let mut nodes = match enrolled(home) {
        Ok(nodes) if !nodes.is_empty() => nodes,
        Ok(_) | Err(Error::Offline) => {
            notice!(
                "No enrolled node. Connect one in Operator and send the task again. No local commands ran.",
                "Нет подключённого узла. Добавьте его в разделе «Оператор» и повторите задачу. Локальные команды не запускались."
            );
            return Ok(None);
        }
        Err(_) => {
            notice!(
                "Cannot read the Operator registry.",
                "Не удалось прочитать реестр Оператора."
            );
            return Ok(None);
        }
    };
    nodes.sort_by_key(|s| std::cmp::Reverse(s.last_seen));
    let labels: Vec<_> = nodes.iter().take(6).map(|s| &s.name).collect();
    loop {
        if dialog::connected() {
            let data = serde_json::json!({"labels":labels,"numbered":false});
            dialog::output("choices", format_args!("{data}"));
        } else {
            for name in &labels {
                eprintln!("  {name}");
            }
        }
        let Some(answer) = form_line(copy(
            "Which node should handle this task? Choose a name or enter a name or unique tag. The node’s approval mode will apply.",
            "На каком узле выполнить задачу? Выберите узел или введите имя либо уникальную метку. Будет действовать режим подтверждений узла.",
        ))?
        else {
            return Ok(None);
        };
        let target = answer.trim();
        if target.is_empty() || target == "/exit" {
            return Ok(None);
        }
        let Ok(now) = Registry::open(home, false).and_then(|db| db.enrolled()) else {
            notice!(
                "Cannot read the Operator registry.",
                "Не удалось прочитать реестр Оператора."
            );
            return Ok(None);
        };
        let Ok(name) = resolve(&now, target) else {
            notice!(
                "Enter the name of one enrolled node or a unique tag.",
                "Укажите имя одного подключённого узла или уникальную метку."
            );
            continue;
        };
        // A node can be revoked and re-enrolled while the form is open.
        // Never translate an old button into a request to a replacement.
        let same = nodes.iter().find(|s| s.name == name).is_some_and(|old| {
            now.status()
                .iter()
                .any(|s| s.name == name && s.binding == old.binding)
        });
        let selected = format!("{} «{name}»\n{task}", copy("On node", "На узле"));
        if !same || route(&selected) != Some(Route::One(name.to_ascii_lowercase())) {
            notice!(
                "The node changed. Send a new request.",
                "Узел изменился. Отправьте новый запрос."
            );
            return Ok(None);
        }
        return Ok(Some(selected));
    }
}

// In Russian "узла" is both singular genitive and the form after "оба".
// Resolve an explicit quantity before parsing singular selectors.
pub(super) fn counted(task: &str) -> Option<super::Route> {
    use super::Route;
    static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?ix)\b(оба|обоих|обоим|обоими|два|двух|двум|двумя|три|тр[её]х|both|two|three|[0-9]+)\s+
            (?:
                (?:узла|узлов|узлах|узлам|узлами|сервера|серверов|серверах|хоста|хостов|хостах|nodes|hosts|servers)
                (?:\s+(?:с\s+меткой|по\s+метке|из\s+группы|tagged|with\s+tag))?\s+[«"'“\x60@]?([a-z0-9_-]+)
                |([a-z0-9_-]+)\s+(?:nodes|hosts|servers)
            )\b"#).unwrap()
    });
    let mut hits = PATTERN.captures_iter(task);
    let first = hits.next()?;
    let count = match first[1].to_lowercase().as_str() {
        "три" | "трех" | "трёх" | "three" => 3,
        n if n.as_bytes()[0].is_ascii_digit() => n.parse::<usize>().ok()?,
        _ => 2,
    };
    let token = first.get(2).or_else(|| first.get(3))?;
    let label = token.as_str().to_ascii_lowercase();
    let tail = &task[token.end()..];
    if count < 2 {
        return None;
    }
    if !za_operator::label(&label)
        || hits.next().is_some()
        || tail.starts_with(['/', '\\'])
        || tail
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
    {
        return Some(Route::Unclear);
    }
    Some(Route::Counted { count, label })
}
