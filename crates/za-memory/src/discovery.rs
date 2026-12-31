//! Обнаружение сервера памяти и проверки статуса (R1-M D136; MEM-007, MEM-010, MEM-011).
//!
//! - **Путь** — `GET /api/v1/health` без токена: корневой `/health` отдаёт HTML WebUI, и
//!   ответ не JSON — L0 с причиной `not a ZeroAIMemory API`.
//! - **Уровни** — по флагам, номер версии ни с чем не сравнивается (только печатается):
//!   L0 — нет ответа или не ZAM; L1 — нет `features` (`0.0.10-m5.7`); L2 — в `features` есть
//!   `m6` (`0.0.11-m6`, `0.0.12-m6.5` и новее). Неизвестные флаги и поля пропускаются
//!   разбором и сохраняются в [`ServerInfo::features`] (`api-compat.md` ZAM).
//! - **Статус** ([`status`]) — для `doctor` и `memory status`: токен (`GET /api/v1/spaces`),
//!   решение (`GET /api/v1/solutions/{guid}`), личный Vault (`GET /api/v1/spaces/knowledge/
//!   vault`, поле `locked`) и выключенные типы подсказок (`hooks` ответа `POST /api/v1/recall
//!   {event: "session_start", record: false, budget_tokens: 1}` без сессии — ни отметок
//!   показа, ни учёта). Несовместимость или недоступность сервера агента не останавливает
//!   (MEM-011): статус только описывает. Не проверенное — не «всё хорошо»: Vault без
//!   булева `locked` — [`VaultState::Unchecked`], подсказки без `hooks` или с ошибкой
//!   `/recall` — [`MemoryStatus::hooks_unchecked`] (M2 ревью задачи 2).

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::{ErrorKind, ZamError};
use crate::transport::{Ctx, Method, NOT_ZAM_TITLE, STATUS_LIMIT, VAULT_LIMIT, ZamClient};

/// Флаг выпуска M6 в `features` — признак уровня L2.
pub const FEATURE_M6: &str = "m6";

/// Переключатели пользователя из ответа `session_start` в порядке сервера.
pub const RECALL_HOOKS: [&str; 10] = [
    "session_start",
    "prompt",
    "pre_tool",
    "post_tool",
    "checkpoint",
    "subagent_start",
    "file_context",
    "session_journal",
    "recovery",
    "code_map",
];

/// Уровень памяти (D136): L2 и L3 части 04 на `0.0.11-m6` слились.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Нет ответа или не ZAM: агент работает без памяти.
    L0,
    /// Сервер без `features` (`0.0.10-m5.7`).
    L1,
    /// В `features` есть `m6`.
    L2,
}

impl Level {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
        }
    }
}

/// Что сервер сообщил о себе в `/api/v1/health`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub version: String,
    pub git: Option<String>,
    /// Все строковые флаги `features`, в том числе неизвестные клиенту.
    pub features: BTreeSet<String>,
    pub tokenizer_id: Option<String>,
    pub token_counter: Option<String>,
}

impl ServerInfo {
    /// Есть ли флаг `name`.
    pub fn has(&self, name: &str) -> bool {
        self.features.contains(name)
    }
}

/// Итог обнаружения.
///
/// Инвариант полей (M12 ревью задачи 2): `level == L0` ⇔ `info.is_none()` ⇔
/// `reason.is_some()` ⇔ `error.is_some()`. У L1 и L2 есть только `info`; у L0 — только
/// причина текстом (`reason`, для людей) и видом (`error`, для порта: повторная проба по
/// `Offline`, `Timeout`, `Interrupted`, 5xx — D137). Значения строят только [`from_health`] и
/// ошибка обнаружения; при следующей правке интерфейса поля L0 можно свернуть в одно
/// `l0: Option<(ErrorKind, String)>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub level: Level,
    /// Ответ сервера; у L0 — `None`.
    pub info: Option<ServerInfo>,
    /// Почему L0: текст ошибки (`not a ZeroAIMemory API`, нет соединения, код 5xx).
    pub reason: Option<String>,
    /// Вид ошибки L0 (`Offline`, `Timeout`, `NotZam`, `Server` …): по нему порт решает о
    /// повторной пробе (D137).
    pub error: Option<ErrorKind>,
}

impl Discovery {
    fn l0(e: &ZamError) -> Self {
        Self {
            level: Level::L0,
            info: None,
            reason: Some(e.to_string()),
            error: Some(e.kind),
        }
    }
}

/// `GET /api/v1/health` без токена (срок `HEALTH_LIMIT`, 3 с) и уровень по флагам.
pub async fn discover(c: &ZamClient) -> Discovery {
    match c.health().await {
        Ok(v) => from_health(&v),
        Err(e) => {
            tracing::debug!(error = %e, "память: /api/v1/health без ответа ZAM");
            Discovery::l0(&e)
        }
    }
}

/// Bounded recovery on interactive startup, before committing to offline mode.
pub async fn discover_for_start(c: &ZamClient) -> Discovery {
    use crate::transport::{HEALTH_LIMIT, HEALTH_PATH};
    match c
        .probe_json(HEALTH_PATH, &Ctx::default(), HEALTH_LIMIT, false)
        .await
    {
        Ok(v) => from_health(&v),
        Err(e) => Discovery::l0(&e),
    }
}

/// Уровень по телу `/api/v1/health`: нет строки `version` — не ZAM (L0); нет `features` —
/// L1; есть `m6` — L2; список флагов без `m6` — L1 (консервативно). Не строки в `features`
/// и незнакомые поля пропускаются.
pub fn from_health(v: &Value) -> Discovery {
    let str_of = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let Some(version) = str_of("version").filter(|s| !s.trim().is_empty()) else {
        return Discovery::l0(&ZamError::new(ErrorKind::NotZam, NOT_ZAM_TITLE));
    };
    let features: Option<BTreeSet<String>> = v.get("features").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    });
    let level = match &features {
        Some(f) if f.contains(FEATURE_M6) => Level::L2,
        _ => Level::L1,
    };
    Discovery {
        level,
        info: Some(ServerInfo {
            version,
            git: str_of("git"),
            features: features.unwrap_or_default(),
            tokenizer_id: str_of("tokenizer_id"),
            token_counter: str_of("token_counter"),
        }),
        reason: None,
        error: None,
    }
}

/// Токен памяти по `GET /api/v1/spaces`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenState {
    /// `ZA_MEMORY_TOKEN` не задан.
    NotSet,
    Accepted,
    /// 401: неверен или отозван.
    Rejected,
    /// 429: проверка отложена (`Retry-After`).
    RateLimited(Option<Duration>),
    /// Не проверен: причина.
    Unchecked(String),
}

/// Safe reason codes for UI and CLI. Never log the body returned by a proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolutionIssue {
    ListedButMissing,
    ListingUnavailable,
    UnexpectedResponse,
    Timeout,
    Network,
    Busy,
    Token,
    Server,
}

impl SolutionIssue {
    pub fn code(self) -> &'static str {
        match self {
            Self::ListedButMissing => "listed_but_missing",
            Self::ListingUnavailable => "listing_unavailable",
            Self::UnexpectedResponse => "unexpected_response",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::Busy => "busy",
            Self::Token => "token_rejected",
            Self::Server => "server_error",
        }
    }
}

/// Привязка к решению проекта по `GET /api/v1/solutions/{guid}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolutionState {
    /// Проект не привязан к решению.
    NotBound,
    /// Доступно: имя, роль (`owner`, `member`, `admin`) и доступ (`rw`, `ro`).
    Bound {
        name: String,
        role: String,
        access: String,
    },
    /// 403: подробность сервера (`solution-access`: ждёт, отклонён, отозван).
    Forbidden(String),
    /// 404: решения нет у пользователя токена.
    NotFound,
    Unavailable(SolutionIssue),
    Unchecked(String),
}

/// Личный Vault (`knowledge`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultState {
    /// `locked: false` в ответе списка.
    Unlocked,
    /// Заблокирован (`locked: true`): причина сервера.
    Locked(String),
    /// Не проверен: причина (ошибка запроса, токен не принят, в ответе нет булева `locked`).
    /// «Не проверено» — не «открыт» (M2 ревью задачи 2).
    Unchecked(String),
}

/// Статус памяти для `doctor` и `memory status` (D136).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryStatus {
    pub discovery: Discovery,
    pub token: TokenState,
    pub solution: SolutionState,
    pub vault: VaultState,
    /// Выключенные у пользователя типы подсказок из [`RECALL_HOOKS`] (`hooks.<тип> = false`).
    /// Значим только при `hooks_unchecked == None`.
    pub hooks_off: Vec<String>,
    /// Подсказки не проверены: причина (`/recall` не удался, в ответе нет `hooks`, токен не
    /// принят, сервер недоступен). Пустой `hooks_off` тогда ничего не значит (M2 ревью
    /// задачи 2).
    pub hooks_unchecked: Option<String>,
}

/// Обнаружение и проверки статуса: без ответа ZAM и без токена — только обнаружение;
/// токен не принят — решение, Vault и подсказки не проверяются; иначе три проверки идут
/// параллельно. `solution` — GUID решения проекта (`None` — не привязан).
pub async fn status(c: &ZamClient, solution: Option<&str>) -> MemoryStatus {
    let discovery = discover_for_start(c).await;
    let unchecked = |why: &str| MemoryStatus {
        discovery: discovery.clone(),
        token: if c.has_token() {
            TokenState::Unchecked(why.to_owned())
        } else {
            TokenState::NotSet
        },
        solution: SolutionState::Unchecked(why.to_owned()),
        vault: VaultState::Unchecked(why.to_owned()),
        hooks_off: Vec::new(),
        hooks_unchecked: Some(why.to_owned()),
    };
    if discovery.level == Level::L0 {
        return unchecked("сервер памяти недоступен");
    }
    if !c.has_token() {
        return unchecked("токен не задан (ZA_MEMORY_TOKEN)");
    }
    let identity = match token_info(c, solution).await {
        Ok(info) => info,
        Err(token) => {
            return MemoryStatus {
                token,
                ..unchecked("токен не принят")
            };
        }
    };
    let token = TokenState::Accepted;
    let (solution, vault, hooks) =
        tokio::join!(check_solution(c, solution), check_vault(c), check_hooks(c));
    let solution = identity.reconcile(solution);
    let (hooks_off, hooks_unchecked) = match hooks {
        Ok(off) => (off, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    MemoryStatus {
        discovery,
        token,
        solution,
        vault,
        hooks_off,
        hooks_unchecked,
    }
}

/// Проверяет токен без привязки решения, запросов к Vault и вызова хуков.
pub async fn check_token(c: &ZamClient) -> TokenState {
    match token_info(c, None).await {
        Ok(_) => TokenState::Accepted,
        Err(state) => state,
    }
}

/// Display hints only. Keep the account out of logs, dialogue and model context.
/// A listing must never be used to authorize reads or writes.
pub struct TokenInfo {
    pub account: Option<String>,
    pub listed: Option<bool>,
}

impl TokenInfo {
    /// A positive listing can clarify a contradictory 404, never grant access.
    pub fn reconcile(&self, detail: SolutionState) -> SolutionState {
        match (self.listed, detail) {
            (
                Some(true),
                SolutionState::NotFound
                | SolutionState::Unavailable(SolutionIssue::ListingUnavailable),
            ) => SolutionState::Unavailable(SolutionIssue::ListedButMissing),
            (_, state) => state,
        }
    }
}

/// Compare locally. Even when testing a different server, do not send the project ID.
pub async fn token_info(c: &ZamClient, solution: Option<&str>) -> Result<TokenInfo, TokenState> {
    let v = c
        .probe_json("/api/v1/spaces", &Ctx::default(), STATUS_LIMIT, false)
        .await
        .map_err(|e| match e.kind {
            ErrorKind::Auth => TokenState::Rejected,
            ErrorKind::RateLimited => TokenState::RateLimited(e.retry_after),
            _ => TokenState::Unchecked(e.to_string()),
        })?;
    let account = v["user"]["name"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s.to_ascii_lowercase().contains("zam_")
                && s.chars()
                    .all(|c| c.is_alphanumeric() || " ._@-".contains(c))
        })
        .map(str::to_owned);
    let listed = solution.and_then(|id| listing(v["spaces"].as_array(), id, true));
    Ok(TokenInfo { account, listed })
}

// Only a complete listing proves absence. Personal and team spaces do not have a GUID.
fn listing(rows: Option<&Vec<Value>>, id: &str, spaces: bool) -> Option<bool> {
    let mut complete = true;
    for row in rows? {
        if spaces
            && row["agent_solution_id"].is_null()
            && matches!(
                row["kind"].as_str(),
                Some("rules" | "human" | "knowledge" | "team")
            )
        {
            continue;
        }
        match row["agent_solution_id"].as_str() {
            Some(guid) if guid.eq_ignore_ascii_case(id) => return Some(true),
            Some(guid) if crate::scope::is_guid(guid) => {}
            _ => complete = false,
        }
    }
    complete.then_some(false)
}

/// GUID решения в пути: только буквы, цифры и `-` (UUID), иначе запрос не идёт.
fn guid_ok(g: &str) -> bool {
    !g.is_empty() && g.len() <= 64 && g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Older servers report membership only. A token can narrow that grant.
pub(crate) fn solution_access(v: &Value, id: &str) -> Option<&'static str> {
    if !v["agent_solution_id"].as_str()?.eq_ignore_ascii_case(id) {
        return None;
    }
    let role = v["access"].as_str()?;
    let effective = match v.get("effective_access") {
        None => role,
        Some(value) => value.as_str()?,
    };
    match (role, effective) {
        ("rw", "rw") => Some("rw"),
        ("ro", "ro" | "rw") | ("rw", "ro") => Some("ro"),
        _ => None,
    }
}

#[test]
fn effective_access_can_only_restrict_the_matching_solution() {
    let mut v = serde_json::json!({"agent_solution_id":"A","access":"rw"});
    assert_eq!(solution_access(&v, "a"), Some("rw"));
    assert_eq!(solution_access(&v, "b"), None);
    for bad in [Value::Null, Value::Bool(true), Value::from("unknown")] {
        v["effective_access"] = bad;
        assert_eq!(solution_access(&v, "a"), None);
    }
    v["effective_access"] = Value::from("rw");
    assert_eq!(solution_access(&v, "a"), Some("rw"));
    v["effective_access"] = Value::from("ro");
    assert_eq!(solution_access(&v, "a"), Some("ro"));
    v["access"] = Value::from("ro");
    assert_eq!(solution_access(&v, "a"), Some("ro"));
    v["effective_access"] = Value::from("rw");
    assert_eq!(solution_access(&v, "a"), Some("ro"));
    v["access"] = Value::Null;
    assert_eq!(solution_access(&v, "a"), None);
}

/// Проверка привязки и прав на одно решение без открытия сессии.
pub async fn check_solution(c: &ZamClient, solution: Option<&str>) -> SolutionState {
    let Some(g) = solution else {
        return SolutionState::NotBound;
    };
    if !guid_ok(g) {
        return SolutionState::Unchecked("GUID решения недопустимого вида".to_owned());
    }
    let path = format!("/api/v1/solutions/{g}");
    let ctx = Ctx::default();
    let response = c.probe_json(&path, &ctx, STATUS_LIMIT, true).await;
    use SolutionIssue as Issue;
    match response {
        Ok(v) => {
            let Some(access) = solution_access(&v, g) else {
                return SolutionState::Unchecked(
                    "Сервер не подтвердил идентификатор или права решения".to_owned(),
                );
            };
            let s = |k: &str| {
                v.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            SolutionState::Bound {
                name: s("name"),
                role: s("role"),
                access: access.to_owned(),
            }
        }
        Err(e) => match e.kind {
            ErrorKind::Forbidden => SolutionState::Forbidden(if e.detail.is_empty() {
                e.title
            } else {
                e.detail
            }),
            ErrorKind::NotFound => {
                // A directory listing can diagnose mismatched routes. It cannot
                // authorize access, even if the role in the listing says "rw".
                let data = c
                    .probe_json("/api/v1/solutions", &ctx, STATUS_LIMIT, false)
                    .await;
                match listing(data.as_ref().ok().and_then(Value::as_array), g, false) {
                    Some(true) => SolutionState::Unavailable(Issue::ListedButMissing),
                    _ if e.problem_type.as_deref() != Some("about:blank") => {
                        SolutionState::Unavailable(Issue::UnexpectedResponse)
                    }
                    Some(false) => SolutionState::NotFound,
                    None => SolutionState::Unavailable(Issue::ListingUnavailable),
                }
            }
            ErrorKind::Timeout | ErrorKind::RequestTimeout => {
                SolutionState::Unavailable(Issue::Timeout)
            }
            ErrorKind::Offline | ErrorKind::Interrupted => {
                SolutionState::Unavailable(Issue::Network)
            }
            ErrorKind::Busy | ErrorKind::RateLimited => SolutionState::Unavailable(Issue::Busy),
            ErrorKind::Auth => SolutionState::Unavailable(Issue::Token),
            ErrorKind::Server => SolutionState::Unavailable(Issue::Server),
            _ => SolutionState::Unavailable(Issue::UnexpectedResponse),
        },
    }
}

async fn check_vault(c: &ZamClient) -> VaultState {
    let v = match c
        .get_json(
            "/api/v1/spaces/knowledge/vault",
            &Ctx::default(),
            VAULT_LIMIT,
        )
        .await
    {
        Ok(v) => v,
        Err(e) => return VaultState::Unchecked(e.to_string()),
    };
    match v.get("locked").and_then(Value::as_bool) {
        Some(true) => {
            let reason = v
                .get("reason")
                .and_then(Value::as_str)
                .filter(|r| !r.trim().is_empty())
                .unwrap_or("причина не указана");
            VaultState::Locked(reason.to_owned())
        }
        Some(false) => VaultState::Unlocked,
        None => VaultState::Unchecked("в ответе Vault нет поля locked".to_owned()),
    }
}

/// Выключенные типы подсказок: `hooks` ответа `/recall` `session_start` без сессии и без
/// учёта (`record: false`). Ошибка запроса или ответ без объекта `hooks` — `Err(причина)`:
/// подсказки не проверены.
pub(crate) async fn check_hooks(c: &ZamClient) -> Result<Vec<String>, String> {
    let body = json!({"event": "session_start", "record": false, "budget_tokens": 1});
    match c
        .send_json(
            Method::POST,
            "/api/v1/recall",
            &body,
            &Ctx::default(),
            None,
            None,
            STATUS_LIMIT,
        )
        .await
    {
        Ok((_, v)) if v.get("hooks").is_some_and(Value::is_object) => Ok(hooks_off(&v)),
        Ok(_) => Err("в ответе /recall нет hooks".to_owned()),
        Err(e) => {
            tracing::debug!(error = %e, "память: hooks не прочитаны");
            Err(e.to_string())
        }
    }
}

/// Типы из [`RECALL_HOOKS`] со значением `false` в `hooks` ответа `/recall`.
pub fn hooks_off(recall: &Value) -> Vec<String> {
    let Some(h) = recall.get("hooks") else {
        return Vec::new();
    };
    RECALL_HOOKS
        .iter()
        .filter(|k| h.get(**k).and_then(Value::as_bool) == Some(false))
        .map(|k| (*k).to_owned())
        .collect()
}
