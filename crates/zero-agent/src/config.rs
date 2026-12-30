//! Конфигурация агента: `ZA_HOME/config.toml`, разделы `[models]`, `[resources]` (D23),
//! `[budgets.run]` (бюджет run по умолчанию, R1-B1 D19), `[context]` (пороги контекста,
//! R1-B2 D65), `[policy]` с `[[policy.rules]]` и `[[policy.grants]]` (политика, R1-C1
//! D78, D80; правила по домену — R1-C2 D105), `[web]` с `[web.search]` (сетевой шлюз и
//! поставщик поиска, R1-C2 D107, D122, D125), `[skills]` (источники скиллов, D114, D122) и
//! `[memory]` (сервер памяти ZeroAIMemory, R1-M D134, D152).
//! Проектная конфигурация — `[policy]`, `[web] enabled = false` и `[memory] enabled = false`
//! ([`parse_project_config`]): адрес поставщика поиска и сервера памяти проект не задаёт
//! (D126, D134).
//!
//! `[policy]`, `[web]`, `[skills]` и `[memory]` разбираются вторым проходом по уже
//! прочитанной таблице: ошибка называет путь поля (`policy.rules[0]`, `web.search.url`,
//! `memory.url`), а не только строку.
//!
//! Текст ошибки разбора наружу — только [`ConfigParseError`] (белый список: место,
//! категория, имя известного поля). `Display` ошибки `toml` печатает строку исходника,
//! где может стоять ключ (`api_key = "sk-…"`), поэтому он не используется нигде (SEC-044).
//!
//! Файла нет — пустая конфигурация. Раздела `[models]` нет, а `LLAMA_URL` задан — один
//! эндпоинт `local` (`llama_cpp`) и `default = "local"`: совместимость с `doctor` R0.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use za_agent::{
    ContextConfig, ContextConfigError, GrantConfig, PolicyConfig, PolicyError, PolicySnapshot, Rule,
};
use za_llm::config::{ConfigError, ConfigParseError, EndpointConfig, ModelsConfig};
use za_llm::{BackendKind, EndpointId};
use za_memory::{MemoryConfig, TOKEN_ENV, Token};
use za_protocol::Budget;
use za_res::{ResourcesConfig, ResourcesConfigError};

use crate::doctor::LLAMA_URL_ENV;

/// Имя файла конфигурации в `ZA_HOME`.
pub const CONFIG_FILE: &str = "config.toml";
/// id эндпоинта, который создаётся из `LLAMA_URL` без раздела `[models]`.
pub const LLAMA_URL_ENDPOINT: &str = "local";

/// Конфигурация агента (R1-A, R1-B1, R1-C1).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentConfig {
    /// Optional second model for an individually approved question.
    pub advisor: Option<OptionalModel>,
    /// Optional local model for a missed skill card on the small tier.
    pub skill_router: Option<OptionalModel>,
    /// Явно выбранные оператором инструменты для конкретной папки.
    pub mcp: Vec<crate::connectors::Binding>,
    pub models: Option<ModelsConfig>,
    pub resources: ResourcesConfig,
    /// `[budgets.run]`: пределы run по умолчанию (R1-B1 D19).
    pub budgets: BudgetsConfig,
    /// `[context]`: тир, пороги компакции и удаления, доля выгрузки (R1-B2 D65).
    /// Незнакомый ключ — ошибка разбора (`deny_unknown_fields` у `ContextConfig`).
    pub context: ContextConfig,
    /// `[policy]`: `allow_bypass`, правила и гранты глобальной конфигурации (D78, D80).
    pub policy: PolicyConfig,
    /// `[web]` и `[web.search]` (D107, D122): шлюз, лимиты, поставщик поиска.
    pub web: WebSettings,
    /// `[skills]` (D114, D122): источники скиллов вне проекта.
    pub skills: SkillsSettings,
    /// `[memory]` (D134, D152): сервер памяти; `None` — память не настроена (L0).
    pub memory: Option<MemoryConfig>,
    /// `models` — запасной эндпоинт `local` из `LLAMA_URL`, а не раздел файла.
    pub llama_url_fallback: bool,
}

/// Потолок `[web] max_bytes`, байт (m8 ревью задачи 14): предел тела PDF у `web_fetch`
/// (`za_core::extract::PDF_MAX_BYTES`, 32 МиБ, D113) — самого большого тела, которое шлюз
/// уже читает. Больше смысла нет: HTML до разбора обрезается до 2 МиБ (`za_extract::
/// HTML_MAX_BYTES`), результат слота — до 128 КиБ, остальное выгружается (D44), а тело
/// держится в памяти вызова в нескольких копиях (байты, текст UTF-8, очищенный текст).
/// Опечатка на порядок от 5 МиБ по умолчанию (50 МиБ) — ошибка конфигурации.
pub const WEB_MAX_BYTES_CEILING: u64 = za_core::extract::PDF_MAX_BYTES as u64;

/// Раздел `[web]` глобальной конфигурации (D107, D122). Значения по умолчанию — D107:
/// веб включён, `robots.txt` соблюдается, 5 МиБ тела, 60 запросов в минуту, порты 80, 443,
/// 8080, 8443. При отсутствии [web.search] используется встроенный метапоиск.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSettings {
    /// `false` — `web_fetch` и `web_search` не регистрируются ни в одном run.
    pub enabled: bool,
    pub robots: bool,
    /// Предел тела ответа, байт (у PDF — свой, 32 МиБ, D113); от 1 до
    /// [`WEB_MAX_BYTES_CEILING`].
    pub max_bytes: u64,
    /// Запросов в минуту на процесс, не меньше 1.
    pub requests_per_minute: u32,
    /// Разрешённые порты `web_fetch`, непустой список.
    pub ports: Vec<u16>,
    /// Метапоиск по умолчанию. Явный SearXNG без URL отключает поиск.
    pub search: Option<SearchSettings>,
}

impl Default for WebSettings {
    fn default() -> Self {
        let d = za_web::WebConfig::default();
        Self {
            enabled: true,
            robots: d.robots,
            max_bytes: d.max_bytes,
            requests_per_minute: d.requests_per_minute,
            ports: d.ports,
            search: Some(SearchSettings::native()),
        }
    }
}

/// Основной адрес публичного поиска либо адрес своего экземпляра SearXNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSettings {
    pub native: za_web::NativeOptions,
    pub provider: String,
    pub url: url::Url,
}

impl SearchSettings {
    const BUILT_IN: za_web::NativeOptions = za_web::NativeOptions {
        firecrawl: true,
        registries: false,
        project_index: false,
    };

    pub(crate) fn native() -> Self {
        Self {
            provider: NATIVE_SEARCH.into(),
            native: Self::BUILT_IN,
            url: za_web::duckduckgo_url(),
        }
    }
}

pub const DUCKDUCKGO: &str = "duckduckgo";
pub const NATIVE_SEARCH: &str = "native";
pub const SEARXNG: &str = "searxng";

/// Раздел `[skills]` (D114, D122): `enabled = false` — каталога нет (ни `activate_skill`,
/// ни `/имя`, ни роутера); `dirs` — каталоги источника `extra` по порядку (абсолютные
/// пути); `max_entries` — предел записей обхода на корень `user` и `extra` (перенос задачи
/// 12; по умолчанию [`za_skills::LOCAL_TREE_LIMITS`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillsSettings {
    pub enabled: bool,
    pub dirs: Vec<PathBuf>,
    pub max_entries: usize,
}

impl Default for SkillsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            dirs: Vec::new(),
            max_entries: za_skills::LOCAL_TREE_LIMITS.max_entries,
        }
    }
}

/// Наибольшее `[skills] max_entries`: обход стоит около 1,25 мс на файл (замер задачи 12),
/// так что 100 000 записей — около двух минут старта run на корень.
pub const MAX_SKILL_ENTRIES: usize = 100_000;

/// Only a profile ID is accepted. Setting an ID alone does not opt in.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionalModel {
    #[serde(default)]
    pub enabled: bool,
    pub endpoint: za_llm::EndpointId,
}

/// Файл как его читает `toml`: `[policy]`, `[web]`, `[skills]` и `[memory]` — таблицами, их
/// разбирают [`parse_policy`], [`parse_web`], [`parse_skills`] и [`parse_memory`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    advisor: Option<OptionalModel>,
    skill_router: Option<OptionalModel>,
    #[serde(default)]
    mcp: Vec<crate::connectors::Binding>,
    models: Option<ModelsConfig>,
    #[serde(default)]
    resources: ResourcesConfig,
    #[serde(default)]
    budgets: BudgetsConfig,
    #[serde(default)]
    context: ContextConfig,
    #[serde(default)]
    policy: Option<toml::Value>,
    #[serde(default)]
    web: Option<toml::Value>,
    #[serde(default)]
    skills: Option<toml::Value>,
    #[serde(default)]
    memory: Option<toml::Value>,
}

/// Раздел `[budgets]`. Незнакомый ключ — ошибка разбора: `deny_unknown_fields`
/// здесь и у `Budget` (атрибут внешней структуры на вложенную не действует).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetsConfig {
    /// `[budgets.run]`: `tokens`, `gpu_ms`, `usd`, `steps`, `duration_ms`; всё необязательно.
    #[serde(default)]
    pub run: Budget,
}

/// Ошибка чтения конфигурации. Текст не содержит фрагментов исходника.
#[derive(Debug, thiserror::Error)]
pub enum AppConfigError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{file}: {0}", file = CONFIG_FILE)]
    Parse(ConfigParseError),
    #[error("{file}: {0}", file = CONFIG_FILE)]
    Models(ConfigError),
    #[error("{file}: {0}", file = CONFIG_FILE)]
    Resources(ResourcesConfigError),
    /// Недопустимое значение предела `[budgets.run]`.
    #[error("{file}: budgets.run.{field}: {reason}", file = CONFIG_FILE)]
    Budget {
        field: &'static str,
        reason: &'static str,
    },
    /// Значение `[context]` вне диапазона (R1-B2 D65).
    #[error("{file}: {0}", file = CONFIG_FILE)]
    Context(ContextConfigError),
    /// Неверное поле `[policy]`: `at` — путь поля (`policy.rules[0]`).
    #[error("{file}: {at}: {reason}", file = CONFIG_FILE)]
    Policy { at: String, reason: String },
    /// Правило `[[policy.rules]]` без полей или с неверным шаблоном (D80).
    #[error("{file}: {0}", file = CONFIG_FILE)]
    PolicyRules(PolicyError),
    /// Неверное поле `[web]` или `[skills]` (D122): `at` — путь поля (`web.search.url`),
    /// значение в текст не попадает.
    #[error("{file}: {at}: {reason}", file = CONFIG_FILE)]
    Section { at: String, reason: String },
    /// Ошибка проектной конфигурации `.zero-agent/config.toml` (D80, D83): текст — как у
    /// ошибок глобальной (место, категория, путь поля), без фрагментов исходника.
    #[error("{file} проекта: {0}", file = PROJECT_CONFIG)]
    Project(String),
}

/// Проектная конфигурация в каталоге проекта (D80, D83): читается только у доверенного
/// проекта.
pub const PROJECT_CONFIG: &str = ".zero-agent/config.toml";

/// Проектная конфигурация (R1-C1 D80, ARC-041): действует раздел `[policy]`, и в нём —
/// правила `ask` и `deny` (проектные `allow`, `allow_bypass` и `[[policy.grants]]`
/// отбрасывает `PolicySnapshot::build` с `warn`), `[web] enabled = false` (R1-C2 D105) и
/// `[memory] enabled = false` (R1-M D134). Прочие разделы и ключи не действуют — `warn`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectConfig {
    pub policy: PolicyConfig,
    /// `Some(false)` — проект выключил веб (`[web] enabled = false`): `web_search` и
    /// `web_fetch` в run не регистрируются. Проект только ужесточает: `true` и отсутствие
    /// ключа — `None`.
    pub web_enabled: Option<bool>,
    /// `Some(false)` — проект выключил память (`[memory] enabled = false`): run этого
    /// проекта — без памяти (L0). Только ужесточение, как у веба: `true` и отсутствие
    /// ключа — `None`; адрес и машину проект не задаёт (D134).
    pub memory_enabled: Option<bool>,
}

/// Разделы глобальной конфигурации, которые в проектной не действуют: их имена `warn`
/// называет; прочие — без имени (ключ может оказаться секретом).
const GLOBAL_ONLY_SECTIONS: &[&str] = &["models", "resources", "budgets", "context"];

/// Ключи `[web]` и `[web.search]` глобальной конфигурации (D122): в проекте, кроме
/// `enabled`, не действуют. Только эти имена предупреждение называет (как у
/// [`GLOBAL_ONLY_SECTIONS`]).
const WEB_KEYS: &[&str] = &[
    "robots",
    "max_bytes",
    "requests_per_minute",
    "ports",
    "search",
];
const WEB_SEARCH_KEYS: &[&str] = &["provider", "url"];
/// Ключи `[memory]` глобальной конфигурации (D134): в проекте, кроме `enabled`, не действуют
/// — чужой репозиторий не направит запросы с токеном на свой адрес.
const MEMORY_KEYS: &[&str] = &["url", "machine"];
/// Что действует в проектной конфигурации — для текста предупреждений.
const PROJECT_SCOPE: &str = "только [policy], [web] enabled и [memory] enabled";

/// Разбор текста `.zero-agent/config.toml` (D80, D105, D134): `[policy]` — тем же разбором,
/// что глобальный, `[web] enabled` и `[memory] enabled` — выключение веба и памяти, прочие
/// разделы и ключи — `warn` без ошибки. Правила проверяются (шаблоны, `..`).
pub fn parse_project_config(src: &str) -> Result<ProjectConfig, AppConfigError> {
    let table = toml::from_str::<toml::Table>(src).map_err(|e| {
        AppConfigError::Project(
            ConfigParseError::from_message(e.message(), e.span().map(|s| s.start), src).to_string(),
        )
    })?;
    let mut out = ProjectConfig::default();
    for (key, value) in table {
        if key == "policy" {
            out.policy = parse_policy(value).map_err(project_error)?;
        } else if key == "web" {
            out.web_enabled = parse_project_web(value)?;
        } else if key == "memory" {
            out.memory_enabled = parse_project_memory(value)?;
        } else if let Some(name) = GLOBAL_ONLY_SECTIONS.iter().find(|s| **s == key) {
            tracing::warn!(
                section = *name,
                "раздел проектной конфигурации не действует: {PROJECT_SCOPE} (ARC-041)"
            );
            eprintln!(
                "bfg: {PROJECT_CONFIG}: раздел [{name}] в проекте не действует, {PROJECT_SCOPE}"
            );
        } else {
            tracing::warn!("незнакомый раздел проектной конфигурации не действует");
            eprintln!("bfg: {PROJECT_CONFIG}: незнакомый раздел не действует, {PROJECT_SCOPE}");
        }
    }
    // Только проверка правил: отбрасывание проектных `allow` (с `warn`) — при сборке
    // снимка run.
    PolicySnapshot::build(&out.policy, None).map_err(|e| AppConfigError::Project(e.to_string()))?;
    Ok(out)
}

/// Раздел `[web]` проектной конфигурации (D105, D122): `enabled = false` выключает веб,
/// `true` ничего не включает; `enabled` не булево — ошибка с путём `web.enabled`. Прочие
/// ключи `[web]` и `[web.search]` — `warn` с именем ключа (адрес поставщика поиска проект
/// не задаёт, D126); незнакомое имя не называется. Значения в предупреждения не попадают.
fn parse_project_web(v: toml::Value) -> Result<Option<bool>, AppConfigError> {
    let toml::Value::Table(t) = v else {
        return Err(AppConfigError::Project(
            "web: ожидается таблица [web]".to_owned(),
        ));
    };
    let mut enabled = None;
    for (key, value) in t {
        match (key.as_str(), value) {
            ("enabled", v) => enabled = project_enabled("web", &v)?,
            ("search", toml::Value::Table(search)) => {
                for k in search.keys() {
                    warn_project_key(
                        "web",
                        &format!("web.search.{k}"),
                        WEB_SEARCH_KEYS.contains(&k.as_str()),
                    );
                }
            }
            (k, _) => warn_project_key("web", &format!("web.{k}"), WEB_KEYS.contains(&k)),
        }
    }
    Ok(enabled)
}

/// Раздел `[memory]` проектной конфигурации (D134, D152) — по образцу [`parse_project_web`]:
/// `enabled = false` выключает память run проекта, `true` ничего не включает; `enabled` не
/// булево — ошибка с путём `memory.enabled`. `url` и `machine` — `warn` с именем ключа и не
/// действуют: адрес сервера памяти, куда уходит токен, задаёт только глобальная
/// конфигурация. Значения в предупреждения не попадают.
fn parse_project_memory(v: toml::Value) -> Result<Option<bool>, AppConfigError> {
    let toml::Value::Table(t) = v else {
        return Err(AppConfigError::Project(
            "memory: ожидается таблица [memory]".to_owned(),
        ));
    };
    let mut enabled = None;
    for (key, value) in t {
        if key == "enabled" {
            enabled = project_enabled("memory", &value)?;
        } else {
            warn_project_key(
                "memory",
                &format!("memory.{key}"),
                MEMORY_KEYS.contains(&key.as_str()),
            );
        }
    }
    Ok(enabled)
}

/// `[<section>] enabled` проекта: `false` — `Some(false)`, `true` — `None` (проект только
/// ужесточает), не булево — ошибка с путём `<section>.enabled`.
fn project_enabled(section: &str, v: &toml::Value) -> Result<Option<bool>, AppConfigError> {
    match v {
        toml::Value::Boolean(b) => Ok((!b).then_some(false)),
        _ => Err(AppConfigError::Project(format!(
            "{section}.enabled: ожидается true или false"
        ))),
    }
}

/// Предупреждение о ключе раздела `[<section>]` проекта, который не действует; `known` — имя
/// ключа из белого списка, иначе имя не называется (ключ может оказаться секретом).
fn warn_project_key(section: &str, key: &str, known: bool) {
    if known {
        tracing::warn!(
            key,
            "ключ [{section}] проектной конфигурации не действует: только enabled = false"
        );
        eprintln!(
            "bfg: {PROJECT_CONFIG}: ключ {key} в проекте не действует, только [{section}] enabled = false"
        );
    } else {
        tracing::warn!("незнакомый ключ [{section}] проектной конфигурации не действует");
        eprintln!(
            "bfg: {PROJECT_CONFIG}: незнакомый ключ [{section}] в проекте не действует, только enabled = false"
        );
    }
}

/// Ошибка глобального разбора — как ошибка проектной конфигурации (без имени файла
/// глобальной).
fn project_error(e: AppConfigError) -> AppConfigError {
    match e {
        AppConfigError::Policy { at, reason } => AppConfigError::Project(format!("{at}: {reason}")),
        AppConfigError::PolicyRules(p) => AppConfigError::Project(p.to_string()),
        other => AppConfigError::Project(
            other
                .to_string()
                .trim_start_matches(&format!("{CONFIG_FILE}: "))
                .to_owned(),
        ),
    }
}

/// В веб-диалоге действует его профиль, включая явное отключение.
/// Остальные команды берут токен из [`TOKEN_ENV`] (`ZA_MEMORY_TOKEN`, D134).
pub fn memory_token_from_env() -> Option<Token> {
    crate::ui::dialog::memory_token()
        .unwrap_or_else(|| Token::from_env_value(std::env::var(TOKEN_ENV).ok()))
}

/// Читает `home/config.toml`; `LLAMA_URL` — из окружения.
pub fn load_config(home: &Path) -> Result<AgentConfig, AppConfigError> {
    let url = std::env::var(LLAMA_URL_ENV).ok();
    load_config_with(home, url.as_deref())
}

/// [`load_config`] с явным `LLAMA_URL`.
pub fn load_config_with(
    home: &Path,
    llama_url: Option<&str>,
) -> Result<AgentConfig, AppConfigError> {
    load_snapshot(home, llama_url).map(|(cfg, _)| cfg)
}

/// Keep the exact input only for determining which settings were explicit. Never serialize it.
pub(crate) fn load_snapshot(
    home: &Path,
    llama_url: Option<&str>,
) -> Result<(AgentConfig, String), AppConfigError> {
    let path = home.join(CONFIG_FILE);
    let (mut cfg, src) = match std::fs::read_to_string(&path) {
        Ok(src) => (parse_config(&src)?, src),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (AgentConfig::default(), String::new())
        }
        Err(source) => return Err(AppConfigError::Io { path, source }),
    };
    crate::ui::dialog::apply_memory(home, &mut cfg.memory);
    if cfg.models.is_none()
        && let Some(url) = llama_url.map(str::trim).filter(|u| !u.is_empty())
    {
        cfg.models = Some(llama_url_models(url));
        cfg.llama_url_fallback = true;
    }
    crate::subscription::setup::merge(home, &mut cfg);
    validate(&cfg)?;
    Ok((cfg, src))
}

/// Разбор текста `config.toml` без проверки значений.
pub fn parse_config(src: &str) -> Result<AgentConfig, AppConfigError> {
    let raw = toml::from_str::<RawConfig>(src).map_err(|e| {
        AppConfigError::Parse(ConfigParseError::from_message(
            e.message(),
            e.span().map(|s| s.start),
            src,
        ))
    })?;
    crate::connectors::runtime::validate(&raw.mcp).map_err(|why| section_error("mcp", why))?;
    Ok(AgentConfig {
        advisor: raw.advisor,
        skill_router: raw.skill_router,
        mcp: raw.mcp,
        models: raw.models,
        resources: raw.resources,
        budgets: raw.budgets,
        context: raw.context,
        policy: raw
            .policy
            .map(parse_policy)
            .transpose()?
            .unwrap_or_default(),
        web: raw.web.map(parse_web).transpose()?.unwrap_or_default(),
        skills: raw
            .skills
            .map(parse_skills)
            .transpose()?
            .unwrap_or_default(),
        memory: raw.memory.map(parse_memory).transpose()?,
        llama_url_fallback: false,
    })
}

fn section_error(at: impl Into<String>, reason: impl Into<String>) -> AppConfigError {
    AppConfigError::Section {
        at: at.into(),
        reason: reason.into(),
    }
}

/// Имя незнакомого ключа, которое можно показать: строчные латинские буквы, цифры и `_`,
/// с буквы, не длиннее 24 символов. Ключи и токены известных форматов (`sk-…`, `ghp_…`
/// длиной 40, `AKIA…`, JWT) под это не подходят, и их имя не печатается (SEC-044).
fn shown_key(k: &str) -> Option<&str> {
    let ok = k.len() <= 24
        && k.starts_with(|c: char| c.is_ascii_lowercase())
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    ok.then_some(k)
}

/// Ошибка незнакомого ключа раздела `section`: путь — `section.<ключ>`, если имя можно
/// показать ([`shown_key`]), иначе только раздел.
fn unknown_key(section: &str, key: &str, expected: &str) -> AppConfigError {
    let at = match shown_key(key) {
        Some(k) => format!("{section}.{k}"),
        None => section.to_owned(),
    };
    section_error(at, format!("неизвестное поле; ожидается {expected}"))
}

fn table_at(at: &str, v: toml::Value) -> Result<toml::Table, AppConfigError> {
    match v {
        toml::Value::Table(t) => Ok(t),
        _ => Err(section_error(at, format!("ожидается таблица [{at}]"))),
    }
}

fn bool_at(at: &str, v: &toml::Value) -> Result<bool, AppConfigError> {
    v.as_bool()
        .ok_or_else(|| section_error(at, "ожидается true или false"))
}

/// Целое в `min..=max`.
fn int_at(at: &str, v: &toml::Value, min: i64, max: i64) -> Result<i64, AppConfigError> {
    match v.as_integer() {
        Some(n) if (min..=max).contains(&n) => Ok(n),
        Some(_) => Err(section_error(
            at,
            format!("ожидается целое от {min} до {max}"),
        )),
        None => Err(section_error(at, "ожидается целое число")),
    }
}

/// Раздел `[web]` (D107, D122): значения по умолчанию у отсутствующих ключей; незнакомый
/// ключ и неверный тип — ошибка с путём поля.
fn parse_web(v: toml::Value) -> Result<WebSettings, AppConfigError> {
    let mut out = WebSettings::default();
    for (key, value) in table_at("web", v)? {
        let at = format!("web.{key}");
        match key.as_str() {
            "enabled" => out.enabled = bool_at(&at, &value)?,
            "robots" => out.robots = bool_at(&at, &value)?,
            "max_bytes" => {
                let ceiling = i64::try_from(WEB_MAX_BYTES_CEILING).unwrap_or(i64::MAX);
                out.max_bytes = int_at(&at, &value, 1, ceiling)?.unsigned_abs();
            }
            "requests_per_minute" => {
                out.requests_per_minute =
                    u32::try_from(int_at(&at, &value, 1, i64::from(u32::MAX))?).unwrap_or(u32::MAX);
            }
            "ports" => out.ports = parse_ports(value)?,
            "search" => out.search = parse_search(value)?,
            other => {
                return Err(unknown_key(
                    "web",
                    other,
                    "enabled, robots, max_bytes, requests_per_minute, ports или [web.search]",
                ));
            }
        }
    }
    Ok(out)
}

/// `[web] ports`: непустой список портов 1–65535.
fn parse_ports(v: toml::Value) -> Result<Vec<u16>, AppConfigError> {
    let toml::Value::Array(items) = v else {
        return Err(section_error("web.ports", "ожидается список портов"));
    };
    if items.is_empty() {
        return Err(section_error(
            "web.ports",
            "пустой список: web_fetch не открыл бы ни одной страницы",
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let n = int_at(&format!("web.ports[{i}]"), p, 1, i64::from(u16::MAX))?;
            Ok(u16::try_from(n).unwrap_or(u16::MAX))
        })
        .collect()
}

/// Старые конфигурации с одним url выбирают SearXNG. Неполная настройка
/// собственного сервера не должна переключать поиск на внешний сервис.
fn parse_search(v: toml::Value) -> Result<Option<SearchSettings>, AppConfigError> {
    let mut provider = SEARXNG.to_owned();
    let mut url = None;
    let mut native = SearchSettings::BUILT_IN;
    let mut native_only = false;
    for (key, value) in table_at("web.search", v)? {
        match key.as_str() {
            "provider" => {
                let Some(p) = value.as_str() else {
                    return Err(section_error("web.search.provider", "ожидается строка"));
                };
                if !matches!(p, SEARXNG | DUCKDUCKGO | NATIVE_SEARCH | "off") {
                    let shown = shown_key(p).unwrap_or("(имя не показано)");
                    return Err(section_error(
                        "web.search.provider",
                        format!(
                            "unknown search provider {shown}; допустимы {DUCKDUCKGO}, {NATIVE_SEARCH}, {SEARXNG} и off"
                        ),
                    ));
                }
                provider = p.to_owned();
            }
            "url" => url = Some(parse_search_url(&value)?),
            "fallback" => {
                native_only = true;
                native.firecrawl = match value.as_str() {
                    Some("firecrawl") => true,
                    Some("off") => false,
                    _ => {
                        return Err(section_error(
                            "web.search.fallback",
                            "ожидается firecrawl или off",
                        ));
                    }
                };
            }
            "registries" | "project_index" => {
                native_only = true;
                let on = value.as_bool().ok_or_else(|| {
                    section_error(
                        "web.search",
                        "registries и project_index принимают true или false",
                    )
                })?;
                if key == "registries" {
                    native.registries = on;
                } else {
                    native.project_index = on;
                }
            }
            other => {
                return Err(unknown_key(
                    "web.search",
                    other,
                    "provider, url, fallback, registries или project_index",
                ));
            }
        }
    }
    if native_only && provider != NATIVE_SEARCH {
        return Err(section_error(
            "web.search",
            "fallback, registries и project_index допустимы только для native",
        ));
    }
    if provider != SEARXNG {
        if url.is_some() {
            return Err(section_error(
                "web.search.url",
                "адрес задаётся только для searxng",
            ));
        }
        return Ok((provider != "off").then(|| SearchSettings {
            native: if provider == NATIVE_SEARCH {
                native
            } else {
                Default::default()
            },
            provider,
            url: za_web::duckduckgo_url(),
        }));
    }
    let Some(url) = url else {
        tracing::warn!(
            key = "web.search.url",
            "[web.search] url is required: поиск не настроен, web_search не регистрируется"
        );
        return Ok(None);
    };
    Ok(Some(SearchSettings {
        provider,
        url,
        native: Default::default(),
    }))
}

/// Адрес экземпляра поставщика: значение в текст ошибки не попадает (в нём могут быть
/// учётные данные).
fn parse_search_url(v: &toml::Value) -> Result<url::Url, AppConfigError> {
    const AT: &str = "web.search.url";
    let Some(s) = v.as_str() else {
        return Err(section_error(AT, "ожидается строка с адресом"));
    };
    let u = url::Url::parse(s.trim())
        .map_err(|_| section_error(AT, "адрес не разбирается; пример: http://127.0.0.1:8888"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(section_error(AT, "только http или https"));
    }
    if u.host_str().is_none_or(str::is_empty) {
        return Err(section_error(AT, "в адресе нет хоста"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(section_error(
            AT,
            "учётные данные в адресе не допускаются (у SearXNG ключа нет)",
        ));
    }
    Ok(u)
}

/// Раздел `[skills]` (D114, D122): `enabled`, `dirs` (абсолютные пути, `~` и переменные
/// не раскрываются), `max_entries` (1–[`MAX_SKILL_ENTRIES`]).
fn parse_skills(v: toml::Value) -> Result<SkillsSettings, AppConfigError> {
    let mut out = SkillsSettings::default();
    for (key, value) in table_at("skills", v)? {
        let at = format!("skills.{key}");
        match key.as_str() {
            "enabled" => out.enabled = bool_at(&at, &value)?,
            "dirs" => out.dirs = parse_skill_dirs(value)?,
            "max_entries" => {
                let n = int_at(&at, &value, 1, MAX_SKILL_ENTRIES as i64)?;
                out.max_entries = usize::try_from(n).unwrap_or(MAX_SKILL_ENTRIES);
            }
            other => {
                return Err(unknown_key(
                    "skills",
                    other,
                    "enabled, dirs или max_entries",
                ));
            }
        }
    }
    Ok(out)
}

/// Раздел `[memory]` глобальной конфигурации (D134, D152): `url` обязателен (`http` или
/// `https` с хостом, без учётных данных, запроса и фрагмента), `machine` — имя для
/// `X-Zam-Machine` (до 128 печатных символов), `enabled` (по умолчанию `true`). Незнакомый
/// ключ и неверный тип — ошибка с путём поля; значения адреса и машины в текст не попадают.
fn parse_memory(v: toml::Value) -> Result<MemoryConfig, AppConfigError> {
    let mut url = None;
    let mut machine = None;
    let mut enabled = true;
    for (key, value) in table_at("memory", v)? {
        let at = format!("memory.{key}");
        match key.as_str() {
            "url" => {
                let Some(s) = value.as_str() else {
                    return Err(section_error(at, "ожидается строка с адресом"));
                };
                za_memory::config::base_url(s).map_err(memory_error)?;
                url = Some(s.trim().to_owned());
            }
            "machine" => {
                let Some(s) = value.as_str() else {
                    return Err(section_error(at, "ожидается строка"));
                };
                machine = Some(
                    za_memory::config::check_attrib(s).map_err(|why| section_error(&at, why))?,
                );
            }
            "enabled" => enabled = bool_at(&at, &value)?,
            other => return Err(unknown_key("memory", other, "url, machine или enabled")),
        }
    }
    let Some(url) = url else {
        return Err(section_error(
            "memory.url",
            "нужен адрес сервера памяти (пример: http://127.0.0.1:7700); без памяти — уберите раздел [memory]",
        ));
    };
    Ok(MemoryConfig {
        url,
        machine,
        enabled,
    })
}

/// Ошибка проверки `[memory]` из `za-memory` — как ошибка раздела: путь поля и причина —
/// методами ошибки, не разбором её текста (M7 ревью задачи 2); без поля — раздел `memory`.
fn memory_error(e: za_memory::ConfigError) -> AppConfigError {
    match e.field() {
        Some(at) => section_error(at, e.reason()),
        None => section_error("memory", e.to_string()),
    }
}

/// `[skills] dirs`: абсолютные пути каталогов `extra` (как пути грантов, D78).
fn parse_skill_dirs(v: toml::Value) -> Result<Vec<PathBuf>, AppConfigError> {
    let toml::Value::Array(items) = v else {
        return Err(section_error("skills.dirs", "ожидается список путей"));
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let at = format!("skills.dirs[{i}]");
            let Some(s) = item.as_str() else {
                return Err(section_error(at, "ожидается строка с путём"));
            };
            if s.trim().is_empty() {
                return Err(section_error(at, "пустой путь"));
            }
            if s.starts_with(['~', '$', '%']) {
                return Err(section_error(
                    at,
                    "`~` и переменные окружения не раскрываются: укажите полный путь",
                ));
            }
            let p = PathBuf::from(s);
            if !p.is_absolute() {
                return Err(section_error(at, "нужен абсолютный путь"));
            }
            Ok(p)
        })
        .collect()
}

/// Поля `[policy]`, `[[policy.rules]]` и `[[policy.grants]]`: только эти имена ошибка
/// называет (белый список, как у [`ConfigParseError`]: ключ TOML может оказаться секретом).
const POLICY_FIELDS: &[&str] = &[
    "allow_bypass",
    "rules",
    "grants",
    "action",
    "tool",
    "path",
    "command",
    "domain",
    "mode",
    "reason",
];

fn policy_error(at: impl Into<String>, reason: impl Into<String>) -> AppConfigError {
    AppConfigError::Policy {
        at: at.into(),
        reason: reason.into(),
    }
}

/// Разбор таблицы `[policy]` с путём поля в ошибке (`policy.rules[1]`, `policy.grants[0]`).
fn parse_policy(v: toml::Value) -> Result<PolicyConfig, AppConfigError> {
    let toml::Value::Table(t) = v else {
        return Err(policy_error("policy", "ожидается таблица [policy]"));
    };
    let mut out = PolicyConfig::default();
    for (key, value) in t {
        match key.as_str() {
            "allow_bypass" => match value {
                toml::Value::Boolean(b) => out.allow_bypass = b,
                _ => {
                    return Err(policy_error(
                        "policy.allow_bypass",
                        "ожидается true или false",
                    ));
                }
            },
            "rules" => out.rules = parse_items::<Rule>("rules", value)?,
            "grants" => out.grants = parse_items::<GrantConfig>("grants", value)?,
            other => {
                return Err(policy_error(
                    "policy",
                    format!(
                        "{}; ожидается allow_bypass, [[policy.rules]] или [[policy.grants]]",
                        unknown_field(other)
                    ),
                ));
            }
        }
    }
    Ok(out)
}

/// Массив таблиц `[[policy.<name>]]`: каждая разбирается отдельно, ошибка — с индексом.
fn parse_items<T: serde::de::DeserializeOwned>(
    name: &str,
    value: toml::Value,
) -> Result<Vec<T>, AppConfigError> {
    let toml::Value::Array(items) = value else {
        return Err(policy_error(
            format!("policy.{name}"),
            format!("ожидается массив таблиц [[policy.{name}]]"),
        ));
    };
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            item.try_into::<T>()
                .map_err(|e| policy_error(format!("policy.{name}[{i}]"), de_reason(e.message())))
        })
        .collect()
}

/// «Неизвестное поле» с именем из [`POLICY_FIELDS`] или без имени.
fn unknown_field(name: &str) -> String {
    match POLICY_FIELDS.iter().find(|f| **f == name) {
        Some(f) => format!("неизвестное поле `{f}`"),
        None => "неизвестное поле".to_owned(),
    }
}

/// Причина ошибки разбора правила или гранта по началу сообщения serde. Значения
/// пользователя не выводятся, имена полей — только из [`POLICY_FIELDS`].
fn de_reason(message: &str) -> String {
    let m = message.trim_start();
    let name = |rest: &str| rest.split('`').next().unwrap_or("").to_owned();
    if let Some(rest) = m.strip_prefix("unknown field `") {
        return format!(
            "{}; поля правила: action, tool, path, command, domain; поля гранта: path, mode, reason",
            unknown_field(&name(rest))
        );
    }
    if let Some(rest) = m.strip_prefix("missing field `") {
        let n = name(rest);
        return match POLICY_FIELDS.iter().find(|f| **f == n) {
            Some(f) => format!("нет обязательного поля `{f}`"),
            None => "нет обязательного поля".to_owned(),
        };
    }
    if m.starts_with("unknown variant") {
        return "неизвестное значение: action — allow, ask или deny; mode — ro или rw".to_owned();
    }
    if m.starts_with("duplicate") {
        return "поле задано дважды".to_owned();
    }
    if m.starts_with("invalid type") {
        return "неверный тип значения".to_owned();
    }
    "ошибка разбора".to_owned()
}

/// Проверка значений: `[models]` (ссылки, D24, D25), `[resources]`, `[budgets.run]`,
/// `[context]` и `[policy]`.
pub fn validate(cfg: &AgentConfig) -> Result<(), AppConfigError> {
    cfg.resources
        .validate()
        .map_err(AppConfigError::Resources)?;
    validate_budget(&cfg.budgets.run)?;
    cfg.context.validate().map_err(AppConfigError::Context)?;
    validate_policy(&cfg.policy)?;
    if let Some(m) = &cfg.models {
        // Предупреждения (D34) печатает `Gateway::start` и показывают `models`, `doctor`.
        m.validate().map_err(AppConfigError::Models)?;
    }
    if let Some(advisor) = cfg.advisor.as_ref().filter(|a| a.enabled)
        && cfg
            .models
            .as_ref()
            .and_then(|m| m.endpoint(&advisor.endpoint))
            .is_none()
    {
        return Err(section_error(
            "advisor.endpoint",
            "Select an existing model profile.",
        ));
    }
    if let Some(router) = cfg.skill_router.as_ref().filter(|r| r.enabled) {
        let endpoint = cfg
            .models
            .as_ref()
            .and_then(|m| m.endpoint(&router.endpoint));
        if !endpoint.is_some_and(local_router) {
            return Err(section_error(
                "skill_router.endpoint",
                "Choose a keyless local llama.cpp profile at http://127.0.0.1:PORT without a proxy.",
            ));
        }
    }
    Ok(())
}

impl AgentConfig {
    pub(crate) fn local_images(&self, id: &EndpointId) -> bool {
        self.models
            .as_ref()
            .and_then(|m| m.endpoint(id))
            .is_some_and(|ep| {
                ep.host_is_local() && ep.pool() == za_llm::PoolKind::Local && ep.zam_proxy.is_none()
            })
    }

    pub(crate) fn local_skill_router(&self, primary: &EndpointId) -> Option<EndpointId> {
        let profile = self
            .skill_router
            .as_ref()
            .filter(|r| r.enabled && &r.endpoint != primary)?;
        let models = self.models.as_ref()?;
        let aux = models
            .endpoint(&profile.endpoint)
            .filter(|e| local_router(e))?;
        let main = models.endpoint(primary)?;
        let url = url::Url::parse(&main.effective_base_url()).ok()?;
        let target = url::Url::parse(&aux.effective_base_url()).ok()?;
        let same_server = url.port_or_known_default() == target.port_or_known_default()
            && url
                .host_str()
                .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "[::1]"));
        (!same_server).then(|| profile.endpoint.clone())
    }
}

pub(crate) fn local_router(ep: &EndpointConfig) -> bool {
    ep.backend == BackendKind::LlamaCpp
        && ep.key_ref.is_none()
        && ep.zam_proxy.is_none()
        && url::Url::parse(&ep.effective_base_url()).is_ok_and(|url| {
            url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_some_and(|p| p > 0)
                && matches!(url.path(), "/" | "/v1" | "/v1/")
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

/// Пределы `[budgets.run]`: дробный `usd` — конечный и не отрицательный (NaN молча
/// снял бы предел: `x > NaN` всегда ложно). Нулевой предел допустим — «запрещено
/// сразу». Целые поля отрицательными быть не могут: их отвергает разбор.
fn validate_budget(b: &Budget) -> Result<(), AppConfigError> {
    let Some(usd) = b.usd else {
        return Ok(());
    };
    let reason = if !usd.is_finite() {
        "должно быть конечным числом"
    } else if usd < 0.0 {
        "не может быть отрицательным"
    } else {
        return Ok(());
    };
    Err(AppConfigError::Budget {
        field: "usd",
        reason,
    })
}

/// `[policy]`: правила собираются в снимок (поле, шаблон, `..`), путь гранта — абсолютный
/// (`~` и переменные не раскрываются, относительный путь неоднозначен).
fn validate_policy(p: &PolicyConfig) -> Result<(), AppConfigError> {
    PolicySnapshot::build(p, None).map_err(AppConfigError::PolicyRules)?;
    for (i, g) in p.grants.iter().enumerate() {
        let at = format!("policy.grants[{i}].path");
        let shown = g.path.to_string_lossy();
        if shown.trim().is_empty() {
            return Err(policy_error(at, "пустой путь"));
        }
        if shown.starts_with(['~', '$', '%']) {
            return Err(policy_error(
                at,
                "`~` и переменные окружения не раскрываются: укажите полный путь",
            ));
        }
        if !g.path.is_absolute() {
            return Err(policy_error(at, "нужен абсолютный путь"));
        }
    }
    Ok(())
}

/// Один локальный эндпоинт llama.cpp по `LLAMA_URL`.
pub(crate) fn llama_url_models(url: &str) -> ModelsConfig {
    let id = EndpointId(LLAMA_URL_ENDPOINT.to_owned());
    ModelsConfig {
        default: Some(id.clone()),
        endpoints: vec![EndpointConfig {
            id,
            backend: BackendKind::LlamaCpp,
            base_url: Some(url.to_owned()),
            model: None,
            key_ref: None,
            zam_proxy: None,
            pool: None,
            max_parallel: None,
            context_tokens: None,
            daily_budget_usd: None,
            price: None,
            reasoning: None,
        }],
        roles: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Чтение файла и `LLAMA_URL` — в `tests/config.rs` (нужен `CARGO_TARGET_TMPDIR`).

    #[test]
    fn llama_url_models_are_local_default() {
        let m = llama_url_models("http://127.0.0.1:8080");
        assert_eq!(m.default, Some(EndpointId("local".into())));
        assert_eq!(m.endpoints.len(), 1);
        assert_eq!(m.endpoints[0].backend, BackendKind::LlamaCpp);
        assert!(m.validate().is_ok());
    }

    #[test]
    fn resources_are_validated() {
        let e = parse_config("[resources]\nhysteresis = 2.0\n")
            .and_then(|c| validate(&c).map(|_| c))
            .unwrap_err();
        assert!(matches!(e, AppConfigError::Resources(_)), "{e}");
        assert!(e.to_string().contains("resources.hysteresis"), "{e}");
    }

    #[test]
    fn parse_errors_never_show_source() {
        const KEY: &str = "sk-unit-secret-1";
        for src in [
            format!("[models]\n[[models.endpoints]]\nid = \"c\"\napi_key = \"{KEY}\"\n"),
            format!("[models]\n[[models.endpoints]]\nid = \"c\"\napi_key = \"{KEY}\n"),
            format!("[resources]\nnvidia_smi = \"{KEY}\" ]]\n"),
            format!("{KEY} = 1\n"),
        ] {
            let e = parse_config(&src).unwrap_err();
            let shown = format!("{e} {e:?}");
            assert!(!shown.contains(KEY), "{shown}");
            assert!(shown.contains("строка"), "{shown}");
        }
    }

    #[test]
    fn unknown_top_level_section_is_error() {
        // Опечатка раздела молча сняла бы все пределы: `deny_unknown_fields` у `AgentConfig`.
        const SRC: &str = "[budget.run]\nsteps = 2\n";
        let e = parse_config(SRC).unwrap_err();
        assert!(matches!(e, AppConfigError::Parse(_)), "{e}");
        let shown = format!("{e} {e:?}");
        assert!(!shown.contains("steps = 2"), "{shown}");
        assert!(matches!(
            parse_config("[nosuch]\nx = 1\n"),
            Err(AppConfigError::Parse(_))
        ));
    }

    #[test]
    fn budget_values_are_validated() {
        for (src, ok) in [
            ("[budgets.run]\nusd = nan\n", false),
            ("[budgets.run]\nusd = inf\n", false),
            ("[budgets.run]\nusd = -0.5\n", false),
            ("[budgets.run]\nusd = 0.0\nsteps = 0\ntokens = 0\n", true),
            ("[budgets.run]\nusd = 1.5\n", true),
        ] {
            let r = parse_config(src).and_then(|c| validate(&c));
            assert_eq!(r.is_ok(), ok, "{src}: {r:?}");
            if let Err(e) = r {
                assert!(
                    matches!(e, AppConfigError::Budget { field: "usd", .. }),
                    "{e}"
                );
                assert!(e.to_string().contains("budgets.run.usd"), "{e}");
            }
        }
        // Отрицательный целый предел отвергает разбор.
        assert!(matches!(
            parse_config("[budgets.run]\nsteps = -1\n"),
            Err(AppConfigError::Parse(_))
        ));
    }

    #[test]
    fn budget_field_named_in_parse_error() {
        // Имя поля бюджета — в белом списке: ошибка разбора называет его (здесь предел
        // стоит в `[budgets]`, а не в `[budgets.run]`).
        let e = parse_config("[budgets]\nsteps = 2\n").unwrap_err();
        let AppConfigError::Parse(p) = &e else {
            panic!("{e}");
        };
        assert_eq!(p.field, Some("steps"), "{e}");
    }

    /// Разбор и проверка значений; ошибка — текстом.
    fn policy_err(src: &str) -> String {
        match parse_config(src).and_then(|c| validate(&c)) {
            Ok(()) => panic!("ожидалась ошибка: {src}"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn policy_section_parses() {
        let grant_path = if cfg!(windows) { "D:/data" } else { "/data" };
        let src = format!(
            "[policy]\nallow_bypass = true\n\n[[policy.rules]]\naction = \"deny\"\ncommand = \"git push*\"\n\n\
             [[policy.rules]]\naction = \"allow\"\ntool = \"bash\"\ncommand = \"cargo test\"\n\n\
             [[policy.grants]]\npath = \"{grant_path}\"\nmode = \"rw\"\nreason = \"датасет\"\n\n\
             [[policy.grants]]\npath = \"{grant_path}/ro\"\n"
        );
        let cfg = parse_config(&src).unwrap();
        validate(&cfg).unwrap();
        let p = &cfg.policy;
        assert!(p.allow_bypass);
        assert_eq!(p.rules.len(), 2);
        assert_eq!(p.rules[0].action, za_agent::RuleAction::Deny);
        assert_eq!(p.rules[1].tool.as_deref(), Some("bash"));
        assert_eq!(p.grants[0].mode, za_agent::GrantMode::Rw);
        assert_eq!(p.grants[0].reason, "датасет");
        assert_eq!(p.grants[1].mode, za_agent::GrantMode::Ro);
        // Без раздела — пустая политика, bypass выключен.
        assert_eq!(parse_config("").unwrap().policy, PolicyConfig::default());
    }

    #[test]
    fn policy_unknown_rule_field_names_path() {
        let e = policy_err("[[policy.rules]]\naction = \"deny\"\ntol = \"bash\"\n");
        assert!(e.contains("policy.rules[0]"), "{e}");
        assert!(e.contains("неизвестное поле"), "{e}");
        // Второе правило — свой индекс; известное имя поля называется.
        let e = policy_err(
            "[[policy.rules]]\naction = \"deny\"\ntool = \"x\"\n[[policy.rules]]\naction = \"ask\"\nmode = \"rw\"\n",
        );
        assert!(
            e.contains("policy.rules[1]: неизвестное поле `mode`"),
            "{e}"
        );
        // Незнакомое имя (возможно, секрет) не выводится.
        let key = ["sk", "policytest", "0123456789"].join("-");
        let e = policy_err(&format!(
            "[[policy.rules]]\naction = \"deny\"\n\"{key}\" = 1\n"
        ));
        assert!(!e.contains(&key), "{e}");
        let e = policy_err(&format!("[policy]\n\"{key}\" = 1\n"));
        assert!(e.contains("policy: неизвестное поле;"), "{e}");
        assert!(!e.contains(&key), "{e}");
    }

    #[test]
    fn policy_values_are_checked() {
        for (src, want) in [
            (
                "[[policy.rules]]\naction = \"permit\"\ntool = \"x\"\n",
                "policy.rules[0]: неизвестное значение",
            ),
            (
                "[[policy.rules]]\ntool = \"x\"\n",
                "policy.rules[0]: нет обязательного поля `action`",
            ),
            (
                "[[policy.rules]]\naction = \"deny\"\n",
                "policy.rules[0]: нужно хотя бы одно поле tool, path, command или domain",
            ),
            (
                "[[policy.rules]]\naction = \"deny\"\ncommand = \"[\"\n",
                "policy.rules[0].command: неверный шаблон",
            ),
            (
                "[[policy.rules]]\naction = \"allow\"\npath = \"/a/../**\"\n",
                "policy.rules[0].path: неверный шаблон",
            ),
            (
                "[[policy.rules]]\naction = \"deny\"\ntool = 1\n",
                "policy.rules[0]: неверный тип значения",
            ),
            (
                "[policy]\nallow_bypass = \"yes\"\n",
                "policy.allow_bypass: ожидается true или false",
            ),
            ("[policy]\nrules = 1\n", "policy.rules: ожидается массив"),
            (
                "[[policy.grants]]\npath = \"data\"\n",
                "policy.grants[0].path: нужен абсолютный путь",
            ),
            (
                "[[policy.grants]]\npath = \"~/data\"\n",
                "policy.grants[0].path: `~`",
            ),
            (
                "[[policy.grants]]\npath = \"\"\n",
                "policy.grants[0].path: пустой путь",
            ),
            (
                "[[policy.grants]]\nmode = \"rw\"\n",
                "policy.grants[0]: нет обязательного поля `path`",
            ),
            (
                "[[policy.grants]]\npath = \"/x\"\nmode = \"wr\"\n",
                "policy.grants[0]: неизвестное значение",
            ),
        ] {
            let e = policy_err(src);
            assert!(e.contains(want), "{src}: {e}");
            assert!(e.starts_with(CONFIG_FILE), "{e}");
        }
    }

    #[test]
    fn unknown_budgets_field_is_error() {
        // `[budgets]` известен с задачи 13: незнакомый ключ в нём — тоже ошибка разбора.
        assert!(matches!(
            parse_config("[budgets]\nx = 1\n"),
            Err(AppConfigError::Parse(_))
        ));
    }
}
