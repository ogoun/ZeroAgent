//! Бинарник `bfg`: `doctor`, `demo-run`, `replay` (R0), `models`, `ask`,
//! `resources` (R1-A), `run`, `answer` (R1-B1), `inspect`, `stats` (R1-B2), `audit`,
//! `journal export`, `checkpoints`, `secret list`, `trust` (R1-C1), `skills list` и скрытая
//! `extract` (R1-C2).
//!
//! Коды выхода: 0 — готово, 1 — ошибка (в том числе неверные аргументы, ошибка
//! конфигурации, ошибка или неготовность модели), 3 — нужно решение пользователя;
//! у `run` ещё 4 — пауза или `blocked_on_budget`, 5 — `blocked`, 6 — `cancelled` (D28),
//! 2 — удалённый флаг `--agents-md` (D83).
//! Журнал проекта лежит в
//! `ZA_HOME/projects/<project_id>/` (ARC-020), `log.txt` демонстрации — в
//! каталоге проекта.
//!
//! Логи `tracing` ядра и хранилища пишутся в stderr; уровень по умолчанию
//! `warn`, фильтр задаётся `ZA_LOG` (приоритетнее) или `RUST_LOG` в формате
//! `info` или `warn,za_store=debug`.

use zero_agent::connectors;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use za_agent::{GrantMode, WorkMode, parse_grant_flag};
use za_core::{CrashPoint, DemoConfig, DemoOutcome, EffectError, replay_hash, run_demo};
use za_protocol::{Priority, RunId, RunMode, Tier};
use za_store::{ProjectStore, StoreError};
use zero_agent::audit::{self as audit_cmd, AuditCmdError};
use zero_agent::checkpoints::{self as checkpoints_cmd, CheckpointsCmdError};
use zero_agent::doctor::{self, LLAMA_URL_ENV};
use zero_agent::home::{self, NoHome};
use zero_agent::inspect::{self as inspector, InspectArgs, InspectCmdError};
use zero_agent::journal::open_retrying_async;
use zero_agent::memory;
use zero_agent::models::{self, AskArgs, CommandError};
use zero_agent::resources;
use zero_agent::run::{
    self as agent_run, Answer, BudgetFlags, EXIT_NEEDS_DECISION, JOURNAL_FILE, NewRunArgs,
    ResumeArgs, RunAction, RunArgs, RunCrash, RunError, RunHooks, parse_run_crash, parse_usd,
};
use zero_agent::secret::{StoreSecrets, cmd_secret_list};
use zero_agent::skills::{SkillsCmdError, cmd_skills_list};
use zero_agent::trust::{TrustCmdError, cmd_trust};
/// Переменная окружения с фильтром логов; без неё читается `RUST_LOG`.
const LOG_ENV: &str = "ZA_LOG";
/// Фильтр логов по умолчанию.
const DEFAULT_LOG: &str = "warn";
/// Сколько runtime ждёт фоновые задачи при выходе: зависший замер тома (`statvfs`) или
/// обход каталога отменить нельзя, команда не должна из-за них висеть.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Код выхода удалённого флага (`run --agents-md`, D83): как ошибка аргументов.
const EXIT_REMOVED_FLAG: u8 = 2;

#[derive(Debug, Parser)]
#[command(
    name = "bfg",
    version,
    about = "ZeroAgent. Запустите bfg без аргументов для диалога в текущем каталоге."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Выполнить назначенную в памяти проверку заметки или проголосовать по плану.
    Reflect {
        /// Исполнитель или рецензент из списка локальных моделей.
        #[arg(long)]
        model: Option<String>,
        /// Проверять очередь каждые 60 секунд до Ctrl+C.
        #[arg(long, conflicts_with = "once")]
        watch: bool,
        /// Взять не больше одного задания (по умолчанию).
        #[arg(long)]
        once: bool,
    },
    /// Выполнить разовое поручение владельца из Human на локальной модели.
    Human {
        /// Локальная модель llama.cpp из настроек.
        #[arg(long)]
        model: Option<String>,
    },
    /// Защищённое подключение Оператора на узле владельца.
    Operator {
        #[command(subcommand)]
        action: zero_agent::operator::Command,
    },
    /// Расписание для текущего проекта.
    Schedule {
        #[command(subcommand)]
        action: zero_agent::schedule::Command,
    },
    /// Обслуживать расписания проектов и открыть локальный интерфейс.
    Daemon {
        /// Папка расписания. Повторите для нескольких проектов. По умолчанию текущая.
        #[arg(long = "project", value_name = "DIR")]
        projects: Vec<PathBuf>,
        /// Работать без веб-сервера и кода входа.
        #[arg(long, conflicts_with_all = ["port", "metrics", "otlp_port"])]
        headless: bool,
        /// Порт loopback. По умолчанию свободный порт выбирает ОС.
        #[arg(long)]
        port: Option<u16>,
        #[command(flatten)]
        telemetry: zero_agent::ui::Telemetry,
    },
    /// Открыть локальный веб-интерфейс текущего проекта.
    Ui {
        /// List running web interfaces in this profile, with their local addresses.
        #[arg(long, conflicts_with_all=["port","ui_handoff"])]
        list: bool,
        /// Порт loopback. По умолчанию свободный порт выбирает ОС.
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[command(flatten)]
        telemetry: zero_agent::ui::Telemetry,
    },
    /// Диагностика памяти и явная отправка шага из журнала.
    Memory {
        #[command(subcommand)]
        action: MemoryCmd,
    },
    /// Подключение к сети ZeroAgent через защищённый relay.
    Relay {
        #[command(subcommand)]
        action: zero_agent::relay::Command,
    },
    /// Диалог из редактора по ACP через stdio. Только чтение доверенного проекта.
    Acp {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Разрешить поиск и чтение в подключённой памяти.
        #[arg(long)]
        memory_read: bool,
        /// Идентификатор модели из профиля bfg.
        #[arg(long)]
        model: Option<String>,
    },
    /// Сервер проекта через stdio, проверка сервера MCP и подготовка коннектора.
    Mcp {
        #[command(subcommand)]
        action: connectors::Command,
    },
    /// Предпросмотр SQLx в migrations/ для локальной SQLite. Не запускает SQL.
    Migrations {
        /// Путь к существующей базе относительно корня проекта.
        database: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Проверка SQLite, порта, прав профиля, llama.cpp, GPU, моделей и памяти.
    Doctor {
        /// Проверить порт для ui или daemon. По умолчанию свободный порт выбирает ОС.
        #[arg(long, conflicts_with = "journal")]
        port: Option<u16>,
        /// Проверить только схему журнала проекта без подключения к сети и моделям.
        #[arg(long)]
        journal: bool,
        /// Применить ожидающие миграции журнала после проверки резервной копии.
        #[arg(long, requires = "journal")]
        fix: bool,
        /// Каталог проекта для --journal. По умолчанию текущая папка.
        #[arg(long, requires = "journal")]
        project: Option<PathBuf>,
        /// Отчёт в JSON.
        #[arg(long)]
        json: bool,
    },
    /// Демонстрационный run; первая строка stdout — id run.
    DemoRun {
        /// Каталог проекта (создаётся при необходимости); в нём пишется `log.txt`.
        #[arg(long)]
        project: PathBuf,
        /// Число шагов.
        #[arg(long, default_value_t = 20)]
        steps: u32,
        /// Продолжить существующий run.
        #[arg(long, value_parser = parse_run)]
        resume: Option<RunId>,
        /// Аварийно завершить процесс: `intent:N` или `execute:N`.
        #[arg(long, value_parser = parse_crash)]
        crash_at: Option<CrashPoint>,
    },
    /// Печатает хэш значимых событий run.
    Replay {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// id run.
        #[arg(long, value_parser = parse_run)]
        run: RunId,
    },
    /// Модели из `ZA_HOME/config.toml` с состоянием после первого зонда.
    Models {
        /// Вывод в JSON.
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Option<ModelsCmd>,
    },
    /// Проверочный вопрос модели через Gateway: текст — в stdout, usage — в stderr.
    Ask {
        /// id эндпоинта; без него — `models.default`.
        #[arg(long)]
        model: Option<String>,
        /// Класс приоритета заявки в очереди.
        #[arg(long, value_enum, default_value_t = AskPriority::Interactive)]
        priority: AskPriority,
        /// Текст вопроса.
        text: String,
    },
    /// Ресурсы узла, очередь к моделям и эндпоинты.
    Resources {
        /// Вывод в JSON (с `--watch` — по строке на снимок).
        #[arg(long)]
        json: bool,
        /// Печатать каждые 2 с до прерывания.
        #[arg(long)]
        watch: bool,
    },
    /// Run агента: ответ — в stdout, первая строка stderr — `run <id>`; Ctrl+C — пауза.
    Run(Box<RunCli>),
    /// Ответ на прерывание run: вопрос модели, одобрение вызова, доверие к проекту,
    /// неизвестный исход. Одобрение и доверие пишутся в журнал аудита.
    #[command(group(
        ArgGroup::new("reply")
            .required(true)
            .args(["text", "approve", "deny", "done", "not_done"])
    ))]
    Answer {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// id прерывания из подсказки `run`.
        #[arg(long)]
        interrupt: String,
        /// Ответ на вопрос модели (`input-…`).
        #[arg(long)]
        text: Option<String>,
        /// Одобрить вызов (`appr-…`) или довериться проекту (`trust-…`).
        #[arg(long)]
        approve: bool,
        /// Отказать в вызове (`appr-…`) или в доверии к проекту (`trust-…`).
        #[arg(long)]
        deny: bool,
        /// Заметка к отказу.
        #[arg(long, requires = "deny")]
        note: Option<String>,
        /// Действие выполнено (`unk-…`).
        #[arg(long)]
        done: bool,
        /// Действие не выполнено (`unk-…`).
        #[arg(long)]
        not_done: bool,
    },
    /// Журнал аудита проекта: одобрения, гранты, доверие; `--verify` — проверка
    /// hash-цепочки (разрыв — код 1).
    Audit {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// Только проверить цепочку.
        #[arg(long)]
        verify: bool,
        /// Вывод в JSON (строка на запись).
        #[arg(long)]
        json: bool,
    },
    /// Чекпоинты рабочей копии проекта: список и восстановление.
    Checkpoints {
        #[command(subcommand)]
        action: CheckpointsCmd,
    },
    /// Снимок журнала проекта и его данных. Восстановление только в новый профиль.
    Backup {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Показать имена сохранённых копий.
        #[arg(long, conflicts_with = "restore")]
        list: bool,
        /// Имя снимка из --list.
        #[arg(long, requires = "into")]
        restore: Option<String>,
        /// Абсолютный путь нового профиля ZA_HOME. Каталог не должен существовать.
        #[arg(long, requires = "restore")]
        into: Option<PathBuf>,
    },
    /// Журнал проекта.
    Journal {
        #[command(subcommand)]
        action: JournalCmd,
    },
    /// Доверие к проекту заранее (D83): AGENTS.md, CLAUDE.md, .zero-agent/config.toml и
    /// скиллы читаются, команды выполняются по режиму; набор доверенных файлов пишется в
    /// журнал аудита. Изменение этих файлов снимает доверие до нового.
    Trust {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// Отозвать доверие.
        #[arg(long)]
        revoke: bool,
    },
    /// Секреты агента: имена и задан ли секрет, без значений.
    Secret {
        #[command(subcommand)]
        action: SecretCmd,
    },
    /// Скиллы: каталог по источникам (user, bundled, extra, project) и пропущенные.
    Skills {
        #[command(subcommand)]
        action: SkillsCmd,
    },
    /// Запрос хода к модели по журналу: блоки с байтами, токенами и хэшем, расход,
    /// предсказание следующего хода; `--raw` — тело запроса провайдеру.
    Inspect(InspectCli),
    /// Метрики run по журналу: токены и кэш, время до первого токена, скорость, ошибки,
    /// ремонт вызовов, компакции, стоимость.
    Stats {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// id run.
        #[arg(long, value_parser = parse_run)]
        run: RunId,
        /// Вывод в JSON.
        #[arg(long)]
        json: bool,
    },
    /// Расходы основного агента и исполнителей по журналу проекта
    Cost {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Любой запуск выбранного дерева (по умолчанию последнее активное)
        #[arg(long, value_parser = parse_run)]
        run: Option<RunId>,
        /// Вернуть отчёт только для указанной позиции журнала этого дерева
        #[arg(long, requires = "run")]
        expect_seq: Option<u64>,
        /// Добавить отдельную оценку токенов подсказок памяти и время их получения.
        #[arg(long)]
        memory: bool,
        #[arg(long)]
        json: bool,
    },
    /// Состояние дерева и последние действия из журнала, в том числе во время работы
    Progress {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Любой запуск нужного дерева (по умолчанию последнее активное)
        #[arg(long,value_parser=parse_run)]
        run: Option<RunId>,
        /// Только события выбранного исполнителя
        #[arg(long,value_parser=parse_run)]
        agent: Option<RunId>,
        #[arg(long,default_value_t=12,value_parser=clap::value_parser!(u16).range(1..=100))]
        limit: u16,
        #[arg(long)]
        json: bool,
    },
    /// Разбор враждебного HTML или PDF в отдельном процессе (R1-C2 D113, D127): запускает
    /// только сам агент (`ProcessExtractor` через `za_jail::Runner`). Ответ — JSON в stdout.
    #[command(hide = true)]
    Extract(ExtractCli),
}

/// `bfg extract [--hang|--crash] <html|pdf>` (скрытая).
#[derive(Debug, clap::Args)]
struct ExtractCli {
    /// Тест (D128): не завершаться — проверка тайм-аута и броска future.
    #[cfg(feature = "test-hooks")]
    #[arg(long)]
    hang: bool,
    /// Тест (D128): аварийно завершиться — проверка падения подпроцесса.
    #[cfg(feature = "test-hooks")]
    #[arg(long)]
    crash: bool,
    #[command(subcommand)]
    what: ExtractCmd,
}

#[derive(Debug, Subcommand)]
enum ExtractCmd {
    /// HTML DuckDuckGo Lite на stdin, строки выдачи в JSON.
    Duckduckgo,
    /// HTML (UTF-8) на stdin → JSON `{"ok": {title, text, simplified}}`.
    Html,
    /// Текст страниц PDF → JSON `{"ok": {pages_total, pages}}`.
    Pdf {
        /// Файл PDF (копия в рабочем каталоге run), не больше 32 МиБ.
        path: PathBuf,
        /// Первая страница, с 1.
        first: u32,
        /// Сколько страниц.
        count: u32,
        /// Предел текста всех страниц, символов.
        max_chars: usize,
    },
}

/// Подкоманда `extract` — синхронно, без рантайма tokio: подпроцесс только разбирает вход.
fn cmd_extract(e: ExtractCli) -> ExitCode {
    #[cfg(feature = "test-hooks")]
    {
        if e.hang {
            zero_agent::extract::hooks::hang();
        }
        if e.crash {
            zero_agent::extract::hooks::crash();
        }
    }
    match e.what {
        ExtractCmd::Html => zero_agent::extract::cmd_html(),
        ExtractCmd::Duckduckgo => zero_agent::extract::cmd_duckduckgo(),
        ExtractCmd::Pdf {
            path,
            first,
            count,
            max_chars,
        } => zero_agent::extract::cmd_pdf(&path, first, count, max_chars),
    }
}

/// Аргументы `inspect`.
#[derive(Debug, clap::Args)]
struct InspectCli {
    /// Каталог проекта.
    #[arg(long)]
    project: PathBuf,
    /// id run.
    #[arg(long, value_parser = parse_run)]
    run: RunId,
    /// Номер хода (с 1); без него — последний ход.
    #[arg(long)]
    turn: Option<u32>,
    /// Точное тело запроса провайдеру (без ключей) вместо таблицы блоков.
    #[arg(long, conflicts_with = "json")]
    raw: bool,
    /// Вывод в JSON.
    #[arg(long)]
    json: bool,
}

/// Аргументы `run`.
#[derive(Debug, clap::Args)]
struct RunCli {
    /// Печатать в stdout только итоговый ответ, без текста промежуточных шагов.
    #[arg(long)]
    final_only: bool,
    /// Два файла проекта для последовательной правки исполнителями в accept-edits или auto.
    #[arg(long, num_args=2, value_names=["FIRST","SECOND"], conflicts_with_all=["resume","review","work_mode"])]
    work: Option<Vec<String>>,
    /// Независимая проверка на той же модели перед ответом. Только чтение файлов.
    #[arg(long, conflicts_with_all = ["resume", "mode"])]
    review: bool,
    /// Только чтение. Для двух вопросов через | выбрать основной агент или пару по ресурсам.
    #[arg(long, conflicts_with_all = ["resume", "mode", "work", "review", "work_mode"])]
    team: bool,
    /// Два независимых проверяющих с разными заданиями на одной модели.
    #[arg(long, requires = "review")]
    pair: bool,
    /// Выбрать одного или двух проверяющих с учётом очереди модели и бюджета.
    #[arg(long, requires = "review", conflicts_with = "pair")]
    auto: bool,
    /// Каталог проекта (должен существовать).
    #[arg(long)]
    project: PathBuf,
    /// Подсказки ZeroAIMemory. Передаёт памяти очищенный ввод и ошибки инструментов.
    /// Повторите флаг при продолжении такого запуска.
    #[arg(long)]
    recall: bool,
    /// Подсказки, поиск и чтение ZeroAIMemory без изменения записей и отправки снимков.
    #[arg(long, conflicts_with_all = ["recall", "memory"])]
    memory_read: bool,
    /// Подсказки, инструменты чтения и записи, отправка снимков и повтор очереди.
    #[arg(long, conflicts_with = "recall")]
    memory: bool,
    /// Продолжить run.
    #[arg(long, value_parser = parse_run)]
    resume: Option<RunId>,
    /// id эндпоинта; без него — `models.default`. С `--resume` — смена модели на границе шага.
    #[arg(long)]
    model: Option<String>,
    /// Режим run; по умолчанию `ask`.
    #[arg(long, value_enum, conflicts_with = "resume")]
    mode: Option<ModeArg>,
    /// Режим работы (overlay промпта).
    #[arg(long, value_enum, conflicts_with = "resume")]
    work_mode: Option<WorkModeArg>,
    /// Тир промпта; без него — по размеру контекста модели.
    #[arg(long, value_enum, conflicts_with = "resume")]
    tier: Option<TierArg>,
    /// Предел ожидания в очереди к модели, с; без него — без предела.
    #[arg(long, value_name = "СЕК", conflicts_with = "resume")]
    max_wait: Option<u64>,
    /// Предел шагов поверх `[budgets.run]`.
    #[arg(long)]
    max_steps: Option<u32>,
    /// Предел токенов поверх `[budgets.run]`.
    #[arg(long)]
    max_tokens: Option<u64>,
    /// Предел стоимости, USD, поверх `[budgets.run]`.
    #[arg(long, value_name = "USD", value_parser = parse_usd)]
    max_usd: Option<f64>,
    /// Предел времени GPU, мс, поверх `[budgets.run]`.
    #[arg(long, value_name = "МС")]
    max_gpu_ms: Option<u64>,
    /// Предел активного времени run, с, поверх `[budgets.run]` (`duration_ms`).
    #[arg(long, value_name = "СЕК")]
    max_duration: Option<u64>,
    /// Удалён (D83): `AGENTS.md` читается у доверенного проекта (`bfg trust`).
    #[arg(long, hide = true)]
    agents_md: bool,
    /// Грант доступа вне проекта: `<путь>[=ro|=rw]` (по умолчанию `ro`); можно повторять.
    /// С `--resume` — добавляется к грантам run.
    #[arg(long = "grant", value_name = "ПУТЬ[=ro|=rw]", value_parser = parse_grant_flag)]
    grants: Vec<(PathBuf, GrantMode)>,
    /// Ввод пользователя для продолжаемого run.
    #[arg(long, requires = "resume")]
    input: Option<String>,
    /// Аварийно завершить процесс: `after-delta:N`, `in-tool:N` или `after-boundary:N`
    /// (тесты, D33, D92).
    #[arg(long, hide = true, value_parser = parse_run_crash)]
    crash_at: Option<RunCrash>,
    /// Предел чекпоинта git при вызове инструмента, с (тесты под нагрузкой; по умолчанию
    /// 20 с).
    #[arg(long, hide = true, value_name = "СЕК")]
    checkpoint_timeout: Option<u64>,
    /// Тест (D128): `host=ip:port` — шлюз разрешает имя в этот адрес мимо фильтра; можно
    /// повторять. Флага нет без признака `test-hooks`.
    #[cfg(feature = "test-hooks")]
    #[arg(long = "web-resolve", hide = true, value_parser = agent_run::parse_web_resolve)]
    web_resolve: Vec<(String, std::net::SocketAddr)>,
    /// Явный живой тест с изолированной памятью и обычным профилем подписки bfg.
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    #[arg(long, hide = true)]
    test_default_subscription: bool,
    /// Текст задачи.
    #[arg(required_unless_present = "resume", conflicts_with = "resume")]
    task: Option<String>,
}

/// Режим run (CORE-106).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ModeArg {
    ReadOnly,
    Plan,
    Ask,
    AcceptEdits,
    Auto,
    /// Без вопросов, кроме необратимых и путей вне проекта; только при
    /// `[policy] allow_bypass = true` глобальной конфигурации (D80).
    Bypass,
}

impl From<ModeArg> for RunMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::ReadOnly => RunMode::ReadOnly,
            ModeArg::Plan => RunMode::Plan,
            ModeArg::Ask => RunMode::Ask,
            ModeArg::AcceptEdits => RunMode::AcceptEdits,
            ModeArg::Auto => RunMode::Auto,
            ModeArg::Bypass => RunMode::Bypass,
        }
    }
}

/// Режим работы (A.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum WorkModeArg {
    Coder,
    Researcher,
    Operator,
    Writer,
}

impl From<WorkModeArg> for WorkMode {
    fn from(m: WorkModeArg) -> Self {
        match m {
            WorkModeArg::Coder => WorkMode::Coder,
            WorkModeArg::Researcher => WorkMode::Researcher,
            WorkModeArg::Operator => WorkMode::Operator,
            WorkModeArg::Writer => WorkMode::Writer,
        }
    }
}

/// Тир промпта (PRM-002, D20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TierArg {
    Small,
    Standard,
    Full,
}

impl From<TierArg> for Tier {
    fn from(t: TierArg) -> Self {
        match t {
            TierArg::Small => Tier::Small,
            TierArg::Standard => Tier::Standard,
            TierArg::Full => Tier::Full,
        }
    }
}

#[derive(Debug, clap::Subcommand)]
enum QueueCmd {
    List,
    Retry,
    Drop { id: i64 },
}

fn run_args(r: RunCli) -> RunArgs {
    let action = match r.resume {
        Some(run) => RunAction::Resume(ResumeArgs {
            run,
            explicit: true,
            model: r.model,
            input: r.input,
        }),
        None => RunAction::New(NewRunArgs {
            attachment: None,
            work: r.work,
            review: (r.review || r.team).then_some(if r.team {
                za_agent::ReviewMode::Team
            } else if r.pair {
                za_agent::ReviewMode::Pair
            } else if r.auto {
                za_agent::ReviewMode::Auto
            } else {
                za_agent::ReviewMode::Single
            }),
            model: r.model,
            run_mode: if r.team {
                RunMode::ReadOnly
            } else {
                r.mode.map(Into::into).unwrap_or_default()
            },
            work_mode: r.work_mode.map(Into::into),
            tier: r.tier.map(Into::into),
            max_wait: r.max_wait.map(Duration::from_secs),
            task: r.task.unwrap_or_default(),
        }),
    };
    RunArgs {
        project: r.project,
        memory_mode: if r.memory {
            memory::MemoryMode::Full
        } else if r.memory_read {
            memory::MemoryMode::Read
        } else if r.recall {
            memory::MemoryMode::Hints
        } else {
            memory::MemoryMode::Off
        },
        action,
        budget: BudgetFlags {
            steps: r.max_steps,
            tokens: r.max_tokens,
            usd: r.max_usd,
            gpu_ms: r.max_gpu_ms,
            duration_secs: r.max_duration,
        },
        grants: r.grants,
        final_only: r.final_only,
        crash: r.crash_at,
        checkpoint_timeout: r.checkpoint_timeout.map(Duration::from_secs),
        hooks: RunHooks {
            #[cfg(feature = "test-hooks")]
            web_resolve: r.web_resolve,
            #[cfg(all(feature = "test-hooks", debug_assertions))]
            test_default_subscription: r.test_default_subscription,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum JournalFormat {
    /// События одного запуска по порядку seq.
    Jsonl,
    /// ATIF v1.8 для Harbor, включая вложенные запуски.
    Atif,
}

#[derive(Debug, Subcommand)]
enum JournalCmd {
    /// Выгрузить события или траекторию. Секреты маскируются по шаблонам.
    Export {
        #[arg(long, value_enum, default_value_t = JournalFormat::Jsonl)]
        format: JournalFormat,
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// id run.
        #[arg(long, value_parser = parse_run)]
        run: RunId,
    },
}

#[derive(Debug, Subcommand)]
enum SkillsCmd {
    /// Установить дополнительный навык из bfg в текущий проект без запуска скриптов.
    Install {
        /// Имя пакета из поставки (docs-office, mcp-adapt, gamedev, design, re, deploy,
        /// pm, marketing-seo, career, compliance-finance, docuseal, comfy).
        name: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Показать состав и отпечаток без записи.
        #[arg(long)]
        dry_run: bool,
    },
    /// Скиллы каталога: имя, источник, путь, предупреждения; затем пропущенные с причинами.
    /// Скиллы проекта — только у доверенного проекта (`bfg trust`).
    List {
        /// Каталог проекта: с ним — и скиллы проекта (`.zero-agent/skills`,
        /// `.agents/skills`, `.claude/skills`).
        #[arg(long)]
        project: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum MemoryCmd {
    /// Перечислить прочитанные записи успешного запуска или оценить одну из них.
    Feedback {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_parser = parse_run)]
        run: Option<RunId>,
        #[arg(requires_all = ["run", "rating"])]
        entry: Option<String>,
        #[arg(requires = "entry", value_parser = ["useful", "useless"])]
        rating: Option<String>,
    },
    /// Показать ссылку на сеанс в WebUI текущего сервера ZeroAIMemory.
    Session {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_parser = parse_run)]
        run: Option<RunId>,
    },
    /// Показать обращения к памяти по журналу проекта без подключения к серверу.
    Activity {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Запуск основного агента или исполнителя. По умолчанию последнее дерево.
        #[arg(long, value_parser = parse_run)]
        run: Option<RunId>,
        /// Показать до 100 событий строго раньше указанного номера.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        before: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// Отправить один текстовый документ после локальной проверки чувствительных данных.
    Document {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Открыть текст для поиска агентами в решении. По умолчанию сохраняется отчёт для человека.
        #[arg(long)]
        index: bool,
        /// Путь от корня проекта к файлу .txt, .md или .csv в UTF-8.
        path: String,
    },
    /// Отправить отчёт Markdown в ZeroAIMemory с явно выбранными вложениями.
    Report {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Путь от корня проекта к файлу .md с заголовком первого уровня.
        path: String,
        /// Разрешить вложение по ссылке относительно файла .md. Можно повторять.
        #[arg(long = "attach")]
        attachments: Vec<String>,
    },
    /// Сверить ссылки памяти с файлами и отметить устаревшие.
    Check {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    /// Подтвердить актуальность ВСЕХ ссылок памяти на файл и его символы.
    Verify {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Путь от корня проекта.
        path: String,
    },
    /// Обновить карту кода из основной рабочей копии через zam code sync.
    Sync {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    /// Создать новое решение и привязать доверенный проект.
    Init {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Проверить сервер, доступ, привязку и состояние очереди.
    Status {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    /// Показать очередь, повторить отправку или снять запись с отправки.
    Outbox {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[command(subcommand)]
        action: QueueCmd,
    },
    /// Парный опыт на синтетическом журнале и локальном ответчике, без исполнения инструментов.
    #[cfg(feature = "test-hooks")]
    Compare {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, value_parser = parse_run)]
        run: RunId,
        #[arg(long, value_enum)]
        mode: zero_agent::memory::trial::Mode,
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=32))]
        revision: u64,
        #[arg(long, default_value_t = 4096, value_parser = clap::value_parser!(u32).range(1..=16384))]
        budget_bytes: u32,
    },
    /// Отправить в память текст задачи и ответа завершённого одношагового запуска и расход.
    SendStep {
        /// Доверенный проект с неизменной привязкой к решению.
        #[arg(long)]
        project: PathBuf,
        /// Запуск с одним текстовым ответом без инструментов.
        #[arg(long, value_parser = parse_run)]
        run: RunId,
    },
    /// Проверить контекст «Продолжай» для существующей сессии. Только числа и статус в JSON.
    Shadow {
        /// Доверенный проект с привязкой к решению.
        #[arg(long)]
        project: PathBuf,
        /// Идентификатор запуска из журнала проекта.
        #[arg(long, value_parser = parse_run)]
        run: RunId,
        /// Предел вставки в байтах UTF-8.
        #[arg(long, default_value_t = 4096, value_parser = clap::value_parser!(u32).range(1..=16384))]
        budget_bytes: u32,
    },
}

#[derive(Debug, Subcommand)]
enum SecretCmd {
    /// `key_ref` из config.toml: где найден в Vault памяти (решения, затем личном), тип,
    /// «Vault заблокирован»; число записей окружения. Значения не раскрываются и не
    /// печатаются.
    List {
        /// Каталог проекта: Vault его решения (только у доверенного проекта); по умолчанию —
        /// текущий каталог.
        #[arg(long)]
        project: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum CheckpointsCmd {
    /// Предпросмотр очистки всех контрольных точек проекта. Удаление только с --all и подтверждением.
    Prune {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Запросить необратимое удаление всего локального хранилища точек этого проекта.
        #[arg(long)]
        all: bool,
    },
    /// Чекпоинты проекта: id, вид, коммит.
    List {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// Вывод в JSON (строка на чекпоинт).
        #[arg(long)]
        json: bool,
    },
    /// Восстановить рабочую копию по чекпоинту; перед этим делается новый чекпоинт,
    /// восстановление пишется в журнал аудита.
    Restore {
        /// Каталог проекта.
        #[arg(long)]
        project: PathBuf,
        /// id чекпоинта `<run>/<шаг>-<номер>`.
        id: String,
        /// Удалить файлы, которых нет в чекпоинте (кроме игнорируемых).
        #[arg(long)]
        delete_new: bool,
        /// Итог в JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ModelsCmd {
    /// Вход в ChatGPT в браузере для отдельного профиля ZeroAgent.
    Login,
    /// Повторный зонд эндпоинта и сохранение профиля; код 0 — эндпоинт готов.
    Probe {
        /// id эндпоинта.
        id: String,
    },
}

/// Приоритет `ask` (RES-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum AskPriority {
    Interactive,
    Top,
    Worker,
    Job,
}

impl From<AskPriority> for Priority {
    fn from(p: AskPriority) -> Self {
        match p {
            AskPriority::Interactive => Priority::Interactive,
            AskPriority::Top => Priority::Top,
            AskPriority::Worker => Priority::Worker,
            AskPriority::Job => Priority::Job,
        }
    }
}

/// Ошибки команд.
#[derive(Debug, thiserror::Error)]
enum AppError {
    #[error("{0}")]
    Operator(#[from] za_operator::Error),
    #[error("расписание: {0}")]
    Schedule(#[from] zero_agent::schedule::Error),
    #[error("веб-интерфейс: {0}")]
    Ui(std::io::Error),
    #[error("MCP: {0}")]
    Connector(&'static str),
    #[error("ACP: {0}")]
    Editor(&'static str),
    #[error(transparent)]
    NoHome(#[from] NoHome),
    #[error("{what} {}: {source}", path.display())]
    Io {
        what: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("журнал проекта {} не найден: в нём ещё не было run", .0.display())]
    NoJournal(PathBuf),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error("асинхронная среда: {0}")]
    Runtime(std::io::Error),
    #[error("отчёт в JSON: {0}")]
    Json(serde_json::Error),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error(transparent)]
    Inspect(#[from] InspectCmdError),
    #[error(transparent)]
    Audit(#[from] AuditCmdError),
    #[error(transparent)]
    Checkpoints(#[from] CheckpointsCmdError),
    #[error(transparent)]
    Trust(#[from] TrustCmdError),
    #[error(transparent)]
    Skills(#[from] SkillsCmdError),
}

fn parse_run(s: &str) -> Result<RunId, String> {
    uuid::Uuid::parse_str(s.trim())
        .map(RunId)
        .map_err(|e| format!("неверный id run {s:?}: {e}"))
}

fn parse_crash(s: &str) -> Result<CrashPoint, String> {
    let bad = || format!("ожидается intent:N или execute:N, получено {s:?}");
    let (kind, n) = s.split_once(':').ok_or_else(bad)?;
    let n: u32 = n.trim().parse().map_err(|_| bad())?;
    match kind.trim() {
        "intent" => Ok(CrashPoint::AfterIntent(n)),
        "execute" => Ok(CrashPoint::AfterExecute(n)),
        _ => Err(bad()),
    }
}

/// Ставит подписчик `tracing`: текст в stderr, фильтр из `ZA_LOG` или
/// `RUST_LOG`, иначе [`DEFAULT_LOG`]. Неразборчивый фильтр — предупреждение
/// и уровень по умолчанию.
fn init_logging() {
    let spec = [LOG_ENV, "RUST_LOG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    let filter = match spec.as_deref().map(str::parse::<Targets>) {
        Some(Ok(t)) => t,
        Some(Err(e)) => {
            eprintln!("bfg: фильтр логов не разобран ({e}), уровень {DEFAULT_LOG}");
            default_filter()
        }
        None => default_filter(),
    };
    // SSH runs only in the owner panel. Library traces must not reach agent logs.
    let filter = filter
        .with_target("russh", tracing::level_filters::LevelFilter::OFF)
        .with_target("russh_sftp", tracing::level_filters::LevelFilter::OFF);
    let subscriber = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false),
        )
        .with(filter);
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        eprintln!("bfg: подписчик логов уже установлен");
    }
}

fn default_filter() -> Targets {
    let targets = Targets::new().with_default(tracing::Level::WARN);
    if std::env::args_os().len() == 1 {
        // Сохранение слотов необязательно. Отказы ключей и остальные предупреждения видны.
        targets.with_target("za_llm::gateway::slot_cache", tracing::Level::ERROR)
    } else {
        targets
    }
}

mod cli_help;

fn main() -> ExitCode {
    use clap::{CommandFactory, FromArgMatches};
    init_logging();
    let cli = match cli_help::localized(Cli::command())
        .try_get_matches()
        .and_then(|mut args| Cli::from_arg_matches_mut(&mut args))
    {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            // Справка и версия — не ошибка.
            return if e.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("bfg: ошибка: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, AppError> {
    if let Some(Cmd::Extract(e)) = cli.cmd {
        return Ok(cmd_extract(e));
    }
    // Interactive stdin blocks the main thread while the Operator continues to check in.
    let mut builder = if cli.cmd.is_none() {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder.worker_threads(1);
        builder
    } else {
        tokio::runtime::Builder::new_current_thread()
    };
    let rt = builder.enable_all().build().map_err(AppError::Runtime)?;
    let result = match cli.cmd {
        Some(cmd) => rt.block_on(dispatch(cmd)),
        None => rt
            .block_on(zero_agent::interactive::start(&home::za_home()?))
            .map_err(Into::into),
    };
    // Фоновые задачи (зонды, монитор, обход каталогов) отменяются; блокирующие вызовы
    // ждутся не дольше `SHUTDOWN_TIMEOUT`.
    rt.shutdown_timeout(SHUTDOWN_TIMEOUT);
    result
}

async fn dispatch(cmd: Cmd) -> Result<ExitCode, AppError> {
    match cmd {
        Cmd::Reflect { model, watch, .. } => Ok(Box::pin(zero_agent::ui::reflect::command(
            &home::za_home()?,
            model,
            watch,
        ))
        .await),
        Cmd::Human { model } => {
            Ok(Box::pin(zero_agent::ui::human::command(&home::za_home()?, model)).await)
        }
        Cmd::Operator { action } => {
            let home = home::za_home();
            if matches!(
                action,
                zero_agent::operator::Command::Join {
                    autostart: true,
                    ..
                }
            ) && !home.as_ref().is_ok_and(|dir| dir.is_absolute())
            {
                let issue = za_operator::install::BootIssue::Home;
                eprintln!("{}", issue.marker());
                return Err(za_operator::Error::Boot(issue).into());
            }
            Box::pin(zero_agent::operator::command(&home?, action)).await?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Schedule { action } => {
            Box::pin(zero_agent::schedule::command(&home::za_home()?, action)).await?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Daemon {
            projects,
            headless,
            port,
            telemetry,
        } => {
            zero_agent::ui::daemon(
                home::za_home()?,
                projects,
                headless,
                port.unwrap_or(0),
                telemetry,
            )
            .await
            .map_err(AppError::Ui)?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Ui {
            port,
            telemetry,
            list,
        } => {
            if list {
                zero_agent::ui::list(&home::za_home()?).map_err(AppError::Ui)?;
                return Ok(ExitCode::SUCCESS);
            }
            zero_agent::ui::serve(home::za_home()?, port, telemetry)
                .await
                .map_err(AppError::Ui)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(feature = "test-hooks")]
        Cmd::Memory {
            action:
                MemoryCmd::Compare {
                    project,
                    run,
                    mode,
                    revision,
                    budget_bytes,
                },
        } => {
            let home = home::za_home()?;
            let result = zero_agent::memory::trial::compare(
                &home,
                &project,
                run,
                mode,
                revision,
                budget_bytes,
            )
            .await?;
            println!("{result}");
            Ok(if result["state"] == "finished" {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Cmd::Memory {
            action:
                MemoryCmd::Document {
                    project,
                    path,
                    index,
                },
        } => {
            if let Some(summary) = zero_agent::memory::upload_document(
                &home::za_home()?,
                &project,
                &path,
                index,
                || Ok(true),
            )
            .await?
            {
                println!("{summary}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action:
                MemoryCmd::Report {
                    project,
                    path,
                    attachments,
                },
        } => {
            println!(
                "{}",
                zero_agent::memory::upload_report(&home::za_home()?, &project, &path, &attachments)
                    .await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Check { project },
        } => {
            println!(
                "{}",
                zero_agent::memory::check_refs(&home::za_home()?, &project).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Verify { project, path },
        } => {
            println!(
                "{}",
                zero_agent::memory::verify_refs(&home::za_home()?, &project, &path).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Sync { project },
        } => {
            println!(
                "{}",
                zero_agent::memory::sync_code(&home::za_home()?, &project).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Init { project, name },
        } => {
            zero_agent::memory::init(&home::za_home()?, &project, name).await?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action:
                MemoryCmd::Activity {
                    project,
                    run,
                    before,
                    json,
                },
        } => {
            print!(
                "{}",
                inspector::memory_activity(&home::za_home()?, &project, run, before, json).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action:
                MemoryCmd::Feedback {
                    project,
                    run,
                    entry,
                    rating,
                },
        } => {
            let choice = entry.as_deref().zip(rating.as_deref());
            print!(
                "{}",
                zero_agent::memory::feedback::feedback(&home::za_home()?, &project, run, choice)
                    .await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Session { project, run },
        } => {
            println!(
                "{}",
                inspector::memory_session(&home::za_home()?, &project, run).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Status { project, json },
        } => {
            zero_agent::memory::status(&home::za_home()?, &project, json).await?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::Outbox { project, action },
        } => {
            use zero_agent::memory::OutboxAction as A;
            zero_agent::memory::outbox(
                &home::za_home()?,
                &project,
                match action {
                    QueueCmd::List => A::List,
                    QueueCmd::Retry => A::Retry,
                    QueueCmd::Drop { id } => A::Drop(id),
                },
            )
            .await?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Memory {
            action: MemoryCmd::SendStep { project, run },
        } => {
            use za_memory::gateway::StepOutcome;
            let home = home::za_home()?;
            let outcome = zero_agent::memory::send_step(&home, &project, run).await?;
            println!(
                "{}",
                serde_json::to_string(&outcome).map_err(AppError::Json)?
            );
            Ok(match outcome {
                StepOutcome::Recorded | StepOutcome::AlreadyRecorded => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            })
        }
        Cmd::Memory {
            action:
                MemoryCmd::Shadow {
                    project,
                    run,
                    budget_bytes,
                },
        } => {
            let home = home::za_home()?;
            let report =
                zero_agent::memory::context_shadow(&home, &project, run, budget_bytes).await?;
            println!(
                "{}",
                serde_json::to_string(&report).map_err(AppError::Json)?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Relay { action } => Ok(Box::pin(action.run()).await),
        Cmd::Acp {
            project,
            memory_read,
            model,
        } => {
            Box::pin(zero_agent::acp::serve(
                &home::za_home()?,
                &project,
                memory_read,
                model,
            ))
            .await
            .map_err(AppError::Editor)?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Mcp { action } => {
            action.run().await.map_err(AppError::Connector)?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Migrations {
            project,
            database,
            json,
        } => {
            let report =
                zero_agent::migrations::preview(&home::za_home()?, &project, &database).await;
            println!("{}", report.render(json));
            Ok(if report.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Cmd::Doctor {
            json,
            port,
            journal,
            fix,
            project,
        } => {
            // Preserve the original serialized report for scripts in both locales.
            let ru = std::env::var("ZA_LANG").as_deref() == Ok("ru");
            zero_agent::ui::in_language(
                json || ru,
                cmd_doctor(
                    json,
                    journal,
                    fix,
                    project.as_deref(),
                    port.unwrap_or(0),
                    ru,
                ),
            )
            .await
        }
        Cmd::DemoRun {
            project,
            steps,
            resume,
            crash_at,
        } => cmd_demo(&project, steps, resume, crash_at).await,
        Cmd::Replay { project, run } => cmd_replay(&project, run).await,
        Cmd::Models { json, action } => {
            let home = home::za_home()?;
            Ok(match action {
                None => models::cmd_models(&home, json).await?,
                Some(ModelsCmd::Login) => zero_agent::subscription::login(&home).await?,
                Some(ModelsCmd::Probe { id }) => models::cmd_probe(&home, &id, json).await?,
            })
        }
        Cmd::Ask {
            model,
            priority,
            text,
        } => {
            let home = home::za_home()?;
            let args = AskArgs {
                model,
                priority: priority.into(),
                text,
            };
            Ok(models::cmd_ask(&home, args).await?)
        }
        Cmd::Resources { json, watch } => {
            let home = home::za_home()?;
            Ok(resources::cmd_resources(&home, json, watch).await?)
        }
        Cmd::Run(r) => {
            if r.agents_md {
                // D83: флаг удалён, инструкции проекта — по доверию.
                eprintln!(
                    "bfg: флаг --agents-md удалён: AGENTS.md (или CLAUDE.md) читается у доверенного проекта; доверие: bfg trust --project \"{}\"",
                    r.project.display()
                );
                return Ok(ExitCode::from(EXIT_REMOVED_FLAG));
            }
            let home = home::za_home()?;
            Ok(agent_run::cmd_run(&home, run_args(*r)).await?)
        }
        Cmd::Answer {
            project,
            interrupt,
            text,
            approve,
            deny,
            note,
            done,
            not_done: _,
        } => {
            let home = home::za_home()?;
            // Ровно один вид ответа обеспечивает группа `reply`.
            let answer = match text {
                Some(t) => Answer::Text(t),
                None if approve => Answer::Approve,
                None if deny => Answer::Deny(note),
                None if done => Answer::Done,
                None => Answer::NotDone,
            };
            Ok(agent_run::cmd_answer(&home, &project, &interrupt, answer).await?)
        }
        Cmd::Inspect(i) => {
            let home = home::za_home()?;
            let args = InspectArgs {
                project: i.project,
                run: i.run,
                turn: i.turn,
                raw: i.raw,
                json: i.json,
            };
            Ok(inspector::cmd_inspect(&home, args).await?)
        }
        Cmd::Cost {
            project,
            run,
            expect_seq,
            memory,
            json,
        } => {
            let home = home::za_home()?;
            print!(
                "{}",
                inspector::cost(&home, &project, run, expect_seq, json, memory).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Progress {
            project,
            run,
            agent,
            limit,
            json,
        } => {
            let home = home::za_home()?;
            print!(
                "{}",
                inspector::progress(&home, &project, run, agent, limit, json).await?
            );
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Stats { project, run, json } => {
            let home = home::za_home()?;
            Ok(inspector::cmd_stats(&home, &project, run, json).await?)
        }
        // `run` вызывает `extract` до рантайма; здесь — тот же разбор.
        Cmd::Extract(e) => Ok(cmd_extract(e)),
        Cmd::Audit {
            project,
            verify,
            json,
        } => {
            let home = home::za_home()?;
            // D144: журнал маскировался при записи (D100) — выгрузка маскирует шаблонами,
            // ключи Vault не раскрываются.
            let masker = StoreSecrets::patterns_only().masker();
            Ok(audit_cmd::cmd_audit(&home, &project, verify, json, &masker).await?)
        }
        Cmd::Checkpoints { action } => {
            let home = home::za_home()?;
            Ok(match action {
                CheckpointsCmd::Prune { project, all } => {
                    checkpoints_cmd::cmd_prune(&home, &project, all).await?
                }
                CheckpointsCmd::List { project, json } => {
                    checkpoints_cmd::cmd_list(&home, &project, json).await?
                }
                CheckpointsCmd::Restore {
                    project,
                    id,
                    delete_new,
                    json,
                } => checkpoints_cmd::cmd_restore(&home, &project, &id, delete_new, json).await?,
            })
        }
        Cmd::Backup {
            project,
            list,
            restore,
            into,
        } => {
            let dir = journal_dir(&project)?;
            if list {
                for name in za_store::backup::list(&dir)? {
                    println!("{name}");
                }
            } else if let (Some(name), Some(target)) = (restore, into) {
                let dest = zero_agent::journal::restore_profile(&dir, &project, &name, &target)?;
                println!(
                    "Журнал восстановлен в {}. Перед продолжением проверьте доверие, разрешения и выполненные действия.",
                    dest.display()
                );
            } else {
                let store = zero_agent::journal::open_read_only_async(&dir).await?;
                let path = store.backup().await?;
                println!("{}", path.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Journal {
            action:
                JournalCmd::Export {
                    project,
                    run,
                    format,
                },
        } => {
            let home = home::za_home()?;
            // D144: только шаблоны, как у `audit`.
            let masker = StoreSecrets::patterns_only().masker();
            Ok(match format {
                JournalFormat::Jsonl => {
                    audit_cmd::cmd_journal_export(&home, &project, run, &masker).await?
                }
                JournalFormat::Atif => audit_cmd::cmd_atif(&home, &project, run, &masker).await?,
            })
        }
        Cmd::Trust { project, revoke } => {
            let home = home::za_home()?;
            Ok(cmd_trust(&home, &project, revoke).await?)
        }
        Cmd::Secret {
            action: SecretCmd::List { project },
        } => {
            let home = home::za_home()?;
            Ok(cmd_secret_list(&home, project.as_deref()).await)
        }
        Cmd::Skills {
            action:
                SkillsCmd::Install {
                    name,
                    project,
                    dry_run,
                },
        } => {
            zero_agent::skills::install(&home::za_home()?, &project, &name, dry_run)?;
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Skills {
            action: SkillsCmd::List { project },
        } => {
            let home = home::za_home()?;
            Ok(cmd_skills_list(&home, project.as_deref()).await?)
        }
    }
}

async fn cmd_doctor(
    json: bool,
    journal: bool,
    fix: bool,
    project: Option<&Path>,
    port: u16,
    ru: bool,
) -> Result<ExitCode, AppError> {
    if journal {
        let report = doctor::journal_with_fix(
            home::za_home().ok().as_deref(),
            project.unwrap_or(Path::new(".")),
            fix,
        )
        .await;
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(AppError::Json)?
            );
        } else {
            if let Some(repair) = &report.repair {
                if ru {
                    println!(
                        "Обновление с v{}. Резервная копия {}",
                        repair.from, repair.backup
                    );
                } else {
                    println!("Upgrade from v{}. Backup {}", repair.from, repair.backup);
                }
            }
            println!(
                "journal {} {}",
                report.journal.label(),
                report.journal.detail()
            );
        }
        return Ok(
            if matches!(report.journal, doctor::Check::Fail(_)) || report.schema.is_none() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            },
        );
    }
    let url = std::env::var(LLAMA_URL_ENV).ok();
    let token = zero_agent::config::memory_token_from_env();
    let za_home = home::za_home().ok();
    // Защищённое место в каталоге запуска — строка stderr, как у `run` (R1-M D157).
    for line in doctor::sealed_in_cwd_lines(za_home.as_deref()).await {
        eprintln!("{line}");
    }
    let report = doctor::run_with_port(url.as_deref(), za_home.as_deref(), token, port).await;
    if json {
        let text = serde_json::to_string_pretty(&report).map_err(AppError::Json)?;
        println!("{text}");
    } else {
        print!("{}", report.render());
    }
    Ok(if report.has_failure() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

async fn cmd_demo(
    project: &Path,
    steps: u32,
    resume: Option<RunId>,
    crash_at: Option<CrashPoint>,
) -> Result<ExitCode, AppError> {
    std::fs::create_dir_all(project).map_err(|source| AppError::Io {
        what: "каталог проекта",
        path: project.to_path_buf(),
        source,
    })?;
    let dir = journal_dir(project)?;
    // Продолжение часто идёт сразу после аварийного завершения: блокировка
    // убитого процесса может сниматься не мгновенно.
    let store = if resume.is_some() {
        open_retrying_async(&dir).await?
    } else {
        ProjectStore::open(&dir)?
    };
    let run = match resume {
        Some(run) => {
            if store.get_run(run).await?.is_none() {
                return Err(StoreError::UnknownRun(run).into());
            }
            run
        }
        None => RunId::new(),
    };
    // id run нужен до шагов: при аварийном завершении по нему продолжают.
    println!("{run}");
    let _ = std::io::stdout().flush();

    let cfg = DemoConfig {
        steps,
        workdir: project.to_path_buf(),
        crash_at,
    };
    match run_demo(&store, run, &cfg).await? {
        DemoOutcome::Done => {
            println!("done");
            Ok(ExitCode::SUCCESS)
        }
        DemoOutcome::NeedsDecision(ids) => {
            println!("needs_decision");
            for id in &ids {
                println!("{id}");
            }
            eprintln!(
                "bfg: исход необратимых действий неизвестен, run приостановлен до решения пользователя"
            );
            Ok(ExitCode::from(EXIT_NEEDS_DECISION))
        }
    }
}

async fn cmd_replay(project: &Path, run: RunId) -> Result<ExitCode, AppError> {
    let dir = journal_dir(project)?;
    if !dir.join(JOURNAL_FILE).is_file() {
        return Err(AppError::NoJournal(dir));
    }
    let store = open_retrying_async(&dir).await?;
    println!("{}", replay_hash(&store, run).await?);
    Ok(ExitCode::SUCCESS)
}

/// Каталог журнала проекта в `ZA_HOME`.
fn journal_dir(project: &Path) -> Result<PathBuf, AppError> {
    home::journal_dir(&home::za_home()?, project).map_err(|source| AppError::Io {
        what: "каталог проекта",
        path: project.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_point_parses() {
        assert_eq!(parse_crash("intent:2"), Ok(CrashPoint::AfterIntent(2)));
        assert_eq!(parse_crash("execute:3"), Ok(CrashPoint::AfterExecute(3)));
        assert!(parse_crash("execute").is_err());
        assert!(parse_crash("receipt:1").is_err());
        assert!(parse_crash("intent:-1").is_err());
    }

    /// D78: `--grant <путь>=rw` — режим rw, без режима — ro; повтор флага — несколько
    /// грантов, `=` отделяет режим от пути Windows с `:`.
    #[test]
    fn grant_flag_parsed() {
        let cli = Cli::try_parse_from([
            "bfg",
            "run",
            "--project",
            "p",
            "--grant",
            r"D:\data=rw",
            "--grant",
            "/srv/ro",
            "задача",
        ])
        .unwrap();
        let Some(Cmd::Run(r)) = cli.cmd else { panic!() };
        let args = run_args(*r);
        assert_eq!(args.grants.len(), 2);
        assert_eq!(args.grants[0], (PathBuf::from(r"D:\data"), GrantMode::Rw));
        assert_eq!(args.grants[1].1, GrantMode::Ro);
        // С `--resume` грант допустим (добавляется с границы, D92).
        let id = RunId::new().to_string();
        assert!(
            Cli::try_parse_from([
                "bfg",
                "run",
                "--project",
                "p",
                "--resume",
                &id,
                "--grant",
                "/x"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["bfg", "run", "--project", "p", "--grant", "/x=wr", "t"]).is_err()
        );
    }

    #[test]
    fn bypass_mode_parses() {
        let cli =
            Cli::try_parse_from(["bfg", "run", "--project", "p", "--mode", "bypass", "t"]).unwrap();
        let Some(Cmd::Run(r)) = cli.cmd else { panic!() };
        assert_eq!(r.mode.map(RunMode::from), Some(RunMode::Bypass));
    }

    #[test]
    fn cli_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
