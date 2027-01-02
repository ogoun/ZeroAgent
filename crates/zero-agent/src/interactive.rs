//! Терминал без аргументов. Перерыв между вопросом и ответом проходит без
//! открытого журнала и без удержания ключей модели. Решения пишет обычный answer.
// Translate static prompts before formatting. Keep all model text, file names,
// protocol values, and other dynamic data unchanged.
pub(crate) fn copy(en: &'static str, ru: &'static str) -> &'static str {
    if crate::ui::dialog::russian() { ru } else { en }
}

// Blocking workers do not inherit Tokio task locals. Pass only a language
// flag, never the web session or its grants, credentials and input queue.
pub(crate) fn localized_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let ru = crate::ui::dialog::russian();
    tokio::task::spawn_blocking(move || crate::ui::dialog::with_language(ru, work))
}

macro_rules! notice {
    ($en:literal, $ru:literal $($args:tt)*) => {{
        if crate::ui::dialog::russian() {
            eprintln!($ru $($args)*);
        } else {
            eprintln!($en $($args)*);
        }
    }};
}

macro_rules! message {
    ($en:literal, $ru:literal $($args:tt)*) => {{
        if crate::ui::dialog::russian() {
            format!($ru $($args)*)
        } else {
            format!($en $($args)*)
        }
    }};
}

macro_rules! write_line {
    ($to:expr, $en:literal, $ru:literal $($args:tt)*) => {{
        if crate::ui::dialog::russian() {
            writeln!($to, $ru $($args)*)
        } else {
            writeln!($to, $en $($args)*)
        }
    }};
}

pub(crate) use {message, notice};

mod articles;
mod backups;
pub(crate) mod files;
mod preferences;
mod projects;
pub(crate) mod sessions;
pub(crate) use projects::{
    NewProject, Selection, create_project, default_parent, forget_saved, overview, saved_ids,
    saved_path, select_known,
};
mod setup;
mod study;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;
use za_agent::LoopOutcome;
use za_core::InterruptKind;
use za_protocol::{BudgetKind, RunId, RunMode, RunStatus, audit_action};
use za_secrets::SecretMasker;
use za_store::{AuditNew, INTERRUPT_OPEN, ProjectStore};

use crate::config::{AgentConfig, load_config_with, memory_token_from_env};
use crate::doctor::LLAMA_URL_ENV;
use crate::memory::MemoryMode;
use crate::models::CommandError;
use crate::run::{self, Answer, BudgetFlags, NewRunArgs, ResumeArgs, RunAction, RunArgs, RunError};
use crate::trust::{current_set, grant_set, trust_check};

pub(crate) const LOCAL: &str = "http://127.0.0.1:8080";
fn trust_prompt() -> &'static str {
    copy("Trust this folder?", "Доверять этой папке?")
}
pub(crate) const HELP: &str = "\
Введите задачу и нажмите Enter. Следующая задача использует ту же папку и настройки.
  /mode     Выбрать режим работы, например /mode auto или /mode ask
  /mode save  Запомнить режим для этой папки
  /model    Выбрать подключение для новых задач по номеру или через /model ID
  /split use ID   Подключить локального помощника для облачной модели в этой папке
  /split off      Отключить помощника для следующих задач
  /resources  Нагрузка, память, видеокарта и подключения
  /chat     Общий разговор без доступа к проекту, вернуться через /back
  /projects  Папки и последние задачи
  /project   Перейти к другой папке из списка
  /project open   Добавить существующую папку
  /project here   Настроить проект в текущей папке без создания новой
  /project new [ПУТЬ]   Создать пустую папку после подтверждения
  /project draft [ПУТЬ]   Подготовить проект с README, памятью или расписанием
  /project forget НОМЕР   Убрать из списка, сохранив папку
  @ИМЯ ВОПРОС   Спросить о проекте по имени или номеру в режиме чтения
  /schedule   Задания этой папки. Создать через /schedule add
  /schedule status   Какие проекты обслуживает текущий bfg daemon
  /schedule preview   Проверить даты до создания задания
  /schedule calendar   Ближайшие сроки активных заданий
  /schedule history   История запусков по расписанию
  /schedule due ID    Проверить срок и запустить одно задание с подтверждением
  /schedule pause ID   Приостановить задание, продолжить через /schedule resume ID
  /schedule monitor    Ежедневный обзор темы в выбранном часовом поясе
  /schedule report ID  Последний отчёт, новые строки — /schedule changes ID
  /trust    Проверить доверие к папке
  /untrust  Отозвать доверие к папке
  /memory   Включить или выключить подсказки ZeroAIMemory
  /memory hints   Перейти к подсказкам без поиска и записи
  /memory setup   Подключить сервер ZeroAIMemory
  /memory read   Подсказки, поиск и чтение без изменения записей
  /memory full   Подсказки, поиск, чтение, запись и снимки
  /memory init   Создать новое решение для папки
  /memory bind ID Привязать папку к существующему решению
  /memory sync   Обновить карту кода основной рабочей копии
  /memory sync auto|off   Фоновое обновление карты при полной памяти
  /memory check  Сверить ссылки с рабочей копией и отметить устаревшие
  /memory verify ПУТЬ   Подтвердить все ссылки на файл и его символы
  /memory report ФАЙЛ.md [| ВЛОЖЕНИЕ]   Отправить отчёт в память
  /memory document [--index] ФАЙЛ   Сохранить отчёт или открыть документ для поиска
  /memory status   Показать режим, сервер и очередь
  /memory activity [ID [N]]  История обращений к памяти до события N
  /memory feedback [ID [ССЫЛКА useful|useless]]  Оценить прочитанную запись
  /memory session [ID]  Ссылка на сеанс в ZeroAIMemory
  /memory outbox   Проверить очередь проекта без подключения к серверу
  /memory retry    Повторить отправку ожидающих записей после подтверждения
  /memory off   Выключить память для новых задач
  /resume   Паузы и восстановимые отмены. ?1 — просмотр, 1+ — смена модели, если доступна
  /history  Завершённые разговоры. Просмотр и выбор как в /resume
  /journal [N]  Последние 100 событий проекта или события до номера N
  /backups      Создать копию журнала или восстановить в отдельный профиль
  /progress  Показать последнее активное дерево и его действия
  /cost [ID]  Расходы основного агента и исполнителей
  /cost memory [ID]   Добавить оценку токенов подсказок памяти и время их получения
  /stats [ID]  Токены и время ответа модели
  /plan     Собрать и утвердить план по фазам с командой проверки
  /goal ЗАДАЧА  Продолжать до результата, вопроса или препятствия
  /goal КОМАНДА :: ЗАДАЧА  Цель с обязательным планом и проверкой
  /goal --plan [\"Шаг\"] КОМАНДА :: ЗАДАЧА  Заранее утвердить шаги
  /evidence [ID]  План, результаты команд и изменения файлов
  /network [ID]  Запросы к поиску и страницам за выбранный запуск
  /inspect [ID]  Состав контекста последнего хода
  /checkpoints  Список контрольных точек
  /checkpoints prune  Размер хранилища и предпросмотр очистки
  /files [ШАБЛОН]  Файлы проекта, например /files **/*.rs
  /articles ФАЙЛ.jsonl | ФРАЗА  Разобрать до 200 статей локально, --step для паузы после 100
  /checks | /checks save НОМЕР       Команды проекта и запись успешного запуска в память
  /study ФАЙЛ.jsonl | ПОЛЕ = ЗНАЧЕНИЕ | ПОЛЕ  Сверить до 500 источников и сохранить отчёт
  /utility   Общие утилиты для списков строк в ZeroAIMemory
  /migrations ПУТЬ  Ожидающие миграции SQLx для базы SQLite в проекте
  /file ПУТЬ  Открыть текстовый файл внутри проекта
  /skills [ТЕКСТ]  Найти доступные навыки без обращения к модели
  /packs    Установить навык из поставки bfg. /packs update ИМЯ обновит с копией
  /skill ИМЯ ЗАДАНИЕ  Загрузить выбранный навык с первого хода
  /review ЗАДАНИЕ  Независимая проверка на той же модели, без правок и команд
  /review --pair ЗАДАНИЕ  Две проверки, основная логика и граничные случаи
  /review --auto ЗАДАНИЕ  Выбрать число проверяющих по очереди и бюджету
  /team ВОПРОС [| ВОПРОС]  Ответить самому или распределить два вопроса, только чтение
  /work ФАЙЛ | ФАЙЛ | ЗАДАНИЕ  Правки по очереди в accept-edits или auto
  /new      Начать разговор без предыдущих реплик
  /exit     Выйти
Подтверждение [y/N] — y разрешает, n или Enter отклоняет.
При вопросе по задаче введите /pause, чтобы отложить ответ.";

pub(crate) fn config(home: &Path) -> Result<AgentConfig, CommandError> {
    let url = std::env::var(LLAMA_URL_ENV).ok();
    let url = url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(LOCAL);
    let mut cfg = load_config_with(home, Some(url))?;
    crate::ui::dialog::apply_settings(home, &mut cfg)?;
    Ok(cfg)
}

/// Use only where the caller treats None as abandoning this form.
pub(crate) fn form_line(prompt: &str) -> io::Result<Option<String>> {
    if let Some(reply) = crate::ui::dialog::form(prompt) {
        return Ok(reply);
    }
    line(prompt)
}

pub(crate) fn line(prompt: &str) -> io::Result<Option<String>> {
    if let Some(reply) = crate::ui::dialog::read(prompt) {
        return Ok(reply);
    }
    terminal_line(prompt, crate::terminal::Kind::Form)
}

fn terminal_line(prompt: &str, kind: crate::terminal::Kind) -> io::Result<Option<String>> {
    if let Some(result) = crate::terminal::read(prompt, kind) {
        return result;
    }
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut s = String::new();
    if io::stdin().read_line(&mut s)? == 0 {
        return Ok(None);
    }
    Ok(Some(s.trim().to_owned()))
}

fn choice(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "yes" | "y" => Some(true),
        "" | "no" | "n" => Some(false),
        _ => None,
    }
}

fn permission_line(question: &str) -> io::Result<Option<String>> {
    let prompt = format!("{question} [y/N] ");
    if let Some(reply) = crate::ui::dialog::permission(&prompt) {
        return Ok(reply);
    }
    terminal_line(&prompt, crate::terminal::Kind::Approval)
}

pub(crate) fn confirm(prompt: &str) -> io::Result<Option<bool>> {
    loop {
        let Some(s) = permission_line(prompt)? else {
            return Ok(None);
        };
        if s == "/exit" {
            return Ok(None);
        }
        if let Some(answer) = choice(&s) {
            return Ok(Some(answer));
        }
        notice!("Enter y or n.", "Введите y или n.");
    }
}

pub(crate) fn show_mode(mode: RunMode) -> &'static str {
    match mode {
        RunMode::ReadOnly => copy("Read only", "Только чтение"),
        RunMode::Ask => copy(
            "Ask before edits and commands",
            "Правки и команды с подтверждением",
        ),
        RunMode::Plan => copy(
            "Plan without edits or commands",
            "Планирование без правок и команд",
        ),
        RunMode::AcceptEdits => copy(
            "Allow edits and ask before commands",
            "Правки без подтверждения, команды с подтверждением",
        ),
        RunMode::Auto => copy(
            "auto — allow routine edits and commands",
            "auto — обычные правки и команды без подтверждения",
        ),
        RunMode::Unattended => copy(
            "Don't ask in this conversation, including local paths outside the project",
            "Не спрашивать в этом диалоге, включая локальные пути за пределами проекта",
        ),
        RunMode::Bypass => "bypass",
    }
}

fn model_label(ep: &za_llm::config::EndpointConfig) -> String {
    model_label_for(ep, crate::ui::dialog::russian())
}

pub(crate) fn model_label_for(ep: &za_llm::config::EndpointConfig, ru: bool) -> String {
    let pool = match (ep.pool(), ru) {
        (za_llm::PoolKind::Local, true) => "локальное",
        (za_llm::PoolKind::Cloud, true) => "облачное",
        (za_llm::PoolKind::Local, false) => "local",
        (za_llm::PoolKind::Cloud, false) => "cloud",
    };
    format!("{} ({pool})", ep.id.0)
}

/// Выбор по уже проверенным именам. Зондов и открытия Vault ради меню нет.
fn select_model(cfg: &AgentConfig, current: &mut Option<String>) -> io::Result<bool> {
    let Some(models) = cfg.models.as_ref().filter(|m| !m.endpoints.is_empty()) else {
        notice!(
            "Add an endpoint to [models] in ZA_HOME/config.toml.",
            "Добавьте подключение в раздел [models] файла ZA_HOME/config.toml."
        );
        return Ok(true);
    };
    for (i, ep) in models.endpoints.iter().enumerate() {
        let mark = if current.as_ref() == Some(&ep.id.0) {
            "•"
        } else {
            " "
        };
        eprintln!(" {mark} {}  {}", i + 1, model_label(ep));
    }
    loop {
        let Some(s) = line(copy(
            "Model number [Enter to keep current] > ",
            "Номер модели [Enter — без изменений] > ",
        ))?
        else {
            return Ok(false);
        };
        if s == "/exit" {
            return Ok(false);
        }
        if s.is_empty() {
            return Ok(true);
        }
        if let Some(ep) = s
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| models.endpoints.get(i))
        {
            notice!(
                "Endpoint for new tasks  {}",
                "Подключение для новых задач  {}",
                model_label(ep)
            );
            *current = Some(ep.id.0.clone());
            return Ok(true);
        }
        notice!(
            "Choose a number from the list.",
            "Выберите номер из списка."
        );
    }
}

const MODES: [RunMode; 6] = [
    RunMode::Ask,
    RunMode::ReadOnly,
    RunMode::Plan,
    RunMode::AcceptEdits,
    RunMode::Auto,
    RunMode::Unattended,
];

fn parse_mode(s: &str) -> Option<RunMode> {
    if let Ok(i) = s.parse::<usize>() {
        return MODES.get(i.checked_sub(1)?).copied();
    }
    let mode = serde_json::from_value(Value::String(s.to_owned())).ok()?;
    MODES.contains(&mode).then_some(mode)
}

fn select_mode(current: RunMode) -> io::Result<Option<RunMode>> {
    for (i, mode) in MODES.iter().enumerate() {
        let mark = if *mode == current { "•" } else { " " };
        eprintln!(" {mark} {}  {}", i + 1, show_mode(*mode));
    }
    loop {
        let Some(s) = line(copy(
            "Mode [Enter to keep current] > ",
            "Режим [Enter — оставить текущий] > ",
        ))?
        else {
            return Ok(None);
        };
        match s.as_str() {
            "" => return Ok(Some(current)),
            "/exit" => return Ok(None),
            _ => match parse_mode(&s) {
                Some(mode) => return Ok(Some(mode)),
                None => notice!(
                    "Choose a number from 1 to {}.",
                    "Выберите номер от 1 до {}.",
                    MODES.len()
                ),
            },
        }
    }
}

/// Решение относится только к показанному набору. Удерживать блокировку на
/// время чтения stdin нельзя. Перед записью заново сверяем файлы и аудит.
async fn trust(
    home: &Path,
    project: &Path,
    explicit: bool,
    history: &mut crate::dialogue::History,
) -> Result<Option<bool>, RunError> {
    let dir = run::journal_dir(home, project)?;
    loop {
        let (set, trusted) = if dir.join(run::JOURNAL_FILE).is_file() {
            let store = run::open_existing(home, project).await?;
            let check = trust_check(&store, project).await?;
            if check.chain_broken {
                notice!(
                    "The audit chain is damaged. Trust is unavailable.",
                    "Цепочка аудита повреждена. Доверие недоступно."
                );
                return Ok(Some(false));
            }
            if let Some(diff) = check.diff {
                notice!(
                    "Project files changed. {}",
                    "Файлы проекта изменились. {}",
                    diff.describe()
                );
            }
            (check.set, check.trusted)
        } else {
            (current_set(project).await?, false)
        };
        if trusted {
            if explicit {
                notice!(
                    "The current files are already trusted.",
                    "Текущий набор файлов уже проверен и принят."
                );
            }
            return Ok(Some(true));
        }
        if !explicit && set.files.is_empty() {
            return Ok(Some(false));
        }
        notice!(
            "Project  {}",
            "Проект  {}",
            plain(&project.to_string_lossy())
        );
        for path in set.files.keys() {
            eprintln!("  {}", plain(path));
        }
        if crate::ui::dialog::connected() && set.files.contains_key(crate::memory::SOLUTION_FILE) {
            notice!(
                "An existing ZeroAIMemory link can use the server's read or write access after trust. Saved preferences take priority.",
                "После подтверждения существующая привязка ZeroAIMemory получит доступ по правам на сервере. Сохранённые настройки имеют приоритет."
            );
        }
        notice!(
            "Trust enables project instructions, settings and commands allowed by your mode. It lasts until the files change or you revoke it.",
            "Доверие разрешит инструкции и настройки проекта, а также команды по выбранному режиму. Решение сохранится до изменения файлов или отзыва."
        );
        match confirm(trust_prompt())? {
            None => return Ok(None),
            Some(false) => {
                notice!(
                    "Working without trust. Project instructions and settings were skipped.",
                    "Работаем без доверия. Инструкции и настройки проекта пропущены."
                );
                return Ok(Some(false));
            }
            Some(true) => {}
        }
        let store = ProjectStore::open(&dir)?;
        let check = trust_check(&store, project).await?;
        if check.chain_broken || check.set != set {
            notice!(
                "The files or audit log changed. Checking again.",
                "Набор файлов или аудит изменились. Повторная проверка."
            );
            continue;
        }
        if !check.trusted {
            grant_set(&store, project, &set).await?;
        }
        history.project_trusted();
        return Ok(Some(true));
    }
}

struct Question {
    id: String,
    kind: String,
    task_mode: Option<RunMode>,
    auto_trust: Option<String>,
    task_trust: Option<String>,
    // Only the masked text shown in the feed, never the raw interrupt payload.
    input_prompt: Option<String>,
    file_rule: Option<(String, String)>,
    task_count: Option<usize>,
    choices: Vec<String>,
}

/// Управляющие последовательности из сообщений модели и путей не попадают в терминал.
pub(crate) fn plain(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn approval_hint(p: &Value, auto: bool) -> &'static str {
    use za_protocol::approval_reason as reason;
    let has = |key: &str| {
        p["reasons"]
            .as_array()
            .is_some_and(|r| r.iter().any(|v| v == key))
    };
    if has(reason::RULE) {
        copy(
            "A policy rule requires approval even in Auto.",
            "Правило проекта или профиля требует подтверждения даже в режиме «Авто».",
        )
    } else if has(reason::OUTSIDE_PROJECT) || has(reason::GRANT) {
        copy(
            "Access outside the project needs separate approval.",
            "Доступ за пределами проекта требует отдельного разрешения.",
        )
    } else if p["name"] == crate::operator::tool::NAME {
        if p["node_task_scope"] == true {
            return copy(
                "Don't ask is active. The node or group setting or the type of operation requires separate approval. See Nodes.",
                "Режим «Не спрашивать» включён. Для этой операции требуется отдельное подтверждение из-за настройки узла или группы либо типа операции. Проверьте раздел «Узлы».",
            );
        }
        if p["node_task_scope"] == false {
            return copy(
                "Don't ask is active. This node is outside the task's original trusted scope. Start a new task for the current targets to apply this mode.",
                "Режим «Не спрашивать» включён. Для текущих узлов нет разрешения в этой задаче. Чтобы применить режим к ним, начните новую задачу с этими узлами.",
            );
        }
        if p["node_task_eligible"] == true {
            return copy(
                "Node action. Choose Don't ask for this task to allow one-time actions on eligible nodes.",
                "Действие на узле. Выберите «Не спрашивать до конца задачи», чтобы разрешить разовые действия на узлах, где это допускается.",
            );
        }
        copy(
            "Node action. Set the node or group approval mode under Operator. Project Auto does not change it.",
            "Действие на узле. Режим узла или группы меняется в разделе «Узлы». Авто для проекта на него не влияет.",
        )
    } else if p["irreversible"] == serde_json::json!(["unparsed"]) {
        copy(
            "The shell command could not be fully analyzed.",
            "Команду не удалось полностью разобрать.",
        )
    } else if has(reason::IRREVERSIBLE) || p.get("impact").is_some() {
        copy(
            "This action may have irreversible effects. Check it even in Auto.",
            "Возможны необратимые изменения. Подтверждение нужно и в режиме «Авто».",
        )
    } else if auto {
        copy(
            "Local action. The task mode requires approval.",
            "Локальное действие. Подтверждение запрошено из-за режима задачи.",
        )
    } else {
        copy(
            "This action requires separate approval.",
            "Для этого действия нужно отдельное подтверждение.",
        )
    }
}

fn action_preview(kind: &str, p: &Value, masker: &SecretMasker) {
    let show = |s: &str| plain(&masker.mask(s));
    if kind == InterruptKind::Trust.as_str() {
        notice!(
            "This command requires project trust. It lasts until the files change or you revoke it.",
            "Для команды требуется доверие к проекту. Оно сохранится до изменения файлов или отзыва."
        );
        if let Some(path) = p["project"].as_str() {
            eprintln!("  {}", show(path));
        }
        if let Some(files) = p["files"].as_object() {
            for name in files.keys() {
                eprintln!("  {}", show(name));
            }
        }
    } else if kind == InterruptKind::Approval.as_str() {
        let name = p["name"].as_str().unwrap_or("?");
        if let Some(connection) = p["connection"].as_str() {
            eprintln!("{}", show(connection))
        }
        let a = &p["arguments"];
        if name == za_agent::REQUEST_GRANT_TOOL && p["grant"].is_object() {
            let grant = &p["grant"];
            let access = match grant["mode"].as_str() {
                Some("ro") => copy("read only", "только чтение"),
                Some("rw") => copy("read, write and run commands", "чтение, запись и команды"),
                _ => copy("check access mode", "проверьте режим доступа"),
            };
            notice!(
                "Access outside the project for this task · {access}",
                "Доступ вне проекта до конца задачи · {access}"
            );
            eprintln!("  {}", show(grant["path"].as_str().unwrap_or("?")));
            eprintln!("  {}", show(grant["reason"].as_str().unwrap_or("")));
        } else if name == "edit" && a["old"].is_string() && a["new"].is_string() {
            notice!(
                "Edit  {}",
                "Правка  {}",
                show(a["path"].as_str().unwrap_or("?"))
            );
            for (sign, field) in [("-", "old"), ("+", "new")] {
                for line in masker
                    .mask(a[field].as_str().unwrap_or_default())
                    .split('\n')
                {
                    eprintln!("  {sign} {}", plain(line));
                }
            }
            if a.as_object().is_some_and(|obj| obj.len() > 3) {
                eprintln!("  {}", show(&za_protocol::canonical_json(a)));
            }
        } else {
            let args = p.get("grant").unwrap_or(a);
            notice!(
                "Action  {}  {}",
                "Действие  {}  {}",
                show(name),
                show(&za_protocol::canonical_json(args))
            );
        }
        run::impact_preview(p);
        if let Some(v) = p
            .get("irreversible")
            .filter(|v| **v != serde_json::json!(["unparsed"]))
        {
            notice!(
                "Irreversible action  {}",
                "Необратимое действие  {}",
                show(&v.to_string())
            );
        }
        for path in p["paths"].as_array().into_iter().flatten() {
            if path["inside"] == false {
                notice!(
                    "Outside the project  {}",
                    "Вне проекта  {}",
                    show(path["path"].as_str().unwrap_or("?"))
                );
            }
        }
    } else {
        notice!(
            "Action outcome unknown  {}",
            "Исход действия неизвестен  {}",
            show(&za_protocol::canonical_json(p))
        );
    }
}

enum Reply {
    Send(Answer),
    Pause,
    Exit,
}

impl Question {
    fn ask(
        &self,
        run: RunId,
        rules: &std::collections::HashMap<(RunId, String), String>,
    ) -> io::Result<Reply> {
        let kind = self.kind.as_str();
        if let Some((target, path)) = &self.file_rule
            && let Some(source) = rules.get(&(run, target.clone()))
        {
            notice!(
                "A task rule permits editing {path}.",
                "Правило задачи разрешает правку {path}."
            );
            return Ok(Reply::Send(Answer::FileRule {
                source: source.clone(),
                run,
                target: target.clone(),
            }));
        }
        loop {
            let input = if kind == InterruptKind::Approval.as_str() {
                if self.file_rule.is_some() && !crate::ui::dialog::connected() {
                    notice!(
                        "Enter /rule to allow edits to this file until a pause or the end of the task.",
                        "Для правок этого файла до паузы или конца задачи введите /rule."
                    );
                }
                let option =
                    serde_json::json!({"edit":self.file_rule.is_some(),"mode":self.task_mode});
                if (self.auto_trust.is_some() || self.task_trust.is_some())
                    && crate::ui::dialog::connected()
                {
                    let data = serde_json::json!({"auto":self.auto_trust.is_some(),"unattended":self.task_trust.is_some(),"labels":[]});
                    crate::ui::dialog::output("choices", format_args!("{data}"));
                }
                if self.task_trust.is_some() && !crate::ui::dialog::connected() {
                    notice!(
                        "To approve and allow local work even outside the project and one-time actions on eligible nodes in this conversation, enter /mode unattended.",
                        "Разрешить действие, локальную работу даже вне проекта и разовые операции на доступных узлах в этом диалоге — /mode unattended."
                    );
                }
                if self.auto_trust.is_some() && !crate::ui::dialog::connected() {
                    notice!(
                        "To approve and allow routine local commands and edits, enter /mode auto for this conversation or /mode auto save for this folder.",
                        "Чтобы разрешить действие и обычные локальные команды и правки, введите /mode auto для этого диалога или /mode auto save для этой папки."
                    );
                }
                crate::ui::dialog::output("approval", format_args!("{option}"));
                let prompt = copy("Allow this action?", "Разрешить это действие?");
                let details = self
                    .input_prompt
                    .as_deref()
                    .map(|text| format!("{text}\n\n{prompt}"));
                permission_line(details.as_deref().unwrap_or(prompt))?
            } else if kind == InterruptKind::Trust.as_str() {
                permission_line(trust_prompt())?
            } else if kind == InterruptKind::Input.as_str() {
                if !self.choices.is_empty() && crate::ui::dialog::connected() {
                    let data = serde_json::json!({"labels":self.choices,"numbered":self.task_count.is_some()});
                    crate::ui::dialog::output("choices", format_args!("{data}"));
                }
                form_line(
                    self.input_prompt
                        .as_deref()
                        .unwrap_or(copy("Answer > ", "Ответ > ")),
                )?
            } else if kind == InterruptKind::UnknownOutcome.as_str() {
                // Здесь Enter не может означать, что операцию безопасно повторить.
                if crate::ui::dialog::connected() {
                    let data = serde_json::json!({"labels":["y","n"],"numbered":false});
                    crate::ui::dialog::output("choices", format_args!("{data}"));
                }
                form_line(copy(
                    "The result was lost. This checks execution and grants no permission. Has the action already run? [y/n] ",
                    "Результат не записан. Ответ уточнит исход и не изменит разрешения. Действие уже выполнено? [y/n] ",
                ))?
            } else {
                notice!(
                    "This event needs an external decision.",
                    "Это событие требует внешнего решения."
                );
                return Ok(Reply::Pause);
            };
            let Some(s) = input else {
                if crate::ui::dialog::connected() {
                    return Ok(Reply::Pause);
                }
                return Ok(Reply::Exit);
            };
            match s.as_str() {
                "/pause" => return Ok(Reply::Pause),
                "/exit" => return Ok(Reply::Exit),
                "/mode auto" | "/mode auto save" | "/mode unattended"
                    if kind == InterruptKind::Approval.as_str() =>
                {
                    let unattended = s == "/mode unattended";
                    if let Some(trust) = if unattended {
                        &self.task_trust
                    } else {
                        &self.auto_trust
                    } {
                        return Ok(Reply::Send(Answer::Auto {
                            run,
                            trust: trust.clone(),
                            unattended,
                            remember: s.ends_with(" save"),
                        }));
                    }
                    continue;
                }
                "/rule" if self.file_rule.is_some() => {
                    let (target, path) = self.file_rule.as_ref().expect("checked above");
                    let prompt = message!(
                        "Allow edit to change {path} now and again without asking until a pause or the end of the task?",
                        "Разрешить эту и следующие правки файла {path} инструментом edit без повторных вопросов до паузы или конца задачи?"
                    );
                    match confirm(&prompt)? {
                        Some(true) => {
                            return Ok(Reply::Send(Answer::FileRule {
                                source: self.id.clone(),
                                run,
                                target: target.clone(),
                            }));
                        }
                        Some(false) => continue,
                        None => return Ok(Reply::Exit),
                    }
                }
                _ => {}
            }
            if kind == InterruptKind::Input.as_str() {
                if let Some(count) = self.task_count
                    && !za_agent::valid_task_reply(&s, count)
                {
                    notice!(
                        "Enter a number from 1 to {count}, describe the task or enter /pause.",
                        "Введите номер от 1 до {count}, опишите задачу или введите /pause."
                    );
                    continue;
                }
                if !s.is_empty() {
                    return Ok(Reply::Send(Answer::Text(s)));
                }
            } else if kind == InterruptKind::UnknownOutcome.as_str() {
                if !s.is_empty()
                    && let Some(yes) = choice(&s)
                {
                    return Ok(Reply::Send(if yes {
                        Answer::Done
                    } else {
                        Answer::NotDone
                    }));
                }
            } else if kind == InterruptKind::Approval.as_str()
                && let Some(reason) = s
                    .strip_prefix("n ")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            {
                return Ok(Reply::Send(Answer::Deny(Some(reason.to_owned()))));
            } else if let Some(yes) = choice(&s) {
                return Ok(Reply::Send(if yes {
                    Answer::Approve
                } else {
                    Answer::Deny(None)
                }));
            }
            if kind == InterruptKind::Input.as_str() {
                notice!("Enter your answer or /pause.", "Введите ответ или /pause.");
            } else {
                notice!("Enter y, n or /pause.", "Введите y, n или /pause.");
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Dialog {
    pub(crate) helper: Option<crate::split::Choice>,
    pub(crate) warned_sealed: std::collections::BTreeSet<std::path::PathBuf>,
    pub(crate) editor: Option<crate::acp::Turn>,
    pub(crate) targeted: bool,
    pub(crate) history: crate::dialogue::History,
    question: Option<Question>,
    paused: Option<RunId>,
    pub(crate) selected_status: Option<(RunId, za_protocol::Seq)>,
    pub(crate) refresh: Option<sessions::Refresh>,
    fresh: bool,
    limit: Option<BudgetKind>,
    saved_mode: Option<u64>,
    pub(crate) apply_unattended: bool,
    mode: RunMode,
}

fn mode_key() -> String {
    let thread = crate::ui::dialog::thread_id().unwrap_or_else(|| "main".into());
    format!("ui.approvals.{thread}.choice")
}

pub(crate) fn mode_choice(project: &Path, mode: RunMode, trust: &str) -> AuditNew {
    AuditNew {
        actor: "user".into(),
        action: mode_key(),
        target: run::display_path(project),
        payload: serde_json::json!({"mode":mode,"trust":trust}),
    }
}

/// Доверие, выданное заново, не восстанавливает прежнее разрешение.
async fn saved_mode(store: &ProjectStore) -> Result<Option<(RunMode, u64)>, RunError> {
    let key = mode_key();
    // Saving a folder default in a different conversation must not change
    // this conversation's explicit choice, even to a more permissive mode.
    let latest = if crate::ui::dialog::connected()
        && let Some(choice) = store.last_audit(&key).await?
        && choice.action == key
    {
        Some(choice)
    } else {
        store.last_audit(audit_action::TERMINAL_MODE).await?
    };
    let Some(row) = latest else {
        return Ok(None);
    };
    if (row.action != audit_action::TERMINAL_MODE && row.action != key) || row.actor != "user" {
        return Ok(None);
    }
    let Some(mode) = row.payload["mode"]
        .as_str()
        .and_then(parse_mode)
        .filter(|m| *m != RunMode::Unattended || row.action == key)
    else {
        return Ok(None);
    };
    let Some(trust) = store.last_audit("trust.").await? else {
        return Ok(None);
    };
    Ok((trust.action == audit_action::TRUST_GRANTED
        && trust.seq < row.seq
        && (row.action != key || row.payload["trust"] == trust.hash))
        .then_some((mode, row.seq)))
}

async fn load_mode(home: &Path, project: &Path) -> Result<Option<(RunMode, u64)>, RunError> {
    if !run::journal_dir(home, project)?
        .join(run::JOURNAL_FILE)
        .is_file()
    {
        return Ok(None);
    }
    let store = run::open_existing(home, project).await?;
    let saved = saved_mode(&store).await?;
    if saved.is_some() && !trust_check(&store, project).await?.trusted {
        return Ok(None);
    }
    Ok(saved)
}

impl Dialog {
    /// Only a choice made by the owner can change subsequent tasks. Never
    /// promote a snapshot, a model request or a temporary review mode.
    async fn choose_mode(
        &mut self,
        home: &Path,
        project: &Path,
        mode: RunMode,
        proof: Option<&str>,
    ) -> Result<(), RunError> {
        self.saved_mode = None;
        self.mode = mode;
        if !crate::ui::dialog::connected() || run::existing_journal(home, project).is_err() {
            return Ok(());
        }
        let store = run::open_existing(home, project).await?;
        let Some(trust) = store.last_audit("trust.").await?.filter(|t| {
            t.action == audit_action::TRUST_GRANTED && proof.is_none_or(|p| p == t.hash)
        }) else {
            if proof.is_some() || mode == RunMode::Unattended {
                self.mode = RunMode::Ask;
                notice!(
                    "Folder trust changed. Using Ask.",
                    "Доверие к папке изменилось. Включён режим «Спрашивать»."
                );
            }
            return Ok(());
        };
        let row = store
            .append_audit(mode_choice(project, mode, &trust.hash))
            .await?;
        self.saved_mode = Some(row.seq);
        Ok(())
    }

    fn start_current_step(&mut self, fresh: sessions::Refresh) {
        notice!(
            "The task has advanced. Checking its current step in ZeroAIMemory without replaying previous actions.",
            "Задача обновилась. Сверяю текущий шаг в ZeroAIMemory. Действия из старой паузы не повторяю."
        );
        self.history.clear();
        self.fresh = false;
        self.paused = None;
        self.limit = None;
        self.refresh = Some(fresh);
    }

    pub(crate) fn for_editor() -> Self {
        Self {
            targeted: true,
            mode: RunMode::ReadOnly,
            ..Self::default()
        }
    }

    /// Повторная проверка в момент запуска под блокировкой журнала.
    pub(crate) async fn mode_valid(
        &mut self,
        store: &ProjectStore,
        trusted: bool,
        mode: RunMode,
    ) -> Result<bool, RunError> {
        let Some(seq) = self.saved_mode else {
            return Ok(true);
        };
        if trusted
            && (self.mode == mode || mode == RunMode::ReadOnly)
            && saved_mode(store).await? == Some((self.mode, seq))
        {
            return Ok(true);
        }
        self.saved_mode = None;
        self.mode = RunMode::Ask;
        Ok(false)
    }

    /// Текст из журнала показываем, пока доступна маска этого запуска.
    /// Для формы сохраняем уже очищенный текст и варианты ответа.
    pub(crate) async fn report(
        &mut self,
        store: &ProjectStore,
        run: RunId,
        outcome: LoopOutcome,
        masker: &SecretMasker,
    ) -> Result<ExitCode, RunError> {
        if let Some(editor) = &mut self.editor {
            return editor
                .report(&mut self.history, store, run, outcome, masker)
                .await;
        }
        self.paused = None;
        self.limit = None;
        // Keep a question in the same conversation only when the controller
        // explicitly published a partial answer. Refusals and loop failures
        // have no such marker. The next turn still checks the full scope.
        let partial_plan = matches!(
            &outcome,
            LoopOutcome::Finished {
                status: RunStatus::Blocked,
                answer: Some(_),
                ..
            }
        ) && store.latest_snapshot(run).await?.is_some_and(|(_, s)| {
            s["counters"]["open_plan"]["partial_answer"] == true
                || s["counters"]["continuation"]["partial_answer"] == true
        });
        if let LoopOutcome::Finished {
            status,
            answer: Some(answer),
            ..
        } = &outcome
            && (partial_plan || matches!(status, RunStatus::Done | RunStatus::Partial))
        {
            match self.history.operator_answer(run, answer, masker) {
                Some(crate::operator::direct::Route::One(target)) => notice!(
                    "Continuing with node «{target}». Use /new for a separate conversation.",
                    "Диалог с узлом «{target}». Чтобы начать отдельный разговор, введите /new."
                ),
                Some(crate::operator::direct::Route::Lookup) => notice!(
                    "Service lookup on enrolled nodes. Name a node for a change or use /new for a local task.",
                    "Поиск служб на подключённых узлах. Для изменения назовите узел, для локальной задачи введите /new."
                ),
                Some(_) => notice!(
                    "Continuing with project nodes. Use /new for a separate conversation.",
                    "Диалог с узлами проекта. Чтобы начать отдельный разговор, введите /new."
                ),
                None if *status == RunStatus::Done || partial_plan => {
                    self.history.completed(store, run).await?
                }
                None => {}
            }
        }
        match outcome {
            LoopOutcome::Finished {
                status: RunStatus::Done | RunStatus::Partial,
                ..
            } => {}
            LoopOutcome::Finished {
                status: RunStatus::Blocked,
                answer: Some(text),
                ..
            } if !text.trim().is_empty() => {
                // The printer has already shown the specific explanation.
                // Displaying it does not make this a resumable partial plan.
            }
            LoopOutcome::Finished {
                status: RunStatus::Blocked,
                ..
            } => {
                let reason = run::blocked_reason(store, run).await;
                notice!("Task stopped. {reason}", "Задача остановлена. {reason}");
            }
            LoopOutcome::Finished { status, .. } => notice!(
                "Task stopped ({status:?}).",
                "Задача остановлена ({status:?})."
            ),
            LoopOutcome::Cancelled => {
                if store
                    .interrupted_cancellations()
                    .await?
                    .iter()
                    .any(|(id, _)| *id == run)
                    && let Some((_, snap)) = store.latest_snapshot(run).await?
                    && sessions::recoverable(&snap)
                {
                    notice!(
                        "Task cancelled. Use /resume to continue in a copy. Use Pause next time to keep the same task.",
                        "Задача отменена. Через /resume можно продолжить в копии. Чтобы сохранить исходную задачу, нажимайте «Пауза»."
                    );
                } else {
                    notice!("Task cancelled.", "Задача отменена.");
                }
            }
            LoopOutcome::BlockedOnBudget { kind } => {
                self.limit = Some(kind);
                self.paused = Some(run);
                notice!(
                    "Limit reached. Enter /resume to set a new limit.",
                    "Достигнут лимит. Введите /resume, чтобы задать новый предел."
                );
            }
            LoopOutcome::Paused { reason, interrupt } => {
                self.paused = Some(run);
                if run::needs_answer(&reason) {
                    let row = store.interrupts(run).await?.into_iter().find(|r| {
                        r.status == INTERRUPT_OPEN
                            && interrupt.as_ref().is_none_or(|id| *id == r.id)
                    });
                    if let Some(row) = row {
                        let p = row.payload.unwrap_or_default();
                        let mut choices = Vec::new();
                        let mut input_prompt = None;
                        if row.kind == InterruptKind::Input.as_str() {
                            if let Some(q) = p["question"].as_str() {
                                let q = if p["task_choice"] == true {
                                    copy(
                                        "Which task should I continue? Enter its number or describe what to continue. Prefix your clarification with --no-tools to answer without tools.",
                                        za_agent::TASK_QUESTION,
                                    )
                                } else {
                                    q
                                };
                                let question = plain(&masker.mask(q));
                                notice!("Question  {question}", "Вопрос  {question}");
                                if crate::ui::dialog::connected() {
                                    input_prompt = Some(message!(
                                        "{question}\nAnswer > ",
                                        "{question}\nОтвет > "
                                    ));
                                }
                            }
                            if let Some(options) = p["options"].as_array() {
                                for opt in options.iter().filter_map(|v| v.as_str()) {
                                    let label = plain(&masker.mask(opt));
                                    eprintln!("  • {label}");
                                    if choices.len() < 64 {
                                        choices.push(label);
                                    }
                                }
                            }
                        } else {
                            action_preview(&row.kind, &p, masker);
                            // Keep the entire approved question next to the buttons, even if
                            // the user has scrolled away from the latest feed entry.
                            if row.kind == InterruptKind::Approval.as_str()
                                && p["name"] == crate::advisor::NAME
                                && crate::ui::dialog::connected()
                                && let Some(connection) = p["connection"].as_str()
                            {
                                input_prompt = Some(masker.mask(connection).into_owned());
                            }
                        }
                        let file_rule = (row.kind == InterruptKind::Approval.as_str())
                            .then(|| {
                                p["file_target"]
                                    .as_str()
                                    .zip(p["arguments"]["path"].as_str())
                            })
                            .flatten()
                            .filter(|(_, path)| masker.mask(path) == *path && plain(path) == *path)
                            .map(|(target, path)| (target.to_owned(), path.to_owned()));
                        let scope = if row.kind == InterruptKind::Approval.as_str()
                            && (run::local_auto_candidate(&p) || run::task_candidate(&p))
                            && let Some((_, snap)) = store.latest_snapshot(run).await?
                        {
                            run::auto_scope(store, run, &snap).await?
                        } else {
                            None
                        };
                        let auto_trust = scope
                            .as_ref()
                            .filter(|(mode, _)| {
                                *mode != RunMode::Auto && run::local_auto_candidate(&p)
                            })
                            .map(|(_, trust)| trust.clone());
                        let task_trust = scope
                            .filter(|_| run::task_candidate(&p))
                            .map(|(_, trust)| trust);
                        if input_prompt.is_none() && row.kind == InterruptKind::Approval.as_str() {
                            input_prompt = Some(approval_hint(&p, auto_trust.is_some()).into());
                        }
                        self.question = Some(Question {
                            id: row.id,
                            kind: row.kind,
                            task_mode: serde_json::from_value(p["task_mode"].clone()).ok(),
                            auto_trust,
                            task_trust,
                            input_prompt,
                            file_rule,
                            choices,
                            task_count: (p["task_choice"] == true)
                                .then(|| p["options"].as_array().map_or(0, Vec::len)),
                        });
                        return Ok(ExitCode::from(run::EXIT_NEEDS_DECISION));
                    }
                }
                if reason == za_protocol::run::pause_reason::PRIVACY {
                    let hint = run::privacy_hint(store, run, crate::ui::dialog::russian()).await;
                    notice!("Paused ({reason}). {hint}", "Пауза ({reason}). {hint}");
                } else {
                    notice!(
                        "Paused ({reason}). Enter /resume to continue.",
                        "Пауза ({reason}). Введите /resume для продолжения."
                    );
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn budget(kind: BudgetKind) -> io::Result<Option<BudgetFlags>> {
    let name = match kind {
        BudgetKind::Steps => copy("steps", "шагов"),
        BudgetKind::Tokens => copy("tokens", "токенов"),
        BudgetKind::Usd => copy("dollars", "долларов"),
        BudgetKind::GpuMs => copy("GPU milliseconds", "миллисекунд GPU"),
        BudgetKind::Duration => copy("seconds", "секунд"),
    };
    loop {
        let Some(s) = form_line(&message!(
            "New total limit for {name} [Enter to cancel] > ",
            "Новый общий предел {name} [Enter — отмена] > "
        ))?
        else {
            return Ok(None);
        };
        if s.is_empty() {
            return Ok(None);
        }
        let mut flags = BudgetFlags::default();
        match kind {
            BudgetKind::Steps => flags.steps = s.parse().ok(),
            BudgetKind::Tokens => flags.tokens = s.parse().ok(),
            BudgetKind::Usd => flags.usd = run::parse_usd(&s).ok(),
            BudgetKind::GpuMs => flags.gpu_ms = s.parse().ok(),
            BudgetKind::Duration => flags.duration_secs = s.parse().ok(),
        }
        if flags.any() {
            return Ok(Some(flags));
        }
        notice!("Enter a number.", "Введите число.");
    }
}

fn resume(run: RunId, explicit: bool) -> RunAction {
    RunAction::Resume(ResumeArgs {
        run,
        explicit,
        model: None,
        input: None,
    })
}

/// Без аргументов. По умолчанию ни доверия, ни передачи подсказок.
pub async fn start(home: &Path) -> Result<ExitCode, RunError> {
    let _terminal = crate::terminal::start();
    start_selected(home, None).await
}

pub(crate) async fn start_selected(
    home: &Path,
    selection: Option<Selection>,
) -> Result<ExitCode, RunError> {
    let launch = selection.is_none() && !crate::ui::dialog::opened_from_tree();
    let mut project = if let Some(next) = selection {
        let path = run::canonical_project(&next.path)?;
        if path != next.path {
            return Err(RunError::Dialogue("Project path changed"));
        }
        if let Some(draft) = next.draft
            && let Err(e) = Box::pin(draft.setup(home, &path)).await
        {
            notice!(
                "Project setup is incomplete. {e}",
                "Настройка проекта не завершена. {e}"
            );
        }
        path
    } else if let Some(path) = crate::ui::dialog::restart_project() {
        run::canonical_project(&path)?
    } else {
        run::canonical_project(Path::new("."))?
    };
    if launch && let Err(e) = projects::register_launch(home, &project) {
        notice!(
            "Could not update the list of projects. {e}",
            "Не удалось обновить список проектов. {e}"
        );
    }
    // The browser's Panel already owns the listener. The embedded chat
    // must not bind a second port or outlive the UI's Stop action.
    let _operators =
        (!crate::ui::dialog::connected()).then(|| crate::operator::listener::startup(home));
    while let Some(next) = Box::pin(in_project(home, project)).await? {
        project = next.path;
        if let Some(draft) = next.draft
            && let Err(e) = Box::pin(draft.setup(home, &project)).await
        {
            notice!(
                "Project setup is incomplete. {e}",
                "Настройка проекта не завершена. {e}"
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn full_prompt() -> &'static str {
    copy(
        "Enable search, writes, retries and sharing memory with the model? ZeroAIMemory will receive sanitized input, errors, snapshots, paths and commands.",
        "Включить поиск и запись в ZeroAIMemory, повтор очереди и передачу модели данных памяти? Сервер получит очищенный ввод, ошибки, снимки, пути и команды.",
    )
}
fn read_prompt() -> &'static str {
    copy(
        "Allow read-only search and retrieval? ZeroAIMemory will receive input, errors and queries. The model will receive retrieved data.",
        "Разрешить поиск и чтение ZeroAIMemory без изменения записей? Сервер получит ввод, ошибки и запросы, модель получит данные памяти.",
    )
}

enum MemoryDecision {
    Enabled,
    ChooseAgain,
    Without,
    CancelTask,
    Closed,
}

// Keep the error on the active question. Repeated checks replace that question
// instead of appending identical notices or consuming the pending task.
fn retry_memory(reason: &str, id: uuid::Uuid) -> io::Result<Option<MemoryDecision>> {
    let labels = [
        copy("Retry check", "Повторить проверку"),
        copy("Without memory", "Без памяти"),
        copy("Cancel task", "Отменить задачу"),
    ];
    let data = serde_json::json!({"labels":labels,"numbered":false});
    let prompt = message!(
        "{reason} Project ID · {id}. Task pending. Retry after restoring access or run just this task without memory.",
        "{reason} ID проекта · {id}. Задача ещё не отправлена. Повторите проверку после восстановления доступа или запустите только эту задачу без памяти."
    );
    loop {
        crate::ui::dialog::output("choices", format_args!("{data}"));
        let Some(answer) = line(&prompt)? else {
            return Ok(Some(MemoryDecision::Closed));
        };
        match answer.as_str() {
            "Retry check" | "Повторить проверку" | "1" => return Ok(None),
            "Without memory" | "Без памяти" => {
                return Ok(Some(MemoryDecision::Without));
            }
            "Cancel task" | "Отменить задачу" | "3" | "/exit" | "" => {
                return Ok(Some(MemoryDecision::CancelTask));
            }
            _ => {}
        }
    }
}

/// The settings form and the first task share one consent and access check.
/// A rejected upgrade never makes a read-only session writable.
async fn request_memory(
    home: &Path,
    project: &Path,
    mode: MemoryMode,
    current: &mut MemoryMode,
    history: &mut crate::dialogue::History,
    pending_task: bool,
) -> Result<MemoryDecision, RunError> {
    let (prompt, message) = match mode {
        MemoryMode::Read => (
            read_prompt(),
            copy(
                "Read-only memory enabled for new tasks.",
                "Чтение памяти включено для новых задач.",
            ),
        ),
        MemoryMode::Full => (
            full_prompt(),
            copy(
                "Full memory enabled for new tasks.",
                "Полная память включена для новых задач.",
            ),
        ),
        MemoryMode::Hints => (
            copy(
                "Send input and errors to ZeroAIMemory and share hints with the model?",
                "Передавать ввод и ошибки в ZeroAIMemory, а подсказки модели?",
            ),
            copy(
                "Hints enabled for new tasks.",
                "Подсказки включены для новых задач.",
            ),
        ),
        MemoryMode::Off => return Ok(MemoryDecision::ChooseAgain),
    };
    let ui = crate::ui::dialog::connected();
    let binding = if ui {
        let Ok(key) = preferences::fingerprint(home, project).await else {
            *current = MemoryMode::Off;
            history.clear();
            notice!(
                "Check folder trust, the linked solution and project memory permissions.",
                "Проверьте доверие к папке, привязку решения и разрешение памяти в проекте."
            );
            return Ok(MemoryDecision::ChooseAgain);
        };
        Some(key)
    } else {
        None
    };
    let prompt = if ui {
        format!(
            "{prompt} {}",
            copy(
                "Remember this access for the trusted folder on subsequent starts.",
                "Этот доступ сохранится для доверенной папки при следующих запусках."
            )
        )
    } else {
        prompt.to_owned()
    };
    let Some(yes) = confirm(&prompt)? else {
        return Ok(MemoryDecision::Closed);
    };
    if !yes {
        if *current == MemoryMode::Off {
            notice!(
                "Server configured. Project access is still off.",
                "Сервер настроен. Доступ проекта к памяти не предоставлен."
            );
        }
        return Ok(MemoryDecision::ChooseAgain);
    }
    if crate::ui::dialog::connected() {
        use crate::memory::UiAccess;
        loop {
            match crate::memory::project_access_for_ui(home, project).await {
                Ok(UiAccess::ReadOnly) if mode == MemoryMode::Full => {
                    if *current == MemoryMode::Full {
                        *current = MemoryMode::Off;
                        history.clear();
                    }
                    notice!(
                        "Cannot write. Choose read-only access or check token and member permissions in ZeroAIMemory.",
                        "Запись недоступна. Выберите «Только чтение» или проверьте права токена и участника в ZeroAIMemory."
                    );
                    return Ok(MemoryDecision::ChooseAgain);
                }
                Ok(UiAccess::Writable | UiAccess::ReadOnly) => break,
                Ok(UiAccess::Blocked(reason, id)) => {
                    *current = MemoryMode::Off;
                    history.clear();
                    let Some(id) = id else {
                        eprintln!("{reason}");
                        return Ok(MemoryDecision::ChooseAgain);
                    };
                    if !pending_task {
                        notice!("{reason} Project ID · {id}", "{reason} ID проекта · {id}");
                        return Ok(MemoryDecision::ChooseAgain);
                    }
                    if let Some(answer) = retry_memory(reason, id)? {
                        return Ok(answer);
                    }
                    // Retry only the same permission check. Never transfer consent to
                    // a different profile or trusted file set while the dialog is open.
                    if preferences::fingerprint(home, project).await.ok() != binding {
                        notice!(
                            "The memory connection or trust changed. Choose access again.",
                            "Изменилось подключение к памяти или доверие. Выберите доступ заново."
                        );
                        return Ok(MemoryDecision::ChooseAgain);
                    }
                }
                Err(e) => {
                    *current = MemoryMode::Off;
                    history.clear();
                    notice!(
                        "Could not check memory access. {e}",
                        "Не удалось проверить доступ к памяти. {e}"
                    );
                    return Ok(MemoryDecision::ChooseAgain);
                }
            }
        }
    }
    if let Some(key) = binding {
        if preferences::fingerprint(home, project).await.as_ref().ok() != Some(&key) {
            *current = MemoryMode::Off;
            history.clear();
            notice!(
                "The memory connection or trust changed. Choose access again.",
                "Изменилось подключение к памяти или доверие. Выберите доступ заново."
            );
            return Ok(MemoryDecision::ChooseAgain);
        }
        preferences::remember_memory(home, project, mode, &key).await?;
    }
    *current = mode;
    history.clear();
    eprintln!("{message}");
    Ok(MemoryDecision::Enabled)
}

/// Keep the pending task and attachment on this stack. No model or recall
/// request is made while the user is deciding, even in auto mode.
fn memory_choice() -> io::Result<Option<MemoryMode>> {
    let labels = [
        copy("Read only", "Только чтение"),
        copy("Full access", "Полный доступ"),
        copy("Hints", "Подсказки"),
        copy("Without memory", "Без памяти"),
        copy("Cancel task", "Отменить задачу"),
    ];
    loop {
        let data = serde_json::json!({"labels":labels,"numbered":false});
        crate::ui::dialog::output("choices", format_args!("{data}"));
        let Some(answer) = line(copy(
            "ZeroAIMemory · Folder linked. Choose memory access for this project. A confirmed choice is remembered.",
            "ZeroAIMemory · Папка привязана, но доступ ещё не выбран. Как работать с памятью? Подтверждённый выбор сохранится.",
        ))?
        else {
            return Ok(None);
        };
        match answer.as_str() {
            "Read only" | "Только чтение" | "1" => return Ok(Some(MemoryMode::Read)),
            "Full access" | "Полный доступ" | "2" => return Ok(Some(MemoryMode::Full)),
            "Hints" | "Подсказки" | "3" => return Ok(Some(MemoryMode::Hints)),
            "Without memory" | "Без памяти" | "4" => return Ok(Some(MemoryMode::Off)),
            "Cancel task" | "Отменить задачу" | "5" | "/exit" | "" => {
                return Ok(None);
            }
            _ => notice!(
                "Choose a memory mode or cancel the task.",
                "Выберите режим памяти или отмените задачу."
            ),
        }
    }
}

// Handed to a verified successor through a private pipe, never the project
// or the browser. Reopen configuration, trust and credentials independently.
#[derive(serde::Deserialize)]
struct Continuation {
    general: bool,
    chat_model: Option<String>,
    chat: crate::models::Chat,
    history: crate::dialogue::History,
    paused: Option<RunId>,
    fresh: bool,
    limit: Option<BudgetKind>,
}

async fn in_project(
    home: &Path,
    project: std::path::PathBuf,
) -> Result<Option<projects::Selection>, RunError> {
    let mut chat = crate::models::Chat::default();
    let mut chat_model = None;
    let _scheduled = crate::schedule::daemon::for_chat(home, &project)?;
    let mut general = false;
    let mut memory_mode = MemoryMode::Off;
    // Distinguish an explicit opt-out from the initial state of a fresh UI.
    let ui = crate::ui::dialog::connected();
    // Keep the project visible in the launching console, even when the
    // browser owns the conversation. Leave stdout for the sign-in link.
    if ui {
        std::eprintln!("ZeroAgent  ·  {}", plain(&project.to_string_lossy()));
    } else {
        eprintln!("ZeroAgent  ·  {}", plain(&project.to_string_lossy()));
    }
    let mut disconnected = ui && projects::disconnected(home, &project).unwrap_or(true);
    let mut without_memory = disconnected;
    // A form can request a prompt, never permission. Both values are scoped to
    // this project and are discarded on disconnect or project switch.
    let mut after_binding: Option<&'static str> = None;
    let mut show_picker = "";
    let mut ask_access: Option<&'static str> = None;
    let mut checked = false;
    let mut dialog = Dialog::default();
    let mut cfg = config(home)?;
    dialog.helper = crate::split::load(home, &project, &cfg)
        .await
        .unwrap_or_default();
    dialog.mode = match load_mode(home, &project).await {
        Ok(Some((mode, seq))) => {
            dialog.saved_mode = Some(seq);
            mode
        }
        Ok(None) => RunMode::Ask,
        Err(e) => {
            notice!(
                "Could not check the saved mode. Using ask. {e}",
                "Не удалось проверить сохранённый режим. Включён ask. {e}"
            );
            RunMode::Ask
        }
    };
    fn primary(cfg: &AgentConfig) -> Option<&za_llm::config::EndpointConfig> {
        let m = cfg.models.as_ref()?;
        m.roles
            .get("top")
            .or(m.default.as_ref())
            .and_then(|id| m.endpoint(id))
    }
    fn endpoint<'a>(
        cfg: &'a AgentConfig,
        id: &Option<String>,
    ) -> Option<&'a za_llm::config::EndpointConfig> {
        cfg.models
            .as_ref()?
            .endpoints
            .iter()
            .find(|ep| Some(&ep.id.0) == id.as_ref())
    }
    let initial = primary(&cfg);
    let mut model = initial.map(|ep| ep.id.0.clone());
    if ui {
        preferences::restore_model(home, &project, &cfg, &mut model).await?;
        if !disconnected {
            memory_mode = preferences::linked_memory(home, &project, &cfg).await?;
        }
    }
    if !ui {
        eprintln!(
            "{}  ·  /mode  ·  /model  ·  /help  ·  /exit",
            show_mode(dialog.mode)
        );
        if cfg.llama_url_fallback
            && initial.is_some_and(|ep| ep.id.0 == "local")
            && std::env::var(LLAMA_URL_ENV).map_or(true, |s| s.trim().is_empty())
        {
            notice!("Local model  {LOCAL}", "Локальная модель  {LOCAL}");
        } else if let Some(ep) = initial {
            notice!("Endpoint  {}", "Подключение  {}", model_label(ep));
        } else {
            notice!(
                "Select a model with /model before starting your first task.",
                "Перед первой задачей выберите модель через /model."
            );
        }

        if crate::terminal::enabled()
            && cfg.web.enabled
            && let Some(s) = &cfg.web.search
            && s.provider == crate::config::NATIVE_SEARCH
        {
            notice!(
                "Public search · DuckDuckGo, GitHub, Crossref{} · /network",
                "Публичный поиск · DuckDuckGo, GitHub, Crossref{} · /network",
                if s.native.firecrawl {
                    copy(" · Firecrawl fallback", " · резерв Firecrawl")
                } else {
                    ""
                }
            );
        }
        notice!(
            "Type a task and press Enter. To continue a paused task, enter /resume.",
            "Напишите задачу и нажмите Enter. Для продолжения отложенной задачи введите /resume."
        );
    }

    let publish = |general: bool,
                   mode: RunMode,
                   model: &Option<String>,
                   memory: &str,
                   bind: bool,
                   picker: &str,
                   connected: bool| {
        // The initial state is published before the browser pairs. A later
        // reload can also display that state in the other language.
        let (entry, entry_en) = if connected {
            ("Настройки ZeroAIMemory", "ZeroAIMemory settings")
        } else {
            ("Подключить ZeroAIMemory", "Connect ZeroAIMemory")
        };
        let view = serde_json::json!({"general":general,"project":plain(&project.to_string_lossy()),"mode":mode,"model":model,"memory":memory,"memory_en":crate::ui::labels::english(memory),"bind":bind,"picker":picker,"entry":entry,"entry_en":entry_en,"linked":connected});
        crate::ui::dialog::output("state", format_args!("{view}"));
    };
    if let Some(saved) = crate::ui::dialog::restore_conversation() {
        let saved: Continuation = serde_json::from_slice(&saved).map_err(io::Error::other)?;
        general = saved.general;
        chat = saved.chat;
        chat_model = saved
            .chat_model
            .or_else(|| chat.has_history().then(|| model.clone()).flatten());
        dialog.history = saved.history;
        dialog.paused = saved.paused;
        dialog.fresh = saved.fresh;
        dialog.limit = saved.limit;
    } else if ui
        && preferences::reopen_chat(
            home,
            &project,
            &cfg,
            model.as_deref(),
            memory_mode,
            &mut dialog.history,
        )
        .await
        .is_err()
    {
        notice!(
            "Cannot restore the last conversation. See /history.",
            "Не удалось восстановить диалог. Проверьте /history."
        );
    }
    if crate::ui::dialog::thread_id().is_some()
        && dialog.history.bookmark().is_none()
        && dialog.paused.is_none()
    {
        dialog.fresh = true;
    }
    let mut bookmark = (dialog.history.bookmark(), dialog.paused, dialog.fresh);
    'session: loop {
        if general && chat_model.is_none() {
            chat_model = model.clone();
        }
        let active_model = if general { &chat_model } else { &model };
        if disconnected {
            without_memory = true;
        }
        if crate::ui::dialog::connected() {
            crate::ui::dialog::connections(
                &cfg,
                active_model.as_deref(),
                general,
                &project,
                dialog
                    .helper
                    .as_ref()
                    .filter(|h| model.as_deref().is_some_and(|p| h.applies(&cfg, p)))
                    .map(|c| c.id.0.as_str()),
            );
            crate::ui::dialog::journal_project(
                (!general).then_some(&project),
                memory_mode,
                dialog.mode,
            );
            let configured =
                cfg.memory.as_ref().is_some_and(|m| m.enabled) && memory_token_from_env().is_some();
            let linked =
                configured && !disconnected && project.join(crate::memory::SOLUTION_FILE).is_file();
            let bind = configured
                && !without_memory
                && memory_mode == MemoryMode::Off
                && !project.join(crate::memory::SOLUTION_FILE).is_file();
            let memory = if ask_access.is_some() {
                "сервер настроен · подтвердите доступ"
            } else if memory_mode != MemoryMode::Off {
                memory_mode.label()
            } else if bind {
                "сервер настроен · выберите решение"
            } else if without_memory {
                "выключена для задач"
            } else if configured {
                "сервер настроен · выберите доступ"
            } else {
                "сервер не подключён"
            };
            let next = (dialog.history.bookmark(), dialog.paused, dialog.fresh);
            if bookmark != next && !general {
                let id = next.0.filter(|_| next.1.is_none() && !next.2);
                if preferences::remember_chat(home, &project, id).await.is_ok() {
                    bookmark = next;
                } else {
                    notice!(
                        "Could not save the conversation reference.",
                        "Не удалось сохранить ссылку на диалог."
                    );
                }
            }
            crate::ui::dialog::refresh_attention(
                home,
                (!general && !dialog.fresh).then_some(&project),
                dialog.paused.or(next.0),
            );
            crate::ui::dialog::save_conversation(|| {
                serde_json::to_vec(&serde_json::json!({
                    "general":general,"chat":chat,"chat_model":chat_model,"history":dialog.history,
                    "paused":dialog.paused,"fresh":dialog.fresh,"limit":dialog.limit
                }))
                .ok()
            });
            publish(
                general,
                dialog.mode,
                active_model,
                memory,
                bind,
                std::mem::take(&mut show_picker),
                linked,
            );
        }
        let prompt = copy("\nYou > ", "\nВы > ");
        let input = if let Some(command) = ask_access.take() {
            Some(crate::ui::dialog::UserLine {
                text: command.into(),
                attachment: None,
            })
        } else {
            match crate::ui::dialog::user_line(prompt) {
                Some(row) => row,
                None => terminal_line(
                    prompt,
                    crate::terminal::Kind::Task {
                        general,
                        project: project.clone(),
                        status: format!(
                            "{} · {} · {}",
                            active_model.as_deref().unwrap_or("—"),
                            show_mode(dialog.mode),
                            if general {
                                copy("chat", "чат")
                            } else {
                                copy("project", "проект")
                            }
                        ),
                    },
                )?
                .map(|text| crate::ui::dialog::UserLine {
                    text,
                    attachment: None,
                }),
            }
        };
        let Some(crate::ui::dialog::UserLine { text, attachment }) = input else {
            break;
        };
        if crate::ui::dialog::take_reset() {
            // Deleting the primary conversation reuses its worker and key.
            // Never hand its permissions to the replacement conversation.
            dialog
                .choose_mode(home, &project, RunMode::Ask, None)
                .await?;
            chat.clear();
            chat_model = None;
            general = false;
            dialog.fresh = false;
            bookmark.2 = false;
        }
        if attachment.is_some() && (text.is_empty() || text.starts_with(['/', '@'])) {
            notice!(
                "Attach a file to a regular project task.",
                "Добавьте файл к обычной задаче в проекте."
            );
            continue;
        }
        let mut limits = BudgetFlags::default();
        let first = text.split_whitespace().next().unwrap_or("");
        if matches!(first, "/project" | "/projects") {
            match projects::select(home, &project, &text) {
                Ok(Some(next)) => {
                    if next.path != project && crate::ui::dialog::connected() {
                        if crate::ui::open_project(next).is_err() {
                            notice!("Unable to open project", "Не удалось открыть проект");
                        }
                        continue;
                    }
                    notice!(
                        "Opened project  {}",
                        "Открыт проект  {}",
                        plain(&next.path.to_string_lossy())
                    );
                    return Ok(Some(next));
                }
                Ok(None) => {}
                Err(e) => notice!(
                    "Could not select project. {e}",
                    "Не удалось выбрать проект. {e}"
                ),
            }
            continue;
        }
        if let Some(key) = first.strip_prefix('@').filter(|key| !key.is_empty()) {
            if let Err(e) = Box::pin(projects::question(
                home,
                &project,
                key,
                text[first.len()..].trim(),
                model.clone(),
            ))
            .await
            {
                notice!(
                    "Could not ask the question. {e}",
                    "Не удалось задать вопрос. {e}"
                );
            }
            continue;
        }
        if text == "/chat" || text == "/back" {
            general = text == "/chat";
            // The browser switches transcripts on the next state event. A notice here
            // would be appended to the conversation the user just left.
            if crate::ui::dialog::connected() {
                continue;
            }
            if general {
                notice!(
                    "General chat has no project access. Web search follows your global settings. Use /new to clear the conversation, /projects to list projects or /back to return.",
                    "Общий разговор без доступа к проекту. Веб-поиск зависит от общих настроек. /new очистит разговор, /projects покажет список, /back вернёт к проекту."
                );
            } else {
                notice!(
                    "Back to project  {}",
                    "Возврат к проекту  {}",
                    plain(&project.to_string_lossy())
                );
            }
            continue;
        }
        if text == "/resources" {
            if let Err(e) = Box::pin(crate::resources::show(home, cfg.clone(), false, false)).await
            {
                eprintln!("{e}")
            }
            continue;
        }
        if general && !matches!(first, "" | "/exit" | "/quit" | "/help" | "/?" | "/model") {
            if text == "/new" {
                chat.clear();
                if crate::ui::dialog::connected() {
                    crate::ui::dialog::output("clear_chat", format_args!(""));
                }
                notice!("General chat cleared.", "Общий разговор очищен.");
            } else if first.starts_with('/') {
                notice!(
                    "Enter /back to work on the project.",
                    "Для работы с проектом введите /back."
                );
            } else if let Err(e) =
                Box::pin(chat.ask(home, &cfg, chat_model.clone(), text, attachment.as_deref()))
                    .await
            {
                notice!("Error. {e}", "Ошибка. {e}");
            }
            continue;
        }
        if first == "/packs" {
            if matches!(dialog.mode, RunMode::ReadOnly | RunMode::Plan) {
                notice!(
                    "Choose a mode that allows edits to install a skill.",
                    "Для установки навыка выберите режим с правкой файлов."
                );
                continue;
            }
            match Box::pin(crate::skills::pick_pack(
                home,
                &project,
                text[first.len()..].trim(),
            ))
            .await
            {
                Ok(None) => break,
                Ok(Some(true)) => {
                    checked = false;
                    dialog.history.clear();
                    memory_mode = MemoryMode::Off;
                    if dialog.saved_mode.take().is_some() || dialog.mode == RunMode::Unattended {
                        dialog.mode = RunMode::Ask;
                        notice!("Switched to ask mode.", "Включён режим ask.");
                    }
                }
                Ok(Some(false)) => {}
                Err(e) => eprintln!("{}", plain(&e.to_string())),
            }
            continue;
        }
        let explicit = if first == "/plan" {
            if text != "/plan" {
                notice!(
                    "Enter /plan without arguments to create a phased plan.",
                    "Введите /plan без параметров, чтобы составить план по фазам."
                );
                continue;
            }
            if matches!(dialog.mode, RunMode::ReadOnly | RunMode::Plan) {
                notice!(
                    "Verification requires a mode that allows commands. Select /mode ask.",
                    "Для запуска проверки нужен режим с командами. Выберите /mode ask."
                );
                continue;
            }
            let Some(task) = crate::phases::compose()? else {
                continue;
            };
            Some(task)
        } else if matches!(first, "/skills" | "/skill") {
            match crate::skills::terminal_skill(
                home,
                &project,
                text[first.len()..].trim(),
                first == "/skill",
            )
            .await
            {
                Ok(Some(task)) => Some(task),
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("{}", plain(&e.to_string()));
                    continue;
                }
            }
        } else {
            None
        };
        dialog.selected_status = None;
        dialog.refresh = None;
        let mut action = match text.as_str() {
            "" => continue,
            "/exit" | "/quit" => break,
            "/help" | "/?" => {
                if crate::terminal::enabled() {
                    notice!(
                        "↑ ↓ history · Ctrl+R search · Alt+Enter new line · Tab complete command\nDuring a task, Enter interrupts with a clarification and Tab queues it for the next step when available. Ctrl+C requests a pause.\nPress F2 or Tab when asked to focus an answer. Your draft is kept.",
                        "↑ ↓ история · Ctrl+R поиск · Alt+Enter новая строка · Tab дополнить команду\nВо время задачи при доступном вводе Enter прерывает ответ для уточнения, Tab ставит его в очередь к следующему шагу. Ctrl+C запрашивает паузу.\nПо приглашению нажмите F2 или Tab для перехода к ответу. Черновик сохранится."
                    );
                }
                eprintln!("{}", copy(include_str!("interactive/help.en.txt"), HELP));
                continue;
            }
            _ if first == "/split" => {
                let id = match text.strip_prefix("/split use ") {
                    Some(id) if !id.trim().is_empty() => {
                        let Some(trusted) =
                            trust(home, &project, true, &mut dialog.history).await?
                        else {
                            break;
                        };
                        if !trusted {
                            continue;
                        }
                        Some(id.trim())
                    }
                    None if text == "/split off" => None,
                    _ => {
                        notice!(
                            "Use /split use ID or /split off.",
                            "Введите /split use ID или /split off."
                        );
                        continue;
                    }
                };
                match crate::split::save(home, &project, &cfg, model.as_deref(), id).await {
                    Ok(helper) => {
                        dialog.helper = helper;
                        if let Some(id) = id {
                            notice!(
                                "Local helper {} enabled for this project. The main model delegates analysis. Cloud privacy checks run separately in bfg.",
                                "Локальный помощник {} включён для проекта. Основная модель может поручать ему анализ. Передачу данных в облако отдельно проверяет bfg.",
                                id
                            );
                        } else {
                            notice!(
                                "Work sharing disabled. Existing schedules are unchanged.",
                                "Разделение выключено. Сохранённые расписания не изменились."
                            );
                        }
                    }
                    Err(e) => notice!(
                        "Cannot save the helper setting. {e}",
                        "Не удалось сохранить выбор помощника. {e}"
                    ),
                }
                continue;
            }
            _ if first == "/model" => {
                crate::subscription::setup::merge(home, &mut cfg);
                let before = if general {
                    chat_model.clone()
                } else {
                    model.clone()
                };
                let mut selected = before.clone();
                let id = text[first.len()..].trim();
                if id.is_empty() {
                    if !select_model(&cfg, &mut selected)? {
                        break;
                    }
                } else if let Some(ep) = cfg
                    .models
                    .as_ref()
                    .and_then(|m| m.endpoints.iter().find(|ep| ep.id.0 == id))
                {
                    notice!(
                        "Endpoint for new tasks  {}",
                        "Подключение для новых задач  {}",
                        model_label(ep)
                    );
                    selected = Some(ep.id.0.clone());
                } else {
                    notice!(
                        "Unknown endpoint. Use /model to see available endpoints.",
                        "Нет такого подключения. Список доступен через /model."
                    );
                    continue;
                }
                if general {
                    if before != selected
                        && chat.has_history()
                        && let Some(new) = endpoint(&cfg, &selected)
                    {
                        let label = model_label(new);
                        let Some(share) = confirm(&message!(
                            "Share recent general chat messages with {label} on your next request? The conversation stays visible either way.",
                            "Передать недавние реплики общего разговора модели {label} со следующим запросом? Переписка останется на экране при любом выборе."
                        ))?
                        else {
                            break;
                        };
                        if !share {
                            chat.clear();
                        }
                    }
                    chat_model = selected;
                    continue;
                }
                model = selected;
                if before != model {
                    let mut carry = false;
                    if dialog.history.transferable()
                        && let (Some(old), Some(new)) =
                            (endpoint(&cfg, &before), endpoint(&cfg, &model))
                    {
                        let label = model_label(new);
                        let Some(yes) = confirm(&message!(
                            "Continue with {label}? Share recent messages and the original goal on your next request. No permissions transfer. Choose No to start fresh.",
                            "Продолжить с {label}? Следующий запрос передаст исходную цель и недавние реплики. Разрешения не переносятся. Выберите «Нет» для нового диалога."
                        ))?
                        else {
                            break;
                        };
                        if yes {
                            dialog.history.transfer(old, new);
                            carry = true;
                        }
                    }
                    if !carry {
                        dialog.history.clear();
                    }
                }
                if before != model || !id.is_empty() {
                    preferences::remember_model(home, &project, &cfg, model.as_deref()).await;
                }
                continue;
            }
            "/mode save" if dialog.mode == RunMode::Unattended => {
                notice!(
                    "Don't ask stays in this conversation. It cannot be the folder default.",
                    "«Не спрашивать» сохраняется в этом диалоге. Назначить его для всей папки нельзя."
                );
                continue;
            }
            "/mode save" | "/mode auto save" => {
                let selected = if text == "/mode auto save" {
                    RunMode::Auto
                } else {
                    dialog.mode
                };
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if !trusted {
                    continue;
                }
                let Some(save) = confirm(&message!(
                    "Remember “{}” for future sessions in this folder?",
                    "Запомнить «{}» для следующих запусков в этой папке?",
                    show_mode(selected)
                ))?
                else {
                    break;
                };
                if save {
                    let store = run::open_existing(home, &project).await?;
                    if !trust_check(&store, &project).await?.trusted {
                        notice!(
                            "Trust changed. Mode was not saved.",
                            "Доверие изменилось. Режим не сохранён."
                        );
                        continue;
                    }
                    let row = store
                        .append_audit(AuditNew {
                            actor: "user".to_owned(),
                            action: audit_action::TERMINAL_MODE.to_owned(),
                            target: run::display_path(&project),
                            payload: serde_json::json!({ "mode": selected }),
                        })
                        .await?;
                    if crate::ui::dialog::connected() {
                        dialog.choose_mode(home, &project, selected, None).await?;
                    } else {
                        dialog.mode = selected;
                        dialog.saved_mode = Some(row.seq);
                    }
                    notice!(
                        "Mode saved for this folder until trust changes or is revoked.",
                        "Режим сохранён для этой папки до изменения или отзыва доверия."
                    );
                }
                continue;
            }
            s if s == "/mode" || s.starts_with("/mode ") => {
                let next = if s == "/mode" {
                    let Some(next) = select_mode(dialog.mode)? else {
                        break;
                    };
                    next
                } else if let Some(next) = parse_mode(s[6..].trim()) {
                    next
                } else {
                    notice!(
                        "Unknown mode. Enter /mode to choose one.",
                        "Неизвестный режим. Введите /mode для выбора."
                    );
                    continue;
                };
                if next == RunMode::Unattended {
                    if trust(home, &project, true, &mut dialog.history).await? == Some(true) {
                        dialog.choose_mode(home, &project, next, None).await?;
                        notice!(
                            "Don't ask in this conversation. Includes local work outside the project and one-time actions on selected nodes. Critical actions and explicit node, group and project rules still apply.",
                            "Не спрашивать в этом диалоге. Доступны локальные команды и файлы вне проекта и разовые действия на выбранных узлах. Сохраняются проверки критичных действий и явные правила узлов, групп и проекта."
                        );
                    }
                    continue;
                }
                dialog.choose_mode(home, &project, next, None).await?;
                notice!(
                    "This conversation will use “{}”. Enter /mode save for a folder default.",
                    "В этом диалоге выбрано «{}». Для всей папки — /mode save.",
                    show_mode(dialog.mode)
                );
                continue;
            }
            "/trust" => {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                checked = true;
                if !trusted {
                    memory_mode = MemoryMode::Off;
                } else if ui && !without_memory {
                    memory_mode = preferences::linked_memory(home, &project, &cfg).await?;
                }
                continue;
            }
            "/untrust" => {
                if !run::journal_dir(home, &project)?
                    .join(run::JOURNAL_FILE)
                    .is_file()
                {
                    notice!(
                        "This folder has not been trusted yet.",
                        "Этой папке доверие ещё не выдавалось."
                    );
                    continue;
                }
                let Some(yes) = confirm(copy(
                    "Revoke trust for this folder?",
                    "Отозвать доверие к этой папке?",
                ))?
                else {
                    break;
                };
                if yes {
                    match crate::trust::cmd_trust(home, &project, true).await {
                        Ok(_) => {
                            after_binding = None;
                            checked = true;
                            memory_mode = MemoryMode::Off;
                            dialog.helper = None;
                            dialog.history.clear();
                            if dialog.saved_mode.take().is_some()
                                || dialog.mode == RunMode::Unattended
                            {
                                dialog.mode = RunMode::Ask;
                                notice!("Switched to ask mode.", "Включён режим ask.");
                            }
                        }
                        Err(e) => notice!(
                            "Could not revoke trust. {e}",
                            "Не удалось отозвать доверие. {e}"
                        ),
                    }
                }
                continue;
            }
            s if first == "/schedule" => {
                if matches!(s, "/schedule add" | "/schedule monitor") {
                    let Some(trusted) = trust(home, &project, true, &mut dialog.history).await?
                    else {
                        break;
                    };
                    if !trusted {
                        continue;
                    }
                }
                let helper = dialog
                    .helper
                    .as_ref()
                    .filter(|h| model.as_deref().is_some_and(|p| h.applies(&cfg, p)));
                if let Err(e) = Box::pin(crate::schedule::interactive(
                    home,
                    &project,
                    s["/schedule".len()..].trim(),
                    model.clone(),
                    helper,
                ))
                .await
                {
                    notice!(
                        "Could not run the schedule command. {e}",
                        "Не удалось выполнить команду расписания. {e}"
                    );
                }
                continue;
            }
            "/memory project disconnect" if ui => {
                if confirm(copy(
                    "Disconnect memory for this folder in bfg UI, including after restart? The solution, link file and other projects will be kept.",
                    "Отключить память этой папки в bfg UI, в том числе после перезапуска? Решение, файл привязки и другие проекты сохранятся.",
                ))? == Some(true)
                {
                    if projects::disconnect(home, &project, true).is_err() {
                        notice!(
                            "Could not save this preference.",
                            "Не удалось сохранить настройку."
                        );
                        continue;
                    }
                    disconnected = true;
                    without_memory = true;
                    memory_mode = MemoryMode::Off;
                    after_binding = None;
                    dialog.history.clear();
                    notice!("Project memory disconnected.", "Память проекта отключена.");
                }
                continue;
            }
            cmd if ui && cmd.starts_with("/memory project ") => {
                let options: Vec<_> = cmd.split_whitespace().skip(2).collect();
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if !trusted {
                    continue;
                }
                if options == ["trust"] {
                    if !without_memory {
                        memory_mode = preferences::linked_memory(home, &project, &cfg).await?;
                    }
                    if memory_mode == MemoryMode::Off {
                        show_picker = "setup";
                    }
                    continue;
                }
                let [access, target, transfer] = options.as_slice() else {
                    continue;
                };
                let mode = match *access {
                    "full" => MemoryMode::Full,
                    "read" => MemoryMode::Read,
                    "hints" => MemoryMode::Hints,
                    _ => continue,
                };
                if !matches!(*transfer, "keep" | "transfer")
                    || (*transfer == "transfer" && mode != MemoryMode::Full)
                {
                    continue;
                }
                let solution = project.join(crate::memory::SOLUTION_FILE);
                let result = if *target == "new" {
                    if solution.symlink_metadata().is_ok()
                        || confirm(copy(
                            "Create a ZeroAIMemory solution named after this folder and write .zeroaimemory/solution.toml?",
                            "Создать новое решение ZeroAIMemory по имени папки и записать .zeroaimemory/solution.toml?",
                        ))? != Some(true)
                    {
                        continue;
                    }
                    crate::memory::init(home, &project, None)
                        .await
                        .map(|()| true)
                } else if let Ok(id) = uuid::Uuid::parse_str(target) {
                    crate::memory::link_existing(home, &project, id).await
                } else if *target == "current" && solution.is_file() {
                    Ok(true)
                } else {
                    continue;
                };
                match result {
                    Err(e) => {
                        eprintln!("{e}");
                        continue;
                    }
                    Ok(false) => continue,
                    Ok(true) => {}
                }
                after_binding = None;
                let allowed = if mode == memory_mode && *target == "current" {
                    matches!(
                        crate::memory::project_access_for_ui(home, &project).await,
                        Ok(crate::memory::UiAccess::Writable)
                    ) && mode == MemoryMode::Full
                } else {
                    false
                };
                if !allowed
                    && !matches!(
                        request_memory(
                            home,
                            &project,
                            mode,
                            &mut memory_mode,
                            &mut dialog.history,
                            false
                        )
                        .await?,
                        MemoryDecision::Enabled
                    )
                {
                    continue;
                }
                if disconnected && projects::disconnect(home, &project, false).is_err() {
                    memory_mode = MemoryMode::Off;
                    notice!(
                        "Could not save this preference.",
                        "Не удалось сохранить настройку."
                    );
                    continue;
                }
                disconnected = false;
                without_memory = false;
                if *transfer == "transfer" {
                    show_picker = "transfer"
                }
                continue;
            }
            cmd if cmd == "/memory bind" || cmd.starts_with("/memory bind ") => {
                let Ok(id) = uuid::Uuid::parse_str(cmd.trim_start_matches("/memory bind").trim())
                else {
                    notice!(
                        "Enter a solution ID after /memory bind.",
                        "Укажите идентификатор решения после /memory bind."
                    );
                    continue;
                };
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if trusted {
                    match crate::memory::link_existing(home, &project, id).await {
                        Err(e) => eprintln!("{e}"),
                        Ok(false) => {}
                        Ok(true) => {
                            dialog.history.clear();
                            memory_mode = MemoryMode::Off;
                            without_memory = false;
                            ask_access = after_binding.take();
                        }
                    }
                }
                continue;
            }
            "/memory init" => {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if trusted
                    && confirm(copy(
                        "Create a ZeroAIMemory solution named after this folder and write .zeroaimemory/solution.toml?",
                        "Создать новое решение ZeroAIMemory по имени папки и записать .zeroaimemory/solution.toml?",
                    ))? == Some(true)
                {
                    if let Err(e) = crate::memory::init(home, &project, None).await {
                        eprintln!("{e}");
                    } else {
                        dialog.history.clear();
                        memory_mode = MemoryMode::Off;
                        without_memory = false;
                        ask_access = after_binding.take();
                    }
                }
                continue;
            }
            "/memory document" => {
                notice!(
                    "Try /memory document docs/data.csv or /memory document --index docs/data.csv",
                    "Пример /memory document docs/замеры.csv или /memory document --index docs/замеры.csv"
                );
                continue;
            }
            s if s.starts_with("/memory document ") => {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if trusted {
                    let path = s["/memory document ".len()..].trim();
                    let (index, path) = match path.strip_prefix("--index ") {
                        Some(p) => (true, p.trim()),
                        None => (false, path),
                    };
                    let dest = if index {
                        copy(
                            "to a ZeroAIMemory note that solution agents can search and read",
                            "в заметку ZeroAIMemory для поиска и чтения агентами решения",
                        )
                    } else {
                        copy(
                            "as an immutable ZeroAIMemory report",
                            "в неизменяемом отчёте ZeroAIMemory",
                        )
                    };
                    match crate::memory::upload_document(home, &project, path, index, || {
                        Ok(confirm(&message!("Send the entire file “{}” {dest}? Personal data will be included.", "Отправить «{}» целиком {dest}? Личные данные будут переданы вместе с файлом.",
                            plain(path)
                        ))? == Some(true))
                    }).await {
                        Ok(Some(summary)) => eprintln!("{summary}"),
                        Ok(None) => (),
                        Err(e) => eprintln!("{e}"),
                    }
                }
                continue;
            }
            "/memory report" => {
                notice!(
                    "Try /memory report docs/results.md | img/plot.png | data.csv",
                    "Пример /memory report docs/итог.md | img/график.png | замеры.csv"
                );
                continue;
            }
            s if s.starts_with("/memory report ") => {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                let mut files = s["/memory report ".len()..].split('|').map(str::trim);
                let path = files.next().unwrap_or_default();
                let attachments: Vec<_> = files.map(str::to_owned).collect();
                if path.is_empty()
                    || attachments.iter().any(String::is_empty)
                    || s.chars().any(za_core::text::hidden_char)
                {
                    notice!(
                        "Separate the Markdown file and attachment paths with | and omit empty names.",
                        "Укажите Markdown и пути вложений через | без пустых имён."
                    );
                    continue;
                }
                let mask = za_memory::process_mask(memory_token_from_env().as_ref()).current();
                if mask.mask_counted(s).1 > 0 {
                    notice!(
                        "Upload cancelled. A path may contain a secret.",
                        "Отправка отменена, в пути есть признаки секрета."
                    );
                    continue;
                }
                if trusted
                    && confirm(&message!(
                        "Send “{}” as an immutable ZeroAIMemory report and allow linked attachments ({})? Check the contents for secrets.",
                        "Отправить в ZeroAIMemory неизменяемый отчёт «{}» и разрешить вложения по ссылкам ({})? Проверьте содержимое на секреты.",
                        plain(path),
                        if attachments.is_empty() {
                            copy("none", "нет").into()
                        } else {
                            plain(&attachments.join(" | "))
                        }
                    ))? == Some(true)
                {
                    match crate::memory::upload_report(home, &project, path, &attachments).await {
                        Ok(summary) => eprintln!("{summary}"),
                        Err(e) => eprintln!("{e}"),
                    }
                }
                continue;
            }
            "/memory verify" => {
                notice!(
                    "Enter a path relative to the project root, e.g. /memory verify src/main.rs",
                    "Укажите путь от корня проекта, например /memory verify src/main.rs"
                );
                continue;
            }
            s if s == "/memory check" || s.starts_with("/memory verify ") => {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                let file = s.strip_prefix("/memory verify ").map(str::trim);
                let ask = match file {
                    Some(p) => message!("Have you checked the entries against “{}”? Confirm all references to the file and its symbols in ZeroAIMemory?", "Вы сверили записи с файлом «{}»? Подтвердить все ссылки на него и его символы в ZeroAIMemory?",
                        plain(p)
                    ),
                    None => copy("Send paths, symbol names and hashes to ZeroAIMemory, check references and mark stale ones?", "Сверить ссылки в ZeroAIMemory, отправить пути, имена символов и хэши и отметить устаревшие ссылки?").to_owned(),
                };
                if trusted && confirm(&ask)? == Some(true) {
                    let result = match file {
                        Some(p) => crate::memory::verify_refs(home, &project, p).await,
                        None => crate::memory::check_refs(home, &project).await,
                    };
                    match result {
                        Ok(summary) => eprintln!("{summary}"),
                        Err(e) => eprintln!("{e}"),
                    }
                }
                continue;
            }
            "/memory sync off" => {
                match crate::memory::sync::set_auto(home, &project, false).await {
                    Ok(()) => notice!(
                        "Background code map updates disabled.",
                        "Фоновое обновление карты выключено."
                    ),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            "/memory sync" | "/memory sync auto" | "/memory sync transfer" => {
                let transfer = text == "/memory sync transfer";
                if transfer && (!ui || memory_mode != MemoryMode::Full || disconnected) {
                    continue;
                }
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if transfer && trusted {
                    show_picker = "transfer";
                }
                let auto = text == "/memory sync auto";
                let ask = if auto {
                    copy(
                        "Update the code map in the background and check dependencies before edits in new full-memory tasks until trust changes?",
                        "Обновлять карту в фоне и проверять зависимости по ней перед правкой в новых задачах с полной памятью до изменения доверия?",
                    )
                } else {
                    copy(
                        "Update the ZeroAIMemory code map using zam?",
                        "Обновить карту в ZeroAIMemory через zam?",
                    )
                };
                if trusted
                    && confirm(&message!(
                        "{ask} This sends paths, names, references, hashes and permitted signatures. Deleted files will be removed from the map.",
                        "{ask} Будут отправлены пути, имена, ссылки, хэши и разрешённые настройками сигнатуры. Исчезнувшие файлы удалятся из карты."
                    ))? == Some(true)
                {
                    let result = if auto {
                        crate::memory::sync::set_auto(home, &project, true)
                            .await
                            .map(|()| {
                                copy("Background code map updates enabled. Enter /memory sync off to disable.", "Фоновое обновление карты включено. Отключить — /memory sync off.")
                                    .to_owned()
                            })
                    } else {
                        crate::memory::sync_code(home, &project).await
                    };
                    if transfer {
                        show_picker = if result.is_ok() {
                            "transfer-synced"
                        } else {
                            "transfer-failed"
                        };
                    }
                    match result {
                        Ok(summary) => eprintln!("{summary}"),
                        Err(e) => eprintln!("{e}"),
                    }
                }
                continue;
            }
            "/settings refresh" if crate::ui::dialog::connected() => {
                match config(home) {
                    Ok(fresh) => {
                        let target = primary(&fresh);
                        if primary(&cfg).map(|ep| &ep.id) != target.map(|ep| &ep.id) {
                            // Never switch to a cloud destination merely by removing
                            // the local port. An explicit selection is required.
                            let selected = target.filter(|ep| ep.pool() == za_llm::PoolKind::Local);
                            model = selected.map(|ep| ep.id.0.clone());
                            if let Some(ep) = selected {
                                notice!(
                                    "Endpoint for new tasks  {}",
                                    "Подключение для новых задач  {}",
                                    model_label(ep)
                                );
                            } else {
                                notice!(
                                    "Choose a model in settings before starting a new task.",
                                    "Перед новой задачей выберите модель в настройках."
                                );
                            }
                            dialog.history.clear();
                        }
                        if endpoint(&cfg, &chat_model) != endpoint(&fresh, &chat_model) {
                            chat.clear();
                            chat_model = None;
                        }
                        cfg = fresh;
                        dialog.helper = crate::split::load(home, &project, &cfg)
                            .await
                            .unwrap_or_default();
                        notice!(
                            "Settings applied to new tasks in this window.",
                            "Настройки применены к новым задачам этого окна."
                        );
                    }
                    Err(_) => notice!(
                        "Could not update settings. Check the configuration.",
                        "Не удалось обновить настройки. Проверьте конфигурацию."
                    ),
                }
                continue;
            }
            "/memory setup"
            | "/memory setup project"
            | "/memory setup read"
            | "/memory setup full"
            | "/memory setup hints" => {
                if crate::ui::dialog::connected() {
                    cfg = config(home)?;
                    memory_mode = MemoryMode::Off;
                    without_memory = false;
                    after_binding = None;
                    dialog.history.clear();
                    if cfg.memory.as_ref().is_some_and(|m| m.enabled)
                        && memory_token_from_env().is_some()
                    {
                        notice!(
                            "Connected to ZeroAIMemory. Server reachable and token accepted.",
                            "Подключение ZeroAIMemory проверено. Сервер доступен, токен принят."
                        );
                        let requested = match text.as_str() {
                            "/memory setup read" => Some("/memory read"),
                            "/memory setup full" => Some("/memory full"),
                            "/memory setup hints" => Some("/memory hints"),
                            _ => None,
                        };
                        if text == "/memory setup project" {
                            show_picker = "setup";
                        } else if requested.is_none() {
                            notice!(
                                "Only the server is connected. Choose project access under Settings → ZeroAIMemory.",
                                "Подключён только сервер. Для работы с памятью выберите доступ в «Настройки → ZeroAIMemory»."
                            );
                        } else if project.join(crate::memory::SOLUTION_FILE).is_file() {
                            ask_access = requested;
                        } else {
                            after_binding = requested;
                            notice!(
                                "Select Memory at the bottom of the window or open Settings → Project solution. Confirm memory access after linking.",
                                "Нажмите «Память» внизу окна или откройте «Настройки → Решение проекта». После привязки подтвердите выбранный доступ к памяти."
                            );
                        }
                    } else {
                        notice!("Memory disconnected.", "Подключение памяти отключено.");
                    }
                } else if !setup::setup(home, &mut cfg)? {
                    break;
                }
                continue;
            }
            cmd if cmd == "/memory feedback" || cmd.starts_with("/memory feedback ") => {
                let mut args = cmd.split_whitespace().skip(2);
                let parsed = args.next().map(uuid::Uuid::parse_str).transpose();
                let (Ok(id), choice) = (parsed, args.collect::<Vec<_>>()) else {
                    notice!(
                        "Enter a run ID after /memory feedback.",
                        "После /memory feedback укажите ID запуска."
                    );
                    continue;
                };
                let choice = match choice.as_slice() {
                    [] => None,
                    [entry, value] if memory_mode == MemoryMode::Full => Some((*entry, *value)),
                    [_, _] => {
                        notice!(
                            "Enable /memory full to send feedback.",
                            "Для отправки оценки включите /memory full."
                        );
                        continue;
                    }
                    _ => {
                        notice!(
                            "Use /memory feedback [ID [REFERENCE useful|useless]].",
                            "Введите /memory feedback [ID [ССЫЛКА useful|useless]]."
                        );
                        continue;
                    }
                };
                match crate::memory::feedback::feedback(home, &project, id.map(RunId), choice).await
                {
                    Ok(report) => eprintln!("{report}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            cmd if cmd == "/memory session" || cmd.starts_with("/memory session ") => {
                let arg = cmd["/memory session".len()..].trim();
                let Ok(id) = (!arg.is_empty())
                    .then(|| uuid::Uuid::parse_str(arg))
                    .transpose()
                else {
                    notice!(
                        "Use /memory session or /memory session ID with a run ID.",
                        "Введите /memory session или /memory session ID с идентификатором запуска."
                    );
                    continue;
                };
                match crate::inspect::memory_session(home, &project, id.map(RunId)).await {
                    Ok(link) => {
                        if !crate::ui::dialog::output("memory_session", format_args!("{link}")) {
                            eprintln!("{link}");
                        }
                    }
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            cmd if cmd == "/memory activity" || cmd.starts_with("/memory activity ") => {
                let mut args = cmd.split_whitespace().skip(2);
                let run = args.next().map(uuid::Uuid::parse_str).transpose();
                let before = args
                    .next()
                    .map(str::parse::<std::num::NonZeroU64>)
                    .transpose();
                let (Ok(run), Ok(before), None) = (run, before, args.next()) else {
                    notice!(
                        "Use /memory activity [ID [N]] with a run ID and a positive event number N.",
                        "Введите /memory activity [ID [N]], где ID — запуск, N — положительный номер события."
                    );
                    continue;
                };
                match crate::inspect::memory_activity(
                    home,
                    &project,
                    run.map(RunId),
                    before.map(u64::from),
                    false,
                )
                .await
                {
                    Ok(report) => eprintln!("{report}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            "/memory outbox" | "/memory retry" => {
                let stats = match crate::memory::queue_stats(home, &project).await {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("{e}");
                        continue;
                    }
                };
                notice!(
                    "Pending {} · Errors {}{}",
                    "Ожидают отправки {} · Ошибки {}{}",
                    stats.pending,
                    stats.failed,
                    crate::memory::queue_warning(&stats)
                );
                if crate::ui::dialog::connected() && (stats.pending > 0 || stats.failed > 0) {
                    notice!(
                        "Open Settings → Memory queue to inspect entries and errors.",
                        "Откройте «Настройки → Очередь памяти», чтобы посмотреть записи и причины ошибок."
                    );
                } else if stats.warn || stats.failed > 0 {
                    notice!(
                        "Check the queue with bfg memory outbox --project . list in the terminal.",
                        "Проверьте очередь в терминале через bfg memory outbox --project . list"
                    );
                }
                if stats.pending == 0 {
                    notice!("No entries to send.", "Нет записей для отправки.");
                } else if text == "/memory outbox" {
                    if crate::ui::dialog::connected() {
                        notice!(
                            "Choose Send queue in the ZeroAIMemory menu to retry.",
                            "Для повтора выберите «Отправить очередь» в меню ZeroAIMemory."
                        );
                    } else {
                        notice!(
                            "Enter /memory retry to retry.",
                            "Повторить отправку можно через /memory retry."
                        );
                    }
                } else {
                    match confirm(copy(
                        "Send pending project entries to ZeroAIMemory? Only entries with valid access and unchanged trust will be sent.",
                        "Отправить ожидающие записи проекта в ZeroAIMemory? Будут отправлены только записи с действующим доступом и исходным доверием.",
                    ))? {
                        None => break,
                        Some(false) => notice!("Sending cancelled.", "Отправка отменена."),
                        Some(true) => {
                            if let Err(e) = crate::memory::outbox(
                                home,
                                &project,
                                crate::memory::OutboxAction::Retry,
                            )
                            .await
                            {
                                eprintln!("{e}");
                            }
                        }
                    }
                }
                continue;
            }
            "/memory status" => {
                if crate::ui::dialog::connected() {
                    let previous = memory_mode;
                    // A probe may suspend a grant. Only an explicit user choice changes
                    // the persistent preference. Restore it only on a matching live reply.
                    let saved = if !without_memory && memory_mode == MemoryMode::Off {
                        preferences::restore_memory(home, &project, &cfg).await?
                    } else {
                        MemoryMode::Off
                    };
                    if let Err(e) =
                        crate::memory::ui_status(home, &project, &mut memory_mode, saved).await
                    {
                        notice!(
                            "Could not check memory access. {e}",
                            "Не удалось проверить доступ к памяти. {e}"
                        );
                    }
                    if previous != memory_mode {
                        dialog.history.clear();
                    }
                    continue;
                }
                notice!(
                    "Memory mode · {}",
                    "Режим памяти · {}",
                    match memory_mode {
                        MemoryMode::Full => copy("full", "полный"),
                        MemoryMode::Read => copy("read only", "только чтение"),
                        MemoryMode::Hints => copy("hints", "подсказки"),
                        MemoryMode::Off => copy("off", "выключена"),
                    }
                );
                if let Err(e) = crate::memory::status(home, &project, false).await {
                    eprintln!("{e}");
                }
                continue;
            }
            "/memory" | "/memory hints" | "/memory full" | "/memory read" | "/memory off" => {
                after_binding = None;
                if text == "/memory off" || (text == "/memory" && memory_mode != MemoryMode::Off) {
                    if ui {
                        preferences::remember_memory(home, &project, MemoryMode::Off, "").await?;
                    }
                    memory_mode = MemoryMode::Off;
                    without_memory = true;
                    dialog.history.clear();
                    notice!(
                        "Memory disabled for new tasks.",
                        "Память выключена для новых задач."
                    );
                    continue;
                }
                if !cfg.memory.as_ref().is_some_and(|m| m.enabled)
                    || memory_token_from_env().is_none()
                {
                    if crate::ui::dialog::connected() {
                        notice!(
                            "Open Connect in the ZeroAIMemory menu and enter the server URL and token.",
                            "Откройте «Подключить» в меню ZeroAIMemory и укажите адрес и токен."
                        );
                    } else {
                        notice!(
                            "Hints require [memory] in ZA_HOME/config.toml and a separate ZA_MEMORY_TOKEN. Enter /memory setup.",
                            "Для подсказок нужны [memory] в ZA_HOME/config.toml и отдельный ZA_MEMORY_TOKEN. Введите /memory setup."
                        );
                    }
                    continue;
                }
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                checked = true;
                if !trusted {
                    continue;
                }
                let mode = match text.as_str() {
                    "/memory full" => MemoryMode::Full,
                    "/memory read" => MemoryMode::Read,
                    _ => MemoryMode::Hints,
                };
                without_memory = false;
                if crate::ui::dialog::connected()
                    && !project.join(crate::memory::SOLUTION_FILE).is_file()
                {
                    memory_mode = MemoryMode::Off;
                    dialog.history.clear();
                    after_binding = Some(match mode {
                        MemoryMode::Full => "/memory full",
                        MemoryMode::Read => "/memory read",
                        _ => "/memory hints",
                    });
                    show_picker = match mode {
                        MemoryMode::Full => "full",
                        MemoryMode::Read => "read",
                        _ => "hints",
                    };
                    notice!(
                        "Link this folder to a solution first. Confirm access after linking.",
                        "Сначала привяжите решение к текущей папке. После привязки подтвердите доступ."
                    );
                    continue;
                }
                match request_memory(
                    home,
                    &project,
                    mode,
                    &mut memory_mode,
                    &mut dialog.history,
                    false,
                )
                .await?
                {
                    MemoryDecision::Closed => break,
                    MemoryDecision::Enabled if disconnected => {
                        if projects::disconnect(home, &project, false).is_ok() {
                            disconnected = false
                        } else {
                            memory_mode = MemoryMode::Off;
                            notice!(
                                "Could not save this preference.",
                                "Не удалось сохранить настройку."
                            )
                        }
                    }
                    _ => {}
                }
                continue;
            }
            "/new" => {
                dialog.history.clear();
                dialog.paused = None;
                dialog.limit = None;
                dialog.fresh = true;
                notice!(
                    "New conversation. Folder and settings retained.",
                    "Новый разговор. Папка и настройки сохранены."
                );
                continue;
            }
            "/checkpoints prune" | "/checkpoints prune --all" => {
                if let Err(e) =
                    crate::checkpoints::cmd_prune(home, &project, text.ends_with(" --all")).await
                {
                    eprintln!("{e}");
                }
                continue;
            }
            "/checkpoints" => {
                if let Err(e) = crate::checkpoints::cmd_list(home, &project, false).await {
                    eprintln!("{e}");
                }
                continue;
            }
            cmd if first == "/utility" => {
                let result = Box::pin(crate::memory::registry::execute(
                    home,
                    &project,
                    cmd[first.len()..].trim(),
                    memory_mode,
                    dialog.mode,
                ))
                .await;
                match result {
                    Ok(text) => eprintln!("{text}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            cmd if matches!(
                first,
                "/file" | "/files" | "/migrations" | "/articles" | "/study" | "/checks"
            ) =>
            {
                let Some(trusted) = trust(home, &project, true, &mut dialog.history).await? else {
                    break;
                };
                if trusted {
                    let arg = cmd[first.len()..].trim();
                    if first == "/migrations" {
                        let input;
                        let database = if arg.is_empty() {
                            let Some(value) = form_line(copy(
                                "SQLite path relative to the project root, e.g. data/app.db (Enter to cancel) ",
                                "Путь к SQLite от корня проекта, например data/app.db (Enter — отмена) ",
                            ))?
                            else {
                                continue;
                            };
                            input = value;
                            if input.trim().is_empty() {
                                continue;
                            }
                            input.trim()
                        } else {
                            arg
                        };
                        let report = crate::migrations::preview(home, &project, database).await;
                        eprintln!("{}", report.render(false));
                        continue;
                    }
                    let secrets = crate::secret::StoreSecrets::unrevealed(
                        &cfg,
                        memory_token_from_env().as_ref(),
                    );
                    if first == "/checks" {
                        match Box::pin(crate::memory::checks::execute(
                            home,
                            &project,
                            arg,
                            memory_mode,
                            dialog.mode,
                            secrets,
                        ))
                        .await
                        {
                            Ok(report) => eprintln!("{report}"),
                            Err(message) => eprintln!("{message}"),
                        }
                        continue;
                    }
                    if first == "/study" {
                        if matches!(dialog.mode, RunMode::ReadOnly | RunMode::Plan) {
                            notice!(
                                "Choose a mode with write access to save the report.",
                                "Для сохранения отчёта переключитесь в режим с правом записи."
                            );
                            continue;
                        }
                        match study::execute(home, &project, arg, secrets).await {
                            Ok(report) => eprintln!("{report}"),
                            Err(message) => eprintln!("{message}"),
                        }
                        continue;
                    }
                    if first == "/articles" {
                        let store = run::open_existing(home, &project).await?;
                        if !trust_check(&store, &project).await?.trusted {
                            notice!("Project trust changed.", "Доверие к проекту изменилось.");
                            continue;
                        }
                        match Box::pin(articles::execute(&store, home, &project, arg, secrets))
                            .await
                        {
                            Ok(report) => eprintln!("{report}"),
                            Err(message) => eprintln!("{message}"),
                        }
                        continue;
                    }
                    let output = files::show(home, &project, first == "/files", arg, secrets).await;
                    eprintln!("{output}");
                }
                continue;
            }
            cmd if matches!(
                first,
                "/cost" | "/stats" | "/inspect" | "/network" | "/evidence"
            ) =>
            {
                let id = cmd[first.len()..].trim();
                let (id, memory) = match id.split_once(' ').unwrap_or((id, "")) {
                    ("memory", rest) if first == "/cost" => (rest.trim(), true),
                    _ => (id, false),
                };
                let selected = if id.is_empty() {
                    None
                } else if let Ok(id) = uuid::Uuid::parse_str(id) {
                    Some(RunId(id))
                } else {
                    notice!(
                        "Use {first} or {first} ID with a run ID.",
                        "Введите {first} или {first} ID с идентификатором запуска."
                    );
                    continue;
                };
                let report = if first == "/cost" {
                    crate::inspect::cost(home, &project, selected, None, false, memory).await
                } else {
                    use crate::inspect::Summary;
                    let kind = match first {
                        "/network" => Summary::Network,
                        "/evidence" => Summary::Evidence,
                        "/stats" => Summary::Metrics,
                        _ => Summary::Context,
                    };
                    crate::inspect::summary(home, &project, selected, kind).await
                };
                match report {
                    Ok(text) => eprintln!("{text}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            "/backups" => {
                if matches!(dialog.mode, RunMode::ReadOnly | RunMode::Plan) {
                    notice!(
                        "Choose a mode with edit access to manage backups.",
                        "Для работы с копиями выберите режим с правкой файлов."
                    );
                    continue;
                }
                match backups::manage(home, &project).await {
                    Ok(false) => break,
                    Ok(true) => {}
                    Err(_) => notice!(
                        "Could not process the backup. Check the journal, free space and snapshot integrity.",
                        "Не удалось обработать копию. Проверьте журнал, свободное место и целостность снимка."
                    ),
                }
                continue;
            }
            cmd if first == "/journal" => {
                let arg = cmd[first.len()..].trim();
                let before = if arg.is_empty() {
                    None
                } else if let Ok(n @ 1..) = arg.parse::<u64>() {
                    Some(n)
                } else {
                    notice!(
                        "Use /journal or /journal N with a positive event number.",
                        "Введите /journal или /journal N с положительным номером события."
                    );
                    continue;
                };
                match crate::inspect::journal_page(home, &project, before).await {
                    Ok(text) => eprintln!("{text}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            "/progress" => {
                match crate::inspect::progress(home, &project, None, None, 12, false).await {
                    Ok(text) => eprintln!("{text}"),
                    Err(e) => eprintln!("{e}"),
                }
                continue;
            }
            "/history" => {
                if !run::journal_dir(home, &project)?
                    .join(run::JOURNAL_FILE)
                    .is_file()
                {
                    notice!("No completed conversations.", "Нет завершённых диалогов.");
                    continue;
                }
                let options = {
                    let store = run::open_existing(home, &project).await?;
                    crate::dialogue::choices(&store, &project, model.as_deref(), memory_mode)
                        .await?
                };
                if options.is_empty() {
                    notice!(
                        "No completed conversations match this model and memory mode.",
                        "Нет доступных завершённых диалогов для выбранной модели и режима памяти."
                    );
                    continue;
                }
                if let Some(ids) = sessions::pick_history(options, memory_mode)? {
                    dialog.history.select(ids);
                    notice!(
                        "Conversation selected. Enter your next message.",
                        "История выбрана. Введите следующее сообщение."
                    );
                }
                continue;
            }
            "/resume" => {
                match sessions::pick_pause(
                    home,
                    &project,
                    &cfg,
                    model.as_deref(),
                    None,
                    memory_mode == MemoryMode::Full && !disconnected,
                )
                .await
                {
                    Ok(sessions::Pick::Ready(request, at)) => {
                        let run = request.run;
                        if dialog.paused == Some(run)
                            && let Some(kind) = dialog.limit
                        {
                            let Some(b) = budget(kind)? else { continue };
                            limits = b;
                        }
                        dialog.selected_status = at.map(|seq| (run, seq));
                        dialog.history.resume(run);
                        RunAction::Resume(request)
                    }
                    Ok(sessions::Pick::Current(fresh)) => {
                        dialog.start_current_step(fresh);
                        RunAction::New(NewRunArgs {
                            task: copy("Continue", "Продолжай").into(),
                            model: model.clone(),
                            run_mode: dialog.mode,
                            attachment: None,
                            work: None,
                            review: None,
                            work_mode: None,
                            tier: None,
                            max_wait: None,
                        })
                    }
                    Ok(_) => continue,
                    Err(e) => {
                        notice!("Cannot resume. {e}", "Не удалось продолжить. {e}");
                        continue;
                    }
                }
            }
            _ => {
                if model.is_none() {
                    if !select_model(&cfg, &mut model)? {
                        break;
                    }
                    if model.is_none() {
                        continue;
                    }
                    preferences::remember_model(home, &project, &cfg, model.as_deref()).await;
                }
                let text = if !text.starts_with('/')
                    && attachment.is_none()
                    && dialog.history.route(&text) == Some(crate::operator::direct::Route::Missing)
                {
                    let Some(task) = crate::operator::direct::choose(home, &text)? else {
                        continue;
                    };
                    task
                } else {
                    text
                };
                if !checked && dialog.history.route(&text).is_none() {
                    let Some(trusted) = trust(home, &project, false, &mut dialog.history).await?
                    else {
                        break;
                    };
                    // Only adopt a freshly trusted link here. A saved grant suspended
                    // by /memory status still needs the live recheck below.
                    if ui
                        && trusted
                        && !without_memory
                        && memory_mode == MemoryMode::Off
                        && preferences::restore_memory(home, &project, &cfg).await?
                            == MemoryMode::Off
                    {
                        memory_mode = preferences::linked_memory(home, &project, &cfg).await?;
                    }
                    checked = true;
                }
                let review = text == "/review" || text.starts_with("/review ");
                let team = text == "/team" || text.starts_with("/team ");
                let mut mode = za_agent::ReviewMode::Single;
                let mut work = None;
                let text = if let Some(task) = explicit {
                    task
                } else if text == "/work" || text.starts_with("/work ") {
                    let parts: Vec<_> = text["/work".len()..]
                        .splitn(3, '|')
                        .map(str::trim)
                        .collect();
                    if parts.len() != 3 || parts.iter().any(|s| s.is_empty()) {
                        notice!(
                            "Try /work src/lib.rs | tests/lib.rs | Check for empty strings and add a test",
                            "Пример: /work src/lib.rs | tests/lib.rs | Добавь проверку пустой строки и тест"
                        );
                        continue;
                    }
                    if !matches!(dialog.mode, RunMode::AcceptEdits | RunMode::Auto) {
                        notice!(
                            "Use /mode accept-edits or /mode auto for /work. Mode unchanged.",
                            "Для /work нужен режим /mode accept-edits или /mode auto. Режим не изменён."
                        );
                        continue;
                    }
                    work = Some(vec![parts[0].to_owned(), parts[1].to_owned()]);
                    parts[2].to_owned()
                } else if team {
                    let task = text["/team".len()..].trim();
                    if task.is_empty() {
                        notice!(
                            "Try /team How do I run tests? | Where is the build configured?",
                            "Пример /team Как запустить тесты? | Где настраивается сборка?"
                        );
                        continue;
                    }
                    mode = za_agent::ReviewMode::Team;
                    task.to_owned()
                } else if review {
                    let task = text["/review".len()..].trim();
                    let task = match task.split_whitespace().next() {
                        Some("--pair") => {
                            mode = za_agent::ReviewMode::Pair;
                            task["--pair".len()..].trim()
                        }
                        Some("--auto") => {
                            mode = za_agent::ReviewMode::Auto;
                            task["--auto".len()..].trim()
                        }
                        _ => task,
                    };
                    if task.is_empty()
                        || matches!(task.split_whitespace().next(), Some("--pair" | "--auto"))
                    {
                        notice!(
                            "Try /review Check empty input handling in src/main.rs",
                            "Пример: /review Проверь обработку пустого ввода в src/main.rs"
                        );
                        continue;
                    }
                    task.to_owned()
                } else {
                    text
                };
                RunAction::New(NewRunArgs {
                    attachment,
                    work,
                    review: (review || team).then_some(mode),
                    model: model.clone(),
                    task: text,
                    run_mode: if team { RunMode::ReadOnly } else { dialog.mode },
                    work_mode: None,
                    tier: None,
                    max_wait: None,
                })
            }
        };
        let remote = matches!(&action,RunAction::New(n) if n.work.is_none() && n.review.is_none()
            && za_agent::quality::routable_task(&n.task).and_then(|task| dialog.history.route(task)).is_some());
        if ui
            && memory_mode != MemoryMode::Off
            && preferences::restore_memory(home, &project, &cfg).await? != memory_mode
        {
            memory_mode = MemoryMode::Off;
            dialog.history.clear();
            notice!(
                "Memory settings or trust changed. Review access before continuing.",
                "Настройки памяти или доверие изменились. Проверьте доступ перед продолжением."
            );
        }
        // A linked folder uses the same memory consent for local and node tasks.
        // An unbound folder must not force setup just to talk to a node.
        if (!remote || project.join(crate::memory::SOLUTION_FILE).is_file())
            && matches!(&action, RunAction::New(_))
            && crate::ui::dialog::connected()
            && memory_mode == MemoryMode::Off
            && (project.join(crate::memory::SOLUTION_FILE).is_file()
                || cfg.memory.as_ref().is_some_and(|m| m.enabled)
                    && memory_token_from_env().is_some())
        {
            if !without_memory
                && cfg.memory.as_ref().is_some_and(|m| m.enabled)
                && memory_token_from_env().is_some()
            {
                // A command or another browser tab can bypass the composer's picker.
                // Never send such a task without the requested memory silently.
                loop {
                    if !project.join(crate::memory::SOLUTION_FILE).is_file() {
                        if confirm(copy(
                            "No solution is linked. Run this task without memory? Choose No to link this folder.",
                            "Решение не привязано. Запустить эту задачу без памяти? Выберите «Нет», чтобы привязать папку.",
                        ))? != Some(true)
                        {
                            show_picker = "setup";
                            continue 'session;
                        }
                        break;
                    }
                    use preferences::Recheck;
                    let decision = match preferences::recheck_memory(home, &project, &cfg).await? {
                        Recheck::Restored(saved) => {
                            memory_mode = saved;
                            dialog.history.clear();
                            MemoryDecision::Enabled
                        }
                        Recheck::Blocked(reason, id) => {
                            let Some(answer) = retry_memory(reason, id)? else {
                                continue;
                            };
                            answer
                        }
                        Recheck::Choose => match memory_choice()? {
                            None => MemoryDecision::CancelTask,
                            Some(MemoryMode::Off) => {
                                without_memory = true;
                                MemoryDecision::Without
                            }
                            Some(mode) => {
                                request_memory(
                                    home,
                                    &project,
                                    mode,
                                    &mut memory_mode,
                                    &mut dialog.history,
                                    true,
                                )
                                .await?
                            }
                        },
                    };
                    match decision {
                        MemoryDecision::Enabled => break,
                        MemoryDecision::ChooseAgain => continue,
                        MemoryDecision::Closed => break 'session,
                        MemoryDecision::CancelTask => {
                            notice!(
                                "Task cancelled before contacting the model.",
                                "Задача отменена до передачи модели."
                            );
                            continue 'session;
                        }
                        MemoryDecision::Without => {
                            publish(
                                false,
                                dialog.mode,
                                &model,
                                "выключена для задач",
                                false,
                                "",
                                !disconnected,
                            );
                            break;
                        }
                    }
                }
            }
            if memory_mode == MemoryMode::Off {
                notice!(
                    "Running without ZeroAIMemory. Enable access in settings.",
                    "Задача без ZeroAIMemory. Доступ можно включить в настройках."
                );
            } else {
                crate::ui::dialog::journal_project(Some(&project), memory_mode, dialog.mode);
                publish(
                    false,
                    dialog.mode,
                    &model,
                    memory_mode.label(),
                    false,
                    "",
                    !disconnected,
                );
            }
        }
        if dialog.refresh.is_some() && (memory_mode != MemoryMode::Full || disconnected) {
            notice!(
                "Memory access changed. Reconnect and reopen /resume.",
                "Доступ к памяти изменился. Подключите память и откройте /resume заново."
            );
            continue;
        }
        if dialog.fresh
            && memory_mode == MemoryMode::Full
            && matches!(&action,RunAction::New(n)
            if n.attachment.is_none() && n.work.is_none() && n.review.is_none() && za_agent::resume_intent(&n.task))
        {
            notice!(
                "This is a new conversation. Describe the new task, or choose an earlier one with /resume or /history.",
                "Это новый диалог. Опишите новую задачу или выберите прежнюю через /resume или /history."
            );
            continue;
        }
        if memory_mode == MemoryMode::Full
            && !disconnected
            && !dialog.fresh
            && dialog.refresh.is_none()
            && (dialog.paused.is_some() || !dialog.history.transferable())
            && let RunAction::New(n) = &action
            && n.attachment.is_none()
            && n.work.is_none()
            && n.review.is_none()
            && za_agent::resume_intent(&n.task)
        {
            let intent = sessions::Continue {
                current: dialog.paused,
                mode: dialog.mode,
            };
            match sessions::pick_pause(home, &project, &cfg, model.as_deref(), Some(intent), true)
                .await
            {
                Ok(sessions::Pick::Ready(mut request, at)) => {
                    if za_agent::quality::continuous_task(&n.task).is_some()
                        && request.input.is_none()
                    {
                        request.input = Some(n.task.clone());
                    }
                    if dialog.paused == Some(request.run)
                        && let Some(kind) = dialog.limit
                    {
                        let Some(b) = budget(kind)? else { continue };
                        limits = b;
                    }
                    dialog.selected_status = at.map(|seq| (request.run, seq));
                    dialog.history.resume(request.run);
                    action = RunAction::Resume(request);
                }
                Ok(sessions::Pick::Current(fresh)) => {
                    dialog.start_current_step(fresh);
                }
                Ok(sessions::Pick::Cancelled) => continue,
                Ok(sessions::Pick::Empty) if dialog.paused.is_some() => {
                    notice!(
                        "The paused conversation has changed. Check /resume.",
                        "Состояние приостановленной задачи изменилось. Проверьте /resume."
                    );
                    continue;
                }
                Ok(sessions::Pick::Empty) => {}
                Err(e) => {
                    notice!("Cannot resume. {e}", "Не удалось продолжить. {e}");
                    continue;
                }
            }
        }
        let (use_memory, same_model) = match &action {
            RunAction::New(_) => (memory_mode, true),
            RunAction::Resume(r) => {
                let store = run::inspect_resume(home, &project, None).await?;
                store
                    .latest_snapshot(r.run)
                    .await?
                    .map(|(_, snap)| {
                        (
                            MemoryMode::from_scope(
                                snap.pointer("/memory/recall_scope").and_then(Value::as_str),
                            ),
                            r.model.as_deref().or_else(|| {
                                snap.pointer("/setup/endpoint").and_then(Value::as_str)
                            }) == model.as_deref(),
                        )
                    })
                    .unwrap_or_default()
            }
        };
        if disconnected && use_memory != MemoryMode::Off {
            notice!(
                "Reconnect project memory before resuming this task.",
                "Перед продолжением этой задачи подключите память проекта."
            );
            continue;
        }
        let consent = match (use_memory, memory_mode) {
            (MemoryMode::Full, MemoryMode::Off | MemoryMode::Hints | MemoryMode::Read) => {
                Some(full_prompt())
            }
            (MemoryMode::Read, MemoryMode::Off | MemoryMode::Hints) => Some(read_prompt()),
            _ => None,
        };
        if let Some(prompt) = consent
            && confirm(prompt)? != Some(true)
        {
            continue;
        }
        // Разрешения хранятся только в пределах этого цикла. Ручная пауза,
        // переключение проекта, завершение или перезапуск очищают набор.
        dialog.fresh = false;
        dialog.apply_unattended = dialog.mode == RunMode::Unattended;
        let mut file_rules = std::collections::HashMap::new();
        loop {
            let args = RunArgs {
                project: project.clone(),
                memory_mode: use_memory,
                action,
                budget: std::mem::take(&mut limits),
                grants: Vec::new(),
                final_only: false,
                crash: None,
                checkpoint_timeout: None,
                hooks: Default::default(),
            };
            let outcome = Box::pin(run::run_once(home, args, Some(&mut dialog))).await;
            dialog.apply_unattended = false;
            if let Some((chosen, seq)) = crate::ui::dialog::take_selected_mode() {
                dialog.mode = chosen;
                dialog.saved_mode = Some(seq);
            }
            if let Err(e) = outcome {
                notice!("Error. {e}", "Ошибка. {e}");
                break;
            }
            let Some(question) = dialog.question.take() else {
                if (use_memory != memory_mode && !dialog.history.in_operator()) || !same_model {
                    dialog.history.clear();
                }
                break;
            };
            let Some(run) = dialog.paused else { break };
            let answer = match question.ask(run, &file_rules)? {
                Reply::Send(answer) => answer,
                Reply::Pause => {
                    notice!(
                        "Action deferred. Enter /resume to continue.",
                        "Действие отложено. Введите /resume для продолжения."
                    );
                    break;
                }
                Reply::Exit => break 'session,
            };
            let confirmation = match &answer {
                Answer::Text(_) => {
                    copy("Answer recorded in the journal.", "Ответ записан в журнал.")
                }
                Answer::Approve => copy(
                    "Approval recorded in the journal.",
                    "Разрешение записано в журнал.",
                ),
                Answer::Auto {
                    unattended: true, ..
                } => copy(
                    "Approved. Don't ask in this conversation, including outside this project.",
                    "Разрешено. Не спрашивать в этом диалоге, в том числе вне проекта.",
                ),
                Answer::Auto { remember: true, .. } => copy(
                    "Approved. Auto saved for this folder.",
                    "Разрешено. Авто сохранено для этой папки.",
                ),
                Answer::Auto { .. } => copy(
                    "Approved. Auto in this conversation.",
                    "Разрешено. Авто в этом диалоге.",
                ),
                Answer::Deny(_) => {
                    copy("Denial recorded in the journal.", "Отказ записан в журнал.")
                }
                Answer::FileRule { .. } => copy(
                    "Edit permission recorded in the journal.",
                    "Разрешение на правку записано в журнал.",
                ),
                Answer::Done | Answer::NotDone => copy(
                    "Action result recorded in the journal.",
                    "Результат действия записан в журнал.",
                ),
            };
            let create = matches!(&answer,Answer::FileRule{source,..} if source==&question.id);
            let remember = matches!(answer, Answer::Auto { remember: true, .. });
            let choice = match &answer {
                Answer::Auto {
                    unattended, trust, ..
                } => Some((
                    if *unattended {
                        RunMode::Unattended
                    } else {
                        RunMode::Auto
                    },
                    trust.clone(),
                )),
                _ => None,
            };
            match run::answer_once(home, &project, &question.id, answer, true).await {
                Ok(code)
                    if code == ExitCode::SUCCESS
                        || code == ExitCode::from(run::EXIT_NEEDS_DECISION) =>
                {
                    // При смене условий доверия запрашиваем решение заново.
                    if code == ExitCode::SUCCESS {
                        if let Some((chosen, proof)) = choice {
                            dialog
                                .choose_mode(home, &project, chosen, Some(&proof))
                                .await?;
                        }
                        if remember
                            && !crate::ui::dialog::connected()
                            && let Ok(Some((RunMode::Auto, seq))) = load_mode(home, &project).await
                        {
                            dialog.mode = RunMode::Auto;
                            dialog.saved_mode = Some(seq);
                        }
                        crate::ui::dialog::output("decision", format_args!("{confirmation}"));
                    }
                    if code == ExitCode::SUCCESS
                        && create
                        && let Some((target, path)) = question.file_rule
                    {
                        file_rules.insert((run, target), question.id);
                        notice!(
                            "Rule created for {path} until a pause or the end of the task.",
                            "Создано правило для {path} до паузы или конца задачи."
                        );
                    }
                    action = resume(run, false)
                }
                Ok(_) => break,
                Err(e) => {
                    notice!(
                        "Could not record the answer. {e}",
                        "Не удалось записать ответ. {e}"
                    );
                    break;
                }
            }
        }
    }
    if dialog.paused.is_some() {
        notice!(
            "Task saved. Enter /resume in ZeroAgent in this folder to continue.",
            "Задача сохранена. Для продолжения в этой папке введите /resume в ZeroAgent."
        );
    }
    Ok(None)
}
