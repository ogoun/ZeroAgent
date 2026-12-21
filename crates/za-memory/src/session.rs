//! Сессия run в памяти (R1-M D139; часть 04, §5; MEM-063).
//!
//! - **Id** — `za-<project_id>-<run>`: 16 hex `project_id` (`zero-agent/src/home.rs`) и UUIDv7
//!   run, 56 символов из 128 допустимых. Id нового run известен до создания run.
//! - **Регистрация** — `POST /api/v1/sessions {id, agent: "zero-agent", solution, area,
//!   agent_type: "top"}` перед первым запросом run; повтор безопасен, а resume той же сессии
//!   снимает отметку конца (`ended_at`). Тело строгое (`NewSession` ZAM —
//!   `deny_unknown_fields`): других полей нет, `new_epoch`, `holdout` и `tokens` не шлются —
//!   с ними запрос был бы не регистрацией, а учётом.
//! - **Без регистрации** сервер создаёт сессию неявно по `X-Zam-Session` первого `/recall`
//!   (`touch_from_request`, `api/sessions.rs:197-209@v0.0.12-m6.5`): теряются только метаданные
//!   (`agent`, `solution`, `area`, `agent_type`). Повтор после временной ошибки — в порту.
//! - **Конец** (`PATCH /sessions/{id} {ended: true}`) — задача 9.

use std::time::Duration;

use serde_json::{Map, Value, json};
use za_protocol::RunId;

use crate::error::{ErrorKind, ZamError};
use crate::transport::{Ctx, Method, ZamClient};

/// Путь регистрации сессии.
pub const SESSIONS_PATH: &str = "/api/v1/sessions";
/// Имя агента в сессии.
pub const AGENT: &str = "zero-agent";
/// Тип агента run: верхний (рой — R2).
pub const AGENT_TYPE_TOP: &str = "top";
/// Срок регистрации: как у `/api/v1/health` (D137) — короткий служебный запрос перед
/// `/recall`.
pub const SESSION_LIMIT: Duration = Duration::from_secs(3);
/// Начало предупреждения в данных события `memory.recall` (D153): сервер отказал в
/// регистрации без повтора (I2 ревью задачи 4), дальше — код и вид ошибки.
pub const WARN_SESSION_NOT_REGISTERED: &str = "session not registered";

/// Привязка run к памяти: проект, решение и область (D135, D139); `writable` — может ли run
/// писать в память (доверенный проект; шлюз записи — задача 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBinding {
    /// 16 hex проекта (`zero-agent/src/home.rs`).
    pub project_id: String,
    /// GUID решения проекта; `None` — проект не привязан (или не доверен).
    pub solution: Option<String>,
    /// Область проекта (`X-Zam-Area`).
    pub area: Option<String>,
    pub writable: bool,
}

/// Id сессии run: `za-<project_id>-<run>` (D139).
pub fn session_id(project_id: &str, run: RunId) -> String {
    format!("za-{project_id}-{run}")
}

/// Ссылка строится только из текущего адреса пользователя и локальных ID.
/// В журнал идёт SHA-256 для проверки после смены настроек.
pub fn web_session(base: &str, project_id: &str, run: RunId) -> Option<(String, String)> {
    use sha2::{Digest, Sha256};
    if project_id.len() != 16 || !project_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let url = crate::config::base_url(base).ok()?;
    let link = format!(
        "{}/#/sessions/{}",
        url.as_str().trim_end_matches('/'),
        session_id(project_id, run)
    );
    let digest = format!("{:x}", Sha256::digest(link.as_bytes()));
    Some((link, digest))
}

/// Сверять до чтения контекста и до записи шага. Регистрация меняет метаданные.
pub(crate) fn matches_binding(s: &Value, id: &str, binding: &RunBinding) -> bool {
    matches_scope(s, id, binding)
        && s["parent_id"].is_null()
        && (s["agent_type"].is_null() || s["agent_type"] == AGENT_TYPE_TOP)
}

pub(crate) fn matches_scope(s: &Value, id: &str, binding: &RunBinding) -> bool {
    s["id"] == id
        && s["agent"] == AGENT
        && matches!((s["solution"].as_str(), binding.solution.as_deref()),
            (Some(actual), Some(expected)) if actual.eq_ignore_ascii_case(expected))
        && s["area"] == json!(binding.area)
}

/// Тело регистрации сессии `id` (D139): ровно поля `NewSession`, которые нужны агенту.
pub fn register_body(id: &str, binding: &RunBinding) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("agent".into(), json!(AGENT));
    if let Some(s) = &binding.solution {
        m.insert("solution".into(), json!(s));
    }
    if let Some(a) = &binding.area {
        m.insert("area".into(), json!(a));
    }
    m.insert("agent_type".into(), json!(AGENT_TYPE_TOP));
    Value::Object(m)
}

/// Регистрирует сессию `id` (D139): тело и заголовок `X-Zam-Session` — этот id, решение и
/// область — из `cx`. Пустой id — ошибка [`ErrorKind::BadRequest`] до сети (Minor 8 ревью
/// задачи 4): регистрировать нечего, а запрос без id был бы не регистрацией сессии run.
pub async fn register(
    client: &ZamClient,
    id: &str,
    binding: &RunBinding,
    cx: &Ctx<'_>,
) -> Result<(), ZamError> {
    if id.is_empty() {
        return Err(ZamError::new(ErrorKind::BadRequest, "session id is empty"));
    }
    let cx = Ctx {
        session: Some(id),
        ..*cx
    };
    client
        .send_json(
            Method::POST,
            SESSIONS_PATH,
            &register_body(id, binding),
            &cx,
            None,
            None,
            SESSION_LIMIT,
        )
        .await
        .map(|_| ())
}
