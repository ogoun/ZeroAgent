//! Записи Vault памяти по имени `key_ref` (R1-M D143, D144; решение владельца 1; MEM-110…112).
//!
//! - **Поиск** ([`VaultClient::find`], [`VaultClient::locate`]): имя записи — `key_ref` из
//!   `config.toml`. Сначала Vault решения проекта (`GET /api/v1/spaces/{guid}/vault`, только у
//!   доверенного проекта с решением, D135), затем личный (`GET /api/v1/spaces/knowledge/vault`).
//!   В каждом — точное сравнение `title` с учётом регистра, затем единственное совпадение без
//!   учёта регистра; несколько совпадений — [`VaultError::Ambiguous`] без догадки. Ключ в Vault
//!   решения закрывает личный: запись решения важнее.
//! - **Vault решения недоступен** (403 `/problems/solution-access`, 404 — решение удалено или
//!   неизвестно): поиск идёт в личный Vault, причина пропуска — в [`Located`] и в тексте «нет
//!   ключа» ([`SolutionSkip::Unavailable`], I1 ревью задачи 5). Обрыв связи и временные ошибки
//!   списка решения — по-прежнему ошибка с ожиданием.
//! - **Окружение** — записи `host` и `environment` (адреса, назначение, ограничения, без
//!   паролей) — ключом не считаются и в сравнении имён не участвуют: запись окружения в Vault
//!   решения не закрывает ключ в личном. [`VaultError::NotAKey`] — только если ключа с этим
//!   именем нет нигде, а запись окружения с ним есть.
//! - **Список** — только метаданные: значений в нём нет, аудита у сервера нет. `?name=` не
//!   шлётся (сервер молча отдаёт все записи, CR-24), `?q=` тоже (FTS режет имена по словам,
//!   а список мал). Открытый список (`locked: false`) кэшируется на процесс; список
//!   заблокированного Vault — нет: следующая попытка ожидания должна увидеть разблокировку.
//! - **Раскрытие** (`VaultClient::reveal`) — `GET /api/v1/vault/{id}?reveal=1`; у `run` и
//!   resume — с `X-Zam-Session` этого run (аудит ZAM `vault.reveal {item, session, machine}`),
//!   у `ask` и `models probe` — без сессии. Заблокированный Vault — 503 `/problems/vault-locked`
//!   ([`VaultError::Locked`]). Раскрытие видно только внутри крейта: значение наружу отдаёт
//!   [`crate::keys::VaultKeys`], и только после маски процесса (D160, M5 ревью задачи 5).
//!
//! Значения не попадают в `Debug`, логи и тексты ошибок: ошибки — без тела ответа со
//! значением.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::Value;

use crate::error::{ErrorKind, ZamError};
use crate::transport::{Ctx, VAULT_LIMIT, ZamClient};

/// Пространство личного Vault в пути (`/api/v1/spaces/knowledge/vault`).
pub const KNOWLEDGE: &str = "knowledge";
/// Область Vault решения в журнале и аудите (`secret.revealed {scope}`).
pub const SCOPE_SOLUTION: &str = "solution";
/// Типы записей окружения (`data.type`, `VAULT_ENV_TYPES` ZAM): ключом не считаются.
pub const ENV_TYPES: [&str; 2] = ["host", "environment"];

/// Область записи Vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultScope {
    /// Vault решения: GUID решения.
    Solution(String),
    /// Личный Vault пользователя токена.
    Knowledge,
}

impl VaultScope {
    /// Имя области в журнале и аудите: [`SCOPE_SOLUTION`] или [`KNOWLEDGE`].
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Solution(_) => SCOPE_SOLUTION,
            Self::Knowledge => KNOWLEDGE,
        }
    }

    /// Сегмент пути списка: GUID решения или `knowledge`.
    fn space(&self) -> &str {
        match self {
            Self::Solution(g) => g,
            Self::Knowledge => KNOWLEDGE,
        }
    }
}

/// Vault решения проекта для поиска (D135): привязка доверенного проекта или почему её нет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolutionVault {
    /// Доверенный проект с решением: GUID.
    Bound(String),
    /// Доверенный проект без решения (`bfg memory init` не делался).
    Unbound,
    /// Проект не доверен: Vault решения не читается.
    Untrusted,
    /// Доверие проекта не проверено (журнал проекта занят другим процессом или не
    /// читается): Vault решения не читается; причина для человека (M1 ревью задачи 5).
    Unchecked(String),
}

impl SolutionVault {
    /// По привязке run: решение есть — `Bound`; нет у доверенного (`writable`) — `Unbound`;
    /// у недоверенного — `Untrusted`.
    pub fn of(binding: &crate::session::RunBinding) -> Self {
        match (&binding.solution, binding.writable) {
            (Some(g), _) => Self::Bound(g.clone()),
            (None, true) => Self::Unbound,
            (None, false) => Self::Untrusted,
        }
    }

    /// Почему Vault решения не смотрится; `None` — смотрится.
    fn skipped(&self) -> Option<SolutionSkip> {
        match self {
            Self::Bound(_) => None,
            Self::Unbound => Some(SolutionSkip::Unbound),
            Self::Untrusted => Some(SolutionSkip::Untrusted),
            Self::Unchecked(why) => Some(SolutionSkip::Unchecked(why.clone())),
        }
    }
}

/// Почему поиск не смотрел Vault решения: ключ искался только в личном Vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolutionSkip {
    /// Проект не доверен (D135).
    Untrusted,
    /// Доверенный проект не привязан к решению.
    Unbound,
    /// Доверие проекта не проверено ([`SolutionVault::Unchecked`]): причина.
    Unchecked(String),
    /// Список Vault решения не получен: 403 (`/problems/solution-access`) или 404 (решение
    /// удалено или неизвестно); причина сервера (I1 ревью задачи 5).
    Unavailable(String),
}

impl SolutionSkip {
    /// Пропуск по правилу D135 (недоверенный проект, проект без решения), а не из-за сбоя:
    /// о нём не нужно отдельно сообщать, когда ключ нашёлся в личном Vault.
    pub fn is_expected(&self) -> bool {
        matches!(self, Self::Untrusted | Self::Unbound)
    }
}

impl fmt::Display for SolutionSkip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => {
                f.write_str("Vault решения не читается: проект не доверен (bfg trust)")
            }
            Self::Unbound => f.write_str(
                "Vault решения не читается: проект не привязан к решению (bfg memory init)",
            ),
            Self::Unchecked(why) => write!(f, "Vault решения не читается: {why}"),
            Self::Unavailable(detail) => write!(f, "Vault решения недоступен: {detail}"),
        }
    }
}

/// Запись Vault без значения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultItem {
    pub id: String,
    pub title: String,
    pub scope: VaultScope,
    /// `data.type` (`token`, `password`, `host`, …).
    pub item_type: String,
    pub rev: i64,
}

impl VaultItem {
    /// Запись окружения (`host`, `environment`): не ключ.
    pub fn is_environment(&self) -> bool {
        ENV_TYPES.contains(&self.item_type.as_str())
    }
}

/// Найденный ключ: запись, блокировка её Vault и почему Vault решения не смотрелся.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub item: VaultItem,
    /// `Some(reason)` — Vault записи заблокирован (`locked: true` её списка): ключ ждёт без
    /// запроса раскрытия.
    pub locked: Option<String>,
    /// Ключ из личного Vault, а Vault решения не смотрелся: почему. `None` — смотрелся (или
    /// ключ из него).
    pub solution_skipped: Option<SolutionSkip>,
}

/// Ошибка поиска или раскрытия. Тексты — для человека, без значений.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// Vault заблокирован (`locked: true` списка или 503 `vault-locked`): причина сервера.
    Locked(String),
    /// 403 у записи или личного Vault (403 списка Vault решения — пропуск решения,
    /// [`SolutionSkip::Unavailable`]).
    Forbidden,
    /// Ключа с таким именем нет; `solution_skipped` — почему Vault решения не смотрелся.
    NotFound {
        solution_skipped: Option<SolutionSkip>,
    },
    /// Несколько ключей без учёта регистра: их имена.
    Ambiguous(Vec<String>),
    /// Ключа с таким именем нет, а запись окружения (`host`, `environment`) с ним есть; или
    /// раскрытая запись без значения.
    NotAKey,
    /// Сервер не ответил или ответил ошибкой.
    Unavailable(ZamError),
}

impl VaultError {
    /// Ожидание имеет смысл (решение владельца 1): Vault заблокирован, сервер недоступен
    /// (не соединились, срок, обрыв, «не ZAM»), временная ошибка сервера. `Forbidden`,
    /// `NotFound`, `Ambiguous`, `NotAKey`, отказ токена — ошибка без ожидания.
    pub fn is_waitable(&self) -> bool {
        match self {
            Self::Locked(_) => true,
            Self::Unavailable(e) => {
                e.is_unreachable()
                    || matches!(
                        e.kind,
                        ErrorKind::Server
                            | ErrorKind::Busy
                            | ErrorKind::RateLimited
                            | ErrorKind::RequestTimeout
                            | ErrorKind::VaultLocked
                    )
            }
            Self::Forbidden | Self::NotFound { .. } | Self::Ambiguous(_) | Self::NotAKey => false,
        }
    }
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked(reason) if reason.trim().is_empty() => f.write_str("Vault заблокирован"),
            Self::Locked(reason) => write!(f, "Vault заблокирован ({reason})"),
            Self::Forbidden => f.write_str("нет доступа к записи Vault"),
            Self::NotFound {
                solution_skipped: None,
            } => f.write_str("не найден в Vault памяти (Vault решения, затем личный)"),
            Self::NotFound {
                solution_skipped: Some(skip),
            } => write!(f, "{skip}; в личном Vault ключа нет"),
            Self::Ambiguous(titles) => write!(
                f,
                "в Vault несколько записей без учёта регистра ({}): назовите key_ref точно",
                titles.join(", ")
            ),
            Self::NotAKey => f.write_str(
                "запись Vault — окружение (host, environment) или без значения, не ключ",
            ),
            Self::Unavailable(e) if e.is_unreachable() => {
                write!(f, "сервер памяти недоступен: {e}")
            }
            Self::Unavailable(e) => write!(f, "Vault памяти: {e}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// Список области: записи и признак блокировки.
#[derive(Debug, Clone)]
struct Listing {
    items: Vec<VaultItem>,
    /// `Some(reason)` — Vault заблокирован.
    locked: Option<String>,
}

/// Клиент Vault: поиск по имени, раскрытие, записи окружения. Открытые списки кэшируются на
/// процесс (D143).
pub struct VaultClient {
    client: Arc<ZamClient>,
    lists: Mutex<BTreeMap<String, Listing>>,
}

impl fmt::Debug for VaultClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cached: Vec<String> = self.lists().keys().cloned().collect();
        f.debug_struct("VaultClient")
            .field("client", &self.client)
            .field("cached", &cached)
            .finish()
    }
}

/// Сегмент пути (GUID решения, id записи): буквы, цифры, `-`, `_`, до 64 байт; иначе запрос не
/// идёт.
fn segment_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn protocol(title: &str) -> VaultError {
    VaultError::Unavailable(ZamError::new(ErrorKind::Protocol, title))
}

/// Ошибка сервера как ошибка Vault: 503 `vault-locked` — `Locked` (причина — `detail`), 403 —
/// `Forbidden`, 404 — `NotFound`, прочее — `Unavailable`. 403 и 404 списка Vault решения сюда
/// не доходят: это пропуск решения ([`solution_unavailable`]).
fn vault_error(e: ZamError) -> VaultError {
    match e.kind {
        ErrorKind::VaultLocked => VaultError::Locked(if e.detail.is_empty() {
            e.title
        } else {
            e.detail
        }),
        ErrorKind::Forbidden => VaultError::Forbidden,
        ErrorKind::NotFound => VaultError::NotFound {
            solution_skipped: None,
        },
        _ => VaultError::Unavailable(e),
    }
}

/// 403 или 404 списка Vault решения — пропуск решения с причиной сервера (I1 ревью задачи 5):
/// доступа к решению нет (`solution-access`: запрос ждёт, отклонён, отозван) или решения нет.
/// Прочие ошибки — `None`: связь и временные сбои ждут, как у личного Vault.
fn solution_unavailable(e: &ZamError) -> Option<SolutionSkip> {
    if !matches!(e.kind, ErrorKind::Forbidden | ErrorKind::NotFound) {
        return None;
    }
    let reason = if e.detail.trim().is_empty() {
        e.to_string()
    } else {
        e.detail.clone()
    };
    Some(SolutionSkip::Unavailable(reason))
}

/// В списке есть запись окружения с именем `name` (точно или без учёта регистра).
fn environment_named(items: &[VaultItem], name: &str) -> bool {
    let lower = name.to_lowercase();
    items
        .iter()
        .any(|i| i.is_environment() && (i.title == name || i.title.to_lowercase() == lower))
}

impl VaultClient {
    pub fn new(client: Arc<ZamClient>) -> Self {
        Self {
            client,
            lists: Mutex::new(BTreeMap::new()),
        }
    }

    fn lists(&self) -> MutexGuard<'_, BTreeMap<String, Listing>> {
        self.lists.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Список области `scope`: из кэша или с сервера (открытый — в кэш). Ошибка — как пришла:
    /// 403 и 404 списка Vault решения вызывающий считает пропуском решения.
    async fn listing(&self, scope: &VaultScope) -> Result<Listing, ZamError> {
        let space = scope.space();
        if let Some(l) = self.lists().get(space) {
            return Ok(l.clone());
        }
        if !segment_ok(space) {
            return Err(ZamError::new(
                ErrorKind::Protocol,
                "solution id is not a valid path segment",
            ));
        }
        let path = format!("/api/v1/spaces/{space}/vault");
        let v = self
            .client
            .get_json(&path, &Ctx::default(), VAULT_LIMIT)
            .await?;
        let Some(raw) = v.get("items").and_then(Value::as_array) else {
            return Err(ZamError::new(
                ErrorKind::Protocol,
                "Vault list without items",
            ));
        };
        let items = raw
            .iter()
            .filter_map(|it| item_of(it, scope))
            .collect::<Vec<_>>();
        let locked = match v.get("locked").and_then(Value::as_bool) {
            Some(true) => Some(
                v.get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => None,
        };
        let l = Listing { items, locked };
        if l.locked.is_none() {
            self.lists().insert(space.to_owned(), l.clone());
        }
        Ok(l)
    }

    /// Ключ по имени `name` (D143): Vault решения (если `solution` — `Bound`), затем личный.
    /// Список заблокированного Vault ищется так же (метаданные открыты), блокировка мешает
    /// только раскрытию.
    pub async fn find(
        &self,
        name: &str,
        solution: &SolutionVault,
    ) -> Result<VaultItem, VaultError> {
        self.locate(name, solution).await.map(|l| l.item)
    }

    /// Как [`VaultClient::find`], а также блокировка Vault записи (`locked: true` её списка:
    /// ключ заблокированного Vault ждёт без запроса раскрытия) и почему Vault решения не
    /// смотрелся.
    ///
    /// Записи окружения в сравнении имён не участвуют (D143): `host` с именем ключа в Vault
    /// решения не закрывает ключ в личном. Несколько ключей без учёта регистра в одной
    /// области — [`VaultError::Ambiguous`] без догадки. 403 и 404 списка Vault решения — поиск
    /// в личном с причиной [`SolutionSkip::Unavailable`] (I1 ревью задачи 5).
    pub async fn locate(
        &self,
        name: &str,
        solution: &SolutionVault,
    ) -> Result<Located, VaultError> {
        let mut skipped = solution.skipped();
        let mut environment = false;
        if let SolutionVault::Bound(g) = solution {
            match self.listing(&VaultScope::Solution(g.clone())).await {
                Ok(l) => {
                    if let Some(item) = pick(&l.items, name)? {
                        return Ok(Located {
                            item,
                            locked: l.locked,
                            solution_skipped: None,
                        });
                    }
                    environment |= environment_named(&l.items, name);
                }
                Err(e) => match solution_unavailable(&e) {
                    Some(skip) => {
                        tracing::warn!(error = %e, "Vault решения недоступен: ключ ищется в личном");
                        skipped = Some(skip);
                    }
                    None => return Err(vault_error(e)),
                },
            }
        }
        let l = self
            .listing(&VaultScope::Knowledge)
            .await
            .map_err(vault_error)?;
        if let Some(item) = pick(&l.items, name)? {
            return Ok(Located {
                item,
                locked: l.locked,
                solution_skipped: skipped,
            });
        }
        if environment || environment_named(&l.items, name) {
            return Err(VaultError::NotAKey);
        }
        Err(VaultError::NotFound {
            solution_skipped: skipped,
        })
    }

    /// Значение записи (`?reveal=1`); `session` — `X-Zam-Session` run (`None` у `ask` и
    /// `models probe`). Запись окружения — [`VaultError::NotAKey`] без запроса; ответ без
    /// строки `secret` — тоже `NotAKey`. Только внутри крейта (M5 ревью задачи 5): значение
    /// наружу отдаёт [`crate::keys::VaultKeys`] — после того, как оно попало в маску процесса
    /// (D160).
    pub(crate) async fn reveal(
        &self,
        item: &VaultItem,
        session: Option<&str>,
    ) -> Result<String, VaultError> {
        if item.is_environment() {
            return Err(VaultError::NotAKey);
        }
        if !segment_ok(&item.id) {
            return Err(protocol("Vault item id is not a valid path segment"));
        }
        let path = format!("/api/v1/vault/{}?reveal=1", item.id);
        let cx = Ctx {
            session,
            ..Ctx::default()
        };
        let v = self
            .client
            .get_json(&path, &cx, VAULT_LIMIT)
            .await
            .map_err(vault_error)?;
        match v.get("secret") {
            Some(Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(VaultError::NotAKey),
        }
    }

    /// Раскрытие мимо маски процесса — только тесты (признак `test-hooks`, D128): обычная и
    /// release-сборка его не содержат.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn reveal_unmasked(
        &self,
        item: &VaultItem,
        session: Option<&str>,
    ) -> Result<String, VaultError> {
        self.reveal(item, session).await
    }

    /// Записи окружения (`host`, `environment`) Vault решения (если `Bound`) и личного — для
    /// `secret list` (D144); без раскрытия. Vault решения недоступен (403, 404) — только
    /// личный.
    pub async fn environment(
        &self,
        solution: &SolutionVault,
    ) -> Result<Vec<VaultItem>, VaultError> {
        let mut out = Vec::new();
        if let SolutionVault::Bound(g) = solution {
            match self.listing(&VaultScope::Solution(g.clone())).await {
                Ok(l) => out.extend(l.items.into_iter().filter(VaultItem::is_environment)),
                Err(e) if solution_unavailable(&e).is_some() => {}
                Err(e) => return Err(vault_error(e)),
            }
        }
        let l = self
            .listing(&VaultScope::Knowledge)
            .await
            .map_err(vault_error)?;
        out.extend(l.items.into_iter().filter(VaultItem::is_environment));
        Ok(out)
    }
}

/// Запись списка: `id`, `title`, `data.type`, `rev`; без `id` или `title` — пропуск.
fn item_of(v: &Value, scope: &VaultScope) -> Option<VaultItem> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Some(VaultItem {
        id: s("id")?,
        title: s("title")?,
        scope: scope.clone(),
        item_type: v
            .get("data")
            .and_then(|d| d.get("type"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        rev: v.get("rev").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// Ключ с именем `name` в списке: точное совпадение (с учётом регистра), затем единственное
/// без учёта регистра; несколько — `Ambiguous` с именами. Записи окружения не сравниваются:
/// они не ключи (D143).
fn pick(items: &[VaultItem], name: &str) -> Result<Option<VaultItem>, VaultError> {
    let keys: Vec<&VaultItem> = items.iter().filter(|i| !i.is_environment()).collect();
    let exact: Vec<&VaultItem> = keys.iter().copied().filter(|i| i.title == name).collect();
    match exact.as_slice() {
        [one] => return Ok(Some((*one).clone())),
        [] => {}
        many => {
            return Err(VaultError::Ambiguous(
                many.iter().map(|i| i.title.clone()).collect(),
            ));
        }
    }
    let lower = name.to_lowercase();
    let folded: Vec<&VaultItem> = keys
        .into_iter()
        .filter(|i| i.title.to_lowercase() == lower)
        .collect();
    match folded.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).clone())),
        many => Err(VaultError::Ambiguous(
            many.iter().map(|i| i.title.clone()).collect(),
        )),
    }
}
