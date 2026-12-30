//! `bfg doctor`: проверка окружения (OPS-014).
//!
//! Проверяет встроенную SQLite (ARC-031), доступность llama.cpp (`LLAMA_URL`, R0),
//! GPU (`nvidia-smi`, D6) и состояние каждой модели из `config.toml` после первого
//! зонда, показывает версию компилятора. Внешние системы необязательны: их
//! недоступность — предупреждение, не отказ (нет GPU, модель `inactive` или
//! `unreachable` — `Warn`). Старая SQLite, ошибка конфигурации, недоступный
//! порт интерфейса и ошибка записи профиля приводят к отказу. Строка
//! `secrets` называет источник секретов (R1-M D143, D152): «Vault памяти (решение, затем
//! личный)» или «Vault недоступен: <причина>»; без `[memory]` ключей моделей нет (в сборке
//! с `test-hooks` без `[memory]` — переменные `ZA_SECRET_*`). Ключи `doctor` не раскрывает:
//! модели с `key_ref` — `inactive` с причиной. Строки `git` и `shell` (R1-C1 D96): `git` в `PATH` и
//! его версия (без git чекпоинты — копиями файлов, D89), оболочка инструмента `bash`
//! (D85); их нет — `Warn`.
//!
//! R1-C2 (D122, задача 14): строки `web` (`[web]` включён ли и его пределы), `search`
//! (поставщик поиска: не настроен, или пробный запрос к своему экземпляру SearXNG через
//! `WebGateway::get_provider` с подсказками на 403 и 429), `extract` (проба подпроцесса
//! `bfg extract html`), `skills` (число скиллов по источникам вне проекта, пропуски и
//! корни, не прочитанные пределом `[skills] max_entries`) и `window` (тир standard или full
//! на окне меньше 32k, D169). Всё это — `Warn`, не `Fail`: run без них работает.
//!
//! R1-M (D136, D152): строка `memory` — сервер ZeroAIMemory из `[memory] url`: версия, коммит,
//! уровень (L0–L2 по флагам `/api/v1/health`), число флагов, токен `ZA_MEMORY_TOKEN` (принят
//! или нет), личный Vault, выключенные типы подсказок; не проверенные Vault и подсказки —
//! `Warn` «не проверено: <причина>»; адрес `http` на хост вне локальной сети — `Warn` «токен
//! идёт открытым текстом» (и при L0). Нет `[memory]` — `Warn` «память не настроена»;
//! сервер недоступен — `Warn`: агент работает без памяти (L0). Токен — параметром, команда
//! читает переменную один раз.
//!
//! R1-M (D157, Minor 4 повторного ревью fix-1 задачи 1): защищённое место (`ZA_HOME`,
//! `~/.zeroaimemory/`) внутри каталога запуска `doctor` — строка stderr, как у `run`
//! ([`sealed_in_cwd_lines`]): у `doctor` нет проекта, им считается текущий каталог.

use std::path::Path;

mod local;
use crate::interactive::{copy, message};

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use za_core::extract::{Extractor, HtmlRequest};
use za_core::paths::Roots;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_llm::EndpointView;
use za_memory::{
    Level, MemoryConfig, MemoryStatus, SolutionState, Token, TokenState, VaultState, ZamClient,
};
use za_protocol::Tier;
use za_res::{GPU_QUERY_TIMEOUT, GpuStatus, MonitorConfig, ResourcesConfig, query_nvidia_smi};
use za_secrets::MaskCell;

use crate::config::{AgentConfig, AppConfigError, LLAMA_URL_ENDPOINT, load_config};
use crate::home::{sealed_in_project, sealed_in_project_line, with_user_home};
use crate::memory::{KeyRing, KeySource};
use crate::models::{PROBE_WAIT, start_gateway, state_text};
use crate::secret::{StoreSecrets, VAULT_SOURCE};

/// Переменная окружения с адресом `llama-server`.
pub const LLAMA_URL_ENV: &str = "LLAMA_URL";
/// Версия компилятора, которым собран бинарник (см. `build.rs`).
const RUSTC_VERSION: &str = env!("ZA_RUSTC_VERSION");
/// Минимальная поддерживаемая версия Rust из манифеста.
const MSRV: &str = env!("CARGO_PKG_RUST_VERSION");

/// Итог одной проверки.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "detail", rename_all = "lowercase")]
pub enum Check {
    /// Всё в порядке.
    Ok(String),
    /// Работать можно, но с ограничениями.
    Warn(String),
    /// Работать нельзя.
    Fail(String),
}

impl Check {
    /// Короткая метка для вывода.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ok(_) => "ok",
            Self::Warn(_) => "warn",
            Self::Fail(_) => "FAIL",
        }
    }

    /// Пояснение.
    pub fn detail(&self) -> &str {
        match self {
            Self::Ok(d) | Self::Warn(d) | Self::Fail(d) => d,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct JournalReport {
    pub journal: Check,
    pub schema: Option<za_store::backup::SchemaPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair: Option<za_store::backup::Repair>,
}

/// Автономная проверка не требует конфигурации, Vault, сервера или модели.
pub async fn journal(home: Option<&Path>, project: &Path) -> JournalReport {
    journal_with_fix(home, project, false).await
}

/// Исправление касается только схемы журнала bfg. Проектные БД не открываются.
pub async fn journal_with_fix(home: Option<&Path>, project: &Path, fix: bool) -> JournalReport {
    let Some(home) = home else {
        return JournalReport {
            journal: Check::Warn(
                copy(
                    "cannot locate the bfg home directory",
                    "не определён каталог bfg",
                )
                .into(),
            ),
            schema: None,
            repair: None,
        };
    };
    let home = home.to_owned();
    let project = project.to_owned();
    let result = crate::interactive::localized_blocking(move || {
        if !project.is_dir() {
            return None;
        }
        let dir = crate::home::journal_dir(&home, &project).ok()?;
        let plan = za_store::backup::schema_plan(&dir).ok()?;
        Some(journal_report(&dir, plan, fix))
    })
    .await;
    result.ok().flatten().unwrap_or_else(|| JournalReport {
        journal: Check::Fail(
            copy("cannot read the journal schema. Check the project directory, permissions and database health", "не удалось прочитать схему журнала. Проверьте каталог проекта, права и состояние базы")
                .into(),
        ),
        schema: None,
        repair: None,
    })
}

fn journal_report(dir: &Path, mut plan: za_store::backup::SchemaPlan, fix: bool) -> JournalReport {
    let last = plan.supported;
    let mut repair = None;
    let journal = match plan.current {
        Some(0) if fix => {
            Check::Fail(copy("journal has no schema version. Automatic upgrades are disabled", "журнал без версии. Автоматическое обновление запрещено").into())
        }
        Some(v) if fix && plan.backup_required => match za_store::backup::upgrade(dir, v) {
            Ok(receipt) => {
                plan.current = Some(last);
                plan.pending.clear();
                plan.backup_required = false;
                repair = Some(receipt);
                Check::Ok(message!("schema upgraded to v{last}", "схема обновлена до v{last}"))
            }
            Err(za_store::StoreError::Locked | za_store::StoreError::Busy(_)) => {
                Check::Fail(copy("journal busy or version changed. Check again later", "журнал занят или версия изменилась. Повторите проверку позже").into())
            }
            Err(_) => Check::Fail(
                copy("could not verify the upgrade. Check the schema, journal files and available backup space", "обновление не подтверждено. Проверьте схему, файлы журнала и место для копии")
                    .into(),
            ),
        },
        None => Check::Ok(message!("journal has not been created yet. Supported schema v{last}", "журнал ещё не создан. Поддерживаемая схема v{last}"
        )),
        Some(v) if plan.next_schema_reports => Check::Fail(message!("schema v{v} is newer than supported v{last}. You can still use bfg progress and bfg cost. Upgrade bfg to write", "схема v{v} новее поддерживаемой v{last}. Доступны bfg progress и bfg cost. Для записи обновите bfg"
        )),
        Some(v) if v > last => Check::Fail(message!("schema v{v} is newer than supported v{last}. Upgrade bfg", "схема v{v} новее поддерживаемой v{last}. Обновите bfg"
        )),
        Some(v) if v == last => Check::Ok(message!("schema v{v} is current", "схема v{v} актуальна")),
        Some(v) => {
            let steps = plan
                .pending
                .iter()
                .map(|n| format!("v{n}"))
                .collect::<Vec<_>>()
                .join(", ");
            let backup = if plan.backup_required {
                copy(" bfg will create a backup before upgrading.", " Перед обновлением bfg создаст резервную копию.")
            } else {
                ""
            };
            Check::Warn(message!("schema v{v}. Pending on next write open: {steps}.{backup}", "схема v{v}. При открытии на запись ожидаются {steps}.{backup}"
            ))
        }
    };
    JournalReport {
        journal,
        schema: Some(plan),
        repair,
    }
}

/// Отчёт `doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    /// Встроенная SQLite; при `Ok` в пояснении — версия.
    pub sqlite: Check,
    /// Состояние схемы журнала в текущей папке.
    pub journal: Check,
    /// `llama-server` по `LLAMA_URL`.
    pub llama: Check,
    /// Временная привязка loopback как у `ui` и `daemon`.
    pub port: Check,
    /// Проверка реальных операций в каталоге профиля и журналов.
    pub permissions: Check,
    /// GPU по `nvidia-smi`; недоступен — `Warn`.
    pub gpu: Check,
    /// Источник секретов (D90, D143, D152): Vault памяти или почему его нет.
    pub secrets: Check,
    /// `git` в `PATH` и его версия (D89, D96); нет — `Warn`.
    pub git: Check,
    /// Оболочка инструмента `bash` (D85, D96); нет — `Warn`.
    pub shell: Check,
    /// `[web]` (D122): включён ли веб и его пределы.
    pub web: Check,
    /// Поставщик поиска (D111, D122): не настроен или итог пробного запроса.
    pub search: Check,
    /// Извлекатель в подпроцессе (D113, D127): проба `extract html`.
    pub extractor: Check,
    /// Скиллы вне проекта (D114, D122): по источникам, пропуски, пределы корней.
    pub skills: Check,
    /// Тир и окно моделей (D169).
    pub window: Check,
    /// Сервер памяти ZeroAIMemory (D136, D152): уровень, токен, Vault; не настроен или
    /// недоступен — `Warn`.
    pub memory: Check,
    /// Модели по id эндпоинта; `config` — ошибка или предупреждение конфигурации.
    pub models: Vec<(String, Check)>,
    /// Компилятор сборки и MSRV.
    pub rust: String,
}

impl DoctorReport {
    /// Проверки строками отчёта: имя и итог.
    fn rows(&self) -> [(&'static str, &Check); 15] {
        [
            ("sqlite", &self.sqlite),
            ("journal", &self.journal),
            ("port", &self.port),
            ("permissions", &self.permissions),
            ("llama", &self.llama),
            ("gpu", &self.gpu),
            ("secrets", &self.secrets),
            ("git", &self.git),
            ("shell", &self.shell),
            ("web", &self.web),
            ("search", &self.search),
            ("extract", &self.extractor),
            ("skills", &self.skills),
            ("window", &self.window),
            ("memory", &self.memory),
        ]
    }

    /// Есть ли отказ: `doctor` завершается с кодом 1.
    pub fn has_failure(&self) -> bool {
        self.rows()
            .into_iter()
            .map(|(_, c)| c)
            .chain(self.models.iter().map(|(_, c)| c))
            .any(|c| matches!(c, Check::Fail(_)))
    }

    /// Человекочитаемый вывод.
    pub fn render(&self) -> String {
        let mut out = String::from("bfg doctor\n");
        for (name, c) in self.rows() {
            out.push_str(&format!("  {name:<7} {:<5} {}\n", c.label(), c.detail()));
        }
        out.push_str(&format!("  {:<7} {:<5} {}\n", "rust", "", self.rust));
        if self.models.is_empty() {
            out.push_str(copy(
                "  models: none configured (use [models] in config.toml or LLAMA_URL)\n",
                "  модели: не настроены ([models] в config.toml или LLAMA_URL)\n",
            ));
        } else {
            out.push_str(copy("  models:\n", "  модели:\n"));
        }
        for (id, c) in &self.models {
            out.push_str(&format!("    {id:<16} {:<5} {}\n", c.label(), c.detail()));
        }
        out
    }
}

/// Собирает отчёт; `llama_url` — значение `LLAMA_URL`, `home` — `ZA_HOME` (`None` — не
/// определён: GPU и модели не проверяются, `Warn`), `memory_token` — значение
/// `ZA_MEMORY_TOKEN`. Проверки идут параллельно.
///
/// Если эндпоинт `local` создан из `LLAMA_URL` (нет раздела `[models]`), сервер
/// зондируется один раз — как модель, и строка `llama` повторяет её итог.
pub async fn run(
    llama_url: Option<&str>,
    home: Option<&Path>,
    memory_token: Option<Token>,
) -> DoctorReport {
    run_with_port(llama_url, home, memory_token, 0).await
}

/// Выбор порта соответствует `bfg ui --port`. Ноль означает автоматический выбор.
pub async fn run_with_port(
    llama_url: Option<&str>,
    home: Option<&Path>,
    memory_token: Option<Token>,
    port: u16,
) -> DoctorReport {
    let cfg = home.map(load_config);
    let covered = matches!(&cfg, Some(Ok(c)) if c.llama_url_fallback);
    let read: Option<AgentConfig> = cfg.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let llama = async {
        if covered {
            None
        } else {
            Some(check_llama(llama_url).await)
        }
    };
    // Маска строк моделей знает значение токена памяти (D160, M8 ревью задачи 5).
    let mask_token = memory_token.clone();
    // Статус памяти — один на строки `memory` и `secrets` (Vault — источник ключей, D152).
    let memory = async {
        match &read {
            Some(c) => {
                let st = memory_status_live(c.memory.as_ref(), memory_token.clone()).await;
                (
                    check_memory_status(c.memory.as_ref(), memory_token, &st),
                    check_secrets(c, st_vault(&st)),
                )
            }
            None => (no_config(), check_secrets(&AgentConfig::default(), None)),
        }
    };
    let (llama, (gpu, models, windows), git, (web, search), extractor, skills, (memory, secrets)) = tokio::join!(
        llama,
        check_home(home, cfg, mask_token.as_ref()),
        check_git(),
        check_web_search(read.as_ref()),
        check_extractor(home),
        check_skills(home, read.as_ref()),
        memory,
    );
    let window = check_window(read.as_ref().and_then(|c| c.context.tier), &windows);
    let llama = llama.unwrap_or_else(|| {
        let shown = llama_url.map(display_url).unwrap_or_default();
        match models.iter().find(|(id, _)| id == LLAMA_URL_ENDPOINT) {
            Some((_, Check::Ok(d))) => Check::Ok(message!(
                "{shown}: model {LLAMA_URL_ENDPOINT}, {d}",
                "{shown}: модель {LLAMA_URL_ENDPOINT}, {d}"
            )),
            Some((_, Check::Warn(d))) => Check::Warn(message!(
                "{shown}: model {LLAMA_URL_ENDPOINT}, {d}",
                "{shown}: модель {LLAMA_URL_ENDPOINT}, {d}"
            )),
            Some((_, Check::Fail(d))) => Check::Fail(message!(
                "{shown}: model {LLAMA_URL_ENDPOINT}, {d}",
                "{shown}: модель {LLAMA_URL_ENDPOINT}, {d}"
            )),
            None => Check::Warn(message!(
                "{shown}: model {LLAMA_URL_ENDPOINT} not checked",
                "{shown}: модель {LLAMA_URL_ENDPOINT} не проверена"
            )),
        }
    });
    DoctorReport {
        sqlite: check_sqlite(za_store::sqlite_library_version(), za_store::MIN_SQLITE),
        journal: journal(home, Path::new(".")).await.journal,
        port: local::port(port).await,
        permissions: local::permissions(home).await,
        llama,
        gpu,
        secrets,
        git,
        shell: check_shell(),
        web,
        search,
        extractor,
        skills,
        window,
        memory,
        models,
        rust: rust_version(),
    }
}

/// Строки stderr о защищённых местах внутри текущего каталога (R1-M D157, Minor 4
/// повторного ревью fix-1 задачи 1; [`crate::home::sealed_in_project`]): у `doctor` нет
/// проекта, им считается каталог запуска — тот, что обычно передают `run --project .`.
/// `za_home` — `ZA_HOME` (`None` — не определён: сверяется только `~/.zeroaimemory/`).
/// Каталог или домашний каталог, который не разрешается, — строк нет: отказ старта —
/// забота `run`.
pub async fn sealed_in_cwd_lines(za_home: Option<&Path>) -> Vec<String> {
    let Ok(cwd) = std::env::current_dir() else {
        return Vec::new();
    };
    let za = za_home.map(Path::to_path_buf);
    crate::interactive::localized_blocking(move || {
        let roots = match &za {
            Some(h) => Roots::canonical(&cwd, h),
            None => Roots::boundary(&cwd),
        };
        let Some(roots) = roots.ok().and_then(|r| with_user_home(r).ok()) else {
            return Vec::new();
        };
        sealed_in_project(&roots, za.is_some())
            .iter()
            .map(|p| sealed_in_project_line(p))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Строка `memory` с проверкой сервера (D136, D152): клиент по `[memory]`, обнаружение и
/// статус (токен, Vault, подсказки), затем [`check_memory`]. Решение проекта `doctor` не
/// проверяет: проекта у него нет (это делает `memory status`).
pub async fn check_memory_live(cfg: Option<&MemoryConfig>, token: Option<Token>) -> Check {
    let st = memory_status_live(cfg, token.clone()).await;
    check_memory_status(cfg, token, &st)
}

/// Статус сервера памяти для `doctor`: нет или выключен `[memory]` — `Skipped`; клиент не
/// собран — `NoClient` с причиной.
#[derive(Debug, Clone)]
pub enum LiveStatus {
    Skipped,
    NoClient(String),
    Checked(Box<MemoryStatus>),
}

/// Статус сервера памяти по `[memory]` (D136): обнаружение и проверки токена, Vault и
/// подсказок. Ключи не раскрываются.
pub async fn memory_status_live(cfg: Option<&MemoryConfig>, token: Option<Token>) -> LiveStatus {
    let Some(c) = cfg.filter(|c| c.enabled) else {
        return LiveStatus::Skipped;
    };
    match ZamClient::new(c, token) {
        Ok(client) => LiveStatus::Checked(Box::new(za_memory::status(&client, None).await)),
        Err(e) => LiveStatus::NoClient(e.to_string()),
    }
}

/// Строка `memory` по статусу [`memory_status_live`].
fn check_memory_status(cfg: Option<&MemoryConfig>, token: Option<Token>, st: &LiveStatus) -> Check {
    match st {
        LiveStatus::Skipped => check_memory(cfg, token, None),
        LiveStatus::Checked(st) => check_memory(cfg, token, Some(st)),
        LiveStatus::NoClient(e) => Check::Warn(message!(
            "{e}. Could not initialize the memory client. Running without memory (L0)",
            "{e}: клиент памяти не собран, работа без памяти (L0)"
        )),
    }
}

/// Личный Vault по статусу: `None` — сервер не проверялся.
fn st_vault(st: &LiveStatus) -> Option<VaultState> {
    match st {
        LiveStatus::Checked(st) => Some(st.vault.clone()),
        LiveStatus::NoClient(e) => Some(VaultState::Unchecked(message!(
            "could not initialize the memory client: {e}",
            "клиент памяти не собран: {e}"
        ))),
        LiveStatus::Skipped => None,
    }
}

/// Строка `memory` по конфигурации, токену и статусу сервера (D152). Токен — параметром
/// (`Option<Token>`): функция не читает окружение. `Ok` — L1/L2, токен принят, Vault открыт,
/// подсказки проверены и включены, адрес не уходит открытым текстом за пределы локальной
/// сети; иначе `Warn` с причинами («не проверено: <причина>» у Vault и подсказок — тоже
/// `Warn`). `Fail` нет: без памяти агент работает (MEM-011).
pub fn check_memory(
    cfg: Option<&MemoryConfig>,
    token: Option<Token>,
    st: Option<&MemoryStatus>,
) -> Check {
    let Some(cfg) = cfg else {
        return Check::Warn(
            copy("memory is not configured (set url in [memory] in ZA_HOME/config.toml). Running without memory (L0)", "память не настроена ([memory] url в ZA_HOME/config.toml): работа без памяти (L0)")
                .to_owned(),
        );
    };
    if !cfg.enabled {
        return Check::Ok(
            copy(
                "memory disabled ([memory] enabled = false)",
                "память выключена ([memory] enabled = false)",
            )
            .to_owned(),
        );
    }
    let url = display_url(&cfg.url);
    // Открытый текст — свойство адреса, а не ответа: виден и при L0, и без статуса (M9 ревью
    // задачи 2).
    let plaintext = if plaintext_outside_lan(&cfg.url) {
        copy(
            ". The token is sent in plain text to a host outside the local network. Use HTTPS",
            PLAINTEXT_WARNING,
        )
    } else {
        ""
    };
    let Some(st) = st else {
        return Check::Warn(message!(
            "{url}: not checked{plaintext}",
            "{url}: не проверено{plaintext}"
        ));
    };
    let d = &st.discovery;
    let Some(info) = d.info.as_ref().filter(|_| d.level != Level::L0) else {
        return Check::Warn(message!(
            "{url}: memory unavailable ({}). Running without memory (L0){plaintext}",
            "{url}: память недоступна ({}): работа без памяти (L0){plaintext}",
            d.reason
                .as_deref()
                .unwrap_or(copy("no response", "нет ответа"))
        ));
    };
    let mut warn = false;
    let git = info
        .git
        .as_deref()
        .map(|g| format!(" ({g})"))
        .unwrap_or_default();
    let mut text = message!(
        "ZeroAIMemory {}{git}, {}, flags: {}",
        "ZeroAIMemory {}{git}, {}, флаги: {}",
        info.version,
        d.level.as_str(),
        info.features.len()
    );
    let token_text = match (&token, &st.token) {
        (None, _) | (_, TokenState::NotSet) => {
            warn = true;
            copy(
                "missing token (ZA_MEMORY_TOKEN). Memory requests will fail",
                "токен не задан (ZA_MEMORY_TOKEN): запросы к памяти не пройдут",
            )
            .to_owned()
        }
        (Some(_), TokenState::Accepted) => copy("token accepted", "токен принят").to_owned(),
        (Some(_), TokenState::Rejected) => {
            warn = true;
            copy(
                "token rejected (401). Invalid or revoked",
                "токен отклонён (401): неверен или отозван",
            )
            .to_owned()
        }
        (Some(_), TokenState::RateLimited(after)) => {
            warn = true;
            match after {
                Some(a) => message!(
                    "token not checked. Rate limit reached, retry in {} s",
                    "токен не проверен: лимит запросов, повтор через {} с",
                    a.as_secs()
                ),
                None => copy(
                    "token not checked. Rate limit reached",
                    "токен не проверен: лимит запросов",
                )
                .to_owned(),
            }
        }
        (Some(_), TokenState::Unchecked(why)) => {
            warn = true;
            message!("token not checked: {why}", "токен не проверен: {why}")
        }
    };
    text.push_str(&format!("; {token_text}"));
    match &st.solution {
        SolutionState::Bound { name, role, access } => {
            text.push_str(&message!(
                ", solution {name} ({role}, {access})",
                "; решение {name} ({role}, {access})"
            ));
        }
        SolutionState::Forbidden(why) => {
            warn = true;
            text.push_str(&message!(
                ", no access to the solution: {why}",
                "; нет доступа к решению: {why}"
            ));
        }
        SolutionState::NotFound => {
            warn = true;
            text.push_str(copy(
                ", solution not found on the server",
                "; решение не найдено на сервере",
            ));
        }
        SolutionState::Unavailable(issue) => {
            warn = true;
            text.push_str(copy(", project check · ", ", проверка проекта · "));
            text.push_str(issue.code());
        }
        SolutionState::NotBound | SolutionState::Unchecked(_) => {}
    }
    // Проверки после принятого токена: «не проверено» — `Warn` с причиной, а не `Ok` (M2
    // ревью задачи 2). Без принятого токена причина уже названа строкой токена.
    let checked = st.token == TokenState::Accepted;
    match &st.vault {
        VaultState::Unlocked => text.push_str(copy(", Vault unlocked", "; Vault открыт")),
        VaultState::Locked(why) => {
            warn = true;
            text.push_str(&message!(
                ", Vault locked: {why} (models that require keys are waiting for Vault)",
                "; Vault заблокирован: {why} (модели с ключом ждут Vault)"
            ));
        }
        VaultState::Unchecked(why) if checked => {
            warn = true;
            text.push_str(&message!(
                ", Vault not checked: {why}",
                "; Vault: не проверено: {why}"
            ));
        }
        VaultState::Unchecked(_) => {}
    }
    if let Some(why) = st.hooks_unchecked.as_deref().filter(|_| checked) {
        warn = true;
        text.push_str(&message!(
            ", hints not checked: {why}",
            "; подсказки: не проверено: {why}"
        ));
    }
    if !st.hooks_off.is_empty() {
        warn = true;
        text.push_str(&message!(
            ", hints disabled: {}",
            "; выключены подсказки: {}",
            st.hooks_off.join(", ")
        ));
    }
    if !plaintext.is_empty() {
        warn = true;
        text.push_str(plaintext);
    }
    if warn {
        Check::Warn(text)
    } else {
        Check::Ok(text)
    }
}

/// Хвост строки `memory` при [`plaintext_outside_lan`].
const PLAINTEXT_WARNING: &str =
    "; токен идёт открытым текстом: http на хост вне локальной сети (нужен https)";

/// Схема `http`, а хост — не loopback и не частный адрес (D152, preflight 7.1.6): токен
/// идёт открытым текстом через чужие сети. Имя хоста, кроме `localhost`, не разрешается:
/// его адрес неизвестен, и это тоже предупреждение.
fn plaintext_outside_lan(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if u.scheme() != "http" {
        return false;
    }
    match u.host() {
        Some(url::Host::Ipv4(ip)) => !(ip.is_loopback() || ip.is_private() || ip.is_link_local()),
        Some(url::Host::Ipv6(ip)) => {
            let seg = ip.segments()[0];
            let ula = (seg & 0xfe00) == 0xfc00;
            let link_local = (seg & 0xffc0) == 0xfe80;
            !(ip.is_loopback() || ula || link_local)
        }
        Some(url::Host::Domain(d)) => !d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Конфигурация не прочитана — веб, поиск и скиллы не проверяются.
fn no_config() -> Check {
    Check::Warn(
        copy(
            "not checked because the configuration could not be read (see config below)",
            "не проверено: конфигурация не прочитана (строка config ниже)",
        )
        .to_owned(),
    )
}

/// Строки `web` и `search` (D111, D122).
async fn check_web_search(cfg: Option<&AgentConfig>) -> (Check, Check) {
    match cfg {
        Some(c) => (
            crate::web::check_web(&c.web),
            crate::web::check_search(&c.web).await,
        ),
        None => (no_config(), no_config()),
    }
}

/// HTML пробы извлекателя.
const PROBE_HTML: &str =
    "<html><head><title>doctor</title></head><body><p>bfg doctor probe</p></body></html>";

/// Подпроцесс извлечения (D113, D127): `bfg extract html` этого же бинарника через
/// `za_jail::Runner` с каталогом `ZA_HOME/work/tmp/doctor`; ответ должен содержать текст
/// страницы. Нет — `Warn`: PDF в `read` и страницы `web_fetch` не читаются.
async fn check_extractor(home: Option<&Path>) -> Check {
    let lost = copy(
        "read cannot extract PDF text and web_fetch cannot read pages",
        "PDF в read и страницы web_fetch не читаются",
    );
    let Some(home) = home else {
        return Check::Warn(
            copy(
                "not checked. Data directory unknown (ZA_HOME)",
                "не проверено: каталог данных не определён (ZA_HOME)",
            )
            .to_owned(),
        );
    };
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            return Check::Warn(message!(
                "cannot locate the executable ({e}). {lost}",
                "путь бинарника не определён ({e}): {lost}"
            ));
        }
    };
    let tmp = home.join("work").join("tmp").join("doctor");
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        return Check::Warn(message!(
            "cannot create directory {} ({e}). {lost}",
            "каталог {} не создан ({e}): {lost}",
            tmp.display()
        ));
    }
    let ex = crate::extract::ProcessExtractor::new(Arc::new(DirectRunner), exe.clone(), tmp);
    let started = Instant::now();
    let r = ex
        .html(HtmlRequest {
            html: PROBE_HTML.to_owned(),
            base_url: "http://doctor.invalid/".to_owned(),
        })
        .await;
    match r {
        Ok(md) if md.text.contains("bfg doctor probe") => Check::Ok(message!(
            "extract subprocess responded in {} ms for HTML ({})",
            "подпроцесс extract отвечает: HTML за {} мс ({})",
            started.elapsed().as_millis(),
            exe.display()
        )),
        Ok(_) => Check::Warn(message!(
            "extract subprocess returned unexpected text. {lost}",
            "подпроцесс extract вернул не тот текст: {lost}"
        )),
        Err(e) => Check::Warn(message!(
            "extract subprocess did not respond ({e}). {lost}",
            "подпроцесс extract не отвечает ({e}): {lost}"
        )),
    }
}

/// Скиллы вне проекта (D114, D122): по источникам, пропущенные и корни, не прочитанные
/// пределом `[skills] max_entries` (перенос задачи 12); скиллы проекта — `skills list
/// --project`.
async fn check_skills(home: Option<&Path>, cfg: Option<&AgentConfig>) -> Check {
    let (Some(home), Some(cfg)) = (home, cfg) else {
        return no_config();
    };
    if !cfg.skills.enabled {
        return Check::Ok(
            copy(
                "skills disabled ([skills] enabled = false)",
                "скиллы выключены ([skills] enabled = false)",
            )
            .to_owned(),
        );
    }
    let cat = match crate::skills::catalog(home, &cfg.skills, None).await {
        Ok(c) => c,
        Err(e) => {
            return Check::Warn(message!(
                "cannot read the catalog: {e}",
                "каталог не прочитан: {e}"
            ));
        }
    };
    let mut text = message!("skills: {}", "скиллы: {}", crate::skills::summary(&cat));
    let mut limits = crate::skills::limit_lines(&cat, &cfg.skills);
    limits.extend(crate::skills::linked_lines(&cat));
    if cat.skipped.is_empty() {
        return Check::Ok(message!(
            "{text}. For project skills, run bfg skills list --project",
            "{text}; скиллы проекта — bfg skills list --project"
        ));
    }
    text.push_str(&message!(
        ", skipped {} (bfg skills list)",
        "; пропущено {} (bfg skills list)",
        cat.skipped.len()
    ));
    for l in limits {
        text.push_str(&format!("; {l}"));
    }
    Check::Warn(text)
}

/// Предупреждение D169: тир standard или full на окне меньше 32k (у standard окна по
/// умолчанию от 32k, `Tier::for_context`): набор инструментов standard превышает слот окна
/// 16k, рабочая часть окна мала. Окно неизвестно (`n_ctx` — `None`) — run считает его 8192
/// (D43), и при явном тире standard или full предупреждение то же, с пометкой (m4 ревью
/// задачи 14). `None` — тира нет (он берётся по окну), тир small или окно 32k и больше.
pub fn tier_window_warning(tier: Option<Tier>, n_ctx: Option<u32>) -> Option<String> {
    let t = tier?;
    let n = n_ctx.unwrap_or(za_agent::DEFAULT_N_CTX);
    if t == Tier::Small || n >= za_agent::STANDARD_MIN_WINDOW {
        return None;
    }
    let window = match n_ctx {
        Some(n) => message!("a context window of {n} tokens", "окне {n} токенов"),
        None => message!(
            "a context window of {n} tokens (model context unknown, run assumes this size, D43)",
            "окне {n} токенов (окно модели неизвестно — run считает его таким, D43)"
        ),
    };
    Some(message!(
        "tier {} selected for {window}, below {}. Tool descriptions exceed the budget for this tier and leave too little room for the model (D169). Use the small tier or a model with a context of at least 32k",
        "тир {} выбран на {window}, меньше {}: описания инструментов тира не помещаются в слот окна, а на модель остаётся мало места (D169); на таком окне — тир small или модель с окном от 32k",
        t.as_str(),
        za_agent::STANDARD_MIN_WINDOW
    ))
}

/// Строка `window` (D169): `[context] tier` против окна каждой модели с известным окном
/// (без `[context] tier` тир берётся по окну и предупреждения нет; флаг `--tier` `run`
/// проверяет при старте сам).
fn check_window(tier: Option<Tier>, windows: &[(String, Option<u32>)]) -> Check {
    let known: Vec<(&str, u32)> = windows
        .iter()
        .filter_map(|(id, n)| n.map(|n| (id.as_str(), n)))
        .collect();
    if known.is_empty() {
        return Check::Ok(
            copy(
                "unknown model context size. The tier will be selected at run start",
                "окно моделей неизвестно: тир — по окну при старте run",
            )
            .to_owned(),
        );
    }
    let mut warn = Vec::new();
    let mut ok = Vec::new();
    for (id, n) in known {
        let t = tier.unwrap_or_else(|| Tier::for_context(n));
        match tier_window_warning(Some(t), Some(n)) {
            Some(w) => warn.push(format!("{id}: {w}")),
            None => ok.push(message!(
                "{id}: context {n}, tier {}",
                "{id}: окно {n}, тир {}",
                t.as_str()
            )),
        }
    }
    if warn.is_empty() {
        Check::Ok(ok.join("; "))
    } else {
        Check::Warn(warn.join("; "))
    }
}

/// Строка `secrets` (D143, D152): «источник секретов: Vault памяти (решение, затем личный)» —
/// личный Vault открыт; «Vault недоступен: <причина>» — заблокирован или не проверен; без
/// `[memory]` или с выключенной памятью — ключей моделей нет. `vault` — состояние личного
/// Vault по статусу сервера (`None` — сервер не проверялся). Сборка с `test-hooks` без
/// `[memory]` — переменные `ZA_SECRET_*` с предупреждением о значениях короче 8 символов
/// (они не маскируются; значения не печатаются). Ключи не раскрываются.
pub fn check_secrets(cfg: &AgentConfig, vault: Option<VaultState>) -> Check {
    let vault_source = copy("ZeroAIMemory Vault (solution, then personal)", VAULT_SOURCE);
    let ring = KeyRing::unrevealed(cfg);
    match &ring.source {
        KeySource::Env => {
            let short = StoreSecrets::for_command(&ring, &MaskCell::default()).short_names();
            check_env_secrets(&short)
        }
        KeySource::Off(why) => Check::Warn(message!(
            "secret source: {vault_source}. {}. No keys available for models with key_ref",
            "источник секретов: {vault_source} — {}: моделям с key_ref ключей нет",
            why.display_reason()
        )),
        KeySource::Vault => match vault {
            Some(VaultState::Unlocked) => Check::Ok(message!(
                "secret source: {vault_source}",
                "источник секретов: {vault_source}"
            )),
            Some(VaultState::Locked(r)) => Check::Warn(message!(
                "Vault unavailable: locked ({r}). Models with key_ref wait for Vault in run and ask",
                "Vault недоступен: Vault заблокирован ({r}); модели с key_ref ждут его в run и ask"
            )),
            Some(VaultState::Unchecked(r)) => {
                Check::Warn(message!("Vault unavailable: {r}", "Vault недоступен: {r}"))
            }
            None => Check::Warn(message!(
                "secret source: {vault_source}, not checked",
                "источник секретов: {vault_source}; не проверено"
            )),
        },
    }
}

/// Строка `secrets` тестовой сборки без `[memory]`: `ZA_SECRET_*`; `short` — имена со
/// значением короче 8 символов.
fn check_env_secrets(short: &[String]) -> Check {
    let text = message!(
        "secret source: {}",
        "источник секретов: {}",
        copy(
            "ZA_SECRET_* environment variables (test-hooks build without [memory])",
            "переменные ZA_SECRET_* (сборка с test-hooks без [memory])"
        )
    );
    if short.is_empty() {
        Check::Ok(text)
    } else {
        Check::Warn(message!(
            "{text}. Values shorter than 8 characters are not masked: {}",
            "{text}; значения короче 8 символов не маскируются: {}",
            short.join(", ")
        ))
    }
}

/// Предел `git --version` в `doctor`.
const GIT_VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// git в `PATH` (абсолютные каталоги, как у чекпоинтов D89) и его версия: `git --version`
/// через `za_jail::Runner` с очищенным окружением. Нет git или он не запустился — `Warn`
/// (чекпоинты без git — копиями файлов).
async fn check_git() -> Check {
    let Some(git) = find_in_path(if cfg!(windows) { "git.exe" } else { "git" }) else {
        return Check::Warn(
            copy(
                "git not found in PATH. Checkpoints will use copies of affected files",
                "git не найден в PATH: чекпоинты — копиями затронутых файлов",
            )
            .to_owned(),
        );
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut spec = CommandSpec::new(git.clone(), cwd, GIT_VERSION_TIMEOUT);
    spec.args = vec!["--version".into()];
    spec.env_mode = EnvMode::Clear;
    let runner: Arc<dyn Runner> = Arc::new(DirectRunner);
    match runner.run(spec).await {
        Ok(o) if o.exit == Exit::Code(0) => {
            Check::Ok(format!("{} ({})", o.stdout.trim(), git.display()))
        }
        Ok(o) => Check::Warn(format!("{}: git --version: {:?}", git.display(), o.exit)),
        Err(e) => Check::Warn(format!("{}: {e}", git.display())),
    }
}

/// Файл `name` в абсолютных каталогах `PATH`.
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Оболочка `bash` (D85): `pwsh`/`powershell` на Windows, `bash`/`sh` иначе.
fn check_shell() -> Check {
    match za_tools::Shell::detect() {
        Some(s) => Check::Ok(format!("{} ({:?})", s.program.display(), s.dialect)),
        None => Check::Warn(
            copy(
                "no shell for bash found in PATH. Commands will fail",
                "оболочка для bash не найдена в PATH: команды не запустятся",
            )
            .to_owned(),
        ),
    }
}

/// Модели по id и окна готовых моделей (`context_tokens`, D169).
type Models = (Vec<(String, Check)>, Vec<(String, Option<u32>)>);

/// GPU, модели и их окна по конфигурации `home`; `token` — токен памяти для маски.
async fn check_home(
    home: Option<&Path>,
    cfg: Option<Result<AgentConfig, AppConfigError>>,
    token: Option<&Token>,
) -> (Check, Vec<(String, Check)>, Vec<(String, Option<u32>)>) {
    let (Some(home), Some(cfg)) = (home, cfg) else {
        let w = || {
            Check::Warn(
                copy(
                    "data directory unknown (ZA_HOME)",
                    "каталог данных не определён (ZA_HOME)",
                )
                .to_owned(),
            )
        };
        return (w(), vec![("config".to_owned(), w())], Vec::new());
    };
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            // Конфигурация не прочитана: GPU — по `nvidia-smi` из PATH.
            let gpu = gpu_check(home, &ResourcesConfig::default()).await;
            return (
                gpu,
                vec![("config".to_owned(), Check::Fail(e.to_string()))],
                Vec::new(),
            );
        }
    };
    let models = async {
        if cfg.models.as_ref().is_none_or(|m| m.endpoints.is_empty()) {
            return Models::default();
        }
        // `doctor` ключи не раскрывает (D143): эндпоинты с `key_ref` — `inactive` с причиной.
        let secrets = Arc::new(StoreSecrets::unrevealed(&cfg, token));
        match start_gateway(home, &cfg, false, secrets).await {
            Ok(s) => {
                s.gateway.wait_probed(PROBE_WAIT).await;
                let view = s.gateway.view();
                let warnings = view
                    .warnings
                    .into_iter()
                    .map(|w| ("config".to_owned(), Check::Warn(w)));
                let windows = view
                    .endpoints
                    .iter()
                    .map(|v| (v.id.0.clone(), v.context_tokens))
                    .collect();
                let checks = view
                    .endpoints
                    .iter()
                    .map(|v| (v.id.0.clone(), check_endpoint(v)))
                    .chain(warnings)
                    .collect();
                (checks, windows)
            }
            Err(e) => (
                vec![("config".to_owned(), Check::Fail(e.to_string()))],
                Vec::new(),
            ),
        }
    };
    let (gpu, (models, windows)) = tokio::join!(gpu_check(home, &cfg.resources), models);
    (gpu, models, windows)
}

/// Один вызов `nvidia-smi` (D6) с очищенным окружением и временным каталогом
/// монитора `ZA_HOME/work/tmp/monitor` (D33).
async fn gpu_check(home: &Path, res: &ResourcesConfig) -> Check {
    let mc = MonitorConfig::from_resources(res, home.to_path_buf(), Vec::new(), None);
    let tmp = mc.tmp_dir();
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        tracing::warn!(dir = %tmp.display(), error = %e, "{}", copy("cannot create a temporary directory for the monitor", "не создан временный каталог монитора"));
    }
    check_gpu(&query_nvidia_smi(&mc.nvidia_smi, GPU_QUERY_TIMEOUT, &tmp).await)
}

/// Итог проверки GPU: карты — `Ok`, недоступен (нет NVIDIA, нет `nvidia-smi`) — `Warn`.
pub fn check_gpu(g: &GpuStatus) -> Check {
    match g {
        GpuStatus::Available(cards) if !cards.is_empty() => {
            Check::Ok(crate::resources::render_gpu(g).join("; "))
        }
        GpuStatus::Available(_) => Check::Warn(
            copy(
                "nvidia-smi returned no devices",
                "nvidia-smi не вернул ни одной карты",
            )
            .to_owned(),
        ),
        GpuStatus::Unavailable { reason } => Check::Warn(message!(
            "GPU unavailable: {reason}",
            "GPU недоступен: {reason}"
        )),
    }
}

/// Итог проверки модели: `ready` — `Ok`, прочие состояния (`inactive`, `unreachable`,
/// `probing`, `open`, `disabled`) — `Warn` с причиной.
pub fn check_endpoint(v: &EndpointView) -> Check {
    if v.state == "ready" {
        let ctx = v
            .context_tokens
            .map(|n| message!(", context {n}", ", контекст {n}"))
            .unwrap_or_default();
        let slots = v
            .slots
            .map(|n| message!(", slots {n}", ", слотов {n}"))
            .unwrap_or_default();
        let model = v
            .model
            .as_deref()
            .unwrap_or(copy("unspecified model", "модель не названа"));
        Check::Ok(format!("ready: {model}{ctx}{slots}"))
    } else {
        Check::Warn(state_text(v, Some(PROBE_WAIT)))
    }
}

/// Версия компилятора сборки и MSRV.
pub fn rust_version() -> String {
    format!("{RUSTC_VERSION} (MSRV {MSRV})")
}

/// Сравнивает версию SQLite с минимальной: `Ok("<версия> (минимум <min>)")` или `Fail`.
pub fn check_sqlite(version: &str, min: &str) -> Check {
    match (parse_version(version), parse_version(min)) {
        (Some(v), Some(m)) if v >= m => Check::Ok(message!(
            "{version} (minimum {min})",
            "{version} (минимум {min})"
        )),
        (Some(_), Some(_)) => Check::Fail(message!(
            "{version} is older than the required {min}",
            "{version} старше требуемой {min}"
        )),
        _ => Check::Fail(message!(
            "cannot parse SQLite version {version:?}",
            "не удалось разобрать версию SQLite {version:?}"
        )),
    }
}

/// `x.y.z` → `(x, y, z)`; недостающие части считаются нулём.
fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.trim().split('.').map(str::parse::<u32>);
    let major = parts.next()?.ok()?;
    let minor = parts.next().transpose().ok()?.unwrap_or(0);
    let patch = parts.next().transpose().ok()?.unwrap_or(0);
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Зонд `llama-server`: адрес не задан или сервер недоступен — `Warn`, не `Fail`.
///
/// Адрес печатается без учётных данных, параметров запроса и фрагмента
/// ([`display_url`]); адрес с ними не зондируется: текст ошибки HTTP-клиента содержит
/// адрес целиком.
pub async fn check_llama(url: Option<&str>) -> Check {
    let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) else {
        return Check::Warn(message!(
            "{LLAMA_URL_ENV} unset, llama.cpp not checked",
            "{LLAMA_URL_ENV} не задан, llama.cpp не проверялся"
        ));
    };
    let shown = display_url(url);
    if shown != url {
        return Check::Warn(message!(
            "{shown}: skipping {LLAMA_URL_ENV} because it contains credentials or query parameters",
            "{shown}: {LLAMA_URL_ENV} с учётными данными или параметрами запроса не проверяется"
        ));
    }
    match za_llm::probe_llama(url).await {
        Ok(p) => {
            let model = if p.model.is_empty() {
                copy("unspecified model", "модель не названа").to_owned()
            } else {
                p.model
            };
            let slots = p
                .total_slots
                .map(|n| message!(", slots {n}", ", слотов {n}"))
                .unwrap_or_default();
            let images = crate::models::image_input_status(p.vision, !crate::ui::dialog::russian());
            Check::Ok(format!(
                "{url}: {model}, n_ctx {}{slots}, {images}",
                p.n_ctx
            ))
        }
        Err(e) => Check::Warn(format!("{url}: {e}")),
    }
}

/// Адрес для вывода: схема, хост, порт и путь — без `user:password@`, `?query` и
/// `#fragment`.
pub fn display_url(url: &str) -> String {
    let url = url.trim();
    let url = url.split(['?', '#']).next().unwrap_or("");
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (Some(s), r),
        None => (None, url),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    match scheme {
        Some(s) => format!("{s}://{host}{path}"),
        None => format!("{host}{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_url_hides_credentials_and_query() {
        assert_eq!(
            display_url("http://u:sk-test-xyz@127.0.0.1:9/v1?key=sk-q#f"),
            "http://127.0.0.1:9/v1"
        );
        assert_eq!(
            display_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(display_url("sk-a@host:1/p"), "host:1/p");
    }

    #[tokio::test]
    async fn llama_url_with_credentials_is_not_printed() {
        let c = check_llama(Some("http://u:sk-test-xyz@127.0.0.1:9/?t=sk-q")).await;
        assert!(matches!(c, Check::Warn(_)), "{c:?}");
        assert!(!c.detail().contains("sk-"), "{c:?}");
        assert!(c.detail().contains("http://127.0.0.1:9/"), "{c:?}");
    }

    #[test]
    fn sqlite_minimum_is_inclusive() {
        for (ru, label) in [(true, "минимум"), (false, "minimum")] {
            let check = crate::ui::dialog::with_language(ru, || check_sqlite("3.51.3", "3.51.3"));
            assert_eq!(check, Check::Ok(format!("3.51.3 ({label} 3.51.3)")));
        }
        assert!(matches!(check_sqlite("3.54.1", "3.51.3"), Check::Ok(_)));
        assert!(matches!(check_sqlite("4.0", "3.51.3"), Check::Ok(_)));
    }

    #[test]
    fn old_or_garbled_sqlite_fails() {
        assert!(matches!(check_sqlite("3.51.2", "3.51.3"), Check::Fail(_)));
        assert!(matches!(check_sqlite("3.9.99", "3.51.3"), Check::Fail(_)));
        assert!(matches!(check_sqlite("три", "3.51.3"), Check::Fail(_)));
        assert!(matches!(check_sqlite("3.51.3.1", "3.51.3"), Check::Fail(_)));
    }

    #[test]
    fn bundled_sqlite_passes() {
        let c = check_sqlite(za_store::sqlite_library_version(), za_store::MIN_SQLITE);
        assert!(matches!(c, Check::Ok(_)), "{c:?}");
    }

    #[tokio::test]
    async fn llama_unset_is_a_warning() {
        assert!(matches!(check_llama(None).await, Check::Warn(_)));
        assert!(matches!(check_llama(Some("  ")).await, Check::Warn(_)));
    }

    #[test]
    fn gpu_unavailable_is_a_warning() {
        let c = check_gpu(&GpuStatus::Unavailable {
            reason: "nvidia-smi не найден".to_owned(),
        });
        assert!(matches!(c, Check::Warn(_)), "{c:?}");
    }

    #[test]
    fn short_secrets_are_a_warning() {
        crate::ui::dialog::with_language(true, || {
            let c = check_env_secrets(&["pin".to_owned()]);
            assert!(
                matches!(&c, Check::Warn(d) if d.contains("pin") && d.contains("короче 8")),
                "{c:?}"
            );
            assert!(matches!(check_env_secrets(&[]), Check::Ok(_)));
        });
    }

    /// R1-M D152: строка `secrets` — Vault памяти по состоянию личного Vault; без памяти —
    /// ключей моделей нет. Ключи не раскрываются.
    #[test]
    fn secrets_row_follows_vault() {
        crate::ui::dialog::with_language(true, || {
            let on = AgentConfig {
                memory: Some(MemoryConfig::new("http://127.0.0.1:7700")),
                ..AgentConfig::default()
            };
            assert_eq!(
                check_secrets(&on, Some(VaultState::Unlocked)),
                Check::Ok("источник секретов: Vault памяти (решение, затем личный)".to_owned())
            );
            let c = check_secrets(&on, Some(VaultState::Locked("ключ не задан".to_owned())));
            assert!(
                matches!(&c, Check::Warn(d) if d.starts_with("Vault недоступен: Vault заблокирован (ключ не задан)")),
                "{c:?}"
            );
            let c = check_secrets(
                &on,
                Some(VaultState::Unchecked("нет соединения".to_owned())),
            );
            assert_eq!(
                c,
                Check::Warn("Vault недоступен: нет соединения".to_owned())
            );
            let off = AgentConfig {
                memory: Some(MemoryConfig {
                    enabled: false,
                    ..MemoryConfig::new("http://127.0.0.1:7700")
                }),
                ..AgentConfig::default()
            };
            let c = check_secrets(&off, None);
            assert!(
                matches!(&c, Check::Warn(d) if d.contains("память выключена") && d.contains("ключей нет")),
                "{c:?}"
            );
        });
    }

    #[test]
    fn failure_only_from_fail() {
        let mut r = DoctorReport {
            port: Check::Ok("auto".into()),
            permissions: Check::Ok("profile".into()),
            sqlite: Check::Ok("3.54.1".to_owned()),
            journal: Check::Ok("актуально".to_owned()),
            llama: Check::Warn("нет".to_owned()),
            gpu: Check::Warn("нет".to_owned()),
            secrets: check_env_secrets(&[]),
            git: Check::Warn("нет".to_owned()),
            shell: Check::Ok("bash".to_owned()),
            web: Check::Ok("веб".to_owned()),
            search: Check::Warn("поиск не настроен".to_owned()),
            extractor: Check::Ok("extract".to_owned()),
            skills: Check::Ok("скиллы".to_owned()),
            window: Check::Ok("окно".to_owned()),
            memory: Check::Warn("память не настроена".to_owned()),
            models: vec![("local".to_owned(), Check::Warn("inactive".to_owned()))],
            rust: rust_version(),
        };
        assert!(!r.has_failure());
        r.models
            .push(("config".to_owned(), Check::Fail("ошибка".to_owned())));
        assert!(r.has_failure());
        r.models.clear();
        r.sqlite = Check::Fail("старая".to_owned());
        assert!(r.has_failure());
    }

    /// D169: standard (и full) на окне меньше 32k — предупреждение; small и окна от 32k —
    /// нет; без `[context] tier` тир берётся по окну.
    #[test]
    fn standard_below_32k_warns() {
        crate::ui::dialog::with_language(true, || {
            assert!(tier_window_warning(Some(Tier::Standard), Some(16_384)).is_some());
            assert!(tier_window_warning(Some(Tier::Full), Some(16_384)).is_some());
            assert!(tier_window_warning(Some(Tier::Standard), Some(32_768)).is_none());
            assert!(tier_window_warning(Some(Tier::Small), Some(8192)).is_none());
            assert!(tier_window_warning(None, Some(8192)).is_none());
            // m4 ревью задачи 14: окно неизвестно — run считает его 8192 (D43), тир явный.
            let unknown = tier_window_warning(Some(Tier::Standard), None).unwrap();
            assert!(
                unknown.contains("окно модели неизвестно") && unknown.contains("8192"),
                "{unknown}"
            );
            assert!(tier_window_warning(Some(Tier::Small), None).is_none());
            assert!(tier_window_warning(None, None).is_none());
            let w = vec![("local".to_owned(), Some(16_384))];
            let c = check_window(Some(Tier::Standard), &w);
            assert!(
                matches!(&c, Check::Warn(d) if d.starts_with("local: тир standard") && d.contains("16384")),
                "{c:?}"
            );
            assert!(matches!(check_window(None, &w), Check::Ok(d) if d.contains("тир small")));
            assert!(matches!(check_window(None, &[]), Check::Ok(_)));
        });
    }

    /// D152: http на loopback и частные адреса — не предупреждение; на прочие хосты и имена
    /// (кроме `localhost`) — предупреждение; https — нет.
    #[test]
    fn plaintext_token_warning_by_host() {
        for (url, warn) in [
            ("http://127.0.0.1:7700", false),
            ("http://localhost:7700", false),
            ("http://10.0.0.5:7700", false),
            ("http://192.168.0.210:7700", false),
            ("http://172.16.1.1:7700", false),
            ("http://[::1]:7700", false),
            ("http://[fd00::1]:7700", false),
            ("http://example.org:7700", true),
            ("http://8.8.8.8:7700", true),
            ("http://memory.lan:7700", true),
            ("http://[2001:db8::1]:7700", true),
            ("https://example.org", false),
        ] {
            assert_eq!(plaintext_outside_lan(url), warn, "{url}");
        }
    }

    #[test]
    fn json_shape() {
        let r = DoctorReport {
            port: Check::Ok("auto".into()),
            permissions: Check::Ok("profile".into()),
            sqlite: Check::Ok("3.54.1".to_owned()),
            journal: Check::Ok("актуально".to_owned()),
            llama: Check::Warn("нет".to_owned()),
            gpu: Check::Ok("RTX".to_owned()),
            secrets: crate::ui::dialog::with_language(true, || check_env_secrets(&[])),
            git: Check::Ok("git version 2.47.0".to_owned()),
            shell: Check::Warn("нет".to_owned()),
            web: Check::Ok("веб включён".to_owned()),
            search: Check::Warn("поиск не настроен".to_owned()),
            extractor: Check::Ok("extract".to_owned()),
            skills: Check::Ok("скиллы".to_owned()),
            window: Check::Warn("окно".to_owned()),
            memory: Check::Ok("ZeroAIMemory".to_owned()),
            models: vec![("local".to_owned(), Check::Ok("ready".to_owned()))],
            rust: "rustc 1.99.1".to_owned(),
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "sqlite": {"status": "ok", "detail": "3.54.1"},
                "journal": {"status": "ok", "detail": "актуально"},
                "port": {"status": "ok", "detail": "auto"},
                "permissions": {"status": "ok", "detail": "profile"},
                "llama": {"status": "warn", "detail": "нет"},
                "gpu": {"status": "ok", "detail": "RTX"},
                "secrets": {"status": "ok", "detail": "источник секретов: переменные ZA_SECRET_* (сборка с test-hooks без [memory])"},
                "git": {"status": "ok", "detail": "git version 2.47.0"},
                "shell": {"status": "warn", "detail": "нет"},
                "web": {"status": "ok", "detail": "веб включён"},
                "search": {"status": "warn", "detail": "поиск не настроен"},
                "extractor": {"status": "ok", "detail": "extract"},
                "skills": {"status": "ok", "detail": "скиллы"},
                "window": {"status": "warn", "detail": "окно"},
                "memory": {"status": "ok", "detail": "ZeroAIMemory"},
                "models": [["local", {"status": "ok", "detail": "ready"}]],
                "rust": "rustc 1.99.1",
            })
        );
    }
}
