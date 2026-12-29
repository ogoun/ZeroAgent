//! Human-readable fields of browser responses. Never walk arbitrary user JSON.
use serde_json::Value;

pub(crate) fn english(label: &str) -> &str {
    match label {
        "проверьте значение и диапазон" => {
            "check the value and allowed range"
        }
        "ожидается порт 1–65535" => "expected port 1–65535",
        "Нет ответа llama.cpp. Проверьте номер порта и убедитесь, что сервер запущен." => {
            "No response from llama.cpp. Check the port and make sure the server is running."
        }
        "Введите порт от 1 до 65535." => "Enter a port from 1 to 65535.",
        "Проверьте config.toml." => "Check config.toml.",
        "Для локального llama.cpp введите номер порта от 1 до 65535." => {
            "Enter a port from 1 to 65535 for local llama.cpp."
        }
        "Проверьте подключение в config.toml. Имя ui-llama с этим портом уже может быть занято." => {
            "Check the connection in config.toml. The name ui-llama may already be in use with this port."
        }
        "Сжатие от 70 до 80 %, очистка выше 0 и ниже сжатия, доля вывода от 15 до 20 %." => {
            "Set compaction to 70–80%, pruning above 0 and below compaction, and the output share to 15–20%."
        }
        "Проверьте пороги ресурсов. Нагрузка CPU выше 0 и до 100 %, длительность от 1 с." => {
            "Check resource thresholds. CPU usage must be above 0 and at most 100% for at least 1 second."
        }
        "Проверьте диапазоны чисел. Размер ответа, частота запросов и лимит записей должны быть положительными." => {
            "Check the numeric ranges. Response size, request rate and entry limit must be positive."
        }
        "Не удалось сохранить параметры. Проверьте доступ к ZA_HOME и изменения в другом окне bfg." => {
            "Could not save preferences. Check access to ZA_HOME and changes in other bfg windows."
        }
        "Не удалось прочитать настройки. Проверьте конфигурацию и журнал проекта." => {
            "Could not read settings. Check the configuration and the project log."
        }
        "Да" => "Yes",
        "Нет" => "No",
        "Без лимита" => "Unlimited",
        "По умолчанию" => "Default",
        "Сохранено в UI" => "Saved in UI",
        "Это окно" => "This window",
        "Нужно доверие" => "Trust required",
        "Проверьте привязку" => "Check the binding",
        "Есть" => "Linked",
        "Запрещено проектом" => "Blocked by project",
        "Проверьте настройки проекта." => "Check project settings.",
        "Подключите сервер" => "Connect a server",
        "Откройте «Память» и укажите адрес и токен." => {
            "Open Memory and enter the address and token."
        }
        "Подтвердите доверие" => "Confirm trust",
        "Проверьте папку и нажмите «Доверие»." => {
            "Review the folder and select Trust."
        }
        "Откройте «Решение проекта» для проверки файла." => {
            "Open Project solution to check the binding file."
        }
        "Выберите решение" => "Select a solution",
        "Откройте «Решение проекта» и выберите существующее решение или создайте новое." => {
            "Open Project solution and select an existing solution or create one."
        }
        "Выберите доступ" => "Select access",
        "Папка уже привязана. Для чтения и записи нажмите «Полный доступ» и подтвердите выбор." => {
            "This folder is already linked. Choose Full access and confirm to allow reads and writes."
        }
        "Агент получает подсказки без записи в память." => {
            "The agent receives hints without writing to memory."
        }
        "Агент может искать и читать. Запись отключена." => {
            "The agent can search and read. Writing is off."
        }
        "Чтение и запись включены в этом окне. Права на сервере проверьте через «Состояние памяти»." => {
            "Reads and writes are enabled in this window. Check server permissions under Memory status."
        }
        "Профили и UI" => "Profiles and UI",
        "Доверие к каталогу" => "Directory trust",
        "Журнал проекта" => "Project log",
        "Правил проекта" => "Project rules",
        "Проект" => "Project",
        "Подключение разрешено" => "Connection allowed",
        "Сервер памяти" => "Memory server",
        "Настроен" => "Configured",
        "Не подключён" => "Disconnected",
        "Файл привязки" => "Binding file",
        "Решение проекта" => "Project solution",
        "Режим памяти" => "Memory mode",
        "Для новых задач" => "New tasks",
        "Токен задан" => "Token set",
        "Не задан" => "Unset",
        "Модели" => "Models",
        "Порт llama.cpp на этом ПК для новых задач" => {
            "Local llama.cpp port for new tasks"
        }
        "Подключений" => "Connections",
        "Провайдеры" => "Providers",
        "Назначений по ролям" => "Role assignments",
        "Советник" => "Advisor",
        "Веб" => "Web",
        "Доступ разрешён" => "Access allowed",
        "Поиск" => "Search",
        "Резервный поиск через Firecrawl" => "Firecrawl fallback",
        "Пакеты crates.io и npm" => "Packages on crates.io and npm",
        "Индекс страниц проекта" => "Project page index",
        "Выключен" => "Off",
        "Учитывать robots.txt" => "Respect robots.txt",
        "Запросов в минуту" => "Requests per minute",
        "Байт на ответ" => "Bytes per response",
        "Разрешённые порты" => "Allowed ports",
        "Навыки и MCP" => "Skills and MCP",
        "Навыки разрешены" => "Skills allowed",
        "Каталогов" => "Directories",
        "Лимит записей" => "Entry limit",
        "Подключений MCP" => "MCP connections",
        "Контекст" => "Context",
        "Читать большие числовые CSV по частям" => {
            "Read large numeric CSVs in chunks"
        }
        "Читать блоки text и log по частям" => {
            "Read text and log blocks in chunks"
        }
        "Читать строки журнала с датой и уровнем по частям" => {
            "Read timestamped log entries in chunks"
        }
        "Хранить старые результаты чтения файлов по строкам" => {
            "Keep earlier file reads accessible by line"
        }
        "Читать давние длинные ответы агента по строкам" => {
            "Read earlier long answers by line"
        }
        "Загружать подробную справку инструментов по запросу (от 32К)" => {
            "Load tool details on demand (32K and up)"
        }
        "Размер" => "Size",
        "Авто" => "Auto",
        "Порог сжатия" => "Compaction threshold",
        "Порог очистки" => "Pruning threshold",
        "Доля для вывода инструмента" => "Tool output share",
        "Лимиты задачи" => "Task limits",
        "Токены" => "Tokens",
        "Шаги" => "Steps",
        "Время, мс" => "Time, ms",
        "Время GPU, мс" => "GPU time, ms",
        "Стоимость, USD" => "Cost, USD",
        "Разрешения" => "Permissions",
        "Можно включить обход проверок" => "Check bypass available",
        "Глобальных правил" => "Global rules",
        "Выданных прав" => "Access grants",
        "Ресурсы" => "Resources",
        "Резерв RAM, МиБ" => "RAM reserve, MiB",
        "Минимум RAM, МиБ" => "Minimum RAM, MiB",
        "Резерв VRAM, МиБ" => "VRAM reserve, MiB",
        "Минимум VRAM, МиБ" => "Minimum VRAM, MiB",
        "Запас диска, МиБ" => "Disk margin, MiB",
        "Порог журнала, МиБ" => "Journal threshold, MiB",
        "Загрузка CPU, %" => "CPU usage, %",
        "Длительность нагрузки, с" => "Load duration, s",
        "Гистерезис" => "Hysteresis",
        "Путь nvidia-smi" => "nvidia-smi path",
        "Задан" => "Set",
        "Стандартный" => "Standard",
        "Для новых задач проекта. Справа указан источник значения. Ключи и адреса скрыты." => {
            "Applies to new project tasks. Each row shows the source on the right. Keys and addresses are hidden."
        }
        "В ответе на вопрос агента выделите данные от 8 КиБ отдельными строками. Перед ними поставьте ```log или ```text, после них ```. Оставьте задание за пределами блока. Для журнала без разметки включите следующую настройку. Нужны от 64 строк вида 2026-01-01T10:00:00Z INFO событие." => {
            "When replying, place data of 8 KiB or more on separate lines between ```log or ```text and a closing ```. Keep your instructions outside the block. The following option also handles unmarked logs with at least 64 lines such as 2026-01-01T10:00:00Z INFO event."
        }
        "Профиль недоступен" => "Profile unavailable",
        "Профиль Windows" => "Windows profile",
        "сервер настроен · подтвердите доступ" => {
            "configured · confirm access"
        }
        "сервер настроен · выберите решение" => {
            "configured · choose a solution"
        }
        "сервер настроен · выберите доступ" => {
            "configured · choose access"
        }
        "сервер не подключён" => "disconnected",
        "выключена для задач" => "off for tasks",
        "выключена" => "off",
        "подсказки" => "hints",
        "чтение" => "read only",
        "полный доступ" => "full access",
        other => other,
    }
}

fn label(value: &mut Value) {
    if let Value::String(s) = value {
        let copy = english(s);
        if copy != s {
            *s = copy.to_owned();
        }
    }
}

pub(super) fn preferences(mut data: Value) -> Value {
    for key in ["note", "tip", "error"] {
        if let Some(value) = data.get_mut(key) {
            label(value);
        }
    }
    if let Some(groups) = data.get_mut("groups").and_then(Value::as_array_mut) {
        for group in groups {
            label(&mut group[0]);
            if let Some(rows) = group[1].as_array_mut() {
                for row in rows {
                    if row[0] == "Файл привязки"
                        && let Some(name) = row[1].as_str().and_then(|s| s.strip_prefix("Есть · "))
                    {
                        row[1] = Value::String(format!("Linked · {name}"));
                    } else {
                        label(&mut row[1]);
                    }
                    label(&mut row[0]);
                    label(&mut row[2][0]);
                }
            }
        }
    }
    data
}

#[test]
fn preference_labels_leave_user_strings_and_protocol_keys_untouched() {
    let v = preferences(serde_json::json!({
        "groups":[["Проект",[["Файл привязки","Есть · Проект",["По умолчанию","Проект"]]]]],
        "values":{"key":"Проект"}, "models":[["Да","Да"]]
    }));
    assert_eq!(v["groups"][0][0], "Project");
    assert_eq!(v["groups"][0][1][0][1], "Linked · Проект");
    assert_eq!(
        v["groups"][0][1][0][2],
        serde_json::json!(["Default", "Проект"])
    );
    assert_eq!(v["values"]["key"], "Проект");
    assert_eq!(v["models"][0][0], "Да");
}
