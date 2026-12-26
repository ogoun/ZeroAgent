//! Diagnostic fields for tool events shared by the runtime and clients.
use serde::{Deserialize, Serialize};

/// Одно обращение сетевого шлюза (R1-C2 D112, SEC-045): HTTP-запрос вызова, в том числе
/// `robots.txt`, отказ фильтра до соединения и запрос, прерванный дедлайном.
///
/// Шлюз `za-web` кладёт по записи на каждый запрос; пакет пишет из них события
/// `web.request` (`url` и `final_url` — через маску секретов).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetRequest {
    /// Финальная страница web_fetch с доступным текстом после извлечения.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub readable: bool,
    /// Метод: в R1-C2 только `GET`.
    pub method: String,
    /// Адрес запроса (после нормализации хоста, без userinfo).
    pub url: String,
    /// Куда указал ответ-редирект (`Location`, абсолютный адрес без userinfo и фрагмента);
    /// иначе `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    /// Код ответа, если заголовки ответа получены.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Прочитано байт тела.
    pub bytes: u64,
    /// Длительность от начала запроса, мс.
    pub ms: u64,
    /// Исход: `za_protocol::net_outcome::{OK, BLOCKED, ERROR}`.
    pub outcome: String,
    /// Причина отказа или сбоя (`timeout` — дедлайн вызова).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Для карточки плана. В событие tool.finished попадает только код,
/// без аргументов модели, ответа инструмента и содержимого памяти.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanNotice {
    LocalTitle,
    InvalidLink,
    InvalidSteps,
    InvalidStatus,
    ExistingLink,
    TaskChanged,
    PlanChanged,
    Unavailable,
    Storage,
}

/// Owner-facing diagnostic. The event stores the stable code only, never
/// arbitrary worker text. Keep this inline in the common tool result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorNotice {
    Pending,
    Busy,
    Offline,
    Changed,
    Storage,
    Timeout,
    Unknown,
    Denied,
    Unsupported,
    AptPrerequisites,
    AptRestricted,
    AptUnknown,
    AptUnavailable,
    NotAdvertised,
    Protocol,
    Job,
    Exit,
    Failed,
}

/// Preserve all 52 bits of a batch handle without putting long strings of
/// decimal digits into user messages, runtime reminders or cloud requests.
pub fn operator_label(id: u64) -> String {
    format!("op_{:06x}_{:07x}", id >> 28, id & 0x0fff_ffff)
}

/// Controller contact times only, read within the current authorization.
/// A recent poll is not evidence that any particular job completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorContacts {
    pub total: usize,
    pub recent: usize,
    pub window_s: u64,
    /// Bounded sample of registered names without a recent poll.
    pub stale: Vec<String>,
    /// Matched controller records for the interrupted command only. Neither
    /// the script nor its output belongs in the runtime reminder.
    pub recovered: Vec<(String, OperatorJob)>,
    pub matched: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorJob {
    Pending,
    Expired,
    Interrupted,
    Denied,
    Unsupported,
    Failed,
    Exit(i32),
}

/// One bounded page of controller diagnostics. No worker output, addresses
/// or command text. The names come from the owner's registration records.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OperatorSummary {
    pub received: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub none_queued: bool,
    pub issues: Vec<OperatorIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OperatorIssue {
    pub node: String,
    pub code: OperatorNotice,
    pub exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_age_s: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apt: Option<OperatorApt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorApt {
    pub os_id: bool,
    pub codename: bool,
    pub python3_apt: bool,
    pub cached_upgradable: Option<u32>,
}
