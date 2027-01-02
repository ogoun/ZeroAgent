//! Команды `run` и `answer` (R1-B1): цикл агента поверх `Gateway` и журнала проекта.
//!
//! `run` создаёт run (`za_agent::start_run`) или продолжает его (`--resume`,
//! `za_agent::resume_run`). Первая строка stderr — `run <id>`; текст ответа идёт в stdout
//! по событиям `model.delta` шины (D35), в конце — перевод строки. Ctrl+C — пауза run
//! (`RunControl::pause`, D26), второй Ctrl+C — выход с кодом 4 без ожидания паузы.
//!
//! Коды выхода (D28): 0 — `done` или `partial`; 1 — ошибка или `failed`; 3 — нужно
//! решение (`needs_input`, `needs_approval`, `needs_decision`), в stderr строка
//! `bfg: ответьте: bfg answer --interrupt <id> …`; 4 — прочая пауза или
//! `blocked_on_budget`; 5 — `blocked`; 6 — `cancelled`; 130 — ожидание Vault памяти
//! отменено (Ctrl+C до старта run, R1-M D143): run не создан (у resume — не продолжен),
//! строка `run <id> не создан`. Аварийное завершение (`abort`) даёт на Windows
//! `0xC0000409` (`__fastfail`), на Unix — SIGABRT; признак настоящего «нужно решение» —
//! строка `ответьте:`.
//!
//! `answer` открывает журнал, записывает решение прерывания и выходит; цикл продолжает
//! `run --resume`. Ответ на одобрение (`appr-…`) и на доверие (`trust-…`) закрывает
//! прерывание и пишет аудит одной транзакцией (`resolve_with_audit`, R1-C1 D91):
//! `approval.resolved`, а при доверии ещё `trust.granted` с набором доверенных файлов на
//! момент ответа (D83).
//!
//! R1-C1 (задача 13): `run` подключает нативные инструменты (`za_tools::native_capability`),
//! чекпоинты, политику (глобальная, у доверенного проекта — и проектная), корни проекта,
//! маску секретов и набор доверия. До цикла: проверка доверия ([`crate::trust::trust_check`]),
//! уборка остатков прошлых сбоев, `policy.loaded`, гранты (`--grant`, `[[policy.grants]]`);
//! у доверенного проекта — `AGENTS.md` или `CLAUDE.md`. Resume сверяет якорь аудита из
//! снимка и передаёт отличия доверия, политики и грантов через `ResumeChange`. Пауза
//! `needs_trust` — код 3.
//!
//! R1-C2 (задача 14): `run` строит сетевой шлюз один раз на процесс и регистрирует
//! `web_fetch` и `web_search` ([`crate::web`]; веб не выключен глобально или проектом,
//! поиск — встроенный метапоиск, DuckDuckGo Lite или SearXNG), подключает извлекатель в подпроцессе
//! ([`crate::extract::RunExtractor`]: PDF в `read` и `web_fetch`, HTML у `web_fetch`) и
//! каталог скиллов ([`crate::skills::catalog`] после проверки доверия; пустой каталог —
//! без capability `skills` и `activate_skill`, m7 ревью задачи 13). Resume регистрирует
//! веб-инструменты, только если они есть в замороженном префиксе run (новых инструментов
//! посреди run нет, а выключенный сейчас веб не включается); веб-инструмент префикса,
//! выключенный конфигурацией после старта, снимается с исполнения: вызов отвечает модели
//! `<имя>: web tools are disabled by configuration since this run started` (Ruling «Задача
//! 15»), в stderr — строка о выключенном вебе. `policy.loaded` получает
//! `web_disabled` и `search_host` и сверяется с действующим снимком у нового run и у
//! каждого resume (I1 ревью задачи 14). Печать: строки `web.request` (D112), `skill.activated`
//! (D122) и предупреждение о тире standard на окне меньше 32k (D169).
//!
//! R1-M (задача 1): корни run знают домашний каталог пользователя (`Roots::with_home` по
//! [`crate::home::user_home`]) — `ZA_HOME` и `~/.zeroaimemory/` защищены от любого доступа
//! инструментов модели (D157); проект внутри защищённого места — [`RunError::SealedProject`].
//!
//! R1-M (задача 5, D143, D160): ключи моделей — из Vault памяти, порядок `cmd_run`:
//! конфигурация → план ключей ([`KeyPlan`], порядок D24) → статические проверки
//! ([`preflight`]: корни, защищённое место, гранты — до ожидания, M2 ревью задачи 5) →
//! журнал проекта: доверие и привязка к решению (D135), журнал закрывается → память
//! ([`memory_runtime`]: обнаружение, привязка) → ожидание и раскрытие ([`wait_for_keys`]) →
//! маска процесса ([`za_secrets::MaskCell`]) → сверка доверия, если ключ из Vault решения
//! (I2) → [`StoreSecrets`] (кэш, фильтр чекпоинтов) → `start_gateway` → `select` → журнал
//! проекта снова (блокировка `journal.lock` на run), `prepare` и её сверка доверия (I2) →
//! `start_run`. На время ожидания журнал не держится. Ctrl+C во время ожидания — код 130,
//! run не создаётся. Доверие снято во время ожидания, а ключ — из Vault решения: run не
//! создаётся, код 1, [`TRUST_CHANGED`]. Раскрытия — записи аудита `secret.revealed` и события
//! `secret.revealed` шага 0 (или первые события resume), значений нет; старт сорвался после
//! раскрытия — аудит всё равно пишется, журнал недоступен — строка stderr без значения.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use za_agent::{
    AuditHead, EnvInfo, Grant, GrantMode, GrantSource, LoopDeps, LoopError, LoopOutcome,
    PolicyError, PolicySnapshot, ResumeChange, RuleOfTwoNotice, RunSpec, TrustSetFn, WorkMode,
    builtin_tools, control_channel, git_branch, resume_run, skills_capability, start_run,
};
use za_core::extract::Extractor;
use za_core::paths::{self, Roots};
use za_core::{
    Access, AgentEvent, EventBus, InterruptKind, Journal, Tool, ToolRegistry, UnknownDecision,
    resolve_unknown,
};
use za_jail::DirectRunner;
use za_llm::{EndpointId, SelectError, Selection};
use za_memory::vault::SCOPE_SOLUTION;
use za_memory::{Revealed, TokioClock, process_mask, session_id};
use za_protocol::{
    Actor, Budget, BudgetKind, EventKind, Priority, RunId, RunMode, RunRole, RunStatus, Seq, Tier,
    audit_action, pause_reason,
};
use za_secrets::SecretMasker;
use za_store::{AuditNew, INTERRUPT_OPEN, InterruptRow, ProjectStore, StoreError};
use za_tools::{
    AgentHome, GitCheckpointer, NativeDeps, ReadTracker, SecretFilter, Shell, native_capability,
};

use crate::config::{
    AgentConfig, PROJECT_CONFIG, ProjectConfig, load_config, parse_project_config,
};
use crate::extract::RunExtractor;
use crate::home;
use crate::interactive::Dialog;
use crate::journal::open_retrying_async;
use crate::memory::{
    JournalAccess, KeyPlan, KeyRing, MemoryMode, WaitError, memory_runtime, project_binding,
    revealed_audit, revealed_event, wait_for_keys,
};
use crate::models::{CommandError, PROBE_WAIT, start_gateway, state_text, wait_endpoint};
use crate::operator::direct::{self, Route};
use crate::secret::StoreSecrets;
use crate::trust::{
    TrustSet, current_set, project_instructions, read_trusted, trust_check, trust_set,
};

/// Код выхода: `done` или `partial`.
pub const EXIT_DONE: u8 = 0;
/// Код выхода: ошибка или `failed`.
pub const EXIT_ERROR: u8 = 1;
/// Код выхода: нужно решение пользователя (`needs_input`, `needs_approval`, `needs_decision`).
pub const EXIT_NEEDS_DECISION: u8 = 3;
/// Код выхода: прочая пауза или `blocked_on_budget`.
pub const EXIT_PAUSED: u8 = 4;
// Use only the most recent receipt. Older builds did not record a
// category, and a previous invocation of Operator does not identify a source.
fn privacy_category(receipt: &serde_json::Value, russian: bool) -> Option<&'static str> {
    let raw = receipt
        .pointer("/result/message")?
        .as_str()?
        .strip_prefix("model_error:")?;
    let failure: serde_json::Value = serde_json::from_str(raw).ok()?;
    if failure["error"]["class"] != "privacy_blocked" {
        return None;
    }
    let (ru, en) = match failure["error"]["message"].as_str()? {
        "privacy/phone" => ("номер телефона", "a phone number"),
        "privacy/email" => ("адрес электронной почты", "an email address"),
        "privacy/identifier" => ("номер документа или карты", "a personal ID or card number"),
        "privacy/personal" => ("персональные данные", "personal data"),
        "privacy/assignment" => (
            "присваивание значения паролю, ключу или токену",
            "a password, key or token assignment",
        ),
        "privacy/credential" => ("секрет или данные авторизации", "a secret or credential"),
        "privacy/attachment" => ("вложение", "an attachment"),
        _ => return None,
    };
    Some(if russian { ru } else { en })
}

pub(crate) async fn privacy_hint(store: &ProjectStore, run: RunId, russian: bool) -> String {
    let operator = store
        .has_tool_start(run, crate::operator::tool::NAME)
        .await
        .unwrap_or(true);
    let receipt = store
        .latest_event(run, EventKind::EffectReceipt)
        .await
        .ok()
        .flatten();
    let category = receipt
        .as_ref()
        .and_then(|e| privacy_category(&e.payload, russian));
    let reason = match (russian,category) {
        (true,Some(kind)) => format!("Встроенный фильтр bfg остановил отправку в облако. В запросе или его истории найдено совпадение по формату ({kind}). Возможна ошибка распознавания."),
        (false,Some(kind)) => format!("The built-in bfg filter stopped the cloud request. The request or its history matched a pattern for {kind}. This may be a false positive."),
        (true,None) => "Встроенный фильтр bfg остановил отправку в облако. Проверяется весь запрос, включая историю и результаты инструментов.".to_owned(),
        (false,None) => "The built-in bfg filter stopped the cloud request. It covers the whole request, including history and tool results.".to_owned(),
    };
    let next = match (operator, russian) {
        (true, true) => {
            "Проверьте результаты в «Узлы → Задания». Пауза не отменяет выданные задания. Не повторяйте изменения с неизвестным результатом. Для работы с закрытыми данными выберите локальную модель и введите /resume."
        }
        (true, false) => {
            "Check results in Nodes → Tasks. Pausing does not cancel issued jobs. Do not repeat changes with unknown outcomes. For sensitive data, choose a local model and enter /resume."
        }
        (false, true) => {
            "Для работы с закрытыми данными выберите локальную модель и введите /resume."
        }
        (false, false) => "For sensitive data, choose a local model and enter /resume.",
    };
    let helper = if russian {
        "Фильтр работает независимо от локального помощника."
    } else {
        "The filter runs independently of the local helper."
    };
    format!("{reason} {helper} {next}")
}
/// Код выхода: `blocked`.
pub const EXIT_BLOCKED: u8 = 5;
/// Код выхода: `cancelled`.
pub const EXIT_CANCELLED: u8 = 6;
/// Код выхода: ожидание Vault памяти отменено (Ctrl+C) — run не создан (R1-M D143).
pub const EXIT_INTERRUPTED: u8 = 130;
/// Имя файла журнала в каталоге журнала проекта.
pub const JOURNAL_FILE: &str = "journal.db";
/// Поле payload прерывания доверия с хэшем показанного набора (`TrustSet::hash`).
pub const TRUST_SET_HASH: &str = "set_hash";
/// Разделитель в id повторного прерывания доверия (`<база>-set<хэш>`).
const TRUST_REASK_MARK: &str = "-set";
/// Actor записей аудита, которые пишет решение пользователя в `answer`.
const AUDIT_ACTOR_USER: &str = "user";
/// Actor записей аудита, которые пишет бинарник сам (`policy.loaded`, гранты
/// `[[policy.grants]]`, раскрытия ключей `secret.revealed`).
pub(crate) const AUDIT_ACTOR_RUNTIME: &str = "runtime";
/// Длина аргументов вызова в подсказке одобрения, символы (D96).
const ARGS_SHOWN_CHARS: usize = 400;

/// Ошибка команд `run` и `answer`.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("терминал: {0}")]
    Terminal(#[from] std::io::Error),
    #[error("{0}")]
    Operator(&'static str),
    #[error("история диалога: {0}")]
    Dialogue(&'static str),
    #[error("ZeroAIMemory: {0}")]
    Recall(&'static str),
    #[error("ZeroAIMemory: {0}")]
    MemorySession(String),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Loop(#[from] LoopError),
    #[error("{what} {}: {source}", path.display())]
    Io {
        what: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("журнал проекта {} не найден: в нём ещё не было run", .0.display())]
    NoJournal(PathBuf),
    #[error("прерывание {0} не найдено")]
    UnknownInterrupt(String),
    #[error("набор доверенных файлов проекта {}: {source}", path.display())]
    TrustSet {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("прерывание {id} вида {kind}: {hint}")]
    WrongAnswer {
        id: String,
        kind: String,
        hint: &'static str,
    },
    /// Политика: режим `bypass` без `allow_bypass`, неверное правило (D80).
    #[error(transparent)]
    Policy(#[from] PolicyError),
    /// Путь гранта (`--grant`, `[[policy.grants]]`) не разрешается (D78).
    #[error("грант {path}: {reason}")]
    Grant { path: String, reason: String },
    /// Запись аудита из снимка run не найдена в цепочке (D91, m1 ревью задачи 4).
    #[error(
        "журнал аудита проекта изменён: записи {seq}, сохранённой при прошлом запуске run, нет в цепочке; проверка: bfg audit --verify"
    )]
    AuditAnchor { seq: u64 },
    /// Сетевой шлюз не построен (D107): неверные настройки `[web]`.
    #[error("веб: {0}")]
    Web(#[from] za_web::WebError),
    /// Каталог проекта внутри защищённого места (R1-M D157): `ZA_HOME` или
    /// `~/.zeroaimemory/` — там инструменты агента не работают.
    #[error(
        "каталог проекта {} внутри защищённого места (ZA_HOME или ~/.zeroaimemory): инструменты агента туда не обращаются; запустите run в другом каталоге",
        display_path(.0)
    )]
    SealedProject(PathBuf),
    /// Домашний каталог пользователя не канонизируется (R1-M D157, Minor 5 ревью задачи 1):
    /// сетевой путь, висячая ссылка. Защищённое место `~/.zeroaimemory/` не построить —
    /// run не стартует (fail-closed).
    #[error(
        "домашний каталог пользователя {} ({}): {source}; защищённое место ~/.zeroaimemory не построить — run не запускается",
        display_path(path),
        home::user_home_var()
    )]
    UserHome {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Точка аварийного завершения `--crash-at` (D33; только для тестов).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCrash {
    /// `std::process::abort()` на первом `model.delta` хода N (ходы с 1).
    AfterDelta(u32),
    /// `std::process::abort()` внутри слота вызова инструмента шага N (шаги с 1) после
    /// самого вызова: `tool.started` и чекпоинт записаны, инструмент отработал,
    /// квитанции и `tool.finished` нет (R1-C1 D92, `CrashPoint::InTool`). Resume видит
    /// намерение без квитанции: класс `NonIdempotent` даёт прерывание `unk-…`.
    InTool(u64),
    /// `std::process::abort()` после записи эффекта границы шага N (шаги с 1), до снимка
    /// шага (`CrashPoint::AfterBoundary`): квитанции вызовов шага N − 1 записаны, а снимка
    /// после них нет. Resume реплеит шаг N − 1 по квитанциям — без повторного вызова
    /// (R1-C2, приёмка: реплей `web_fetch` без сети, D112).
    AfterBoundary(u64),
}

/// Разбор `--crash-at after-delta:N`, `in-tool:N` и `after-boundary:N`.
pub fn parse_run_crash(s: &str) -> Result<RunCrash, String> {
    let bad = || format!("ожидается after-delta:N, in-tool:N или after-boundary:N, получено {s:?}");
    let (kind, n) = s.split_once(':').ok_or_else(bad)?;
    let n: u32 = n.trim().parse().map_err(|_| bad())?;
    match kind.trim() {
        "after-delta" if n >= 1 => Ok(RunCrash::AfterDelta(n)),
        "in-tool" if n >= 1 => Ok(RunCrash::InTool(u64::from(n))),
        "after-boundary" if n >= 1 => Ok(RunCrash::AfterBoundary(u64::from(n))),
        _ => Err(bad()),
    }
}

/// Крюк сбоя цикла для `--crash-at in-tool:N` и `after-boundary:N`: настоящее аварийное
/// завершение процесса (эквивалент `kill -9`) в точке `CrashPoint::InTool { step: N,
/// after_call: true }` или `CrashPoint::AfterBoundary { step: N }`.
fn crash_hook(crash: Option<RunCrash>) -> Option<za_agent::CrashHook> {
    let at = match crash? {
        RunCrash::InTool(step) => za_agent::CrashPoint::InTool {
            step,
            after_call: true,
        },
        RunCrash::AfterBoundary(step) => za_agent::CrashPoint::AfterBoundary { step },
        RunCrash::AfterDelta(_) => return None,
    };
    Some(Arc::new(move |p| {
        if p == at {
            std::process::abort();
        }
        false
    }))
}

/// Аргументы нового run.
#[derive(Debug, Clone)]
pub struct NewRunArgs {
    pub attachment: Option<Box<za_agent::TextAttachment>>,
    pub work: Option<Vec<String>>,
    pub review: Option<za_agent::ReviewMode>,
    pub model: Option<String>,
    pub run_mode: RunMode,
    pub work_mode: Option<WorkMode>,
    pub tier: Option<Tier>,
    pub max_wait: Option<Duration>,
    pub task: String,
}

/// Аргументы `run --resume`.
#[derive(Debug, Clone)]
pub struct ResumeArgs {
    pub run: RunId,
    pub explicit: bool,
    pub model: Option<String>,
    pub input: Option<String>,
}

/// Что делает `run`.
#[derive(Debug, Clone)]
pub enum RunAction {
    New(NewRunArgs),
    Resume(ResumeArgs),
}

/// Аргументы `run`.
#[derive(Debug, Clone)]
pub struct RunArgs {
    pub project: PathBuf,
    pub memory_mode: MemoryMode,
    pub action: RunAction,
    pub budget: BudgetFlags,
    /// `--grant <путь>[=ro|=rw]` (D78): у нового run и у resume (добавляются с границы).
    pub grants: Vec<(PathBuf, GrantMode)>,
    /// Output policy for this invocation. Does not change the stored run.
    pub final_only: bool,
    pub crash: Option<RunCrash>,
    /// Предел чекпоинта git при вызове инструмента вместо `CHECKPOINT_TIMEOUT` (скрытый
    /// `--checkpoint-timeout`, только для тестов под нагрузкой: × `ZA_TEST_TIME_SCALE`).
    pub checkpoint_timeout: Option<Duration>,
    /// Тестовые подмены (D128); без признака `test-hooks` — пусто.
    pub hooks: RunHooks,
}

/// Тестовые подмены `run` (D128): поля существуют только с признаком `test-hooks`, обычная
/// и release-сборка флага `--web-resolve` не знают.
#[derive(Debug, Clone, Default)]
pub struct RunHooks {
    /// `--web-resolve host=addr`: имя разрешается шлюзом в заданный адрес мимо фильтра
    /// (`WebGateway::with_test_resolve`).
    #[cfg(feature = "test-hooks")]
    pub web_resolve: Vec<(String, std::net::SocketAddr)>,
    /// Только локальный стенд, без копирования профиля в тестовый каталог.
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    pub test_default_subscription: bool,
}

/// Разбор `--web-resolve host=addr` (D128): `addr` — `ip:port`.
#[cfg(feature = "test-hooks")]
pub fn parse_web_resolve(s: &str) -> Result<(String, std::net::SocketAddr), String> {
    let (host, addr) = s
        .split_once('=')
        .ok_or_else(|| format!("ожидается host=ip:port, получено {s:?}"))?;
    let addr = addr
        .trim()
        .parse()
        .map_err(|e| format!("адрес {addr:?}: {e}"))?;
    Ok((host.trim().to_owned(), addr))
}

/// Флаги бюджета `run`: каждый задаёт своё поле поверх базового бюджета.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BudgetFlags {
    /// `--max-steps`.
    pub steps: Option<u32>,
    /// `--max-tokens`.
    pub tokens: Option<u64>,
    /// `--max-usd`.
    pub usd: Option<f64>,
    /// `--max-gpu-ms`.
    pub gpu_ms: Option<u64>,
    /// `--max-duration` в секундах; в бюджете — `duration_ms`.
    pub duration_secs: Option<u64>,
}

impl BudgetFlags {
    /// Задан хотя бы один флаг.
    pub fn any(&self) -> bool {
        self.steps.is_some()
            || self.tokens.is_some()
            || self.usd.is_some()
            || self.gpu_ms.is_some()
            || self.duration_secs.is_some()
    }
}

/// Флаг `run`, меняющий предел вида `kind` (подсказка при `blocked_on_budget`).
pub fn budget_flag(kind: BudgetKind) -> &'static str {
    match kind {
        BudgetKind::Steps => "--max-steps N",
        BudgetKind::Tokens => "--max-tokens N",
        BudgetKind::Usd => "--max-usd USD",
        BudgetKind::GpuMs => "--max-gpu-ms МС",
        BudgetKind::Duration => "--max-duration СЕК",
    }
}

/// Разбор `--max-usd`: конечное неотрицательное число (NaN снял бы предел молча, как в
/// проверке `[budgets.run]`).
pub fn parse_usd(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("ожидается число долларов, получено {s:?}"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "предел usd должен быть конечным и не отрицательным: {s:?}"
        ));
    }
    Ok(v)
}

/// Ответ на прерывание (`answer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Ответ на `ask_user` (`input-…`).
    Text(String),
    /// Одобрение вызова (`appr-…`) или доверие к проекту (`trust-…`).
    Approve,
    /// Explicit approval of the current local action and Auto for this run.
    Auto {
        run: RunId,
        trust: String,
        unattended: bool,
        remember: bool,
    },
    /// Явное согласие на серию правок одного файла или применение этого согласия.
    FileRule {
        source: String,
        run: RunId,
        target: String,
    },
    /// Отказ в вызове (`appr-…`) или в доверии (`trust-…`) с необязательной заметкой.
    Deny(Option<String>),
    /// Неизвестный исход (`unk-…`): действие выполнено.
    Done,
    /// Неизвестный исход (`unk-…`): действие не выполнено.
    NotDone,
}

/// Бюджет `base` (у нового run — `[budgets.run]`, у resume — текущий бюджет run), поверх
/// него заданные флаги; незаданные поля остаются из `base`.
pub fn run_budget(base: &Budget, f: &BudgetFlags) -> Budget {
    let mut b = base.clone();
    if f.steps.is_some() {
        b.steps = f.steps;
    }
    if f.tokens.is_some() {
        b.tokens = f.tokens;
    }
    if f.usd.is_some() {
        b.usd = f.usd;
    }
    if f.gpu_ms.is_some() {
        b.gpu_ms = f.gpu_ms;
    }
    if let Some(s) = f.duration_secs {
        b.duration_ms = Some(s.saturating_mul(1000));
    }
    b
}

/// Текущий бюджет run — поле `budget` последнего снимка; снимка нет — без пределов
/// (`resume_run` такой run всё равно не продолжит).
async fn current_budget(store: &ProjectStore, run: RunId) -> Result<Budget, RunError> {
    let Some((_, v)) = store.latest_snapshot(run).await? else {
        return Ok(Budget::default());
    };
    match v.get("budget") {
        Some(b) => serde_json::from_value(b.clone())
            .map_err(|e| StoreError::Corrupt(format!("бюджет в снимке run {run}: {e}")).into()),
        None => Ok(Budget::default()),
    }
}

/// Путь для человека и модели: без префикса `\\?\` канонического пути Windows
/// (`\\?\C:\x` → `C:\x`, `\\?\UNC\srv\share` → `\\srv\share`).
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.into_owned()
    }
}

/// Канонический путь проекта без префикса `\\?\` (`display_path`): им пользуются
/// `<env>`, подсказки и `RunSpec.project_dir`; `project_id` канонизирует путь сам.
pub(crate) fn canonical_project(p: &Path) -> Result<PathBuf, RunError> {
    std::fs::canonicalize(p)
        .map(|c| PathBuf::from(display_path(&c)))
        .map_err(|source| RunError::Io {
            what: "каталог проекта",
            path: p.to_path_buf(),
            source,
        })
}

/// Каталог журнала проекта в `ZA_HOME`.
pub(crate) fn journal_dir(home: &Path, project: &Path) -> Result<PathBuf, RunError> {
    home::journal_dir(home, project).map_err(|source| RunError::Io {
        what: "каталог проекта",
        path: project.to_path_buf(),
        source,
    })
}

/// Журнал существующего проекта: наличие `journal.db` проверяется до открытия, иначе
/// `ProjectStore::open` создал бы пустой журнал. Открытие — с повтором на `Locked`
/// (Windows снимает блокировку убитого процесса не сразу), пауза — асинхронная (M1 ревью
/// задачи 5 R1-M).
pub(crate) async fn open_existing(home: &Path, project: &Path) -> Result<ProjectStore, RunError> {
    Ok(open_retrying_async(&existing_journal(home, project)?).await?)
}

pub(crate) async fn inspect_resume(
    home: &Path,
    project: &Path,
    recover: Option<RunId>,
) -> Result<ProjectStore, RunError> {
    let dir = existing_journal(home, project)?;
    Ok(crate::journal::open_for_resume_async(&dir, recover).await?)
}

/// Каталог журнала проекта, если `journal.db` в нём есть; иначе [`RunError::NoJournal`].
pub(crate) fn existing_journal(home: &Path, project: &Path) -> Result<PathBuf, RunError> {
    let dir = journal_dir(home, project)?;
    if !dir.join(JOURNAL_FILE).is_file() {
        return Err(RunError::NoJournal(dir));
    }
    Ok(dir)
}

/// Оболочка для `<env>`: `powershell` на Windows, иначе имя из `$SHELL` без пути или `sh`.
fn shell_name() -> String {
    if cfg!(windows) {
        return "powershell".into();
    }
    std::env::var("SHELL")
        .ok()
        .and_then(|s| {
            Path::new(s.trim())
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "sh".into())
}

/// Сегодняшняя дата по UTC, `YYYY-MM-DD` (D24).
fn today_utc() -> String {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%Y-%m-%d")
        .to_string()
}

/// `<env>` нового run. `tier`, `n_ctx` и `budget` перезаписывает `start_run` (D37).
/// Блокирующий ввод-вывод (`git_branch`): вызывать через [`blocking`].
fn env_info(project: &Path) -> EnvInfo {
    EnvInfo {
        os: std::env::consts::OS.into(),
        shell: shell_name(),
        project_dir: display_path(project),
        date: today_utc(),
        tier: Tier::Small,
        n_ctx: 0,
        budget: String::new(),
        branch: git_branch(project),
    }
}

/// Строка аргумента для подсказок: путь в кавычках.
fn quoted(p: &Path) -> String {
    format!("\"{}\"", display_path(p))
}

/// Что `run` знает о проекте до цикла (D78, D80, D83, D84): доверие, политика,
/// инструкции, гранты и корни.
struct Prepared {
    trusted: bool,
    /// Последнее решение о доверии — явный отзыв (`trust --revoke`).
    revoked: bool,
    set: TrustSet,
    policy: PolicySnapshot,
    grants: Vec<Grant>,
    roots: Roots,
    project_id: String,
    /// Проектная конфигурация доверенного проекта (`[web] enabled = false`, D105).
    project_cfg: Option<ProjectConfig>,
}

/// Статические проверки run, не зависящие от журнала и доверия: корни (D76), домашний
/// каталог, проект внутри защищённого места (D157), гранты (`--grant` и глобальные
/// `[[policy.grants]]`, пути канонизируются, D78).
struct Preflight {
    roots: Roots,
    grants: Vec<Grant>,
}

/// Дешёвые статические проверки до ожидания Vault (M2 ревью задачи 5 R1-M): незачем ждать
/// Vault и раскрывать ключ ради run, который всё равно не стартует ([`RunError::SealedProject`],
/// неверный грант, домашний каталог). Строки о защищённом месте внутри проекта — здесь же.
async fn preflight(
    za_home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    cli_grants: &[(PathBuf, GrantMode)],
    warn: bool,
) -> Result<Preflight, RunError> {
    let roots = blocking("корни проекта", project, {
        let (p, h) = (project.to_path_buf(), za_home.to_path_buf());
        move || Roots::canonical(&p, &h)
    })
    .await?;
    // Домашний каталог — своя ошибка с его путём (Minor 5 ревью задачи 1 R1-M).
    let roots = blocking("корни проекта", project, move || {
        Ok(home::with_user_home(roots))
    })
    .await?
    .map_err(|home::UserHomeError { path, source }| RunError::UserHome { path, source })?;
    // Проект внутри защищённого места (D157): любой вызов был бы отказом.
    if paths::sealed_place(&roots, &roots.project) {
        return Err(RunError::SealedProject(roots.project.clone()));
    }
    // Защищённое место внутри проекта (проект — домашний каталог или предок `ZA_HOME`):
    // команды `bash` внутри проекта его лексически не узнают (Minor 4 повторного ревью
    // fix-1 задачи 1) — строка stderr на место.
    if warn {
        let inside = blocking("защищённые места проекта", project, {
            let r = roots.clone();
            move || Ok(home::sealed_in_project(&r, true))
        })
        .await?;
        for place in inside {
            eprintln!("{}", home::sealed_in_project_line(&place));
        }
    }
    let mut grants = Vec::new();
    for (path, mode) in cli_grants {
        grants.push(grant(&roots, path, *mode, GrantSource::Cli, String::new()).await?);
    }
    for g in &cfg.policy.grants {
        grants.push(
            grant(
                &roots,
                &g.path,
                g.mode,
                GrantSource::Config,
                g.reason.clone(),
            )
            .await?,
        );
    }
    Ok(Preflight { roots, grants })
}

/// Подготовка run (новый и resume) после [`preflight`]. Порядок: доверие (D83: набор сейчас
/// против последней записи аудита доверия; не доверен — сообщение и отличия), уборка
/// остатков прошлых сбоев (`reap_leftovers` реестра групп в `ZA_HOME`, временные файлы
/// правок, D84), проектная конфигурация — только у доверенного проекта, снимок политики
/// (глобальная и проектная, ARC-041). Записи бинарника в аудит (`policy.loaded`,
/// `grant.added`) и голова аудита — в [`record_start`], прямо перед циклом (m3, m4 ревью
/// задачи 13).
async fn prepare(
    project: &Path,
    store: &ProjectStore,
    cfg: &AgentConfig,
    pre: Preflight,
    interactive: bool,
) -> Result<Prepared, RunError> {
    let check = trust_check(store, project).await?;
    if !check.trusted && !interactive {
        untrusted_message(project, &check);
    } else if !check.trusted && (check.chain_broken || check.diff.is_some()) {
        eprintln!("Доверие к папке потеряно. Проверьте файлы проекта и журнал.");
    }
    let Preflight { roots, grants } = pre;
    let project_id = home::project_id(project).map_err(|source| RunError::Io {
        what: "каталог проекта",
        path: project.to_path_buf(),
        source,
    })?;
    cleanup_leftovers(&roots, &project_id).await;
    let project_cfg = if check.trusted {
        let (p, set) = (project.to_path_buf(), check.set.clone());
        match blocking(
            "проектная конфигурация",
            project,
            move || read_trusted(&p, &set, PROJECT_CONFIG),
        )
        .await?
        {
            Some(src) => Some(parse_project_config(&src).map_err(CommandError::from)?),
            None => None,
        }
    } else {
        None
    };
    let policy = PolicySnapshot::build(&cfg.policy, project_cfg.as_ref().map(|c| &c.policy))?;
    if project_cfg
        .as_ref()
        .is_some_and(|c| c.web_enabled == Some(false))
    {
        eprintln!(
            "bfg: {PROJECT_CONFIG}: веб выключен проектом ([web] enabled = false): web_fetch и web_search в run нет"
        );
    }
    for _ in &policy.ignored {
        eprintln!(
            "bfg: {PROJECT_CONFIG}: правило allow проекта не действует (только ask и deny, ARC-041)"
        );
    }
    Ok(Prepared {
        trusted: check.trusted,
        revoked: check.revoked,
        set: check.set,
        policy,
        grants,
        roots,
        project_id,
        project_cfg,
    })
}

/// Подключения run R1-C2 (задача 14): веб-инструменты, извлекатель, каталог скиллов и
/// что из этого пишется в `policy.loaded`.
struct Wiring {
    media_gateway: Option<Arc<za_web::WebGateway>>,
    tracker: Arc<ReadTracker>,
    web: Vec<Arc<dyn Tool>>,
    extractor: Option<Arc<dyn Extractor>>,
    /// `None` — `[skills] enabled = false`.
    catalog: Option<Arc<za_skills::Catalog>>,
    /// Кто выключил веб (`crate::web::DISABLED_BY_*`); `None` — включён.
    web_disabled: Option<&'static str>,
    /// Хост поставщика поиска, если `web_search` зарегистрирован (D105).
    search_host: Option<String>,
    /// Multiple public recipients cannot be represented by the single-host field.
    search_hosts: Vec<String>,
    /// Resume: веб-инструменты и `activate_skill` замороженного префикса, которые
    /// конфигурация выключила после старта run, — имя и текст вызова
    /// (`ToolRegistry::withdraw`, Ruling «Задача 15»; [`withdrawn_skills`]).
    withdrawn: Vec<(String, String)>,
}

/// Веб-инструменты замороженного префикса `frozen`, которых нет среди зарегистрированных
/// `web`, с текстом вызова (Ruling «Задача 15», находка 1): веб выключен —
/// [`za_web::WEB_DISABLED`], убран `[web.search] url` — [`za_web::SEARCH_UNCONFIGURED`].
/// Префикс не меняется (кэш), поэтому модель видит описание и может позвать инструмент.
fn withdrawn_web(
    frozen: &BTreeSet<String>,
    web: &[Arc<dyn Tool>],
    web_disabled: Option<&str>,
) -> Vec<(String, String)> {
    [za_web::WEB_FETCH, za_web::WEB_SEARCH]
        .into_iter()
        .filter(|n| frozen.contains(*n) && !web.iter().any(|t| t.spec().schema.name == *n))
        .filter_map(|n| {
            let reason = match (web_disabled, n) {
                (Some(_), _) => za_web::WEB_DISABLED,
                (None, za_web::WEB_SEARCH) => za_web::SEARCH_UNCONFIGURED,
                // `web_fetch` при включённом вебе регистрируется всегда.
                _ => return None,
            };
            Some((n.to_owned(), za_web::withdrawn_text(n, reason)))
        })
        .collect()
}

/// `activate_skill` замороженного префикса `frozen`, когда скиллы выключены после старта
/// run (`[skills] enabled = false`, каталога нет), — имя и текст вызова (Minor 4 финального
/// ревью скиллов, по образцу веба). Записанный `skill.load` пакет реплеит до реестра (D92).
fn withdrawn_skills(
    frozen: &BTreeSet<String>,
    catalog: Option<&Arc<za_skills::Catalog>>,
) -> Option<(String, String)> {
    (catalog.is_none() && frozen.contains(za_agent::ACTIVATE_SKILL_TOOL)).then(|| {
        (
            za_agent::ACTIVATE_SKILL_TOOL.to_owned(),
            za_agent::skills_withdrawn_text(),
        )
    })
}

/// Строка stderr resume о снятых веб-инструментах (`withdrawn` из [`withdrawn_web`]).
fn withdrawn_line(withdrawn: &[(String, String)], web_disabled: Option<&str>) -> Option<String> {
    if withdrawn.is_empty() {
        return None;
    }
    let names: Vec<&str> = withdrawn.iter().map(|(n, _)| n.as_str()).collect();
    let why = match web_disabled {
        Some(crate::web::DISABLED_BY_PROJECT) => {
            format!("веб выключен после старта run ({PROJECT_CONFIG}: [web] enabled = false)")
        }
        Some(_) => "веб выключен после старта run ([web] enabled = false)".to_owned(),
        None => "поиск отключён или изменился поставщик после старта run ([web.search])".to_owned(),
    };
    Some(format!(
        "bfg: {why}: вызовы {} этого run не исполняются",
        names.join(", ")
    ))
}

/// Имена инструментов замороженного префикса из снимка run (`frozen.tools[].name`).
fn frozen_tools(snap: &Value) -> BTreeSet<String> {
    snap.get("frozen")
        .and_then(|f| f.get("tools"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// Сетевой шлюз процесса (D107) из `[web]` глобальной конфигурации; с признаком
/// `test-hooks` — подмена имён `--web-resolve` (D128).
fn gateway(
    cfg: &AgentConfig,
    #[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))] hooks: &RunHooks,
) -> Result<za_web::WebGateway, RunError> {
    let gw = za_web::WebGateway::new(crate::web::web_config(&cfg.web))?;
    #[cfg(feature = "test-hooks")]
    if !hooks.web_resolve.is_empty() {
        return Ok(gw.with_test_resolve(hooks.web_resolve.clone()));
    }
    Ok(gw)
}

/// Извлекатели run по пути бинарника `exe` (`current_exe`): нативным инструментам (`read`) и
/// `web_fetch`. Путь известен — у обоих `RunExtractor` (подпроцесс `extract`, каталог
/// `work_dir("tmp/<run>")` по первому вызову). Путь не определён (m2 ревью задачи 14):
/// `read` без извлекателя (PDF — `binary file`), а `web_fetch` остаётся в наборе с
/// [`za_core::extract::Unavailable`] — текст, JSON и XML читает, на HTML и PDF отвечает
/// `html: …`/`pdf: extraction is unavailable in this session`. DuckDuckGo Lite требует
/// извлечения HTML, а SearXNG возвращает JSON и работает без извлекателя.
pub(crate) fn extractors(
    exe: std::io::Result<PathBuf>,
    project: &Path,
    run: RunId,
) -> (Option<Arc<dyn Extractor>>, Arc<dyn Extractor>) {
    match exe {
        Ok(exe) => {
            let ex: Arc<dyn Extractor> = Arc::new(RunExtractor::new(
                Arc::new(DirectRunner),
                exe,
                project.to_path_buf(),
                run,
            ));
            (Some(Arc::clone(&ex)), ex)
        }
        Err(e) => {
            tracing::warn!(error = %e, "путь бинарника не определён: PDF и HTML не извлекаются");
            eprintln!(
                "bfg: путь бинарника не определён ({e}): PDF и HTML не извлекаются — read отвечает на PDF «binary file», web_fetch читает текст, JSON и XML, а на HTML и PDF отвечает отказом"
            );
            (None, Arc::new(za_core::extract::Unavailable))
        }
    }
}

/// Подключения run: извлекатели ([`extractors`]), шлюз и веб-инструменты, если веб не выключен
/// (`snapshot` — замороженный префикс при resume), каталог скиллов
/// после проверки доверия (проектные — у доверенного проекта по сверенному обходу, D116).
async fn wire(
    home: &Path,
    project: &Path,
    run: RunId,
    cfg: &AgentConfig,
    prep: &Prepared,
    hooks: &RunHooks,
    snapshot: Option<&Value>,
) -> Result<Wiring, RunError> {
    let names = snapshot.map(frozen_tools);
    let allowed = names.as_ref();
    let (extractor, web_extractor) = extractors(std::env::current_exe(), project, run);
    let web_disabled = crate::web::web_disabled(cfg, prep.project_cfg.as_ref());
    let mut web = Vec::new();
    let mut media_gateway = None;
    if web_disabled.is_none() {
        let mut gw = gateway(cfg, hooks)?;
        let frozen_search = snapshot.and_then(|snap| {
            snap["frozen"]["tools"]
                .as_array()?
                .iter()
                .find(|t| t["name"] == za_web::WEB_SEARCH)
                .and_then(|t| t["description"].as_str())
        });
        if let Some(search) = cfg
            .web
            .search
            .as_ref()
            .filter(|s| s.provider == crate::config::NATIVE_SEARCH)
        {
            // web_fetch remains available when a search provider is withdrawn.
            // Resuming an older task must not opt its reads into storage.
            let index = (prep.trusted
                && search.native.project_index
                && (snapshot.is_none()
                    || frozen_search == Some(search.native.description().as_str())))
            .then(|| {
                let scope = format!(
                    "{}:{}:{}:{:?}:{}",
                    prep.set.hash(),
                    prep.policy.hash,
                    cfg.web.robots,
                    cfg.web.ports,
                    cfg.web.max_bytes
                );
                home.join("projects")
                    .join(&prep.project_id)
                    .join("web-index")
                    .join(format!(
                        "{}.sqlite3",
                        blake3::hash(scope.as_bytes()).to_hex()
                    ))
            });
            gw = gw.with_search_storage(home.join("search"), index);
        }
        let gw = Arc::new(gw);
        web = crate::web::web_tools(&gw, web_extractor, &cfg.web);
        media_gateway = Some(gw);
        if let Some(names) = allowed {
            web.retain(|t| names.contains(&t.spec().schema.name));
        }
        // Если убрали URL SearXNG, нельзя незаметно отправить старую задачу
        // во внешний поиск. Новые сеансы получают текущие настройки.
        if snapshot.is_some() {
            // Сверяем полное замороженное описание с получателем. Если старый
            // формат неизвестен, безопаснее оставить поиск выключенным.
            web.retain(|t| {
                t.spec().schema.name != za_web::WEB_SEARCH
                    || frozen_search == Some(t.spec().schema.description.as_str())
            });
        }
    }
    let withdrawn = allowed.map_or_else(Vec::new, |names| withdrawn_web(names, &web, web_disabled));
    if let Some(line) = withdrawn_line(&withdrawn, web_disabled) {
        eprintln!("{line}");
    }
    let search_host = web
        .iter()
        .any(|t| t.spec().schema.name == za_web::WEB_SEARCH)
        .then(|| crate::web::search_host(&cfg.web))
        .flatten();
    let search_hosts = web
        .iter()
        .find(|t| t.spec().schema.name == za_web::WEB_SEARCH)
        .map(|t| t.subjects(&Value::Null).hosts)
        .filter(|hosts| hosts.len() > 1)
        .unwrap_or_default();
    let catalog = if cfg.skills.enabled {
        let trusted = prep.trusted.then_some((project, &prep.set));
        let cat = crate::skills::catalog(home, &cfg.skills, trusted)
            .await
            .map_err(|source| RunError::Io {
                what: "каталог скиллов",
                path: project.to_path_buf(),
                source,
            })?;
        for k in cat
            .skipped
            .iter()
            .filter(|k| k.reason == crate::skills::TREE_CHANGED)
        {
            eprintln!(
                "bfg: дерево скиллов {} изменилось после проверки доверия: его скиллы в run не читаются",
                k.path
            );
        }
        for line in crate::skills::limit_lines(&cat, &cfg.skills)
            .into_iter()
            .chain(crate::skills::linked_lines(&cat))
        {
            tracing::warn!("{line}");
        }
        Some(Arc::new(cat))
    } else {
        None
    };
    let mut withdrawn = withdrawn;
    if let Some(off) = allowed.and_then(|names| withdrawn_skills(names, catalog.as_ref())) {
        eprintln!(
            "bfg: скиллы выключены после старта run ([skills] enabled = false): вызовы {} этого run не исполняются",
            off.0
        );
        withdrawn.push(off);
    }
    Ok(Wiring {
        media_gateway,
        tracker: ReadTracker::new(),
        web,
        extractor,
        catalog,
        web_disabled,
        search_host,
        search_hosts,
        withdrawn,
    })
}

/// Записи бинарника в аудит прямо перед циклом (D78, D91): `policy.loaded` с действующим
/// снимком политики run — у нового run и у каждого resume (I1 ревью задачи 14: смена
/// `web_disabled` или `search_host` при том же хэше видна в аудите; дубликат последней
/// записи [`policy_loaded`] не пишет), `grant.added` на каждый новый грант run (источник
/// `cli` — actor `user`, `config` — `runtime`); затем голова цепочки — якорь снимка (после
/// всех записей, m3 ревью задачи 13). Аудит раскрытий ключей ([`audit_revealed`]) — после
/// грантов; `audited` ставится, как только он записан.
#[allow(clippy::too_many_arguments)]
async fn record_start(
    store: &ProjectStore,
    project: &Path,
    run: RunId,
    policy: &PolicySnapshot,
    web: &Wiring,
    grants: &[Grant],
    keys: &KeyRing,
    session: Option<&str>,
    audited: &mut bool,
) -> Result<Option<AuditHead>, RunError> {
    policy_loaded(store, project, policy, web).await?;
    grants_audit(store, run, grants).await?;
    audit_revealed(store, keys, session).await?;
    *audited = true;
    Ok(store
        .audit_head()
        .await?
        .map(|(seq, hash)| AuditHead { seq, hash }))
}

/// D143: каждое раскрытие с сервера — запись аудита проекта `secret.revealed` без значения
/// (из кэша — нет: запроса к Vault не было).
async fn audit_revealed(
    store: &ProjectStore,
    keys: &KeyRing,
    session: Option<&str>,
) -> Result<(), RunError> {
    for r in keys.revealed.iter().filter(|r| !r.cached) {
        store.append_audit(revealed_audit(r, session)).await?;
    }
    Ok(())
}

/// Блокирующая работа с ФС вне потоков tokio; ошибка — `RunError::Io` с `what` и путём.
async fn blocking<T: Send + 'static>(
    what: &'static str,
    path: &Path,
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, RunError> {
    let io = |source| RunError::Io {
        what,
        path: path.to_path_buf(),
        source,
    };
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| io(std::io::Error::other(e.to_string())))?
        .map_err(io)
}

/// Сообщение недоверенному проекту (D83, D96): что не читается и как дать доверие;
/// изменённые доверенные файлы и разрыв цепочки аудита называются.
fn untrusted_message(project: &Path, check: &crate::trust::TrustCheck) {
    if check.chain_broken {
        eprintln!(
            "bfg: цепочка журнала аудита проекта не сходится (bfg audit --verify): прежнее доверие не действует"
        );
    }
    if let Some(d) = check.diff.as_ref().filter(|d| !d.is_empty()) {
        eprintln!(
            "bfg: доверенные файлы проекта изменились после доверия: {}",
            d.describe()
        );
    }
    eprintln!(
        "bfg: проект не доверен: AGENTS.md, CLAUDE.md, {PROJECT_CONFIG} и скиллы не читаются, команды — после разового доверия (вопрос при первой команде или bfg trust --project {})",
        quoted(project)
    );
}

/// Уборка остатков прошлых сбоев (D84; заметка 3 задачи 13): деревья процессов из
/// реестра групп `ZA_HOME/projects/<id>/procs` (Linux) и временные файлы правок в
/// `.zero-agent/work/edits` — только если каталог уже есть (в чужом проекте каталоги
/// агента не создаются). Сбой уборки run не останавливает: `warn`.
async fn cleanup_leftovers(roots: &Roots, project_id: &str) {
    let procs = roots
        .za_home
        .join("projects")
        .join(project_id)
        .join("procs");
    let project = roots.project.clone();
    let r = tokio::task::spawn_blocking(move || {
        let killed = if procs.is_dir() {
            DirectRunner::reap_leftovers(&procs)
        } else {
            0
        };
        let edits = project.join(".zero-agent").join("work").join("edits");
        let cleaned = match std::fs::symlink_metadata(&edits) {
            Ok(m) if m.is_dir() => za_tools::clean_edit_leftovers(&project),
            _ => Ok(0),
        };
        (killed, cleaned)
    })
    .await;
    match r {
        Ok((killed, cleaned)) => {
            if killed > 0 {
                tracing::warn!(killed, "убиты процессы, пережившие прошлый запуск агента");
            }
            if let Err(e) = cleaned {
                tracing::warn!(error = %e, "временные файлы правок не убраны");
            }
        }
        Err(e) => tracing::warn!(error = %e, "уборка остатков не выполнена"),
    }
}

/// Убирает `.zero-agent/work/tmp/<run>` (рабочие каталоги процессов run, D84) после
/// выхода из цикла; каталога нет — ничего. Путь проверяется по компонентам без ссылок
/// (`work_dir`), внутри — `remove_dir_all` (по ссылкам не переходит).
pub(crate) async fn cleanup_run_tmp(project: &Path, run: RunId) {
    let tmp = project
        .join(".zero-agent")
        .join("work")
        .join("tmp")
        .join(run.to_string());
    let root = project.to_path_buf();
    let r = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        match std::fs::symlink_metadata(&tmp) {
            Ok(m) if m.is_dir() => {}
            _ => return Ok(()),
        }
        paths::work_dir(&root, &format!("tmp/{run}"))?;
        std::fs::remove_dir_all(&tmp)
    })
    .await;
    match r {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "рабочий каталог процессов run не убран"),
        Err(e) => tracing::warn!(error = %e, "рабочий каталог процессов run не убран"),
    }
}

/// `policy.loaded` (D91): вызывается у нового run и у каждого resume с действующим снимком
/// политики, а пишется, только если хэш снимка, `web_disabled` (кто выключил веб: `config`,
/// `project` или `null`, D105) или `search_host` (хост поставщика поиска, если `web_search`
/// зарегистрирован) отличаются от
/// последней такой записи аудита — дубликатов нет. Цепочка аудита не сходится — запись не
/// пишется (`warn`): её сверит `audit --verify`.
async fn policy_loaded(
    store: &ProjectStore,
    project: &Path,
    policy: &PolicySnapshot,
    web: &Wiring,
) -> Result<(), RunError> {
    let last = match store.last_audit(audit_action::POLICY_LOADED).await {
        Ok(l) => l,
        Err(StoreError::Corrupt(e)) => {
            tracing::warn!(error = %e, "цепочка аудита не сходится: policy.loaded не записан");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let same = last.as_ref().is_some_and(|e| {
        let p = &e.payload;
        p.get("hash").and_then(Value::as_str) == Some(policy.hash.as_str())
            && p.get("web_disabled").and_then(Value::as_str) == web.web_disabled
            && p.get("search_host").and_then(Value::as_str) == web.search_host.as_deref()
            && p.get("search_hosts")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                == web.search_hosts.as_slice()
    });
    if same {
        return Ok(());
    }
    let project_rules = policy
        .rules
        .iter()
        .filter(|(s, _)| *s == za_agent::RuleSource::Project)
        .count();
    store
        .append_audit(AuditNew {
            actor: AUDIT_ACTOR_RUNTIME.to_owned(),
            action: audit_action::POLICY_LOADED.to_owned(),
            target: display_path(project),
            payload: json!({
                "hash": policy.hash,
                "allow_bypass": policy.allow_bypass,
                "rules": policy.rules.len(),
                "project_rules": project_rules,
                "ignored": policy.ignored,
                "web_disabled": web.web_disabled,
                "search_host": web.search_host,
                "search_hosts": web.search_hosts,
            }),
        })
        .await?;
    Ok(())
}

/// Грант с каноническим путём (D78): относительный путь `--grant` — от текущего
/// каталога; сетевые и device-пути отвергаются до обращения к ФС (D76), несуществующий
/// хвост дописывается к каноническому префиксу.
async fn grant(
    roots: &Roots,
    path: &Path,
    mode: GrantMode,
    source: GrantSource,
    reason: String,
) -> Result<Grant, RunError> {
    let shown = path.display().to_string();
    let bad = |reason: String| RunError::Grant {
        path: shown.clone(),
        reason,
    };
    let abs = std::path::absolute(path).map_err(|e| bad(e.to_string()))?;
    let arg = abs
        .to_str()
        .ok_or_else(|| bad("путь не в UTF-8".to_owned()))?
        .to_owned();
    let roots_c = roots.clone();
    let resolved = tokio::task::spawn_blocking(move || {
        let lex = paths::classify(&roots_c.project, &arg)?;
        paths::resolve(&roots_c, &lex, Access::Read)
    })
    .await
    .map_err(|e| bad(e.to_string()))?
    .map_err(|e| bad(e.to_string()))?;
    Ok(Grant {
        path: resolved.path,
        mode,
        source,
        reason,
    })
}

/// Сверка якоря аудита (D91, m1 ревью задачи 4): запись `seq` из снимка run должна быть
/// в цепочке с тем же хэшем; иначе хвост аудита удалён или переписан —
/// [`RunError::AuditAnchor`]. Снимок без якоря (run до задачи 13) — без сверки.
async fn check_audit_anchor(store: &ProjectStore, snap: &Value) -> Result<(), RunError> {
    let Some(head) = snap
        .get("audit_head")
        .and_then(|v| serde_json::from_value::<AuditHead>(v.clone()).ok())
    else {
        return Ok(());
    };
    verify_head(store, &head).await
}

pub(crate) async fn verify_head(store: &ProjectStore, head: &AuditHead) -> Result<(), RunError> {
    let found = store
        .audit_entries(head.seq.saturating_sub(1), 1)
        .await?
        .into_iter()
        .next()
        .is_some_and(|e| e.seq == head.seq && e.hash == head.hash);
    if !found {
        return Err(RunError::AuditAnchor { seq: head.seq });
    }
    Ok(())
}

/// Отличия resume от снимка run (D92): доверие, политика, гранты — и отдельно действующий
/// снимок политики, с которым run продолжается (для `policy.loaded` при каждом resume, I1
/// ревью задачи 14; в `ResumeChange.policy` он попадает, только если хэш другой). Доверие
/// снимается только явным отзывом (`trust --revoke`): правка доверенных файлов посреди run
/// (тем же агентом) доверие этого run не отменяет, предупреждение — в stderr.
///
/// Проектные `deny` и `ask` не теряются (I1 ревью задачи 13): если снимок доверенный, а
/// проект сейчас не доверен (доверенные файлы изменились или доверие отозвано), проектная
/// часть политики берётся из снимка run — она только ограничивает; глобальная — из
/// нынешней конфигурации.
fn resume_changes(
    p: &Prepared,
    cfg: &AgentConfig,
    snap: &Value,
) -> Result<(ResumeChange, PolicySnapshot), RunError> {
    let snap_trusted = snap
        .get("trusted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let trusted = if p.trusted && !snap_trusted {
        Some(true)
    } else if snap_trusted && p.revoked {
        eprintln!("bfg: доверие к проекту отозвано: команды run больше не выполняются");
        Some(false)
    } else {
        if snap_trusted && !p.trusted {
            eprintln!(
                "bfg: доверие run к проекту сохраняется до его конца; следующий run спросит доверие заново"
            );
        }
        None
    };
    let snap_hash = snap
        .get("policy")
        .and_then(|v| v.get("hash"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let effective = if snap_trusted && !p.trusted {
        let kept: PolicySnapshot = snap
            .get("policy")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let project = za_agent::PolicyConfig {
            rules: kept
                .rules
                .into_iter()
                .filter(|(src, _)| *src == za_agent::RuleSource::Project)
                .map(|(_, r)| r)
                .collect(),
            ..za_agent::PolicyConfig::default()
        };
        PolicySnapshot::build(&cfg.policy, Some(&project))?
    } else {
        p.policy.clone()
    };
    let policy = (effective.hash != snap_hash).then(|| effective.clone());
    let had: Vec<Grant> = snap
        .get("grants")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let grants_add = p
        .grants
        .iter()
        .filter(|g| !had.contains(g))
        .cloned()
        .collect();
    // Run в bypass продолжается, только пока bypass разрешён глобально (D80).
    if snap
        .get("setup")
        .and_then(|s| s.get("run_mode"))
        .and_then(Value::as_str)
        == Some("bypass")
    {
        p.policy.check_mode(RunMode::Bypass)?;
    }
    Ok((
        ResumeChange {
            policy,
            trusted,
            grants_add,
            ..ResumeChange::default()
        },
        effective,
    ))
}

/// Предупреждение D169 на resume с `--model` (`model_changed`, m4 ревью задачи 14): тир run
/// заморожен в снимке (`setup.tier`), а окно — у новой модели `n_ctx` (неизвестно — run
/// считает его 8192, D43). Без `--model` окно то же, что при старте, — без предупреждения.
fn resume_window_warning(snap: &Value, model_changed: bool, n_ctx: Option<u32>) -> Option<String> {
    if !model_changed {
        return None;
    }
    let tier = snap
        .get("setup")
        .and_then(|s| s.get("tier"))
        .and_then(|t| serde_json::from_value::<Tier>(t.clone()).ok())?;
    crate::doctor::tier_window_warning(Some(tier), n_ctx)
}

/// Оболочка `bash` (D85): `pwsh`/`powershell` на Windows, `bash`/`sh` иначе; не найдена —
/// имя по умолчанию: вызов вернёт `failed to start`.
fn shell() -> Shell {
    Shell::detect().unwrap_or_else(|| {
        tracing::warn!("оболочка для bash не найдена в PATH");
        if cfg!(windows) {
            Shell {
                program: PathBuf::from("powershell.exe"),
                dialect: za_core::shell::Dialect::PowerShell,
            }
        } else {
            Shell {
                program: PathBuf::from("/bin/sh"),
                dialect: za_core::shell::Dialect::Bash,
            }
        }
    })
}

/// Набор доверенных файлов для прерывания `Trust` (D83): `{files, set_hash}`; ошибка
/// обхода — пустой набор (доверие к нему `answer` не запишет: набор пересчитывается).
fn trust_set_fn() -> TrustSetFn {
    Arc::new(|p: &Path| match trust_set(p) {
        Ok(s) => json!({"files": s.files, "set_hash": s.hash()}),
        Err(e) => {
            tracing::warn!(error = %e, "набор доверенных файлов не посчитан");
            json!({})
        }
    })
}

/// `bfg run`.
pub async fn cmd_run(home: &Path, args: RunArgs) -> Result<ExitCode, RunError> {
    run_once(home, args, None).await
}

pub(crate) fn snapshot_route(snap: &Value) -> Result<Option<Route>, RunError> {
    let mut route = None;
    let scope = snap["operator_scope"].as_str().unwrap_or_default();
    if scope.starts_with("direct:") || scope.starts_with("group:") || scope.starts_with("lookup:") {
        let one = scope.starts_with("direct:");
        // A follow-up need not repeat the name. The last allowed
        // node value is the original selector (alias or tag).
        // register() still verifies the full frozen scope digest.
        route = if one {
            snap.pointer("/frozen/tools")
                .and_then(Value::as_array)
                .and_then(|tools| {
                    tools
                        .iter()
                        .find(|t| t["name"] == crate::operator::tool::NAME)
                })
                .and_then(|t| t.pointer("/parameters/properties/node/enum"))
                .and_then(Value::as_array)
                .and_then(|names| names.last())
                .and_then(Value::as_str)
                .map(|name| Route::One(name.to_owned()))
        } else if let Some(selected) = scope.strip_prefix("group:counted:") {
            let mut parts = selected.splitn(3, ':');
            let count = parts
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n >= 2);
            let label = parts.next().filter(|s| za_operator::label(s));
            count.zip(label).map(|(count, label)| Route::Counted {
                count,
                label: label.to_owned(),
            })
        } else if scope.starts_with("lookup:") {
            Some(Route::Lookup)
        } else {
            Some(Route::Project)
        };
        if matches!(route, None | Some(Route::Unclear | Route::Missing))
            || one != matches!(route, Some(Route::One(_)))
            || !za_agent::operator_tools(
                frozen_tools(snap).iter().map(String::as_str),
                snap.pointer("/memory/recall_scope")
                    .and_then(Value::as_str)
                    .is_some(),
            )
        {
            return Err(RunError::Operator(direct::changed()));
        }
    }
    Ok(route)
}

async fn check_anchor(
    store: &ProjectStore,
    run: RunId,
    seq: za_protocol::Seq,
) -> Result<(), RunError> {
    if store.pending_stop(run).await?.is_some()
        || store
            .latest_event(run, za_protocol::EventKind::RunStatus)
            .await?
            .is_none_or(|e| e.seq != seq)
    {
        return Err(selection_changed());
    }
    Ok(())
}

fn selection_changed() -> RunError {
    RunError::Dialogue(crate::interactive::copy(
        "The run changed. Check its current outcome before continuing.",
        "Состояние задачи уже изменилось. Проверьте текущий результат перед продолжением.",
    ))
}

async fn check_selection(
    store: &ProjectStore,
    dialog: Option<&Dialog>,
    run: RunId,
) -> Result<(), RunError> {
    if let Some((id, seq)) = dialog.and_then(|d| d.selected_status) {
        if id != run {
            return Err(selection_changed());
        }
        check_anchor(store, run, seq).await?;
    }
    Ok(())
}

pub(crate) async fn run_once(
    home: &Path,
    args: RunArgs,
    dialog: Option<&mut Dialog>,
) -> Result<ExitCode, RunError> {
    run_checked(home, args, dialog, None).await
}

#[cfg(all(feature = "test-hooks", debug_assertions))]
mod subscription_fixture;

pub(crate) async fn run_checked(
    home: &Path,
    args: RunArgs,
    mut dialog: Option<&mut Dialog>,
    scheduled: Option<(RunId, &crate::schedule::Mandate)>,
) -> Result<ExitCode, RunError> {
    let project = canonical_project(&args.project)?;
    // Первая строка stderr — `run <id>` (D28), раньше любых предупреждений и логов
    // (открытие журнала уже пишет `info`). Resume: наличие журнала проверяется до его
    // открытия, конфигурации и моделей; нет журнала — код 1 без `run` и без создания
    // каталога (R0 progress:114).
    let run = match &args.action {
        RunAction::Resume(r) => {
            existing_journal(home, &project)?;
            r.run
        }
        RunAction::New(_) => scheduled.map_or_else(RunId::new, |s| s.0),
    };
    if dialog.is_none() {
        announce(run);
    }
    // Sharing a journal must never allow two controllers to drive the same run.
    let _run_guard = crate::ui::dialog::connected()
        .then(|| crate::ui::dialog::claim_run(run))
        .transpose()?;
    // Resume: run есть в журнале, эндпоинт run — из последнего снимка (ключ, нужный без
    // `--model`). Журнал закрывается до ожидания Vault (D160).
    let interactive_owner = scheduled.is_none()
        && dialog
            .as_deref()
            .is_some_and(|d| !d.targeted && d.editor.is_none());
    let mut route = None;
    let mut alias_candidate = None;
    let resume_endpoint = match &args.action {
        RunAction::Resume(r) => {
            let store = inspect_resume(home, &project, Some(r.run)).await?;
            if !store
                .audit_by(za_protocol::audit_action::PEER_RESULT, &r.run.to_string())
                .await?
                .is_empty()
                || !store
                    .audit_by(za_protocol::audit_action::PEER_TASK, &r.run.to_string())
                    .await?
                    .is_empty()
            {
                return Err(RunError::Dialogue("для задачи узла создайте новый запрос"));
            }
            let saved = store
                .get_run(r.run)
                .await?
                .ok_or(StoreError::UnknownRun(r.run))?;
            if saved.parent_id.is_some() {
                return Err(RunError::Dialogue(
                    "продолжайте основную задачу, а не отдельную проверку",
                ));
            }
            check_selection(&store, dialog.as_deref(), r.run).await?;
            let snapshot = store.latest_snapshot(r.run).await?;
            if store.pending_stop(run).await?.is_some() {
                let snap = snapshot.as_ref().map_or(&Value::Null, |(_, v)| v);
                check_audit_anchor(&store, snap).await?;
                let journal =
                    Journal::new(store.clone(), EventBus::new(EventBus::DEFAULT_CAPACITY));
                let mut deferred = false;
                if let Some(scope) = snap.pointer("/memory/recall_scope").and_then(Value::as_str)
                    && scope.starts_with("full:")
                    && !scope.starts_with("full:offline:")
                {
                    for child in za_agent::reviewer_ids(run) {
                        deferred |=
                            za_memory::outbox::queue_worker_end(&store, run, child, scope).await?;
                    }
                }
                if let Some(outcome) = za_agent::recover_local_stop(&journal, run).await? {
                    if deferred {
                        eprintln!(
                            "Закрытие сессий исполнителей сохранено в очереди памяти. Для отправки введите /memory retry."
                        );
                    }
                    let masker =
                        za_memory::process_mask(crate::config::memory_token_from_env().as_ref())
                            .current();
                    return report(
                        &store,
                        &project,
                        run,
                        Ok(outcome),
                        &masker,
                        args.memory_mode,
                        dialog,
                    )
                    .await;
                }
            }
            #[cfg(all(feature = "test-hooks", debug_assertions))]
            if args.hooks.test_default_subscription
                && !snapshot.as_ref().is_some_and(|(_, v)| {
                    v["setup"]["run_mode"] == serde_json::json!(RunMode::ReadOnly)
                        || (v["setup"]["run_mode"] == serde_json::json!(RunMode::Ask)
                            && subscription_fixture::bound(home, &project, &args))
                })
            {
                return Err(CommandError::Subscription(
                    "тест подписки требует чтения или изолированной пары файлов",
                )
                .into());
            }
            if let Some((_, snap)) = &snapshot {
                route = snapshot_route(snap)?;
                if matches!(route, Some(Route::One(_) | Route::Lookup)) && !interactive_owner {
                    return Err(RunError::Operator(direct::changed()));
                }
                if route.is_none()
                    && interactive_owner
                    && snap["task"].as_str().and_then(direct::route).is_some()
                    && frozen_tools(snap).contains("bash")
                {
                    return Err(RunError::Operator(crate::interactive::copy(
                        "This older task used local tools. Send a new node request.",
                        "У старой задачи были локальные инструменты. Отправьте новый запрос к узлу.",
                    )));
                }
            }
            let ep = snapshot.and_then(|(_, v)| {
                serde_json::from_value::<EndpointId>(v["setup"]["endpoint"].clone()).ok()
            });
            drop(store);
            ep
        }
        RunAction::New(n) => {
            if scheduled.is_none()
                && !dialog
                    .as_deref()
                    .is_some_and(|d| d.targeted || d.editor.is_some())
                && n.review.is_none()
                && n.work.is_none()
                && let Some(task) = za_agent::quality::routable_task(&n.task)
            {
                route = if let Some((source, _)) = dialog
                    .as_deref()
                    .and_then(|d| d.refresh.as_ref()?.operator.as_ref())
                {
                    Some(source.clone())
                } else if let Some(d) = dialog.as_deref_mut() {
                    let route = d.history.route(task);
                    if let Some(r) = &route {
                        alias_candidate = d.history.change_destination(r);
                    }
                    route
                } else {
                    direct::route(task)
                };
                if matches!(route, Some(Route::Unclear | Route::Missing)) {
                    return Err(RunError::Operator(crate::interactive::copy(
                        "Specify a single node by name or unique tag, or request a project group.",
                        "Укажите один узел по имени или уникальной метке либо выберите группу проекта.",
                    )));
                }
                if route.is_some() && (!interactive_owner || n.attachment.is_some()) {
                    return Err(RunError::Operator(crate::interactive::copy(
                        "Send a node request in chat without attachments.",
                        "Отправьте задачу для узла в чате без вложений.",
                    )));
                }
            }
            None
        }
    };

    let mut cfg = if dialog.is_some() || scheduled.is_some() {
        crate::interactive::config(home)?
    } else {
        load_config(home).map_err(CommandError::from)?
    };
    if let Some((_, mandate)) = scheduled {
        mandate.apply(home, &project, &mut cfg).await?;
    }
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    if args.hooks.test_default_subscription {
        cfg.skills.enabled = false;
        cfg.web.enabled = false;
    }
    if route.is_some() || dialog.as_ref().is_some_and(|d| d.targeted) {
        cfg.policy.grants.clear();
        cfg.skills.enabled = false;
        cfg.web.enabled = false;
    }
    // D80: `bypass` — только при `[policy] allow_bypass = true` глобальной конфигурации.
    if let RunAction::New(n) = &args.action {
        PolicySnapshot::build(&cfg.policy, None)?.check_mode(n.run_mode)?;
    }
    if cfg.models.as_ref().is_none_or(|m| m.endpoints.is_empty()) {
        return Err(CommandError::NoModels.into());
    }
    // D160: план ключей (D24) → доверие и привязка (журнал закрыт) → память → ожидание и
    // раскрытие → маска → ключи → `Gateway`.
    let plan = match &args.action {
        RunAction::New(n) => KeyPlan::for_selection(
            cfg.models.as_ref(),
            n.model.clone().map(EndpointId).as_ref(),
            Some(RunRole::Top),
        ),
        RunAction::Resume(r) => match r.model.clone().map(EndpointId).or(resume_endpoint) {
            Some(ep) => KeyPlan::for_endpoint(cfg.models.as_ref(), &ep),
            None => KeyPlan::default(),
        },
    };
    // M2 ревью задачи 5: дешёвые статические проверки — до ожидания Vault.
    let warn = route.is_none()
        && !dialog
            .as_deref()
            .is_some_and(|d| d.warned_sealed.contains(&project));
    let pre = preflight(home, &project, &cfg, &args.grants, warn).await?;
    if warn && let Some(d) = dialog.as_deref_mut() {
        d.warned_sealed.insert(project.clone());
    }
    let bound = project_binding(home, &project, JournalAccess::ReadWrite).await?;
    let token = crate::config::memory_token_from_env();
    let cell = Arc::new(process_mask(token.as_ref()));
    let solution = bound.vault();
    let mem = memory_runtime(&cfg, bound.binding, solution, token, &cell).await;
    let session = mem
        .runtime()
        .map(|rt| session_id(&rt.binding.project_id, run));
    let resume = matches!(args.action, RunAction::Resume(_));
    let keys = match wait_for_keys(
        &mem,
        &plan,
        session.as_deref(),
        &TokioClock,
        interrupt_request(true),
    )
    .await
    {
        Ok(k) => k,
        Err(WaitError::Cancelled) => {
            // M11 ревью задачи 5: строка называет id, показанный первой строкой.
            eprintln!(
                "bfg: ожидание Vault памяти отменено: {}",
                not_started(run, resume)
            );
            return Ok(ExitCode::from(EXIT_INTERRUPTED));
        }
    };
    let mut audited = false;
    let unlocked = Unlocked {
        expected_trust: scheduled.map(|(_, m)| m.trust.clone()),
        peer: scheduled.and_then(|(_, m)| m.peer),
        subscription: plan.subscription,
        recall: (args.memory_mode != MemoryMode::Off).then_some(mem),
        route,
        alias_candidate,
        project: project.clone(),
        run,
        cfg,
        pre,
        trusted_before: bound.trusted,
        keys,
        cell,
        session,
    };
    let keys = unlocked.keys.clone();
    let session = unlocked.session.clone();
    // Состояние старта и цикла — в куче: future `launch` велик, а `main` держит верхнюю
    // future на стеке своего потока (1 МиБ на Windows).
    let outcome = Box::pin(launch(home, args, unlocked, &mut audited, dialog)).await;
    // M2 ревью задачи 5: старт сорвался после раскрытия — аудит раскрытий всё равно пишется.
    if !audited {
        audit_unstarted(home, &project, run, resume, &keys, session.as_deref()).await;
    }
    outcome
}

/// Что `cmd_run` знает после ожидания Vault.
struct Unlocked {
    route: Option<Route>,
    alias_candidate: Option<Box<crate::dialogue::OperatorThread>>,
    peer: Option<crate::relay::TaskMode>,
    subscription: Option<EndpointId>,
    expected_trust: Option<String>,
    recall: Option<crate::memory::Memory>,
    project: PathBuf,
    run: RunId,
    cfg: AgentConfig,
    pre: Preflight,
    /// Доверие первой проверки (до ожидания Vault): по нему искались ключи в Vault решения.
    trusted_before: bool,
    keys: KeyRing,
    cell: Arc<za_secrets::MaskCell>,
    session: Option<String>,
}

/// Причина отказа старта, когда доверие к проекту снято во время ожидания Vault (I2 ревью
/// задачи 5).
pub const TRUST_CHANGED: &str =
    "доверие к проекту изменилось во время ожидания Vault; запустите снова";

/// I2 ревью задачи 5: ключ Vault решения раскрыт по первой проверке доверия, а сверка
/// позже её не подтвердила — run с этим ключом не стартует.
fn trust_lost(trusted_before: bool, trusted_now: bool, revealed: &[Revealed]) -> bool {
    trusted_before && !trusted_now && from_solution(revealed)
}

/// Среди раскрытий есть ключ из Vault решения.
fn from_solution(revealed: &[Revealed]) -> bool {
    revealed.iter().any(|r| r.scope == SCOPE_SOLUTION)
}

/// «run <id> не создан» нового run или «run <id> не продолжен» у resume.
fn not_started(run: RunId, resume: bool) -> String {
    if resume {
        format!("run {run} не продолжен")
    } else {
        format!("run {run} не создан")
    }
}

/// Аудит раскрытий, если старт run сорвался до [`record_start`] (D143, M2 ревью задачи 5):
/// журнал проекта открывается снова (у нового run — создаётся, как его создал бы сам run) и
/// получает записи `secret.revealed`. Журнал недоступен — строка stderr на каждое раскрытие:
/// имя и область, без значения.
async fn audit_unstarted(
    home: &Path,
    project: &Path,
    run: RunId,
    resume: bool,
    keys: &KeyRing,
    session: Option<&str>,
) {
    if keys.revealed.iter().all(|r| r.cached) {
        return;
    }
    let written = async {
        let store = open_retrying_async(&journal_dir(home, project)?).await?;
        audit_revealed(&store, keys, session).await
    }
    .await;
    if let Err(e) = written {
        tracing::warn!(error = %e, "аудит раскрытия ключей не записан");
        let what = if resume {
            format!("run {run} не продолжен")
        } else {
            "run не создан".to_owned()
        };
        for r in keys.revealed.iter().filter(|r| !r.cached) {
            eprintln!("bfg: раскрыт ключ {} ({}); {what}", r.name, r.scope);
        }
    }
}

/// Старт run после ожидания Vault: сверка доверия до первого использования ключа решения
/// (I2), ключи, `Gateway`, журнал, подготовка, цикл. `audited` — аудит раскрытий записан
/// ([`record_start`] или отказ I2); иначе его пишет [`audit_unstarted`].
async fn launch(
    home: &Path,
    args: RunArgs,
    unlocked: Unlocked,
    audited: &mut bool,
    mut dialog: Option<&mut Dialog>,
) -> Result<ExitCode, RunError> {
    let Unlocked {
        route,
        alias_candidate,
        peer,
        subscription,
        expected_trust,
        recall,
        project,
        run,
        cfg,
        pre,
        trusted_before,
        keys,
        cell,
        session,
    } = unlocked;
    let resume = matches!(args.action, RunAction::Resume(_));
    // I2 ревью задачи 5: ключ Vault решения раскрыт по доверию до ожидания; оно могло
    // смениться за время ожидания — сверка до того, как ключ уйдёт хоть в один запрос (зонд
    // `Gateway`). Окончательная сверка — у `prepare`, ниже.
    if trusted_before && from_solution(&keys.revealed) {
        let now = project_binding(home, &project, JournalAccess::ReadWrite)
            .await?
            .trusted;
        if trust_lost(trusted_before, now, &keys.revealed) {
            eprintln!("bfg: {TRUST_CHANGED} ({})", not_started(run, resume));
            return Ok(ExitCode::from(EXIT_ERROR));
        }
    }
    let subscription_home = home;
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    let test_edits = subscription_fixture::bound(home, &project, &args);
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    let (pre, test_home) = if args.hooks.test_default_subscription {
        let invalid = CommandError::Subscription(
            "нужны изолированный ZA_HOME, локальный стенд памяти и профиль bfg по умолчанию",
        );
        let real = crate::home::default_test_home()
            .ok()
            .and_then(|p| p.canonicalize().ok());
        let Some(real) = real else {
            return Err(invalid.into());
        };
        let snapshot_target = std::env::var("ZA_TEST_SNAPSHOT_TARGET").ok();
        if !matches!(args.memory_mode, MemoryMode::Read | MemoryMode::Full)
            || !trusted_before
            || !pre.grants.is_empty()
            || !args.hooks.web_resolve.is_empty()
            || matches!(&args.action, RunAction::New(n) if n.run_mode != RunMode::ReadOnly
                && !(n.run_mode == RunMode::Ask && n.work.is_none() && n.review.is_none() && test_edits))
            || (std::env::var_os("ZA_TEST_EDIT_PROJECT").is_some() && !test_edits)
            || !cfg
                .memory
                .as_ref()
                // Запись снимков требует явного --memory и отдельной привязки
                // процесса к временному серверу.
                .filter(|m| {
                    args.memory_mode != MemoryMode::Full
                        || snapshot_target.as_deref() == Some(m.url.as_str())
                })
                .and_then(|m| za_memory::config::base_url(&m.url).ok())
                .is_some_and(|url| {
                    url.host_str() == Some("127.0.0.1")
                        && url.scheme() == "http"
                        && url.port().is_some()
                })
            || !cfg.mcp.is_empty()
            || [&pre.roots.project, &pre.roots.za_home]
                .into_iter()
                .any(|p| za_core::paths::within(p, &real) || za_core::paths::within(&real, p))
        {
            return Err(invalid.into());
        }
        let mut pre = pre;
        pre.roots.sealed.push(real.clone());
        (pre, Some(real))
    } else {
        (pre, None)
    };
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    let subscription_home = test_home.as_deref().unwrap_or(subscription_home);
    let secrets = Arc::new(
        StoreSecrets::for_model(subscription_home, subscription.as_ref(), &keys, &cell).await?,
    );
    let started = start_gateway(home, &cfg, true, Arc::clone(&secrets)).await?;
    // Маска печати ответа, цикла и инструментов — снимок маски процесса после раскрытия
    // (D160): раскрытий внутри run нет, снимок полон.
    let masker: SecretMasker = (*cell.current()).clone();
    let secret_filter = secrets.checkpoint_filter();
    let revealed: Vec<Value> = keys.revealed.iter().map(revealed_event).collect();
    let gateway = Arc::new(started.gateway);
    let select = |model: Option<String>| -> Result<EndpointId, SelectError> {
        gateway.select(&Selection {
            run_choice: model.map(EndpointId),
            role: Some(RunRole::Top),
            ..Selection::default()
        })
    };

    let mut tools = ToolRegistry::default();
    for t in builtin_tools() {
        // Встроенные инструменты драйвер не добавляет сам: их кладёт вызывающий.
        if let Err(e) = tools.register(t) {
            tracing::warn!(error = %e, "встроенный инструмент уже зарегистрирован");
        }
    }

    match args.action {
        RunAction::New(n) => {
            let linked = n.work.is_some() || n.review.is_some();
            let resume = n.attachment.is_none() && !linked && za_agent::resume_intent(&n.task);
            let mut goal = za_agent::quality::Goal::parse(&n.task).map_err(RunError::Dialogue)?;
            let continuous = za_agent::quality::continuous_task(&n.task);
            if continuous.is_some()
                && (expected_trust.is_some()
                    || n.review.is_some()
                    || n.work.is_some()
                    || n.run_mode == RunMode::Plan)
            {
                return Err(RunError::Dialogue(crate::interactive::copy(
                    "Start /goal in an ordinary conversation outside plan mode.",
                    "Запустите /goal в обычном диалоге вне режима планирования.",
                )));
            }
            if cfg.context.previews_replies() {
                register_table(&mut tools);
            }
            if cfg.context.tool_search {
                register_tool_search(&mut tools);
            }
            if goal.is_some()
                && (expected_trust.is_some()
                    || n.review.is_some()
                    || n.work.is_some()
                    || matches!(n.run_mode, RunMode::ReadOnly | RunMode::Plan))
            {
                return Err(RunError::Dialogue(
                    "Для /goal нужен обычный запуск с возможностью выполнить команду проверки.",
                ));
            }
            let endpoint = select(n.model.clone()).map_err(CommandError::from)?;
            let Some(view) = wait_endpoint(&gateway, &endpoint, PROBE_WAIT).await else {
                return Err(CommandError::from(SelectError::Unknown(endpoint)).into());
            };
            if !matches!(view.state.as_str(), "ready" | "open") {
                // Новый run к неготовому эндпоинту не создаётся (как `ask`).
                crate::ui::dialog::model_unavailable(format_args!(
                    "bfg: модель {endpoint} не готова: {}",
                    state_text(&view, Some(PROBE_WAIT))
                ));
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            if !crate::models::check_images(
                &cfg,
                &gateway,
                &endpoint,
                n.attachment.as_deref(),
                Some(&n.task),
            ) {
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            // D169: тир standard (и full) на окне меньше 32k или на неизвестном окне (run считает
            // его 8192, D43; m4 ревью задачи 14) — только явно, с предупреждением.
            if let Some(line) =
                crate::doctor::tier_window_warning(n.tier.or(cfg.context.tier), view.context_tokens)
            {
                eprintln!("bfg: {line}");
            }
            let dir = journal_dir(home, &project)?;
            let store = if crate::ui::dialog::connected() {
                open_retrying_async(&dir).await?
            } else {
                ProjectStore::open(&dir)?
            };
            if let Some(refresh) = dialog.as_deref().and_then(|d| d.refresh.as_ref()) {
                for &(id, seq) in &refresh.anchors {
                    check_anchor(&store, id, seq).await?;
                }
            }
            let prep = prepare(&project, &store, &cfg, pre, dialog.is_some()).await?;
            if let Some(editor) = dialog.as_ref().and_then(|d| d.editor.as_ref()) {
                editor.check(&store, &prep.set, n.run_mode).await?;
            }
            if let Some(goal) = &mut goal {
                goal.freeze_files(&prep.roots, prep.trusted)
                    .await
                    .map_err(RunError::Dialogue)?;
            }
            if dialog.as_ref().is_some_and(|d| d.targeted) && !prep.trusted {
                return Err(RunError::Dialogue("доверие к выбранной папке изменилось"));
            }
            if expected_trust
                .as_deref()
                .is_some_and(|hash| !prep.trusted || prep.set.hash() != hash)
            {
                return Err(RunError::Dialogue(
                    "настройки доверия изменились, задание остановлено",
                ));
            }
            if n.run_mode == RunMode::Unattended
                && (!prep.trusted
                    || peer.is_some()
                    || !dialog
                        .as_ref()
                        .is_some_and(|d| !d.targeted && d.editor.is_none()))
            {
                return Err(RunError::Dialogue(crate::interactive::copy(
                    "Don't ask requires an interactive task in a trusted folder.",
                    "Режим «Не спрашивать» доступен для диалога в доверенной папке.",
                )));
            }
            if let Some(d) = dialog.as_deref_mut()
                && !d.mode_valid(&store, prep.trusted, n.run_mode).await?
            {
                eprintln!(
                    "Доверие или сохранённый режим изменились. Задача не запущена. Включён ask."
                );
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            if trust_lost(trusted_before, prep.trusted, &keys.revealed) {
                audit_revealed(&store, &keys, session.as_deref()).await?;
                *audited = true;
                eprintln!("bfg: {TRUST_CHANGED} ({})", not_started(run, false));
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            let wiring = wire(home, &project, run, &cfg, &prep, &args.hooks, None).await?;
            let budget = run_budget(&cfg.budgets.run, &args.budget);
            let helper = if prep.trusted
                && route.is_none()
                && peer.is_none()
                && expected_trust.is_none()
                && n.work.is_none()
                && goal.is_none()
                && matches!(n.review, None | Some(za_agent::ReviewMode::Team))
            {
                crate::split::ready(
                    dialog
                        .as_ref()
                        .filter(|d| !d.targeted)
                        .and_then(|d| d.helper.as_ref()),
                    &cfg,
                    Some(&endpoint),
                    &store,
                    &gateway,
                )
                .await
                .cloned()
            } else {
                None
            };
            let primary = endpoint.clone();
            let review = n.review.map(|mode| {
                // One cloud reader and one independently queued local reader.
                let capacity = if helper.is_some() {
                    Some(2)
                } else {
                    gateway.review_capacity(&endpoint)
                };
                za_agent::ReviewPlan::new(mode, capacity, &budget).for_task(&n.task)
            });
            if review.is_none() && helper.is_some() {
                crate::split::register(
                    &mut tools,
                    helper.as_ref(),
                    &gateway,
                    &store,
                    &masker,
                    None,
                );
            }
            if prep.trusted
                && n.work.is_none()
                && review.is_none_or(|p| p.team() && p.selected() == 1)
                && expected_trust.is_none()
                && !dialog.as_ref().is_some_and(|d| d.targeted)
            {
                register_grant(&mut tools);
            }
            let workspace = (prep.trusted
                && route != Some(Route::Lookup)
                && dialog
                    .as_deref()
                    .is_some_and(|d| !d.targeted && d.editor.is_none())
                && expected_trust.is_none()
                && peer.is_none()
                && !linked)
                .then(|| {
                    crate::operator::workspace::Workspace::new(
                        &store,
                        prep.set.hash(),
                        prep.project_id.clone(),
                        secrets.clone(),
                    )
                });
            let mut operator_scope = None;
            let mut operator_binding = None;
            let refresh_scope = dialog
                .as_deref()
                .and_then(|d| d.refresh.as_ref()?.operator.as_ref());
            if refresh_scope.is_some_and(|(source, _)| Some(source) != route.as_ref()) {
                return Err(RunError::Operator(direct::changed()));
            }
            let refresh_scope = refresh_scope.map(|(_, scope)| scope.as_str());
            let mut skill_router = None;
            if !matches!(route, Some(Route::One(_)))
                && prep.trusted
                && !matches!(n.run_mode, RunMode::ReadOnly | RunMode::Plan)
                && n.work.is_none()
                && expected_trust.is_none()
                && !dialog.as_ref().is_some_and(|d| d.targeted)
            {
                crate::connectors::runtime::register(&mut tools, &cfg.mcp, &project, None);
                if peer.is_none() && review.is_none() {
                    skill_router = cfg.local_skill_router(&endpoint);
                    crate::advisor::register(
                        &mut tools,
                        &cfg,
                        Some(&endpoint),
                        &gateway,
                        &store,
                        &masker,
                        None,
                    );
                }
            }
            if !matches!(route, Some(Route::One(_)))
                && (prep.trusted || route == Some(Route::Lookup))
                && (!matches!(n.run_mode, RunMode::ReadOnly | RunMode::Plan) || route.is_some())
                && n.work.is_none()
                && expected_trust.is_none()
                && !dialog.as_ref().is_some_and(|d| d.targeted)
                && peer.is_none()
                && review.is_none()
                && let Some(group) = crate::operator::tool::register(
                    &mut tools,
                    home,
                    &project,
                    &store,
                    prep.set.hash(),
                    None,
                    route.as_ref(),
                    workspace.clone(),
                )
            {
                let scope = group
                    .roster
                    .scope(&store, group.version, route.as_ref())
                    .await?;
                if let Some(saved) = refresh_scope
                    && saved != scope
                    && !group
                        .roster
                        .matches_legacy_scope(&prep.set.hash(), &scope, saved)
                {
                    return Err(RunError::Operator(direct::changed()));
                }
                operator_scope = Some(scope);
                operator_binding = Some(crate::dialogue::Binding::Group(group.roster));
            }
            match &route {
                Some(Route::One(target)) => {
                    tools = ToolRegistry::default();
                    let (version, binding) = direct::register_project(
                        home,
                        target,
                        refresh_scope,
                        &mut tools,
                        workspace,
                    )
                    .await
                    .map_err(RunError::Operator)?;
                    operator_scope = Some(version);
                    operator_binding = Some(crate::dialogue::Binding::Direct(binding));
                }
                Some(Route::Lookup) => {
                    operator_scope.as_ref().ok_or_else(|| {
                        RunError::Operator(crate::interactive::copy(
                            "No registered nodes. Check Settings → Nodes.",
                            "Нет зарегистрированных узлов. Проверьте «Настройки → Узлы».",
                        ))
                    })?;
                }
                Some(Route::Counted { .. }) => {
                    operator_scope.as_ref().ok_or_else(||RunError::Operator(crate::interactive::copy(
                        "The number of accessible nodes with this name, tag or group differs from your request. Check the selection and project access in Operator.",
                        "Число доступных узлов с таким именем, меткой или группой не совпало с запросом. Проверьте выбор и доступ проекта в разделе «Узлы».",
                    )))?;
                }
                Some(Route::Project) => {
                    operator_scope.as_ref().ok_or_else(|| {
                        RunError::Operator(crate::interactive::copy(
                            "For groups, grant this project access in Settings → Nodes. For a single node, specify its name or unique tag.",
                            "Для группы дайте проекту доступ в «Настройки → Узлы». Для одного узла укажите его имя или уникальную метку.",
                        ))
                    })?;
                }
                Some(Route::Unclear | Route::Missing) => {
                    return Err(RunError::Operator(direct::changed()));
                }
                None => register(&mut tools, &wiring),
            }
            // Бюджет нового run: `[budgets.run]`, поверх него флаги.
            let targets = match n.work {
                Some(files) => {
                    if !prep.trusted || !matches!(n.run_mode, RunMode::Auto | RunMode::AcceptEdits)
                    {
                        return Err(RunError::Dialogue(
                            "для --work нужны доверие и режим accept-edits или auto",
                        ));
                    }
                    eprintln!(
                        "Два исполнителя на выбранной модели. Каждый может править только свой файл. Запись по очереди. Координатор проверяет результат."
                    );
                    Some(
                        <[String; 2]>::try_from(files)
                            .map_err(|_| RunError::Dialogue("для --work укажите два файла"))?,
                    )
                }
                None => None,
            };
            let writing = targets.is_some();
            if let Some(plan) = review {
                if !prep.trusted {
                    return Err(RunError::Dialogue(
                        "для независимой проверки нужно доверие к проекту",
                    ));
                }
                if plan.team() && plan.selected() == 1 {
                    eprintln!(
                        "Основной агент отвечает сам. Только чтение. Причина выбора — {}.",
                        plan.explanation()
                    );
                } else {
                    let min_share = 2 * u64::from(plan.selected());
                    if budget
                        .steps
                        .is_some_and(|s| s <= u32::from(plan.selected()))
                        || budget.tokens.is_some_and(|v| v < min_share)
                        || budget.duration_ms.is_some_and(|v| v < min_share)
                        || budget.gpu_ms.is_some_and(|v| v < min_share)
                        || budget.usd == Some(0.)
                    {
                        return Err(RunError::Dialogue(
                            "бюджета недостаточно для проверки и ответа",
                        ));
                    }
                    if let Some(local) = &helper {
                        crate::interactive::notice!(
                            "Parallel readers · {} and {} · read only",
                            "Параллельное чтение · {} и {} · без изменений",
                            endpoint,
                            local.id
                        );
                    } else {
                        eprintln!(
                            "Независимая проверка на выбранной модели. Проверяющих {}. Правки и команды отключены.",
                            plan.selected()
                        );
                    }
                    if matches!(
                        n.review,
                        Some(za_agent::ReviewMode::Auto | za_agent::ReviewMode::Team)
                    ) {
                        eprintln!("Автовыбор · {}", plan.explanation());
                    }
                }
            }
            // D83, CAP-084: инструкции — только у доверенного проекта.
            let agents_md =
                if route.is_none() && prep.trusted && peer != Some(crate::relay::TaskMode::Chat) {
                    let (p, set) = (project.clone(), prep.set.clone());
                    blocking(
                        "файл инструкций проекта",
                        &project,
                        move || project_instructions(&p, &set),
                    )
                    .await?
                    .map(|(_, text)| text)
                } else {
                    None
                };
            // Ветка git — чтение файлов `.git` проекта: вне потоков tokio (ревью R1-C1).
            let p = project.clone();
            let env = if route.is_some() {
                EnvInfo {
                    os: "Operator".into(),
                    shell: if matches!(route, Some(Route::Lookup)) {
                        "service lookup only"
                    } else {
                        "via operator_task if enabled on node"
                    }
                    .into(),
                    project_dir: "remote".into(),
                    date: today_utc(),
                    tier: Tier::Small,
                    n_ctx: 0,
                    budget: String::new(),
                    branch: String::new(),
                }
            } else {
                blocking("ветка git проекта", &project, move || {
                    Ok(env_info(&p))
                })
                .await?
            };
            let recall = crate::memory::run_recall(
                args.memory_mode,
                recall,
                &cfg,
                &cell,
                &store,
                &project,
                run,
                None,
            )
            .await?;
            let memory_cap = recall.as_ref().and_then(|r| {
                r.capability(
                    run,
                    &cfg,
                    &prep.policy,
                    Some(&endpoint),
                    view.context_tokens.unwrap_or(za_agent::DEFAULT_N_CTX),
                    wiring.tracker.clone(),
                )
            });
            if expected_trust.is_none()
                && peer.is_none()
                && !linked
                && dialog
                    .as_deref()
                    .is_some_and(|d| !d.targeted && d.editor.is_none())
            {
                crate::ui::components::Runtime {
                    gateway: gateway.clone(),
                    media_gateway: wiring.media_gateway.clone(),
                    frozen: None,
                    primary: Some(endpoint.clone()),
                    helper: helper.as_ref().map(|h| h.id.clone()),
                    memory_configured: cfg.memory.as_ref().is_some_and(|m| m.enabled),
                    memory_link: prep.trusted
                        && prep.set.files.contains_key(crate::memory::SOLUTION_FILE),
                    memory: recall
                        .as_ref()
                        .map(|r| (MemoryMode::from_scope(Some(&r.scope)), r.port.clone())),
                    trusted: prep.trusted,
                    project: prep.project_id.clone(),
                    trust: prep.set.hash(),
                    nodes: operator_binding
                        .clone()
                        .filter(|_| route != Some(Route::Lookup)),
                    isolated: route.is_some(),
                }
                .register(
                    &mut tools,
                    home,
                    &project,
                    &store,
                    crate::web::web_disabled(&cfg, prep.project_cfg.as_ref()).is_none(),
                    true,
                );
            }
            let mut dialogue = if let Some(d) = dialog.as_deref_mut() {
                let ep = cfg
                    .models
                    .as_ref()
                    .and_then(|m| m.endpoint(&endpoint))
                    .ok_or_else(|| CommandError::from(SelectError::Unknown(endpoint.clone())))?;
                let context = crate::dialogue::Context {
                    store: &store,
                    endpoint: ep,
                    endpoints: cfg
                        .models
                        .as_ref()
                        .map_or(&[][..], |m| m.endpoints.as_slice()),
                    trusted: prep.trusted,
                    set: &prep.set,
                    recall: recall.as_ref().map(|r| (r.scope.as_str(), r.port.as_ref())),
                    masker: &masker,
                    window: view.context_tokens.unwrap_or(za_agent::DEFAULT_N_CTX),
                };
                if let Some(route) = &route {
                    let binding =
                        operator_binding.ok_or_else(|| RunError::Operator(direct::changed()))?;
                    d.history
                        .prepare_operator(
                            run,
                            context,
                            route,
                            binding,
                            continuous.unwrap_or(&n.task),
                            alias_candidate,
                        )
                        .await?
                } else {
                    use crate::dialogue::TaskIntent;
                    let intent = if resume {
                        TaskIntent::Continue
                    } else if linked
                        || za_agent::refers_to_work(continuous.unwrap_or(&n.task))
                        || za_memory::fit::refs_in(&n.task)
                            .iter()
                            .any(|id| id.starts_with("k:"))
                    {
                        TaskIntent::Linked
                    } else {
                        TaskIntent::Request(n.attachment.is_none().then_some(n.task.as_str()))
                    };
                    d.history.prepare(run, context, intent).await?
                }
            } else {
                Default::default()
            };
            // Operator turns use a separate in-memory thread. Only inherit the
            // goal flag from the last turn of the validated route and binding.
            if resume
                && route.is_some()
                && !dialogue.turns.is_empty()
                && let Some(parent) = dialogue.parents.last()
                && let Some((_, snapshot)) = store.latest_snapshot(*parent).await?
            {
                let state = &snapshot["counters"]["continuation"];
                dialogue.continue_goal =
                    state["continuous"] == true || state["partial_answer"] == true;
            }
            if let Some(fresh) = dialog.as_deref_mut().and_then(|d| d.refresh.take()) {
                if !prep.trusted
                    || !za_agent::resume_intent(&n.task)
                    || recall.as_ref().map(|r| &r.scope) != Some(&fresh.scope)
                    || !dialogue.turns.is_empty()
                {
                    return Err(RunError::Dialogue(crate::interactive::copy(
                        "The memory connection changed. Check project access and retry Continue.",
                        "Подключение памяти изменилось. Проверьте доступ проекта и повторите «Продолжай».",
                    )));
                }
                if fresh.operator.is_some() && operator_scope.is_none() {
                    return Err(RunError::Operator(direct::changed()));
                }
                dialogue.refresh_tasks = fresh.tasks;
            }
            dialogue.interactive = expected_trust.is_none()
                && peer.is_none()
                && dialog
                    .as_deref()
                    .is_some_and(|d| !d.targeted && d.editor.is_none());
            let spec = RunSpec {
                from_peer: peer.is_some(),
                attachment: n.attachment,
                goal: goal.map(Box::new),
                dialogue,
                recall_scope: recall.as_ref().map(|r| r.scope.clone()),
                operator_scope,
                role: RunRole::Top,
                parent: None,
                run_mode: n.run_mode,
                work_mode: if route.is_some() {
                    Some(WorkMode::Operator)
                } else {
                    n.work_mode
                },
                // Порядок тира (D65): `--tier` > `[context].tier` > по окну; выбирает
                // `start_run` по `tier` и `context.tier`.
                tier: n.tier,
                budget,
                priority: Priority::Top,
                max_wait: n.max_wait,
                agents_md,
                env,
                context: cfg.context.clone(),
                trusted: prep.trusted,
                grants: prep.grants.clone(),
                secrets_revealed: revealed,
                ..RunSpec::new(prep.project_id.clone(), project.clone(), endpoint, n.task)
            };
            let (mut deps, bus) = deps(
                &store,
                &gateway,
                tools,
                &masker,
                secret_filter.clone(),
                &prep,
                &wiring,
                args.checkpoint_timeout,
            );
            deps.crash = crash_hook(args.crash);
            deps.skill_router = skill_router;
            deps.team_reader = helper.as_ref().map(|h| h.id.clone());
            deps.local_vision = cfg.local_images(&spec.endpoint);
            deps.audit_head = record_start(
                &store,
                &project,
                run,
                &prep.policy,
                &wiring,
                &prep.grants,
                &keys,
                session.as_deref(),
                audited,
            )
            .await?;
            let (ctl, mut rx) = control_channel(store.clone(), run);
            if let Some(RunCrash::AfterDelta(turn)) = args.crash {
                rx.signals()
                    .on_delta_committed(turn, || std::process::abort());
            }
            if route.is_some() {
                let questions =
                    dialog.is_some() && args.memory_mode == MemoryMode::Full && spec.trusted;
                direct::restrict(&mut deps, memory_cap, questions);
                if deps.capabilities.is_empty()
                    && (spec.dialogue.continue_goal
                        || za_agent::quality::continuous_task(&spec.task).is_some())
                {
                    deps.capabilities.push(za_memory::tools::local_planning(
                        store.clone(),
                        cell.clone(),
                    ));
                }
            } else if let Some(cap) = memory_cap {
                deps.capabilities.push(cap);
            } else {
                deps.capabilities.push(za_memory::tools::local_planning(
                    store.clone(),
                    cell.clone(),
                ));
            }
            if let Some(r) = &recall {
                if writing
                    && args.memory_mode == MemoryMode::Full
                    && prep.policy.permits_code_sync()
                {
                    crate::memory::sync::load_for_work(&store, &project, &r.port).await;
                }
                deps.memory = r.port.clone();
            }
            #[cfg(all(feature = "test-hooks", debug_assertions))]
            if test_edits {
                subscription_fixture::restrict(&mut deps);
            }
            if let Some(mode) = peer {
                mode.restrict(&mut deps);
            }
            // Не переносим крупный автомат цикла по стеку в drive (Windows, debug).
            let fut = Box::pin(async {
                if let Some(paths) = targets {
                    Box::pin(za_agent::start_work(&deps, run, spec, rx, paths)).await
                } else if let Some(plan) = review {
                    Box::pin(za_agent::start_planned_reviews(&deps, run, spec, rx, plan)).await
                } else {
                    Box::pin(start_run(&deps, run, spec, rx)).await
                }
            });
            let work = drive(
                &gateway,
                &bus,
                fut,
                &ctl,
                Printer::new(
                    masker.clone(),
                    args.final_only,
                    recall.as_ref().map(|r| r.port.clone()),
                ),
                dialog.as_deref(),
                helper.as_ref(),
            );
            let outcome = if route.is_none()
                && args.memory_mode == MemoryMode::Full
                && !writing
                && review.is_none()
                && !matches!(n.run_mode, RunMode::ReadOnly | RunMode::Plan)
                && prep.policy.permits_code_sync()
                && let Some(r) = &recall
            {
                let mut sync = Box::pin(crate::memory::sync::background(&store, &project, &r.port));
                let mut work = Box::pin(work);
                tokio::select! {
                    () = &mut sync => work.await,
                    outcome = &mut work => {
                        // Короткое задание не должно ждать долгого обхода дерева.
                        // Бросок future останавливает процесс и потомков через Runner.
                        if tokio::time::timeout(std::time::Duration::from_secs(2), sync).await.is_err() {
                            eprintln!("Фоновая синхронизация не успела завершиться. Для полной проверки выполните /memory sync.");
                        }
                        outcome
                    }
                }
            } else {
                work.await
            };
            if let Some(r) = recall {
                r.report();
            }
            if let Some(h) = &helper {
                crate::split::report(&store, run, h, &primary).await;
            }
            cleanup_run_tmp(&project, run).await;
            if peer.is_some() {
                let answer = match &outcome {
                    Ok(LoopOutcome::Finished { answer, .. }) => {
                        answer.as_deref().map(|s| masker.mask(s).into_owned())
                    }
                    _ => None,
                };
                crate::relay::record_result(&store, run, answer.as_deref()).await?;
            }
            report(
                &store,
                &project,
                run,
                outcome,
                &masker,
                args.memory_mode,
                dialog,
            )
            .await
        }
        RunAction::Resume(r) => {
            // Журнал снова — после ожидания Vault (D160).
            let store = open_existing(home, &project).await?;
            check_selection(&store, dialog.as_deref(), r.run).await?;
            if let Some(d) = dialog.as_deref_mut() {
                d.selected_status = None;
            }
            // D91: якорь аудита прошлого запуска — до любых новых записей.
            let snap = store
                .latest_snapshot(r.run)
                .await?
                .map(|(_, v)| v)
                .unwrap_or(Value::Null);
            check_audit_anchor(&store, &snap).await?;
            let prep = prepare(&project, &store, &cfg, pre, dialog.is_some()).await?;
            if trust_lost(trusted_before, prep.trusted, &keys.revealed) {
                audit_revealed(&store, &keys, session.as_deref()).await?;
                *audited = true;
                eprintln!("bfg: {TRUST_CHANGED} ({})", not_started(r.run, true));
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            let (mut change, policy) = resume_changes(&prep, &cfg, &snap)?;
            if snap["setup"]["run_mode"] == "unattended"
                && (!prep.trusted
                    || change.policy.is_some()
                    || change.trusted.is_some()
                    || store.last_audit("trust.").await?.is_some_and(|row| {
                        snap["audit_head"]["seq"]
                            .as_u64()
                            .is_none_or(|seq| row.seq > seq)
                    }))
            {
                return Err(RunError::Dialogue(crate::interactive::copy(
                    "Trust or policy changed. Start a new task after reviewing access.",
                    "Доверие или правила изменились. Проверьте доступ и начните новую задачу.",
                )));
            }
            // An additional question can pause the same batch before the next
            // snapshot. Keep the explicit decision across that replay, never
            // carry it to another run, a fork, or a later step.
            let interactive = dialog
                .as_ref()
                .is_some_and(|d| !d.targeted && d.editor.is_none());
            if let Some((mode, proof)) = task_mode_decision(&store, r.run, &snap).await?
                && (interactive || lowers_task_access(&snap, mode))
            {
                if prep.trusted
                    && change.policy.is_none()
                    && change.trusted.is_none()
                    && task_mode_scope(&store, &snap)
                        .await?
                        .is_some_and(|(_, trust)| proof == trust)
                {
                    change.run_mode = Some(mode);
                    change.auto_after_approval = true;
                } else if lowers_task_access(&snap, mode) {
                    // A request for stricter approvals must never fall back
                    // to the more permissive mode in an older snapshot.
                    return Err(RunError::Dialogue(crate::interactive::copy(
                        "Trust or policy changed. Review access before resuming.",
                        "Доверие или правила изменились. Проверьте доступ перед продолжением.",
                    )));
                } else {
                    eprintln!(
                        "{}",
                        if crate::ui::dialog::russian() {
                            "Доверие или правила изменились. Авто для этой задачи не включено."
                        } else {
                            "Trust or policy changed. Auto was not applied to this task."
                        }
                    );
                }
            }
            if dialog
                .as_ref()
                .is_some_and(|d| d.apply_unattended && !d.targeted && d.editor.is_none())
                && prep.trusted
                && change.policy.is_none()
                && change.trusted.is_none()
                && auto_scope(&store, r.run, &snap).await?.is_some()
            {
                change.run_mode = Some(RunMode::Unattended);
                change.auto_after_approval = true;
            }
            let recall = crate::memory::run_recall(
                args.memory_mode,
                recall,
                &cfg,
                &cell,
                &store,
                &project,
                run,
                Some(&snap),
            )
            .await?;
            // Веб-инструменты — только из замороженного префикса run: новых посреди run нет.
            let wiring = wire(home, &project, r.run, &cfg, &prep, &args.hooks, Some(&snap)).await?;
            if frozen_tools(&snap).contains(za_agent::READ_TABLE_TOOL) {
                register_table(&mut tools);
            }
            if frozen_tools(&snap).contains(za_agent::TOOL_SEARCH) {
                register_tool_search(&mut tools);
            }
            if frozen_tools(&snap).contains(za_agent::REQUEST_GRANT_TOOL) {
                if prep.trusted {
                    register_grant(&mut tools);
                } else {
                    tools.withdraw(za_agent::REQUEST_GRANT_TOOL, "project trust changed");
                }
            }
            let active = if prep.trusted
                && matches!(
                    snap["setup"]["run_mode"].as_str(),
                    Some("auto" | "ask" | "accept-edits" | "bypass")
                ) {
                cfg.mcp.as_slice()
            } else {
                &[]
            };
            crate::connectors::runtime::register(&mut tools, active, &project, Some(&snap));
            let workspace = if frozen_tools(&snap).contains(crate::operator::workspace::NAME) {
                if !prep.trusted || route == Some(Route::Lookup) {
                    return Err(RunError::Operator(direct::changed()));
                }
                Some(crate::operator::workspace::Workspace::new(
                    &store,
                    prep.set.hash(),
                    prep.project_id.clone(),
                    secrets.clone(),
                ))
            } else {
                None
            };
            let mut resumed_binding = None;
            let mut operator_refresh = None;
            if let Some(Route::One(target)) = &route {
                tools = ToolRegistry::default();
                let expected = snap["operator_scope"]
                    .as_str()
                    .ok_or_else(|| RunError::Operator(direct::changed()))?;
                let (_, binding) =
                    direct::register_project(home, target, Some(expected), &mut tools, workspace)
                        .await
                        .map_err(RunError::Operator)?;
                resumed_binding = Some(crate::dialogue::Binding::Direct(binding));
            } else if frozen_tools(&snap).contains(crate::operator::tool::NAME) {
                let saved = crate::operator::tool::SavedRoster::load(&store, &snap).await?;
                let group = saved
                    .as_ref()
                    .filter(|_| prep.trusted || route == Some(Route::Lookup))
                    .and_then(|expected| {
                        crate::operator::tool::register(
                            &mut tools,
                            home,
                            &project,
                            &store,
                            prep.set.hash(),
                            Some(expected),
                            route.as_ref(),
                            workspace,
                        )
                    });
                if let Some(group) = group {
                    if let Some((growth, previous)) = group.replay {
                        let scope = group
                            .roster
                            .scope(&store, group.version, route.as_ref())
                            .await?;
                        let context = growth.announce(route == Some(Route::Lookup), &masker);
                        operator_refresh = Some(za_agent::OperatorRefresh {
                            scope,
                            context,
                            previous,
                        });
                    }
                    resumed_binding = Some(crate::dialogue::Binding::Group(group.roster));
                } else if route.is_some() {
                    return Err(RunError::Operator(crate::interactive::copy(
                        "Could not verify the original nodes, their permissions and settings. The task is paused. Check project access and the original nodes in Operator, then retry /resume.",
                        "Не удалось подтвердить исходные узлы, их права и настройки. Задача на паузе. Проверьте доступ проекта и исходные узлы в разделе «Узлы», затем повторите /resume.",
                    )));
                } else {
                    tools.withdraw(
                        crate::operator::tool::NAME,
                        "Operator access must be checked in a new run.",
                    );
                }
            }
            register(&mut tools, &wiring);
            let endpoint = match r.model {
                Some(m) => Some(select(Some(m)).map_err(CommandError::from)?),
                None => None,
            };
            // Зонды до продолжения: размер контекста и состояние эндпоинта. Неготовый
            // эндпоинт run не останавливает — ошибка модели посреди run ставит паузу (D11).
            gateway.wait_probed(PROBE_WAIT).await;
            // D169 (m4 ревью задачи 14): `--model` на модель с окном меньше 32k или с
            // неизвестным окном при тире run standard или full — предупреждение.
            let saved_endpoint =
                serde_json::from_value::<EndpointId>(snap["setup"]["endpoint"].clone()).ok();
            let helper = if prep.trusted
                && route.is_none()
                && frozen_tools(&snap).contains(crate::split::NAME)
            {
                crate::split::ready(
                    dialog
                        .as_ref()
                        .filter(|d| !d.targeted)
                        .and_then(|d| d.helper.as_ref()),
                    &cfg,
                    endpoint.as_ref().or(saved_endpoint.as_ref()),
                    &store,
                    &gateway,
                )
                .await
                .cloned()
            } else {
                None
            };
            crate::split::register(
                &mut tools,
                helper.as_ref(),
                &gateway,
                &store,
                &masker,
                Some(&snap),
            );
            let advisor_allowed = prep.trusted
                && matches!(
                    snap["setup"]["run_mode"].as_str(),
                    Some("auto" | "ask" | "accept-edits" | "bypass")
                );
            crate::advisor::register(
                &mut tools,
                &cfg,
                endpoint
                    .as_ref()
                    .or(saved_endpoint.as_ref())
                    .filter(|_| advisor_allowed),
                &gateway,
                &store,
                &masker,
                Some(&snap),
            );
            let memory_cap = recall.as_ref().and_then(|m| {
                let n_ctx = snap["setup"]["n_ctx"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(za_agent::DEFAULT_N_CTX);
                m.capability(
                    run,
                    &cfg,
                    &policy,
                    endpoint.as_ref().or(saved_endpoint.as_ref()),
                    n_ctx,
                    wiring.tracker.clone(),
                )
            });
            if frozen_tools(&snap).contains(crate::ui::components::NAME) {
                crate::ui::components::Runtime {
                    gateway: gateway.clone(),
                    media_gateway: wiring.media_gateway.clone(),
                    frozen: Some(frozen_tools(&snap)),
                    primary: endpoint.as_ref().or(saved_endpoint.as_ref()).cloned(),
                    helper: helper.as_ref().map(|h| h.id.clone()),
                    memory_configured: cfg.memory.as_ref().is_some_and(|m| m.enabled),
                    memory_link: prep.trusted
                        && prep.set.files.contains_key(crate::memory::SOLUTION_FILE),
                    memory: recall
                        .as_ref()
                        .map(|r| (MemoryMode::from_scope(Some(&r.scope)), r.port.clone())),
                    trusted: prep.trusted,
                    project: prep.project_id.clone(),
                    trust: prep.set.hash(),
                    nodes: resumed_binding
                        .clone()
                        .filter(|_| route != Some(Route::Lookup)),
                    isolated: route.is_some(),
                }
                .register(
                    &mut tools,
                    home,
                    &project,
                    &store,
                    crate::web::web_disabled(&cfg, prep.project_cfg.as_ref()).is_none(),
                    frozen_tools(&snap).contains(crate::schedule::assistant::NAME),
                );
            }
            let window = endpoint
                .as_ref()
                .and_then(|ep| za_llm::ModelPort::context_tokens(gateway.as_ref(), ep));
            if let Some(line) = resume_window_warning(&snap, endpoint.is_some(), window) {
                eprintln!("bfg: {line}");
            }
            // Бюджет resume: без флагов — бюджет run сохраняется; с флагами — флаги поверх
            // текущего бюджета run из последнего снимка. `[budgets.run]` применён при старте
            // и не перечитывается (решение контроллера, I2 ревью задачи 16).
            let budget = if args.budget.any() {
                let current = current_budget(&store, r.run).await?;
                Some(run_budget(&current, &args.budget))
            } else {
                None
            };
            let (mut deps, bus) = deps(
                &store,
                &gateway,
                tools,
                &masker,
                secret_filter.clone(),
                &prep,
                &wiring,
                args.checkpoint_timeout,
            );
            deps.crash = crash_hook(args.crash);
            deps.operator_refresh = operator_refresh;
            deps.local_vision = endpoint
                .as_ref()
                .or(saved_endpoint.as_ref())
                .is_some_and(|ep| cfg.local_images(ep));
            // I1 ревью задачи 14: `policy.loaded` — с действующим снимком при каждом resume.
            deps.audit_head = record_start(
                &store,
                &project,
                r.run,
                &policy,
                &wiring,
                &change.grants_add,
                &keys,
                session.as_deref(),
                audited,
            )
            .await?;
            // Новый канал управления на каждый resume: `start_run` и `resume_run` забирают
            // `ControlRx`, а Ctrl+C управляет этим `RunControl` (Carry M2 задачи 12).
            let (ctl, mut rx) = control_channel(store.clone(), r.run);
            if let Some(RunCrash::AfterDelta(turn)) = args.crash {
                rx.signals()
                    .on_delta_committed(turn, || std::process::abort());
            }
            let resumed_endpoint = endpoint.as_ref().or(saved_endpoint.as_ref()).cloned();
            change.endpoint = endpoint;
            change.budget = budget;
            change.input = r.input;
            change.explicit = r.explicit;
            change.secrets_revealed = revealed;
            if route.is_some() {
                direct::restrict(
                    &mut deps,
                    memory_cap,
                    frozen_tools(&snap).contains(za_agent::ASK_USER_TOOL),
                );
                if deps.capabilities.is_empty() && frozen_tools(&snap).contains("plan_update") {
                    deps.capabilities.push(za_memory::tools::local_planning(
                        store.clone(),
                        cell.clone(),
                    ));
                }
            } else if let Some(cap) = memory_cap {
                deps.capabilities.push(cap);
            } else {
                deps.capabilities.push(za_memory::tools::local_planning(
                    store.clone(),
                    cell.clone(),
                ));
            }
            if let Some(r) = &recall {
                deps.memory = r.port.clone();
            }
            #[cfg(all(feature = "test-hooks", debug_assertions))]
            if test_edits {
                subscription_fixture::restrict(&mut deps);
            }
            let fut = Box::pin(resume_run(&deps, r.run, change, rx));
            let outcome = drive(
                &gateway,
                &bus,
                fut,
                &ctl,
                Printer::new(
                    masker.clone(),
                    args.final_only,
                    recall.as_ref().map(|r| r.port.clone()),
                ),
                dialog.as_deref(),
                helper.as_ref(),
            )
            .await;
            // Only reconnect the completed answer to this chat. A new copy
            // must never borrow a different conversation's target or tools.
            if matches!(
                outcome,
                Ok(LoopOutcome::Finished {
                    status: RunStatus::Done | RunStatus::Partial,
                    ..
                })
            ) && let (Some(d), Some(route), Some(binding), Some(ep)) = (
                dialog.as_deref_mut(),
                route.as_ref(),
                resumed_binding,
                resumed_endpoint
                    .as_ref()
                    .and_then(|id| cfg.models.as_ref()?.endpoint(id)),
            ) {
                let cx = crate::dialogue::Context {
                    store: &store,
                    endpoint: ep,
                    endpoints: cfg
                        .models
                        .as_ref()
                        .map_or(&[][..], |m| m.endpoints.as_slice()),
                    trusted: prep.trusted,
                    set: &prep.set,
                    recall: recall.as_ref().map(|r| (r.scope.as_str(), r.port.as_ref())),
                    masker: &masker,
                    window: za_agent::DEFAULT_N_CTX,
                };
                let current = snap["task"].as_str().unwrap_or_default();
                let original = snap["memory"]["work"]["goal"].as_str().filter(|goal| {
                    !goal.is_empty() && *goal != current && snap["exposure"]["private"] != true
                });
                let user = original.map(|goal| format!("{goal}\n[Follow-up] {current}"));
                d.history.resumed_operator(
                    r.run,
                    cx,
                    route,
                    binding,
                    user.as_deref().unwrap_or(current),
                    serde_json::from_value(snap["memory"]["work"]["root"].clone()).ok(),
                );
            }
            if let Some(r) = recall {
                r.report();
            }
            if let (Some(h), Some(primary)) = (&helper, &resumed_endpoint) {
                crate::split::report(&store, r.run, h, primary).await;
            }
            cleanup_run_tmp(&project, r.run).await;
            report(
                &store,
                &project,
                r.run,
                outcome,
                &masker,
                args.memory_mode,
                dialog,
            )
            .await
        }
    }
}

/// Аудит грантов run (D78, I2 ревью задачи 13): запись `grant.added` на каждый грант
/// (флаг `--grant` — actor `user`, глобальный `[[policy.grants]]` — `runtime`). Событие
/// `grant.added` журнала run пишет цикл (`za-agent`, шаг 0 и resume). Гранты проектной
/// конфигурации не действуют (ARC-041) и сюда не попадают.
async fn grants_audit(store: &ProjectStore, run: RunId, grants: &[Grant]) -> Result<(), RunError> {
    for g in grants {
        let actor = if g.source == GrantSource::Cli {
            AUDIT_ACTOR_USER
        } else {
            AUDIT_ACTOR_RUNTIME
        };
        store
            .append_audit(AuditNew {
                actor: actor.to_owned(),
                action: audit_action::GRANT_ADDED.to_owned(),
                target: g.path.to_string_lossy().into_owned(),
                payload: json!({
                    "run": run.to_string(),
                    "path": g.path.to_string_lossy(),
                    "mode": g.mode,
                    "source": g.source,
                }),
            })
            .await?;
    }
    Ok(())
}

/// Capability `skills` (`activate_skill` с каталогом, D117) — только у непустого каталога
/// (m7 ревью задачи 13): описание `activate_skill` ссылается на каталог ниже, а без скиллов
/// звать его незачем. Пустой каталог run по-прежнему получает: `skill.catalog` с пропусками.
fn skills_capability_of(cat: &Arc<za_skills::Catalog>) -> Option<za_core::Capability> {
    (!cat.skills.is_empty()).then(|| skills_capability(Arc::clone(cat)))
}

/// Веб-инструменты подключений в реестр run (повтор имени — `warn`, как у встроенных) и
/// снятые с исполнения имена замороженного префикса (`Wiring::withdrawn`).
fn register(reg: &mut ToolRegistry, wiring: &Wiring) {
    for t in &wiring.web {
        if let Err(e) = reg.register(Arc::clone(t)) {
            tracing::warn!(error = %e, "инструмент уже зарегистрирован");
        }
    }
    for (name, text) in &wiring.withdrawn {
        reg.withdraw(name.as_str(), text.as_str());
    }
}

fn register_tool_search(reg: &mut ToolRegistry) {
    if let Err(e) = reg.register(za_agent::tool_search_tool()) {
        tracing::warn!(error=%e,"не удалось зарегистрировать tool_search");
    }
}

fn register_table(reg: &mut ToolRegistry) {
    if let Err(e) = reg.register(za_agent::read_table_tool()) {
        tracing::warn!(error=%e,"не удалось зарегистрировать read_table");
    }
}

fn register_grant(reg: &mut ToolRegistry) {
    if let Err(e) = reg.register(za_agent::request_grant_tool()) {
        tracing::warn!(error = %e, "не удалось зарегистрировать request_grant");
    }
}

/// Первая строка stderr: `run <id>` — по нему продолжают после сбоя.
fn announce(run: RunId) {
    eprintln!("run {run}");
    let _ = std::io::stderr().flush();
}

/// Зависимости цикла и шина его событий (`EventBus::DEFAULT_CAPACITY`, D35): нативные
/// инструменты (D74) с извлекателем PDF (D113), чекпоинты (D89), политика, корни, маска,
/// набор доверия и голова аудита (задача 13 R1-C1), каталог скиллов (D114–D119): capability
/// `skills` — только у непустого каталога (m7 ревью задачи 13: описание `activate_skill`
/// ссылается на каталог ниже), сам каталог — у любого (событие `skill.catalog` с пропусками).
#[allow(clippy::too_many_arguments)]
fn deps(
    store: &ProjectStore,
    gateway: &Arc<za_llm::Gateway>,
    tools: ToolRegistry,
    masker: &SecretMasker,
    secret_filter: SecretFilter,
    prep: &Prepared,
    wiring: &Wiring,
    checkpoint_timeout: Option<Duration>,
) -> (LoopDeps, EventBus) {
    let bus = EventBus::new(EventBus::DEFAULT_CAPACITY);
    let mut deps = LoopDeps::new(
        Journal::new(store.clone(), bus.clone()),
        Arc::clone(gateway) as Arc<dyn za_llm::ModelPort>,
        Arc::new(tools),
    );
    let agent_home = AgentHome {
        za_home: prep.roots.za_home.clone(),
        project_id: prep.project_id.clone(),
    };
    let runner: Arc<dyn za_jail::Runner> = Arc::new(DirectRunner);
    deps.capabilities = vec![native_capability(&NativeDeps {
        runner: Arc::clone(&runner),
        tracker: wiring.tracker.clone(),
        shell: shell(),
        home: agent_home.clone(),
        // Маркер повтора правки в `ZA_HOME` — с маскированным diff (ревью задачи 2 R1-C2).
        mask: Some({
            let m = masker.clone();
            Arc::new(move |s: &str| m.mask(s).into_owned())
        }),
        // Извлекатель PDF в подпроцессе (D113): без него `read` отвечает на PDF
        // `binary file …`.
        extractor: wiring.extractor.clone(),
    })];
    if let Some(cat) = &wiring.catalog {
        deps.capabilities.extend(skills_capability_of(cat));
        deps.skills = Some(Arc::clone(cat));
    }
    // D103: секретные файлы (имя, известные значения, PEM) в чекпоинты не входят. D157:
    // обход файлов проекта для чекпоинта не заходит в `~/.zeroaimemory/` (проект — домашний
    // каталог) — защищённые места корней run.
    let mut checkpointer = GitCheckpointer::new(runner, agent_home, Arc::new(prep.roots.clone()))
        .with_secret_filter(secret_filter);
    if let Some(t) = checkpoint_timeout {
        checkpointer = checkpointer.with_create_timeout_for_tests(t);
    }
    deps.checkpointer = Some(Arc::new(checkpointer));
    deps.policy = prep.policy.clone();
    deps.roots = prep.roots.clone();
    // D100: ответ модели и результаты инструментов маскируются до квитанции.
    deps.masker = Some(Arc::new(masker.clone()));
    deps.trust_set = Some(trust_set_fn());
    (deps, bus)
}

mod citations;

/// Recheck stored links when a scheduled answer is reopened. No model or network.
pub(crate) async fn report_sources(store: &ProjectStore, run: RunId, text: &str) -> String {
    citations::check(store, run, text, citations::active(store, run).await).await
}

/// Печать ответа по `model.delta` шины (D35). Текст проходит маску секретов (D90):
/// каждая дельта отдельно (секрет на границе двух дельт может проскочить, D100), ответ
/// после отставания — целиком.
#[derive(Default)]
pub(crate) struct Printer {
    memory: Option<std::sync::Arc<za_memory::ZamMemory>>,
    active_calls: std::collections::HashMap<String, std::time::Instant>,
    final_only: bool,
    editor: bool,
    goal: bool,
    memory_review: bool,
    image_number_mismatch: bool,
    research: bool,
    searched: bool,
    masker: SecretMasker,
    /// Текст текущей попытки хода: с ним сравнивается `answer` после отставания.
    current: String,
    /// Последний напечатанный байт — перевод строки (или ничего не напечатано).
    at_line_start: bool,
    /// Что-то напечатано.
    any: bool,
    /// Подписчик отстал (`Lagged`): дельты больше не печатаются.
    lagged: bool,
    /// Идёт запрос компакции (`model.request` с `kind: "compact"`, D46): его дельты —
    /// сводка для истории, а не ответ, и не печатаются.
    compacting: bool,
    /// Строка Rule of Two (D106): одна на run, по первому вызову с внешней связью при всех
    /// трёх свойствах.
    rule_of_two: RuleOfTwoNotice,
    interactive: bool,
}

/// Строка D106 (SEC-052): вызов исполнен при всех трёх свойствах по решению заказчика
/// «не спрашивать». Модели не уходит.
const RULE_OF_TWO_LINE: &str = "bfg: в этом запуске сошлись недоверенное содержимое, ваши файлы вне проекта и обращение в сеть (SEC-052); вызов выполнен, запись в аудите";

impl Printer {
    // Both live events and a process resuming mid-turn use this decision.
    // The memory reminder can discard the draft. The next turn can stream again.
    fn begin_turn(&mut self, p: &Value) {
        self.current.clear();
        self.goal |= p["goal"] == true
            || p["continuous"] == true
            || p.get("open_plan").is_some()
            || p["answer_only"] == true;
        self.memory_review = p["memory_review"] == true;
    }

    fn hold_answer(&self) -> bool {
        self.final_only
            || self.lagged
            || self.research
            || self.searched
            || self.goal
            || self.memory_review
    }

    fn new(
        masker: SecretMasker,
        final_only: bool,
        memory: Option<std::sync::Arc<za_memory::ZamMemory>>,
    ) -> Self {
        Self {
            memory,
            final_only,
            masker,
            at_line_start: true,
            ..Self::default()
        }
    }

    fn write(&mut self, s: &str) {
        if self.editor || s.is_empty() {
            return;
        }
        let mut out = std::io::stdout();
        let safe;
        let s = if self.interactive {
            safe = s
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect::<String>();
            safe.as_str()
        } else {
            s
        };
        if !crate::ui::dialog::output("delta", format_args!("{s}")) {
            let _ = out.write_all(s.as_bytes());
            let _ = out.flush();
        }
        self.any = true;
        self.at_line_start = s.ends_with('\n');
    }

    fn event(&mut self, ev: &AgentEvent) {
        let p = &ev.event.payload;
        match ev.event.kind {
            EventKind::ControlApplied if p["action"] == "input" => {
                if let Some(seq) = p["seq"].as_u64() {
                    crate::ui::dialog::output("applied", format_args!("{seq}"));
                }
            }
            EventKind::TurnStarted => self.begin_turn(p),
            EventKind::FollowupAnswered
                if ev.event.actor == Actor::Runtime
                    && self.interactive
                    && !self.final_only
                    && !self.editor
                    && self.goal
                    && !self.research
                    && !self.searched
                    && !self.compacting
                    && !self.lagged =>
            {
                if let Some(text) = p["text"].as_str() {
                    let safe = self.masker.mask(text).into_owned();
                    self.write(&safe);
                    self.write("\n\n");
                }
            }
            EventKind::ContextAlert
                if ev.event.actor == Actor::Runtime
                    && !ev.event.tainted
                    && p["kind"] == za_protocol::alert_kind::IMAGE_NUMBER_MISMATCH =>
            {
                self.image_number_mismatch = true;
            }
            EventKind::MemoryTool
                if ev.event.actor == Actor::Tool
                    && !ev.event.tainted
                    && crate::phases::rejected(p) =>
            {
                eprintln!("{}", crate::phases::REJECTED)
            }
            EventKind::ModelRequest => {
                self.compacting =
                    p.get("kind").and_then(Value::as_str) == Some(za_agent::COMPACT_KIND);
            }
            EventKind::ModelDelta => {
                if self.compacting || self.hold_answer() {
                    return;
                }
                if let Some(t) = p.get("text").and_then(Value::as_str) {
                    let t = self.masker.mask(t).into_owned();
                    self.current.push_str(&t);
                    self.write(&t);
                } else if p.get("restart").is_some() {
                    if !self.at_line_start {
                        self.write("\n");
                    }
                    self.current.clear();
                    eprintln!("bfg: повтор запроса к модели, ответ печатается заново");
                }
            }
            // D106, Ruling I1 ревью задачи 5: отметка `rule_of_two` вызова.
            EventKind::ToolStarted | EventKind::ToolFinished => {
                if let Some(id) = p["call_id"].as_str() {
                    if ev.event.kind == EventKind::ToolStarted {
                        self.active_calls
                            .insert(id.to_owned(), std::time::Instant::now());
                    } else {
                        self.active_calls.remove(id);
                    }
                }
                self.searched |= p["name"] == "web_search";
                if self.rule_of_two.on_event(&ev.event.kind, p) {
                    eprintln!("{RULE_OF_TWO_LINE}");
                }
            }
            // D112: сетевое обращение нативного инструмента — строка на запрос.
            EventKind::WebRequest => eprintln!("{}", crate::web::request_line(p)),
            // R1-M: секреты файла инструкций замаскированы до промпта — число, без значений.
            EventKind::InputMasked => eprintln!("{}", masked_line(p)),
            // D122: загруженный скилл.
            EventKind::SkillActivated => {
                self.research |= citations::selected(p);
                let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("?");
                let by = if s("by") == za_protocol::skill_by::ROUTER {
                    ", карточка роутера. Для полной инструкции введите /skill ИМЯ ЗАДАНИЕ"
                } else {
                    ""
                };
                eprintln!("bfg: скилл {} ({}){by}", s("name"), s("source"));
            }
            // D96: исполненный вызов с путями вне проекта — строка на путь.
            EventKind::BoundaryOutside => {
                let tool = p.get("tool").and_then(Value::as_str).unwrap_or("?");
                for path in p
                    .get("paths")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    outside_line(tool, path);
                }
            }
            _ => {}
        }
    }

    fn lag(&mut self, n: u64) {
        crate::ui::dialog::count(|c| c.skipped(n));
        if !self.lagged {
            tracing::warn!(
                skipped = n,
                "печать отстала от шины событий, ответ будет выведен целиком в конце"
            );
        }
        self.lagged = true;
    }

    /// Конец run: после отставания — остаток ответа (D35); перевод строки в конце.
    fn finish(&mut self, answer: Option<&str>) {
        if self.hold_answer()
            && let Some(a) = answer
        {
            let a = self.masker.mask(a).into_owned();
            let a = a.as_str();
            match a.strip_prefix(self.current.as_str()) {
                Some(rest) => {
                    let rest = rest.to_owned();
                    self.write(&rest);
                }
                None => {
                    if !self.at_line_start {
                        self.write("\n");
                    }
                    self.write(a);
                }
            }
        }
        // The terminal needs a line separator before the next prompt. Browser
        // replies are separate records and copy their original Markdown.
        if self.any && !self.at_line_start && !crate::ui::dialog::connected() {
            self.write("\n");
        }
    }
}

async fn interrupt_request(first: bool) {
    if first && crate::schedule::daemon::background() {
        crate::schedule::daemon::shutdown().await;
    } else {
        ctrl_c().await;
    }
}

/// Ctrl+C; если обработчик не ставится — никогда.
pub(crate) async fn ctrl_c() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        tracing::warn!(error = %e, "обработчик Ctrl+C не установлен");
        std::future::pending::<()>().await;
    }
}

/// У run есть запись аудита `rule_of_two` (D106): строка SEC-052 о нём уже положена.
/// Ошибка чтения — `false` с предупреждением: лишняя строка лучше пропущенной.
async fn rule_of_two_recorded(store: &ProjectStore, run: RunId) -> bool {
    match store
        .audit_by(audit_action::RULE_OF_TWO, &run.to_string())
        .await
    {
        Ok(v) => !v.is_empty(),
        Err(e) => {
            tracing::warn!(error = %e, "записи аудита rule_of_two не прочитаны");
            false
        }
    }
}

/// Ведёт цикл: печатает ответ по шине, обрабатывает Ctrl+C. Строка SEC-052 — одна на run
/// (Ruling I1, m4 ревью задачи 5): resume run с записью `rule_of_two` её не повторяет, а
/// событие, потерянное при отставании шины, восполняет проверка аудита в конце.
pub(crate) async fn drive(
    gateway: &za_llm::Gateway,
    bus: &EventBus,
    fut: impl std::future::Future<Output = Result<LoopOutcome, LoopError>>,
    ctl: &za_agent::RunControl,
    mut printer: Printer,
    dialog: Option<&Dialog>,
    helper: Option<&crate::split::Choice>,
) -> Result<LoopOutcome, LoopError> {
    // Подписка до первого опроса цикла: future ленив, ни одно событие не теряется.
    let store = ctl.store();
    let mut rx = bus.subscribe();
    let interactive = dialog.is_some();
    // У нового запуска до первого опроса fut ещё нет строки в runs.
    // После running сразу доступны и дерево, и адресные команды.
    // У возобновляемого запуска запись уже есть до чтения плана.
    let ui = crate::ui::dialog::connected() || (interactive && crate::terminal::enabled());
    let activate = |masker: &SecretMasker| {
        crate::ui::dialog::active(
            ctl,
            dialog.is_some_and(|d| !d.targeted),
            gateway,
            masker,
            helper,
        )
    };
    let mut active = if ui && store.get_run(ctl.run_id()).await?.is_some() {
        activate(&printer.masker)
    } else {
        None
    };
    printer.interactive = interactive;
    let mut editor_stop = dialog
        .and_then(|d| d.editor.as_ref())
        .map(|e| e.stop.clone());
    printer.editor = editor_stop.is_some();
    if let Some(ev) = store
        .latest_event(ctl.run_id(), EventKind::TurnStarted)
        .await?
    {
        printer.begin_turn(&ev.payload);
        // A resumed search may finish without another network request.
        printer.searched = store.has_tool_start(ctl.run_id(), "web_search").await?;
    }
    printer.research = citations::active(store, ctl.run_id()).await;
    crate::ui::activity::plan(store, ctl.run_id(), &printer.masker).await;
    printer.rule_of_two = RuleOfTwoNotice::new(rule_of_two_recorded(store, ctl.run_id()).await);
    let mut fut = std::pin::pin!(fut);
    let mut interrupt = Box::pin(interrupt_request(true));
    let mut presses = 0u32;
    let mut stops = Vec::new();
    let mut corrections = crate::ui::dialog::Corrections::default();
    if active.is_some() {
        corrections.restore(ctl).await;
    }
    let mut next_ack = tokio::time::Instant::now();
    // У relay отдельный процесс. Канал RunControl локален, поэтому сигнализируем
    // циклу по уже подтверждённой транзакции. Не задерживаем опрос модели чтением SQLite.
    let remote = crate::home::za_home().is_ok_and(|home| home.join("relay.toml").is_file());
    let mut remote_stop = std::pin::pin!(crate::relay::observe_stop(ctl));
    let mut bus_open = true;
    let outcome = loop {
        tokio::select! {
            biased;
            ev = rx.recv(), if bus_open => match ev {
                Ok(ev) => {
                    // Journal публикует событие только после COMMIT. При
                    // отставании шины достаточно первого уцелевшего события корня.
                    if ui && active.is_none() && ev.event.run_id == ctl.run_id() {
                        active = activate(&printer.masker);
                    }
                    // Дочерние запросы идут по отдельной шине. До первого
                    // запроса координатора пользователь уже может изменить
                    // задание, как только в его журнале появится план работы.
                    if ev.event.run_id==ctl.run_id()
                        && matches!(ev.event.kind, EventKind::ModelRequest
                            | EventKind::ReviewPlanned | EventKind::WorkPlanned)
                        && let Some(a)=&mut active {a.enable();}
                    printer.event(&ev);
                    crate::ui::activity::observe(store,&ev,&printer.masker).await;
                },
                Err(RecvError::Lagged(n)) => printer.lag(n),
                Err(RecvError::Closed) => bus_open = false,
            },
            () = crate::acp::cancelled(&mut editor_stop), if editor_stop.is_some() => {
                editor_stop = None;
                if ctl.request_stop(za_store::StopAction::Cancel).await.is_err() {
                    ctl.cancel();
                }
            }
            () = &mut interrupt => {
                presses += 1;
                if presses == 1 {
                    if let Err(e)=ctl.request_interactive_pause().await {
                        eprintln!("bfg: команду не удалось сохранить ({e}), отправлен сигнал паузы");
                        ctl.pause();
                    }
                    eprintln!("\nbfg: пауза run (второй Ctrl+C — выход без ожидания)");
                    interrupt = Box::pin(interrupt_request(false));
                } else {
                    if interactive {
                        eprintln!("\nВыход без ожидания паузы. Для продолжения введите /resume в ZeroAgent.");
                    } else {
                        eprintln!("\nbfg: выход без ожидания паузы; продолжить: run --resume {}", ctl.run_id());
                    }
                    std::process::exit(i32::from(EXIT_PAUSED));
                }
            },
            Some(command)=crate::ui::dialog::Active::next(&mut active)=>{
                match command {
                    crate::ui::dialog::Command::Input(input)=>{
                        let running = printer.active_calls.values().min().map(|t| t.elapsed().as_secs());
                        input.submit(ctl,&printer.masker,&mut corrections,running).await
                    },
                    crate::ui::dialog::Command::Stop(stop)=>{
                        if let Some(request)=stop.submit(ctl,&printer.masker).await && !stops.contains(&request) {
                            stops.push(request);
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(next_ack), if !stops.is_empty() || corrections.pending() => {
                corrections.confirm(ctl).await;
                crate::ui::dialog::confirm_stops(store, ctl.run_id(), &mut stops).await;
                next_ack=tokio::time::Instant::now()+std::time::Duration::from_millis(200);
            }
            ()=&mut remote_stop, if remote=>unreachable!("наблюдатель завершается вместе с запуском"),
            out = &mut fut => break out,
        }
    };
    corrections.confirm(ctl).await;
    crate::ui::dialog::confirm_stops(store, ctl.run_id(), &mut stops).await;
    // Дочитать опубликованное до конца цикла.
    loop {
        match rx.try_recv() {
            Ok(ev) => {
                printer.event(&ev);
                crate::ui::activity::observe(store, &ev, &printer.masker).await;
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(n)) => printer.lag(n),
            Err(_) => break,
        }
    }
    let answer = match &outcome {
        Ok(LoopOutcome::Finished { answer, .. }) => answer.as_deref(),
        _ => None,
    };
    // A controller's explanation can differ from the streamed draft. Print
    // it once, using the same masking and prefix check as held answers.
    if matches!(
        &outcome,
        Ok(LoopOutcome::Finished {
            status: RunStatus::Blocked,
            ..
        })
    ) {
        printer.final_only = true;
    }
    if printer.lagged && answer.is_some() {
        printer.research |= citations::active(store, ctl.run_id()).await;
        printer.searched |= store.has_tool_start(ctl.run_id(), "web_search").await?;
    }
    if let Some(text) = answer
        && (printer.research || printer.searched)
    {
        let result = citations::check(store, ctl.run_id(), text, printer.research).await;
        printer.finish(Some(&result));
    } else {
        printer.finish(answer);
    }
    if printer.image_number_mismatch && answer.is_some() {
        crate::ui::dialog::number_warning();
    }
    if ui
        && active.is_some()
        && let Ok(LoopOutcome::Finished {
            status,
            answer: Some(text),
            finish,
        }) = &outcome
        && !text.trim().is_empty()
    {
        crate::ui::important::show(
            store,
            ctl.run_id(),
            *status,
            finish.as_ref(),
            &printer.masker,
            printer.memory.as_deref(),
        )
        .await;
    }
    if printer.rule_of_two.pending()
        && printer
            .rule_of_two
            .at_end(rule_of_two_recorded(store, ctl.run_id()).await)
    {
        eprintln!("{RULE_OF_TWO_LINE}");
    }
    outcome
}

/// Строка stderr по событию `input.masked {source, masked}` (R1-M, Important 2 ревью
/// задачи 1): сколько секретов замаскировано во вводе до промпта; значений в событии нет.
fn masked_line(p: &Value) -> String {
    let n = p.get("masked").and_then(Value::as_u64).unwrap_or(0);
    match p.get("source").and_then(Value::as_str) {
        Some(za_protocol::input_source::AGENTS_MD) => format!(
            "bfg: в файле инструкций проекта замаскировано секретов: {n} — модель видит метки вместо значений; уберите секреты из AGENTS.md / CLAUDE.md"
        ),
        source => format!(
            "bfg: во вводе {} замаскировано секретов: {n}",
            source.unwrap_or("?")
        ),
    }
}

/// Строка `bfg: вне проекта: <tool> <access> <path>` (D96) по элементу `paths`
/// события `boundary.outside` или payload прерывания (`{path, access, …}`).
fn outside_line(tool: &str, path: &Value) {
    let access = path.get("access").and_then(Value::as_str).unwrap_or("?");
    let shown = path
        .get("path")
        .and_then(Value::as_str)
        .map(|p| display_path(Path::new(p)))
        .unwrap_or_default();
    eprintln!("bfg: вне проекта: {tool} {access} {shown}");
}

/// Текст не длиннее `n` символов: длиннее — обрезка и `…`.
fn cut_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

/// Подробности решения в stderr (D96): у одобрения — инструмент, аргументы (до
/// [`ARGS_SHOWN_CHARS`] символов, для MCP полностью, с маской секретов), причины, метки необратимости и
/// пути вне проекта; у запроса гранта — путь, режим и причина; у доверия — проект и
/// доверенные файлы.
fn decision_lines(kind: &str, p: &Value, masker: &SecretMasker) {
    let list = |key: &str| -> Vec<String> {
        p.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    if kind == InterruptKind::Input.as_str() && p["task_choice"] == true {
        for label in list("options") {
            let value = za_core::text::clean_invisible(&label, za_core::text::Clean::Untrusted).0;
            eprintln!("  {}", masker.mask(&value));
        }
        return;
    }
    if kind == InterruptKind::Trust.as_str() {
        let project = p.get("project").and_then(Value::as_str).unwrap_or_default();
        let files: Vec<String> = p
            .get("files")
            .and_then(Value::as_object)
            .map(|f| f.keys().cloned().collect())
            .unwrap_or_default();
        eprintln!(
            "bfg: нужна команда в недоверенном проекте {}: доверить проект один раз? доверенные файлы: {}",
            display_path(Path::new(project)),
            if files.is_empty() {
                "нет".to_owned()
            } else {
                files.join(", ")
            }
        );
        return;
    }
    if kind != InterruptKind::Approval.as_str() {
        return;
    }
    let name = p.get("name").and_then(Value::as_str).unwrap_or("?");
    if let Some(g) = p.get("grant") {
        let path = g.get("path").and_then(Value::as_str).unwrap_or_default();
        let mode = g.get("mode").and_then(Value::as_str).unwrap_or("?");
        let reason = g.get("reason").and_then(Value::as_str).unwrap_or_default();
        eprintln!(
            "bfg: модель просит грант: {mode} {}: {}",
            display_path(Path::new(path)),
            cut_chars(&masker.mask(reason), ARGS_SHOWN_CHARS)
        );
    } else {
        let args = p
            .get("arguments")
            .map(za_protocol::canonical_json)
            .unwrap_or_default();
        let masked = masker.mask(&args);
        if name.starts_with("mcp_") && p["connection"].is_string() {
            // The approved binding already limits the size of the entire object.
            eprintln!("bfg: вызов: {name} {masked}");
        } else {
            eprintln!(
                "bfg: вызов: {name} {}",
                cut_chars(&masked, ARGS_SHOWN_CHARS)
            );
        }
    }
    if let Some(connection) = p["connection"].as_str() {
        eprintln!("bfg: {}", masker.mask(connection))
    }
    let reasons = list("reasons");
    if !reasons.is_empty() {
        eprintln!("bfg: причины: {}", reasons.join(", "));
    }
    impact_preview(p);
    let irreversible = list("irreversible");
    if !irreversible.is_empty() {
        eprintln!("bfg: необратимо: {}", irreversible.join(", "));
    }
    for path in p
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if path.get("inside").and_then(Value::as_bool) == Some(false) {
            outside_line(name, path);
        }
    }
}

pub(crate) fn impact_preview(p: &Value) {
    use std::fmt::Write as _;
    if let Some(preview) = p.get("impact") {
        let mut text = String::new();
        if preview["kind"] == "sqlx" {
            let versions = preview["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .map(|v| v.to_string())
                .collect::<Vec<_>>();
            let _ = writeln!(
                text,
                "SQLx изменит SQLite в проекте. Ожидают применения ({}) — {}. Объём {} Б. Новых таблиц — {}, индексов — {}. Проверьте резервную копию. При изменении базы, сценариев или программы потребуется новый запрос.",
                versions.len(),
                versions.join(", "),
                preview["bytes"],
                preview["tables"].as_u64().unwrap_or(versions.len() as u64),
                preview["indexes"].as_u64().unwrap_or_default()
            );
        } else if let Some(kind) = preview["kind"].as_str() {
            let effect = match kind {
                "clean" => "Git удалит неотслеживаемые пути.",
                "reset" => "Git сбросит рабочее дерево и индекс к HEAD.",
                _ => "Git вернёт файлы к состоянию в индексе.",
            };
            let _ = writeln!(
                text,
                "{effect} Путей затронуто {}. Файлов на диске {}, папок {}, объём {} байт. Отсутствующих путей {}, изменений в индексе к сбросу {}.",
                preview["count"],
                preview["files"],
                preview["dirs"],
                preview["bytes"],
                preview["missing"],
                preview["staged"]
            );
            if let Some(names) = preview["paths"].as_array() {
                for name in names.iter().filter_map(Value::as_str) {
                    let _ = writeln!(
                        text,
                        "  {}",
                        za_core::text::clean_invisible(name, za_core::text::Clean::Untrusted).0
                    );
                }
                if preview["count"].as_u64().unwrap_or_default() > names.len() as u64 {
                    let _ = writeln!(text, "  … показаны первые {} путей", names.len());
                }
            }
        } else {
            let _ = writeln!(
                text,
                "Будут удалены файлы ({}) и папки ({}). Объём файлов {} байт. При изменении данных команда остановится.",
                preview["files"], preview["dirs"], preview["bytes"]
            );
        }
        let text = text.trim_end();
        if !crate::ui::dialog::output("impact", format_args!("{text}")) {
            eprintln!("{text}");
        }
    }
}

/// Причина паузы, требующая решения пользователя (код 3).
pub(crate) fn needs_answer(reason: &str) -> bool {
    [
        pause_reason::NEEDS_INPUT,
        pause_reason::NEEDS_APPROVAL,
        pause_reason::NEEDS_DECISION,
        pause_reason::NEEDS_TRUST,
    ]
    .contains(&reason)
}

/// Флаги `answer` по виду прерывания.
fn answer_flags(kind: &str) -> &'static str {
    if kind == InterruptKind::Input.as_str() {
        "--text \"<ответ>\""
    } else if kind == InterruptKind::Approval.as_str() {
        "--approve | --deny [--note \"<текст>\"]"
    } else if kind == InterruptKind::Trust.as_str() {
        "--approve | --deny"
    } else if kind == InterruptKind::UnknownOutcome.as_str() {
        "--done | --not-done"
    } else {
        "…"
    }
}

/// Имя статуса, как в журнале (`snake_case`).
fn status_name(s: RunStatus) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{s:?}"))
}

/// Причина `failed`: `reason` последнего `run.status` в `failed`; run не в `failed` — `None`.
async fn failed_reason(store: &ProjectStore, run: RunId) -> Result<Option<String>, RunError> {
    match store.get_run(run).await? {
        Some(r) if r.status == RunStatus::Failed => {}
        _ => return Ok(None),
    }
    let events = store.read_run(run, Seq(0), usize::MAX).await?;
    let reason = events
        .iter()
        .rev()
        .find(|e| e.kind == EventKind::RunStatus && e.payload.get("to") == Some(&json!("failed")))
        .and_then(|e| e.payload.get("reason").and_then(Value::as_str))
        .unwrap_or("-")
        .to_owned();
    Ok(Some(reason))
}

/// Only use runtime facts from the final turn. A blocked run can have
/// successful earlier actions, so avoid implying that nothing ran.
pub(crate) async fn blocked_reason(store: &ProjectStore, run: RunId) -> &'static str {
    let last = store
        .latest_event(run, EventKind::TurnFinished)
        .await
        .ok()
        .flatten();
    let cause = store
        .latest_event(run, EventKind::LoopDetected)
        .await
        .ok()
        .flatten();
    let trusted = |e: &za_protocol::Event| e.actor == Actor::Runtime && !e.tainted;
    let last = last.as_ref().filter(|e| trusted(e)).map(|e| &e.payload);
    let cause = cause.as_ref().filter(|e| trusted(e)).map(|e| &e.payload);
    block_message(last, cause)
}

fn block_message(last: Option<&Value>, cause: Option<&Value>) -> &'static str {
    use crate::interactive::copy;
    use za_protocol::{detector, detector_action};
    let detector = cause
        .filter(|e| {
            e["action"] == detector_action::BLOCK
                && e["turn"].is_u64()
                && last.is_some_and(|t| t["turn"] == e["turn"])
        })
        .and_then(|e| e["detector"].as_str());
    match detector {
        Some(detector::STALL) if last.is_some_and(|t| t["rejected_tool"] == "operator_task") => {
            copy(
                "The model made no further progress. Its last Operator request had invalid arguments and never reached the node. Check earlier actions before retrying.",
                "Последний запрос модели к Оператору содержал неверные аргументы и не дошёл до узла. Перед повтором проверьте историю заданий узла.",
            )
        }
        Some(detector::STALL)
            if last.is_some_and(|t| {
                t["rejected"].as_u64().is_some_and(|n| n > 0) && t["calls"] == t["rejected"]
            }) =>
        {
            copy(
                "The task stalled. Tool calls on the last turn failed validation before execution.",
                "Вызовы инструментов на последнем шаге не прошли проверку и не выполнялись.",
            )
        }
        Some(detector::REPEAT) => copy(
            "The model kept repeating the same tool call. The last attempt was stopped before execution.",
            "Модель повторяла один и тот же вызов инструмента. Последнюю попытку остановили до выполнения.",
        ),
        Some(detector::CYCLE) => copy(
            "The model kept repeating a sequence of actions without new results.",
            "Модель повторяла одни и те же действия без новых результатов.",
        ),
        Some(detector::STALL) => copy(
            "The model made no progress for several turns. Check the last completed actions before retrying.",
            "Несколько шагов подряд не дали новых результатов. Перед повтором проверьте последние выполненные действия.",
        ),
        _ if last.is_some_and(|t| t["outcome"] == "empty") => copy(
            "The model returned empty responses.",
            "Модель вернула несколько пустых ответов подряд.",
        ),
        _ if last.is_some_and(|t| t["outcome"] == "truncated") => copy(
            "The model repeatedly reached the response length limit.",
            "Ответ модели несколько раз подряд обрывался по лимиту длины.",
        ),
        _ => copy(
            "The task could not continue. Check the last steps in the run history.",
            "Не удалось продолжить задачу. Проверьте последние шаги в истории запуска.",
        ),
    }
}

/// Итог run: сообщения в stderr и код выхода (D28).
async fn report(
    store: &ProjectStore,
    project: &Path,
    run: RunId,
    outcome: Result<LoopOutcome, LoopError>,
    masker: &SecretMasker,
    memory: MemoryMode,
    dialog: Option<&mut Dialog>,
) -> Result<ExitCode, RunError> {
    let flag = memory.flag();
    if memory == MemoryMode::Full
        && !matches!(&outcome, Ok(LoopOutcome::Paused { reason, .. }) if needs_answer(reason))
    {
        crate::memory::report_delivery(store, dialog.is_some()).await;
    }
    let resume_hint = || {
        if dialog.is_some() {
            eprintln!("Для продолжения введите /resume.");
            return;
        }
        eprintln!(
            "bfg: продолжить: bfg run --project {} --resume {run}{flag}",
            quoted(project)
        );
    };
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            // Цикл записал `failed` с кодом причины (`fail_reason`): он и показывается.
            if let Some(reason) = failed_reason(store, run).await? {
                eprintln!("bfg: run завершился ошибкой: {reason}");
                eprintln!("bfg: подробность: {e}");
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            // Статус не записался (сбой журнала, R1-C1 D72): run не конечный, resume
            // дорабатывает шаг.
            if let Ok(Some(r)) = store.get_run(run).await
                && !r.status.is_terminal()
            {
                resume_hint();
            }
            return Err(e.into());
        }
    };
    if let Some(ui) = dialog {
        return ui.report(store, run, outcome, masker).await;
    }
    let code = match outcome {
        LoopOutcome::Finished { status, answer, .. } => match status {
            RunStatus::Done | RunStatus::Partial => EXIT_DONE,
            RunStatus::Blocked => {
                if answer.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    eprintln!("bfg (blocked) · {}", blocked_reason(store, run).await);
                } else {
                    eprintln!("bfg (blocked)");
                }
                EXIT_BLOCKED
            }
            other => {
                eprintln!("bfg: run завершён в статусе {}", status_name(other));
                EXIT_ERROR
            }
        },
        LoopOutcome::Paused { reason, interrupt } => {
            eprintln!("bfg: run на паузе: {reason}");
            if reason == pause_reason::PRIVACY {
                eprintln!("bfg: {}", privacy_hint(store, run, true).await);
                return Ok(ExitCode::from(EXIT_PAUSED));
            }
            if needs_answer(&reason) {
                let ids = match interrupt {
                    Some(id) => vec![id],
                    None => store
                        .interrupts(run)
                        .await?
                        .into_iter()
                        .filter(|i| i.status == INTERRUPT_OPEN)
                        .map(|i| i.id)
                        .collect(),
                };
                for id in ids {
                    let row = store.interrupt(&id).await?;
                    let kind = row.as_ref().map(|r| r.kind.clone()).unwrap_or_default();
                    if let Some(q) = row
                        .as_ref()
                        .and_then(|r| r.payload.as_ref())
                        .and_then(|p| p.get("question"))
                        .and_then(Value::as_str)
                    {
                        if row
                            .as_ref()
                            .and_then(|r| r.payload.as_ref())
                            .is_some_and(|p| p["task_choice"] == true)
                        {
                            eprintln!("bfg: {}", za_agent::TASK_QUESTION);
                        } else {
                            eprintln!("bfg: вопрос модели: {q}");
                        }
                    }
                    if let Some(p) = row.as_ref().and_then(|r| r.payload.as_ref()) {
                        decision_lines(&kind, p, masker);
                    }
                    eprintln!(
                        "bfg: ответьте: bfg answer --interrupt {id} --project {} {}",
                        quoted(project),
                        answer_flags(&kind)
                    );
                }
                resume_hint();
                EXIT_NEEDS_DECISION
            } else {
                resume_hint();
                EXIT_PAUSED
            }
        }
        LoopOutcome::BlockedOnBudget { kind } => {
            let name = serde_json::to_value(kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            eprintln!(
                "bfg: run на паузе: {}: исчерпан предел {name}",
                pause_reason::BUDGET
            );
            eprintln!(
                "bfg: продолжить с новым бюджетом: bfg run --project {} --resume {run}{flag} {}",
                quoted(project),
                budget_flag(kind)
            );
            EXIT_PAUSED
        }
        LoopOutcome::Cancelled => {
            eprintln!("bfg: run отменён");
            EXIT_CANCELLED
        }
    };
    Ok(ExitCode::from(code))
}

/// Решение неизвестного исхода именем флага `answer`.
fn decision_flag(d: UnknownDecision) -> &'static str {
    match d {
        UnknownDecision::Done => "--done",
        UnknownDecision::NotDone => "--not-done",
    }
}

/// `bfg answer`: решение прерывания; цикл не запускается.
pub async fn cmd_answer(
    home: &Path,
    project: &Path,
    interrupt: &str,
    answer: Answer,
) -> Result<ExitCode, RunError> {
    answer_once(home, project, interrupt, answer, false).await
}

fn auto_action(run: RunId) -> String {
    format!("approval.auto.{run}")
}

pub(crate) fn local_auto_candidate(p: &Value) -> bool {
    p["name"].is_string()
        && p["name"] != crate::operator::tool::NAME
        && p["reasons"] == json!([za_protocol::approval_reason::MODE])
        && p.get("impact").is_none()
        && p.get("irreversible").is_none()
        && p.get("grant").is_none()
        && p.get("connection").is_none()
        && match p.get("auto_eligible") {
            Some(flag) => flag == true,
            // Older journals have no marker. Keep their ordinary shell
            // questions usable after an upgrade, never infer remote access.
            None => p["name"] == "bash",
        }
}

pub(crate) fn task_candidate(p: &Value) -> bool {
    use za_protocol::approval_reason as reason;
    if p["name"] == crate::operator::tool::NAME {
        return p["node_task_eligible"] == true
            && p["task_eligible"] == false
            && p["connection"].is_string()
            && p.get("impact").is_none()
            && p.get("irreversible").is_none()
            && p["reasons"].as_array().is_some_and(|rs| {
                !rs.is_empty()
                    && rs
                        .iter()
                        .all(|r| r == reason::MODE || r == reason::IRREVERSIBLE)
            });
    }
    p["name"].is_string()
        && p.get("impact").is_none()
        && p.get("connection").is_none()
        && p["reasons"].as_array().is_some_and(|reasons| {
            !reasons.is_empty()
                && reasons.iter().all(|r| {
                    r == reason::MODE
                        || r == reason::OUTSIDE_PROJECT
                        || r == reason::GRANT
                        || r == reason::IRREVERSIBLE
                })
        })
        && (p.get("irreversible").is_none() || p["irreversible"] == json!(["unparsed"]))
        && match p.get("task_eligible") {
            Some(flag) => flag == true,
            // A pending prompt from a pre-upgrade journal still requires
            // explicit approval of the displayed operation.
            None => {
                local_auto_candidate(p)
                    || matches!(
                        p["name"].as_str(),
                        Some("request_grant" | "read" | "edit" | "multi_edit" | "write" | "bash")
                    )
            }
        }
}

// A resume from another controller must honor a restriction made in the UI,
// even if the last snapshot still contains the previous, broader access.
fn lowers_task_access(snap: &Value, mode: RunMode) -> bool {
    matches!(
        (snap["setup"]["run_mode"].as_str(), mode),
        (
            Some("unattended"),
            RunMode::Auto | RunMode::AcceptEdits | RunMode::Ask
        ) | (Some("auto"), RunMode::AcceptEdits | RunMode::Ask)
            | (Some("accept-edits"), RunMode::Ask)
    )
}

async fn task_mode_decision(
    store: &ProjectStore,
    run: RunId,
    snap: &Value,
) -> Result<Option<(RunMode, String)>, RunError> {
    let action = auto_action(run);
    let Some(row) = store.last_audit(&action).await? else {
        return Ok(None);
    };
    if row.action != action
        || row.actor != AUDIT_ACTOR_USER
        || !row.payload["step"].is_u64()
        || row.payload["step"] != snap["step"]
    {
        return Ok(None);
    }
    let mode = match row.payload.get("mode") {
        None => Some(RunMode::Auto), // legacy Auto approvals
        Some(value) => serde_json::from_value::<RunMode>(value.clone()).ok(),
    };
    Ok(mode
        .filter(|m| m.is_task_mode())
        .zip(row.payload["trust"].as_str().map(str::to_owned)))
}

// An approval can interrupt a step before its new mode gets a snapshot.
// Present and validate the same choices that resume will actually honor.
pub(crate) async fn auto_scope(
    store: &ProjectStore,
    run: RunId,
    snap: &Value,
) -> Result<Option<(RunMode, String)>, RunError> {
    let Some((saved, trust)) = task_mode_scope(store, snap).await? else {
        return Ok(None);
    };
    let mode = match task_mode_decision(store, run, snap).await? {
        Some((_, proof)) if proof != trust => return Ok(None),
        Some((mode, _)) => mode,
        None => saved,
    };
    Ok((mode != RunMode::Unattended).then_some((mode, trust)))
}

async fn task_mode_scope(
    store: &ProjectStore,
    snap: &Value,
) -> Result<Option<(RunMode, String)>, RunError> {
    if snap["trusted"] != true || snap["setup"]["role"] != "top" {
        return Ok(None);
    }
    let Some(mode) = serde_json::from_value::<RunMode>(snap["setup"]["run_mode"].clone())
        .ok()
        .filter(|m| m.is_task_mode())
    else {
        return Ok(None);
    };
    Ok(store
        .last_audit("trust.")
        .await?
        .filter(|row| row.action == audit_action::TRUST_GRANTED)
        .map(|row| (mode, row.hash)))
}

/// Called in drive's select loop, while the graph itself is not being polled.
/// The same-step audit record covers a pause before the next snapshot.
pub(crate) async fn switch_task_mode(
    ctl: &za_agent::RunControl,
    project: &Path,
    from: RunMode,
    to: RunMode,
) -> Result<Option<u64>, RunError> {
    if !to.is_task_mode() || ctl.task_mode() != Some(from) || from == to {
        return Ok(None);
    }
    let store = ctl.store();
    let run = ctl.run_id();
    let Some((_, snap)) = store.latest_snapshot(run).await? else {
        return Ok(None);
    };
    let Some((_, trust)) = task_mode_scope(store, &snap).await? else {
        return Ok(None);
    };
    if !snap["step"].is_u64() || !trust_check(store, project).await?.trusted {
        return Ok(None);
    }
    let choice = crate::interactive::mode_choice(project, to, &trust);
    let row = store.append_audit_pair(AuditNew {
        actor: AUDIT_ACTOR_USER.to_owned(),
        action: auto_action(run),
        target: run.to_string(),
        payload: json!({"step":snap["step"],"trust":trust,"mode":to,"from":from,"source":"live"}),
    }, choice).await?;
    Ok(ctl.apply_task_mode(to).then_some(row.seq))
}

pub(crate) async fn answer_once(
    home: &Path,
    project: &Path,
    interrupt: &str,
    answer: Answer,
    interactive: bool,
) -> Result<ExitCode, RunError> {
    let project = canonical_project(project)?;
    let store = open_existing(home, &project).await?;
    let Some(row) = store.interrupt(interrupt).await? else {
        return Err(RunError::UnknownInterrupt(interrupt.to_owned()));
    };
    let snapshot = store.latest_snapshot(row.run).await?;
    let recall = snapshot
        .as_ref()
        .map(|(_, snap)| {
            let scope = snap.pointer("/memory/recall_scope").and_then(Value::as_str);
            MemoryMode::from_scope(scope).flag()
        })
        .unwrap_or_default();
    let wrong = |hint| RunError::WrongAnswer {
        id: interrupt.to_owned(),
        kind: row.kind.clone(),
        hint,
    };
    let approval = InterruptKind::Approval.as_str();
    let trust = InterruptKind::Trust.as_str();
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    let answer = match answer {
        Answer::Text(t) => Answer::Text(mask.mask(&t).into_owned()),
        Answer::Deny(Some(t)) => Answer::Deny(Some(mask.mask(&t).into_owned())),
        _ => answer,
    };
    let response = match (&answer, row.kind.as_str()) {
        (Answer::Text(t), k) if k == InterruptKind::Input.as_str() => {
            if let Some(p) = row.payload.as_ref().filter(|p| p["task_choice"] == true) {
                let count = p["options"].as_array().map_or(0, Vec::len);
                if !za_agent::valid_task_reply(t, count) {
                    return Err(wrong("укажите номер или описание задачи через --text"));
                }
            }
            Some(json!({"answer": t}))
        }
        (
            Answer::FileRule {
                source,
                run,
                target,
            },
            k,
        ) if k == approval && interactive => {
            let valid = |payload: Option<&Value>| {
                payload.is_some_and(|p| {
                    p["name"] == "edit"
                        && p["file_target"] == *target
                        && p["read_basis"].is_string()
                        && p["reasons"] == json!([za_protocol::approval_reason::MODE])
                })
            };
            if row.run != *run || !valid(row.payload.as_ref()) {
                return Err(wrong("правило не относится к этой правке"));
            }
            if *source != row.id {
                let first = store.interrupt(source).await?;
                if !first.is_some_and(|r| {
                    r.run == row.run
                        && r.kind == approval
                        && valid(r.payload.as_ref())
                        && r.response
                            .is_some_and(|v| v["approved"] == true && v["file_rule"] == *source)
                }) {
                    return Err(wrong("нет подтверждения правила для этого файла"));
                }
            }
            let audit = decision_audit(&row, &answer, &project, None)?;
            let response = json!({"approved":true,"note":"","file_rule":source});
            let applied = store.resolve_with_audit(interrupt, response, audit).await?;
            return Ok(answered(
                applied,
                interrupt,
                &project,
                row.run,
                recall,
                interactive,
            ));
        }
        (
            Answer::Auto {
                run,
                trust,
                unattended,
                remember,
            },
            k,
        ) if k == approval && interactive => {
            let Some((_, snap)) = snapshot.as_ref() else {
                return Err(wrong("нет снимка задачи для режима auto"));
            };
            if *run != row.run
                || row.status != INTERRUPT_OPEN
                || !row.payload.as_ref().is_some_and(|p| {
                    if *unattended {
                        !remember && task_candidate(p)
                    } else {
                        local_auto_candidate(p)
                    }
                })
                || !auto_scope(&store, *run, snap)
                    .await?
                    .is_some_and(|(mode, proof)| {
                        &proof == trust && (*unattended || mode != RunMode::Auto)
                    })
                || !trust_check(&store, &project).await?.trusted
            {
                return Err(wrong(
                    "для auto требуется обычное действие в доверенном проекте",
                ));
            }
            let mut audit = decision_audit(&row, &answer, &project, None)?;
            let mode = if *unattended {
                RunMode::Unattended
            } else {
                RunMode::Auto
            };
            audit[0].payload["mode"] = json!(mode);
            audit[0].payload["remember"] = json!(remember);
            audit.push(AuditNew {
                actor: AUDIT_ACTOR_USER.to_owned(),
                action: auto_action(*run),
                target: row.id.clone(),
                payload: json!({"step":snap["step"],"trust":trust,"mode":mode}),
            });
            if *remember {
                audit.push(AuditNew {
                    actor: AUDIT_ACTOR_USER.to_owned(),
                    action: audit_action::TERMINAL_MODE.to_owned(),
                    target: display_path(&project),
                    payload: json!({"mode": RunMode::Auto}),
                });
            }
            let response = json!({"approved":true,"note":"","mode":mode});
            let applied = store.resolve_with_audit(interrupt, response, audit).await?;
            return Ok(answered(
                applied,
                interrupt,
                &project,
                row.run,
                recall,
                interactive,
            ));
        }
        (Answer::Approve | Answer::Deny(_), k) if k == approval || k == trust => {
            let mut set = None;
            if k == trust && answer == Answer::Approve && row.status == INTERRUPT_OPEN {
                let now = current_set(&project).await?;
                if !shown_trust_matches(row.payload.as_ref(), &now) {
                    return reask_trust(&store, &row, &project, now, interactive).await;
                }
                set = Some(now);
            }
            let audit = decision_audit(&row, &answer, &project, set.as_ref())?;
            let response = match &answer {
                Answer::Approve if k == trust => json!({"trusted": true}),
                Answer::Approve => json!({"approved": true, "note": ""}),
                a if k == trust => json!({"trusted": false, "note": deny_note(a)}),
                a => json!({"approved": false, "note": deny_note(a)}),
            };
            let applied = store.resolve_with_audit(interrupt, response, audit).await?;
            return Ok(answered(
                applied,
                interrupt,
                &project,
                row.run,
                recall,
                interactive,
            ));
        }
        (Answer::Done | Answer::NotDone, k) if k == InterruptKind::UnknownOutcome.as_str() => None,
        (_, k) if k == InterruptKind::Input.as_str() => return Err(wrong("ответ — --text")),
        (_, k) if k == approval || k == trust => {
            return Err(wrong("ответ — --approve или --deny"));
        }
        (_, k) if k == InterruptKind::UnknownOutcome.as_str() => {
            return Err(wrong("ответ — --done или --not-done"));
        }
        _ => return Err(wrong("из CLI не решается")),
    };
    let applied = match response {
        Some(v) => store.resolve_interrupt(interrupt, v).await?,
        None => {
            let d = if answer == Answer::Done {
                UnknownDecision::Done
            } else {
                UnknownDecision::NotDone
            };
            let was_open = row.status == INTERRUPT_OPEN;
            let recorded = resolve_unknown(&store, interrupt, d).await?;
            if recorded != d {
                // Действует уже записанное решение (квитанция эффекта или прежний ответ).
                eprintln!(
                    "bfg: прерывание {interrupt} уже решено: действует решение {}, ответ не изменён",
                    decision_flag(recorded)
                );
                return Ok(ExitCode::from(EXIT_ERROR));
            }
            was_open
        }
    };
    Ok(answered(
        applied,
        interrupt,
        &project,
        row.run,
        recall,
        interactive,
    ))
}

/// Итог `answer`: подсказка продолжения или «уже решено» (код 1).
fn answered(
    applied: bool,
    interrupt: &str,
    project: &Path,
    run: RunId,
    recall: &str,
    interactive: bool,
) -> ExitCode {
    if !applied {
        eprintln!("bfg: прерывание {interrupt} уже решено, ответ не изменён");
        return ExitCode::from(EXIT_ERROR);
    }
    if !interactive {
        eprintln!(
            "bfg: ответ записан; продолжить: bfg run --project {} --resume {}{}",
            quoted(project),
            run,
            recall
        );
    }
    ExitCode::from(EXIT_DONE)
}

/// Записи аудита решения пользователя (D91): `approval.resolved` с id прерывания и
/// заметкой к отказу, а при доверии (`set` — набор, пересчитанный в момент ответа и
/// совпавший с показанным, D83) ещё `trust.granted` с путём проекта и набором.
fn decision_audit(
    row: &InterruptRow,
    answer: &Answer,
    project: &Path,
    set: Option<&TrustSet>,
) -> Result<Vec<AuditNew>, RunError> {
    let approved = matches!(
        answer,
        Answer::Approve | Answer::FileRule { .. } | Answer::Auto { .. }
    );
    let mut audit = vec![AuditNew {
        actor: AUDIT_ACTOR_USER.to_owned(),
        action: audit_action::APPROVAL_RESOLVED.to_owned(),
        target: row.id.clone(),
        payload: json!({
            "run": row.run.to_string(),
            "kind": row.kind,
            "approved": approved,
            "note": deny_note(answer),
        }),
    }];
    if let Answer::FileRule { source, .. } = answer {
        audit[0].payload["file_rule"] = json!(source);
        if *source != row.id {
            audit[0].actor = AUDIT_ACTOR_RUNTIME.to_owned();
        }
    }
    if let Some(set) = set {
        let payload = serde_json::to_value(set)
            .map_err(|e| StoreError::Serde(format!("набор доверенных файлов: {e}")))?;
        audit.push(AuditNew {
            actor: AUDIT_ACTOR_USER.to_owned(),
            action: audit_action::TRUST_GRANTED.to_owned(),
            target: display_path(project),
            payload,
        });
    }
    Ok(audit)
}

/// Заметка к отказу; у одобрения — пустая.
fn deny_note(answer: &Answer) -> String {
    match answer {
        Answer::Deny(Some(n)) => n.clone(),
        _ => String::new(),
    }
}

/// Совпадает ли набор `set` с показанным в payload прерывания доверия (ревью задачи 4,
/// m2): по `set_hash`, а без него — по `files`. Payload без того и другого — не
/// совпадает: доверие даётся только тому, что показано.
fn shown_trust_matches(payload: Option<&Value>, set: &TrustSet) -> bool {
    let Some(p) = payload else { return false };
    if let Some(h) = p.get(TRUST_SET_HASH).and_then(Value::as_str) {
        return h == set.hash();
    }
    p.get("files")
        .and_then(|f| serde_json::from_value::<BTreeMap<String, String>>(f.clone()).ok())
        .is_some_and(|f| f == set.files)
}

/// Набор изменился после вопроса: новое прерывание доверия с текущим набором, старое
/// закрывается ответом `{"superseded_by": <новый id>}` от рантайма (доверие не
/// записывается). id нового — `<база>-set<16 hex хэша набора>`: повтор после сбоя
/// откроет то же прерывание. Код 3, подсказка ответить на новое.
async fn reask_trust(
    store: &ProjectStore,
    row: &InterruptRow,
    project: &Path,
    set: TrustSet,
    interactive: bool,
) -> Result<ExitCode, RunError> {
    let hash = set.hash();
    let base = row.id.split(TRUST_REASK_MARK).next().unwrap_or(&row.id);
    let new_id = format!("{base}{TRUST_REASK_MARK}{}", &hash[..16]);
    let payload = json!({
        "project": display_path(project),
        "files": set.files,
        TRUST_SET_HASH: hash,
    });
    store
        .open_interrupt(&new_id, row.run, InterruptKind::Trust.as_str(), payload)
        .await?;
    let closed = store
        .resolve_interrupt_as(&row.id, json!({"superseded_by": new_id}), Actor::Runtime)
        .await?;
    if !closed {
        eprintln!("bfg: прерывание {} уже решено, ответ не изменён", row.id);
        return Ok(ExitCode::from(EXIT_ERROR));
    }
    eprintln!("bfg: доверенные файлы проекта изменились после вопроса, доверие не записано");
    if !interactive {
        eprintln!(
            "bfg: ответьте: bfg answer --project {} --interrupt {new_id} --approve|--deny",
            quoted(project)
        );
    }
    Ok(ExitCode::from(EXIT_NEEDS_DECISION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_hint_distinguishes_assignments_and_supports_old_receipts() {
        let receipt = |code: &str| {
            let failure = json!({"error":{"class":"privacy_blocked","message":code}});
            json!({"result":{"message":format!("model_error:{failure}")}})
        };
        let assignment = receipt("privacy/assignment");
        assert!(
            privacy_category(&assignment, true)
                .unwrap()
                .contains("присваивание")
        );
        assert!(
            privacy_category(&assignment, false)
                .unwrap()
                .contains("assignment")
        );
        assert!(privacy_category(&receipt("privacy/credential"), true).is_some());
        assert_eq!(privacy_category(&receipt("privacy/unknown"), false), None);
    }

    #[test]
    fn auto_offer_is_limited_to_routine_project_actions() {
        let legacy = json!({"name":"bash","reasons":["mode"]});
        assert!(local_auto_candidate(&legacy));
        for value in [
            json!({"name":"operator_task","reasons":["mode"],"auto_eligible":true}),
            json!({"name":"bash","reasons":["mode","rule"]}),
            json!({"name":"bash","reasons":["mode"],"impact":{}}),
            json!({"name":"bash","reasons":["mode"],"auto_eligible":false}),
            json!({"name":"request_grant","reasons":["mode"],"grant":{}}),
            json!({"name":"edit","reasons":["outside_project"],"auto_eligible":true}),
        ] {
            assert!(!local_auto_candidate(&value));
        }
    }

    #[test]
    fn block_message_only_reports_a_matching_final_turn() {
        let turn = json!({"turn":39,"calls":1,"rejected":1,"rejected_tool":"operator_task"});
        let mut cause = json!({"turn":39,"action":"block","detector":"stall"});
        let msg = |ru, cause: &Value| {
            crate::ui::dialog::with_language(ru, || block_message(Some(&turn), Some(cause)))
        };
        assert!(msg(true, &cause).contains("не дошёл до узла"));
        assert!(msg(false, &cause).contains("never reached the node"));
        cause["turn"] = json!(38);
        assert!(!msg(false, &cause).contains("node"));
        cause["turn"] = json!(39);
        cause["action"] = json!("nudge");
        assert!(!msg(false, &cause).contains("node"));
        cause["action"] = json!("block");
        cause["detector"] = json!("repeat");
        assert!(msg(false, &cause).contains("same tool call"));
        cause["detector"] = json!("cycle");
        assert!(msg(true, &cause).contains("одни и те же действия"));
    }

    fn revealed(scope: &str) -> Revealed {
        Revealed {
            name: "demo-key".into(),
            scope: scope.into(),
            item: "01M8SYNTHVAULT000000000001".into(),
            cached: false,
            solution_skipped: None,
            short: false,
        }
    }

    /// I2 ревью задачи 5: run не стартует, только если ключ из Vault решения раскрыт при
    /// доверии, которого теперь нет.
    #[test]
    fn trust_lost_only_for_solution_key() {
        let solution = [revealed(SCOPE_SOLUTION)];
        let knowledge = [revealed("knowledge")];
        assert!(trust_lost(true, false, &solution));
        assert!(!trust_lost(true, true, &solution));
        assert!(!trust_lost(false, false, &solution));
        assert!(!trust_lost(false, true, &solution));
        assert!(!trust_lost(true, false, &knowledge));
        assert!(!trust_lost(true, false, &[]));
    }

    /// M11 ревью задачи 5: строка отмены ожидания называет id, показанный первой строкой.
    #[test]
    fn not_started_names_shown_run() {
        let run = RunId::new();
        assert_eq!(not_started(run, false), format!("run {run} не создан"));
        assert_eq!(not_started(run, true), format!("run {run} не продолжен"));
    }

    #[test]
    fn memory_review_holds_only_a_replaceable_draft() {
        let mut p = Printer::default();
        p.begin_turn(&json!({"turn":1}));
        assert!(!p.hold_answer());
        p.begin_turn(&json!({"turn":2,"memory_review":true}));
        assert!(p.hold_answer());
        p.begin_turn(&json!({"turn":3}));
        assert!(!p.hold_answer());
        p.begin_turn(&json!({"turn":4,"goal":true}));
        p.begin_turn(&json!({"turn":5,"memory_review":true}));
        p.begin_turn(&json!({"turn":6}));
        assert!(p.hold_answer());
    }

    /// D106, Ruling I1 ревью задачи 5: строка Rule of Two — одна на run, по отметке
    /// `rule_of_two` вызова (`tool.started`), а не по `exposure.changed`; два вызова при
    /// трёх свойствах — одна строка; resume run с записью — без строки.
    #[test]
    fn rule_of_two_line_once_per_run() {
        let mut p = Printer::default();
        assert!(p.rule_of_two.pending());
        let marked = |id: &str| json!({"call_id": id, "rule_of_two": true});
        assert!(!p.rule_of_two.on_event(
            &EventKind::ExposureChanged,
            &json!({"untrusted": true, "private": true, "external": true,
                "calls": ["w1"], "rule_of_two": ["w1"]})
        ));
        assert!(
            p.rule_of_two
                .on_event(&EventKind::ToolStarted, &marked("w1"))
        );
        assert!(
            !p.rule_of_two
                .on_event(&EventKind::ToolStarted, &marked("w2"))
        );
        assert!(!p.rule_of_two.pending());
        let mut resumed = RuleOfTwoNotice::new(true);
        assert!(!resumed.on_event(&EventKind::ToolStarted, &marked("w3")));
        assert!(RULE_OF_TWO_LINE.contains("SEC-052"));
    }

    /// m7 ревью задачи 13: пустой каталог — без capability `skills` и `activate_skill`.
    #[test]
    fn empty_catalog_has_no_skills_capability() {
        assert!(skills_capability_of(&Arc::new(za_skills::Catalog::default())).is_none());
        let full = za_skills::discover(&za_skills::DiscoverInput {
            bundled: za_skills::bundled(),
            ..za_skills::DiscoverInput::default()
        });
        let cap = skills_capability_of(&Arc::new(full)).expect("capability у поставки");
        assert_eq!(cap.tools.len(), 1);
        assert_eq!(
            cap.tools[0].spec().schema.name,
            za_agent::ACTIVATE_SKILL_TOOL
        );
    }

    /// Имена инструментов замороженного префикса из снимка (resume, задача 14).
    #[test]
    fn frozen_tool_names() {
        let snap = json!({"frozen": {"tools": [{"name": "read"}, {"name": "web_fetch"}]}});
        let names = frozen_tools(&snap);
        assert!(names.contains("web_fetch") && names.contains("read"));
        assert!(frozen_tools(&json!({})).is_empty());
    }

    /// m4 ревью задачи 14: resume с `--model` сверяет тир run (из снимка) с окном новой
    /// модели; без `--model` и у small — без предупреждения.
    #[test]
    fn resume_model_window_warning() {
        let snap = json!({"setup": {"tier": "standard", "n_ctx": 32768}});
        for (ru, prefix, unknown) in [
            (true, "тир standard выбран на окне 16384", "неизвестно"),
            (
                false,
                "tier standard selected for a context window of 16384",
                "unknown",
            ),
        ] {
            crate::ui::dialog::with_language(ru, || {
                let w = resume_window_warning(&snap, true, Some(16_384)).unwrap();
                assert!(w.contains(prefix), "{w}");
                assert!(
                    resume_window_warning(&snap, true, None)
                        .unwrap()
                        .contains(unknown)
                );
            });
        }
        assert!(resume_window_warning(&snap, false, Some(16_384)).is_none());
        assert!(resume_window_warning(&snap, true, Some(32_768)).is_none());
        let small = json!({"setup": {"tier": "small"}});
        assert!(resume_window_warning(&small, true, Some(8192)).is_none());
        assert!(resume_window_warning(&json!({}), true, Some(8192)).is_none());
    }

    /// m2 ревью задачи 14: путь бинарника не определён — у `read` извлекателя нет, а
    /// `web_fetch` остаётся с `Unavailable` (честный отказ на HTML и PDF), `web_search` тоже.
    #[test]
    fn extractors_without_exe_keep_web_tools() {
        let (native, web) = extractors(
            Err(std::io::Error::other("no path")),
            Path::new("."),
            RunId::new(),
        );
        assert!(native.is_none());
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let r = rt.block_on(web.html(za_core::extract::HtmlRequest {
            html: "<p>x</p>".into(),
            base_url: "https://a.test/".into(),
        }));
        assert_eq!(r.unwrap_err(), za_core::extract::ExtractError::Unavailable);
        let cfg =
            crate::config::parse_config("[web.search]\nurl = \"http://127.0.0.1:8888\"\n").unwrap();
        let gw = Arc::new(za_web::WebGateway::new(crate::web::web_config(&cfg.web)).unwrap());
        let names: Vec<String> = crate::web::web_tools(&gw, web, &cfg.web)
            .iter()
            .map(|t| t.spec().schema.name.clone())
            .collect();
        assert_eq!(names, ["web_fetch", "web_search"]);
        let (native, _) = extractors(Ok(PathBuf::from("bfg")), Path::new("."), RunId::new());
        assert!(native.is_some());
    }

    /// Minor 4 финального ревью скиллов: `activate_skill` префикса при выключенных скиллах
    /// снимается с исполнения с текстом причины; при включённых или без него в префиксе —
    /// нет.
    #[test]
    fn withdrawn_activate_skill_of_frozen_prefix() {
        let frozen: BTreeSet<String> = ["read", "activate_skill"].map(str::to_owned).into();
        assert_eq!(
            withdrawn_skills(&frozen, None),
            Some((
                "activate_skill".to_owned(),
                "activate_skill: skills are disabled by configuration since this run started"
                    .to_owned()
            ))
        );
        let cat = Arc::new(za_skills::Catalog::default());
        assert_eq!(withdrawn_skills(&frozen, Some(&cat)), None);
        let without: BTreeSet<String> = ["read"].map(str::to_owned).into();
        assert_eq!(withdrawn_skills(&without, None), None);
    }

    /// Ruling «Задача 15», находка 1: веб-инструменты префикса, которых нет в реестре resume,
    /// снимаются с исполнения с текстом причины; строка stderr называет, кто выключил.
    #[test]
    fn withdrawn_web_tools_of_frozen_prefix() {
        let frozen: BTreeSet<String> = ["read", "web_fetch", "web_search"]
            .map(str::to_owned)
            .into();
        let off = withdrawn_web(&frozen, &[], Some(crate::web::DISABLED_BY_PROJECT));
        assert_eq!(
            off,
            [
                (
                    "web_fetch".to_owned(),
                    "web_fetch: web tools are disabled by configuration since this run started"
                        .to_owned()
                ),
                (
                    "web_search".to_owned(),
                    "web_search: web tools are disabled by configuration since this run started"
                        .to_owned()
                ),
            ]
        );
        let line = withdrawn_line(&off, Some(crate::web::DISABLED_BY_PROJECT)).unwrap();
        assert!(line.contains(PROJECT_CONFIG), "{line}");
        assert!(line.ends_with("вызовы web_fetch, web_search этого run не исполняются"));
        // Веб включён, поиска нет: снят только `web_search`.
        let only: BTreeSet<String> = ["web_search"].map(str::to_owned).into();
        let search = withdrawn_web(&only, &[], None);
        assert_eq!(search.len(), 1);
        assert_eq!(
            search[0].1,
            "web_search: web search is not configured since this run started"
        );
        // Префикс без веба — ничего не снято, строки нет.
        let none: BTreeSet<String> = ["read"].map(str::to_owned).into();
        assert!(withdrawn_web(&none, &[], Some("config")).is_empty());
        assert!(withdrawn_line(&[], Some("config")).is_none());
    }

    #[test]
    fn crash_parses() {
        assert_eq!(
            parse_run_crash("after-delta:2"),
            Ok(RunCrash::AfterDelta(2))
        );
        assert!(parse_run_crash("after-delta:0").is_err());
        assert!(parse_run_crash("after-delta").is_err());
        assert!(parse_run_crash("intent:1").is_err());
        assert_eq!(parse_run_crash("in-tool:3"), Ok(RunCrash::InTool(3)));
        assert!(parse_run_crash("in-tool:0").is_err());
        assert_eq!(
            parse_run_crash("after-boundary:2"),
            Ok(RunCrash::AfterBoundary(2))
        );
        assert!(parse_run_crash("after-boundary:0").is_err());
    }

    #[test]
    fn budget_flags_override_base() {
        let base = Budget {
            steps: Some(10),
            usd: Some(1.5),
            ..Budget::default()
        };
        let flags = |f: BudgetFlags| run_budget(&base, &f);
        let b = flags(BudgetFlags {
            steps: Some(3),
            ..BudgetFlags::default()
        });
        assert_eq!(b.steps, Some(3));
        assert_eq!(b.usd, Some(1.5));
        assert_eq!(b.tokens, None);
        let b = flags(BudgetFlags {
            tokens: Some(500),
            ..BudgetFlags::default()
        });
        assert_eq!((b.steps, b.tokens), (Some(10), Some(500)));
        let b = flags(BudgetFlags {
            usd: Some(4.0),
            gpu_ms: Some(7),
            duration_secs: Some(600),
            ..BudgetFlags::default()
        });
        assert_eq!(b.usd, Some(4.0));
        assert_eq!((b.gpu_ms, b.duration_ms), (Some(7), Some(600_000)));
        assert_eq!(b.steps, Some(10));
        assert!(!BudgetFlags::default().any());
    }

    #[test]
    fn budget_hint_names_flag_of_kind() {
        assert_eq!(budget_flag(BudgetKind::Duration), "--max-duration СЕК");
        assert_eq!(budget_flag(BudgetKind::Usd), "--max-usd USD");
        assert_eq!(budget_flag(BudgetKind::GpuMs), "--max-gpu-ms МС");
        assert_eq!(budget_flag(BudgetKind::Steps), "--max-steps N");
        assert_eq!(budget_flag(BudgetKind::Tokens), "--max-tokens N");
    }

    #[test]
    fn usd_flag_is_finite_and_non_negative() {
        assert_eq!(parse_usd("2.5"), Ok(2.5));
        assert_eq!(parse_usd("0"), Ok(0.0));
        for bad in ["nan", "inf", "-1", "x"] {
            assert!(parse_usd(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn display_path_strips_verbatim_prefix() {
        assert_eq!(
            display_path(Path::new(r"\\?\H:\Проект\a b")),
            r"H:\Проект\a b"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\srv\share\x")),
            r"\\srv\share\x"
        );
        assert_eq!(display_path(Path::new(r"\\srv\share")), r"\\srv\share");
        assert_eq!(display_path(Path::new("/home/u/p")), "/home/u/p");
    }

    #[test]
    fn date_is_iso() {
        let d = today_utc();
        assert_eq!(d.len(), 10, "{d}");
        assert_eq!(&d[4..5], "-");
        assert_eq!(&d[7..8], "-");
    }

    #[test]
    fn shell_has_no_path() {
        let s = shell_name();
        assert!(!s.contains('/') && !s.contains('\\'), "{s}");
        assert!(!s.is_empty());
    }

    #[test]
    fn decision_reasons_are_code_3() {
        assert!(needs_answer(pause_reason::NEEDS_INPUT));
        assert!(needs_answer(pause_reason::NEEDS_APPROVAL));
        assert!(needs_answer(pause_reason::NEEDS_DECISION));
        assert!(!needs_answer(pause_reason::PROVIDER));
        assert!(!needs_answer(pause_reason::COMMAND));
    }
}
