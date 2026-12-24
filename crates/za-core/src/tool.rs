//! Инструменты run: описание, гейт режима (D14) и реестр по роли и тиру.
//!
//! Инструмент описывает себя [`ToolSpec`] и выполняется через [`Tool::call`].
//! Набор `tools[]` от режима не зависит (CTX-003): режим решает только, можно ли
//! выполнить вызов ([`gate`]); запрещённый вызов получает результат `denied: <причина>`.
//!
//! Для политики R1-C1 инструмент сообщает класс риска ([`RiskClass`], D81) и предметы
//! вызова ([`Tool::subjects`], D77) — сырые пути, рабочий каталог и команду, без
//! ввода-вывода. Результат ([`ToolOutput`], D75) несёт происхождение недоверенного
//! содержимого, сжатое представление и постусловия.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use za_llm::{BoxFuture, ToolSchema};
use za_protocol::{EffectClass, EffectKey, RunId, RunMode, RunRole, Tier};

/// Идентификатор пути внутри разрешённого чтения или ожидания памяти.
pub fn read_target(path: &std::path::Path) -> String {
    blake3::hash(path.as_os_str().as_encoded_bytes())
        .to_hex()
        .to_string()
}

/// Отпечаток версии файла для проверки чтения. Один алгоритм у инструмента и координатора.
pub fn read_basis(run: RunId, path: &std::path::Path, hash: &str) -> String {
    let mut h = blake3::Hasher::new_derive_key("ZeroAgent approved edit v1");
    h.update(run.to_string().as_bytes());
    h.update(path.as_os_str().as_encoded_bytes());
    h.update(hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Вид действия инструмента: по нему режим решает, нужен ли гейт.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Чтение: разрешено в любом режиме.
    Read,
    /// Правка файлов проекта.
    Edit,
    /// Запуск команд.
    Exec,
    /// Задание удалённому оператору без доступа к файлам и командам проекта.
    Remote,
    /// Управление run (вопрос пользователю, завершение): разрешено всегда.
    Control,
}

/// Поправка инструмента к решению режима.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// Решает режим.
    Mode,
    /// Всегда спрашивать: `Allow` режима становится `Ask`.
    Always,
    /// Не спрашивать: `Ask` режима становится `Allow`.
    Never,
}

/// Класс риска инструмента (R1-C1 D81): по нему политика решает, действует ли метка
/// недоверенного содержимого (D82). Порядок вариантов — от безопасного к опасному.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    /// Только чтение.
    Read,
    /// Правка файлов проекта.
    LocalWrite,
    /// Запуск команд.
    Exec,
    /// Сетевой доступ.
    Network,
    /// Необратимое действие.
    Irreversible,
    /// Публикация наружу.
    Publish,
}

/// Вид доступа к пути вызова (D77).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
    Exec,
}

/// Путь из аргументов вызова как его дала модель, до разбора [`crate::paths::classify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPath {
    pub arg: String,
    pub access: Access,
}

/// Предметы вызова (D77): что вызов затронет. Строит [`Tool::subjects`] без ввода-вывода;
/// пути разрешает пакет вызовов непосредственно перед решением (D98).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Subjects {
    pub paths: Vec<RawPath>,
    /// Рабочий каталог команды, как в аргументах.
    pub cwd: Option<String>,
    /// Текст команды.
    pub command: Option<String>,
    /// Разобранная команда (D81, D99): сегменты [`crate::shell::segments`]; политика
    /// решает по ним без второго лексера.
    pub segments: Vec<crate::shell::Segment>,
    /// Метки необратимости (`za_protocol::irreversible`).
    pub irreversible: Vec<&'static str>,
    /// Вызов обращается к сети.
    pub network: bool,
    /// Хосты вызова для правил политики по домену (R1-C2 D104, D105): нормализованы
    /// [`crate::net::normalize_host`] (D124), без повторов. У `bash` — хосты сетевых
    /// сегментов ([`crate::net::shell_hosts`]), у `web_fetch` — хост URL, у `web_search` —
    /// публичный хост DuckDuckGo либо пусто для собственного SearXNG.
    pub hosts: Vec<String>,
    /// Вызов сетевой, но хост определить нельзя (D104: подстановка, подмена адреса, хост
    /// не записан буквально или не принят нормализацией). При правиле `deny` или `ask` по
    /// домену — вопрос с причиной `rule`; без таких правил ни на что не влияет.
    pub hosts_unknown: bool,
}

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

/// Постусловие результата (TOOL-004, D75): что пакет проверяет после вызова.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Postcondition {
    /// Файл существует и его BLAKE3 (hex) равен `blake3`.
    FileHash { path: PathBuf, blake3: String },
    /// Файла нет.
    FileAbsent { path: PathBuf },
}

/// Описание инструмента.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    /// Схема для модели; `schema.name` — имя инструмента в реестре.
    pub schema: ToolSchema,
    /// Класс эффекта вызова по идемпотентности: решает повтор при восстановлении
    /// (CORE-003). Гейт режима на него не смотрит, только на `kind`; ТЗ
    /// соответствия `kind` и `class` не задаёт, согласованность (например, `Read`
    /// не бывает `NonIdempotent`) — ответственность автора инструмента.
    pub class: EffectClass,
    pub kind: ToolKind,
    pub approval: Approval,
    /// Класс риска (D81); у `bash` по вызову может повыситься до `Irreversible`.
    pub risk: RiskClass,
    /// Роли run, которым инструмент доступен.
    pub roles: Vec<RunRole>,
    /// Наименьший тир модели, которому инструмент выдаётся.
    pub min_tier: Tier,
    /// Предел времени вызова.
    pub timeout: Duration,
    /// Предел размера результата в байтах; `None` — без предела инструмента.
    pub output_limit: Option<usize>,
    /// Результат несёт недоверенные данные извне (помечается `tainted`).
    pub tainted: bool,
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

/// Результат вызова инструмента; сериализуется в квитанцию эффекта.
///
/// Поля R1-C1 (D75) необязательны и не пишутся пустыми: квитанции R1-B
/// `{"content", "is_error"}` читаются, а новые без признаков выглядят как прежде.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    #[serde(skip)]
    pub plan_notice: Option<PlanNotice>,
    /// Local diagnostic code only. Never copy a peer's output into the UI event.
    #[serde(skip)]
    pub operator_notice: Option<OperatorNotice>,
    #[serde(skip)]
    pub operator_summary: Option<Box<OperatorSummary>>,
    /// Результат запущенного процесса. Ненулевой код не означает сбоя инструмента.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_ok: Option<bool>,
    /// Ненулевой код. Ноль уже зафиксирован в command_ok. Сигнал и тайм-аут без кода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonzero_exit: Option<std::num::NonZeroI32>,
    /// Происхождение недоверенного содержимого (`za_protocol::taint_origin`), если
    /// инструмент сам знает, что результат недоверенный.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taint: Option<Box<str>>,
    /// Сжатое представление вывода для контекста при выгрузке (D86).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Постусловия (TOOL-004). Как и requests, после возврата не растут.
    #[serde(default, skip_serializing_if = "<[Postcondition]>::is_empty")]
    pub post: Box<[Postcondition]>,
    /// Журнал сетевых обращений вызова (R1-C2 D112): по записи на HTTP-запрос шлюза.
    /// Пакет пишет из них события `web.request` (строки — через маску секретов) и в
    /// квитанцию эффекта поле не кладёт: URL с секретом в параметре оказался бы там без
    /// маски, а при реплее записи не нужны — события уже в журнале. `Box<[_]>`, а не `Vec`:
    /// `ToolOutput` — `Err` многих функций инструментов, и лишние 8 байт довели бы его до
    /// предела `clippy::result_large_err` (128 байт).
    #[serde(skip)]
    pub requests: Box<[NetRequest]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Box<crate::memory::MemoryEffect>>,
}

impl ToolOutput {
    /// Код завершения процесса, если он известен из квитанции.
    pub fn exit_code(&self) -> Option<i32> {
        match (self.command_ok, self.nonzero_exit) {
            (Some(true), None) => Some(0),
            (Some(false), Some(code)) => Some(code.get()),
            _ => None,
        }
    }

    /// Успешный результат без признаков.
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    /// Результат-ошибка без признаков.
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            ..Self::default()
        }
    }
}

/// Контекст одного вызова инструмента.
#[derive(Debug, Clone)]
pub struct ToolCx {
    pub run: RunId,
    /// Корень проекта run.
    pub project_dir: PathBuf,
    /// Id вызова от модели.
    pub call_id: String,
    /// Ключ эффекта вызова: для идемпотентности на стороне инструмента.
    pub effect_key: EffectKey,
    /// Пути вызова, разрешённые пакетом непосредственно перед вызовом (D98), в порядке
    /// предметов политики (`Subjects::paths`, затем `cwd`); пусто — пакет путей не
    /// разрешал (вызов вне пакета, тест инструмента).
    pub paths: Vec<crate::paths::ResolvedPath>,
    /// Канонические корни run (D76, R1-M D157), по которым пакет разрешил `paths`.
    /// Инструменты обхода (`search`, `glob`) по ним не заходят в защищённые места
    /// ([`crate::paths::sealed_place`]: `ZA_HOME`, `~/.zeroaimemory/`), даже если корень
    /// обхода лежит выше них; правка сверяет их и без политики. Поле обязательное (Minor 5
    /// повторного ревью fix-1 задачи 1: по умолчанию закрыто): вызов без корней run не
    /// собрать. Тест инструмента даёт [`crate::paths::Roots::boundary`] или корни с
    /// домашним каталогом.
    pub roots: Arc<crate::paths::Roots>,
    /// Дедлайн вызова (R1-C2 D107, D112): слот ставит [`call_deadline`] от старта вызова.
    /// Инструмент, который сам соблюдает дедлайн (сетевой шлюз), успевает вернуть журнал
    /// обращений раньше внешнего тайм-аута слота. `None` — вызов вне пакета: инструмент
    /// считает дедлайн сам от своего старта.
    pub deadline: Option<std::time::Instant>,
    /// Фактический предел результата вызова в контексте на этом окне, байт текста после
    /// экранирования (R1-C2 D110, I2 ревью задачи 8): с выгрузкой — доля окна
    /// `spill_limit_bytes`, уменьшенная `output_limit`; без выгрузки — `output_limit`.
    /// Инструмент со сжатым представлением (`ToolOutput::digest`) укладывает его в этот
    /// предел за вычетом [`DIGEST_RESERVE`]. `None` — предела нет или вызов вне пакета.
    pub output_budget: Option<usize>,
}

/// Запас под строки слота вокруг `ToolOutput::digest` (R1-C2 D110, I1 и I2 ревью задачи 8):
/// первая строка происхождений `[untrusted content: …]` и указатель выгрузки
/// `[output digest; full output: search …]`, каждая с переводом строки. `digest` не длиннее
/// `output_budget − DIGEST_RESERVE` (после экранирования) приходит в контекст целиком.
/// Худший случай строк — около 220 байт (тест слота `digest_reserve_covers_slot_lines`).
pub const DIGEST_RESERVE: usize = 256;

/// Запас до внешнего тайм-аута слота (D107): дедлайн вызова — тайм-аут инструмента минус
/// это значение.
pub const DEADLINE_GRACE: Duration = Duration::from_secs(1);

/// Дедлайн вызова, начатого в `start`, с пределом `timeout` (D107): `timeout` минус
/// [`DEADLINE_GRACE`]. Предел не больше запаса (тесты с долями секунды) — половина предела:
/// дедлайн остаётся раньше внешнего тайм-аута и не совпадает со стартом.
pub fn call_deadline(start: std::time::Instant, timeout: Duration) -> std::time::Instant {
    let budget = match timeout.checked_sub(DEADLINE_GRACE) {
        Some(d) if !d.is_zero() => d,
        _ => timeout / 2,
    };
    start + budget
}

/// Runtime-only attributes. Never populated from model arguments.
#[derive(Debug, Clone, Default)]
pub struct RunFacts {
    pub images: Option<crate::vision::Inputs>,
    pub untrusted: bool,
    pub origins: Vec<String>,
    pub n_ctx: u32,
    /// Одно чтение — одна ячейка. Другой параллельный read не может
    /// подменить отпечаток между вызовом и сохранением его квитанции.
    /// Отпечаток с привязкой к запуску и хеш именно прочитанных байтов.
    pub read_stamp: Option<Arc<std::sync::OnceLock<(String, String)>>>,
}

/// Локальная миграция. Замер не запускает программу. Замыкание создаётся
/// заново после подтверждения и вызывается только при совпадении замеров.
pub struct Migration {
    pub impact: Value,
    pub execute: Box<dyn FnOnce(ToolCx) -> BoxFuture<'static, ToolOutput> + Send>,
}

/// Инструмент run.
pub trait Tool: Send + Sync {
    fn prepare_migration(
        &self,
        _roots: Arc<crate::paths::Roots>,
        _args: &Value,
    ) -> BoxFuture<'static, Option<Migration>> {
        Box::pin(async { None })
    }

    /// Краткие сведения для человека из локальных настроек подключения.
    fn approval_details(&self) -> Option<String> {
        None
    }

    /// Краткое описание конкретного действия по проверенным аргументам.
    fn approval_for(&self, _args: &Value) -> Option<String> {
        self.approval_details()
    }

    /// Typed observation on a selected remote node. The implementation must
    /// validate the entire request, including its scope, before opting in.
    fn remote_observation(&self, _args: &Value) -> bool {
        false
    }

    /// Local controller metadata only. Never schedule work to refresh it.
    fn operator_contacts(
        &self,
        _interrupted: Option<EffectKey>,
    ) -> BoxFuture<'static, Option<OperatorContacts>> {
        Box::pin(async { None })
    }

    /// Owner opt-in for every resolved target. Only for a validated Operator
    /// request whose pinned management settings are checked again at dispatch.
    fn remote_preapproved(&self, _args: &Value) -> bool {
        false
    }

    /// Дополнительный локальный запрет до разрешения путей, запроса
    /// подтверждения и чекпоинта. Разрешить вызов в обход политики нельзя.
    fn scope_denial(&self, _args: &Value) -> Option<&'static str> {
        None
    }

    fn max_tier(&self) -> Option<Tier> {
        None
    }

    fn call_in_run(
        &self,
        args: Value,
        cx: ToolCx,
        basis: Option<String>,
        _facts: RunFacts,
    ) -> BoxFuture<'static, ToolOutput> {
        self.call_with_basis(args, cx, basis)
    }

    fn spec(&self) -> &ToolSpec;
    /// Выполняет вызов. Ошибка инструмента — `ToolOutput { is_error: true, .. }`.
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput>;

    /// Отпечаток уже прочитанной версии для одобрения правки одного файла.
    /// Только локальное состояние инструмента, без повторного чтения файла.
    fn read_basis(&self, _run: RunId, _path: &std::path::Path) -> Option<String> {
        None
    }

    /// Отпечаток передаёт среда из прерывания этого вызова, отдельно от аргументов модели.
    fn call_with_basis(
        &self,
        args: Value,
        cx: ToolCx,
        _basis: Option<String>,
    ) -> BoxFuture<'static, ToolOutput> {
        self.call(args, cx)
    }

    /// Предметы вызова (D77): без ввода-вывода. По умолчанию — пусто.
    fn subjects(&self, _args: &Value) -> Subjects {
        Subjects::default()
    }

    /// Предметы вызова относительно канонического корня проекта `root` (D77, D99): пакет
    /// вызывает этот вариант, чтобы лексическая граница команды (`overwrite` и пр.)
    /// считалась от настоящего корня. По умолчанию — [`Tool::subjects`].
    fn subjects_in(&self, _root: &std::path::Path, args: &Value) -> Subjects {
        self.subjects(args)
    }

    /// Тексты для модели, входящие в хэш промптов (D94): `(имя, текст)`.
    fn texts(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }
}

/// Решение гейта о вызове.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Allow,
    /// Нужно одобрение пользователя.
    Ask,
    /// Запрещено режимом; строка — причина для `denied: <причина>`.
    Deny(&'static str),
}

/// Причина запрета в режиме `read-only`.
const DENY_READ_ONLY: &str = "read-only mode";
/// Причина запрета в режиме `plan`.
const DENY_PLAN: &str = "plan mode";

/// Таблица D14. Тексты Deny: "read-only mode", "plan mode".
///
/// `Read` и `Control` разрешены всегда; `Edit` — `Deny` в `read-only` и `plan`,
/// `Ask` в `ask`, `Allow` в `accept-edits` и `auto`; `Exec` — `Deny` в `read-only`
/// и `plan`, `Ask` в `ask` и `accept-edits`, `Allow` в `auto`; в `bypass` (R1-C1 D80)
/// `Edit` и `Exec` — `Allow`. Затем
/// [`Approval::Always`] превращает `Allow` в `Ask`, [`Approval::Never`] — `Ask`
/// в `Allow`; `Deny` не меняется. Класс эффекта (`spec.class`) не учитывается.
pub fn gate(mode: RunMode, spec: &ToolSpec) -> Gate {
    let by_mode = match (spec.kind, mode) {
        (ToolKind::Read | ToolKind::Control, _) => Gate::Allow,
        (ToolKind::Edit | ToolKind::Exec | ToolKind::Remote, RunMode::ReadOnly) => {
            Gate::Deny(DENY_READ_ONLY)
        }
        (ToolKind::Edit | ToolKind::Exec | ToolKind::Remote, RunMode::Plan) => {
            Gate::Deny(DENY_PLAN)
        }
        (ToolKind::Remote, _) => return Gate::Ask,
        (ToolKind::Edit | ToolKind::Exec, RunMode::Ask) => Gate::Ask,
        (ToolKind::Edit, RunMode::AcceptEdits) => Gate::Allow,
        (ToolKind::Exec, RunMode::AcceptEdits) => Gate::Ask,
        (ToolKind::Edit | ToolKind::Exec, RunMode::Auto | RunMode::Bypass) => Gate::Allow,
    };
    match (by_mode, spec.approval) {
        (Gate::Allow, Approval::Always) => Gate::Ask,
        (Gate::Ask, Approval::Never) => Gate::Allow,
        (g, _) => g,
    }
}

/// Повторная регистрация имени в [`ToolRegistry`].
#[derive(Debug, thiserror::Error)]
#[error("инструмент {0} уже зарегистрирован")]
pub struct DuplicateTool(pub String);

/// Реестр инструментов по имени.
///
/// Кроме инструментов, реестр знает имена, снятые с исполнения ([`ToolRegistry::withdraw`]):
/// инструмент есть в замороженном префиксе run (модель его видит, префикс не меняется ради
/// кэша), но этот процесс его не исполняет — например, веб выключен конфигурацией между
/// паузой и resume (находка 1 приёмки R1-C2). Вызов такого имени получает текст причины
/// вместо `unknown tool`.
#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    /// Имя, снятое с исполнения → текст результата-ошибки для модели (английский, D23).
    withdrawn: BTreeMap<String, String>,
}

impl ToolRegistry {
    /// Регистрирует инструмент под `spec().schema.name`; занятое имя —
    /// [`DuplicateTool`], первая регистрация остаётся.
    pub fn register(&mut self, t: Arc<dyn Tool>) -> Result<(), DuplicateTool> {
        match self.tools.entry(t.spec().schema.name.clone()) {
            Entry::Occupied(e) => Err(DuplicateTool(e.key().clone())),
            Entry::Vacant(e) => {
                e.insert(t);
                Ok(())
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// Снимает имя `name` с исполнения: вызов отвечает `text` (результат-ошибка). На
    /// зарегистрированный инструмент не действует — [`ToolRegistry::get`] важнее; повтор
    /// заменяет текст.
    pub fn withdraw(&mut self, name: impl Into<String>, text: impl Into<String>) {
        self.withdrawn.insert(name.into(), text.into());
    }

    /// Текст вызова имени, снятого с исполнения ([`ToolRegistry::withdraw`]); `None` —
    /// имя не снималось или инструмент зарегистрирован.
    pub fn withdrawn(&self, name: &str) -> Option<&str> {
        if self.tools.contains_key(name) {
            return None;
        }
        self.withdrawn.get(name).map(String::as_str)
    }

    /// Инструменты роли с `min_tier <= tier`, по имени.
    pub fn for_run(&self, role: RunRole, tier: Tier) -> Vec<Arc<dyn Tool>> {
        self.tools
            .values()
            .filter(|t| {
                let s = t.spec();
                s.min_tier <= tier
                    && t.max_tier().is_none_or(|max| tier <= max)
                    && s.roles.contains(&role)
            })
            .cloned()
            .collect()
    }
}
