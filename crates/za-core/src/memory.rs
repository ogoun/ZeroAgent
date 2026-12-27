//! Порт памяти цикла (часть 04 ТЗ, MEM-020; R1-M D138): то, что цикл знает о памяти, без
//! транспорта. Реализация ZeroAIMemory (`za-memory`) и цикл (`za-agent`) встречаются
//! здесь: `za-agent` не зависит от клиента памяти, клиент — от цикла.
//!
//! Внешнее значение входит в цикл только эффектом (D9): итоги чтения [`Recall`] и
//! [`RecallReply`] пишутся в квитанцию значением `{text, state}` (D140) и при реплее
//! читаются из неё. Признак режима идей [`IdeasSignal`] — необязательное поле `ideas`
//! того же значения (D169). Квитанция R1-B `{text}` без `state` читается: текст —
//! `hits`, `null` — `unavailable`.
//!
//! [`NoMemory`] — режим L0 (N-16): память недоступна, чтения — [`Recall::Unavailable`].

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use za_protocol::RunId;

use crate::BoxFuture;

/// Буквы ссылок ZAM: записи журнала (`i c r t k q p w e`, `zam_store::ENTRY_REF_LETTERS`),
/// заметки (`n`) и Vault (`v`).
pub const REF_LETTERS: &[u8] = b"icrtkqpwenv";
/// Длина id ссылки (ULID).
const REF_ID_LEN: usize = 26;

/// Ссылки ZAM в строке: `<буква>:<ULID>` на границе слова.
pub fn refs_in(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 + REF_ID_LEN <= b.len() {
        let end = i + 2 + REF_ID_LEN;
        let starts = (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            && REF_LETTERS.contains(&b[i])
            && b[i + 1] == b':';
        if starts
            && b[i + 2..end]
                .iter()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            && b.get(end).is_none_or(|c| !c.is_ascii_alphanumeric())
        {
            // Все байты `i..end` — ASCII: срез по границам символов.
            out.push(&s[i..end]);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// Ranges of quoted titles associated with a stale entry in a ZAM handoff.
/// Apply the returned byte ranges in reverse order to the same input.
/// A malformed quote never extends into the next line.
pub fn stale_title_ranges(text: &str, stale: impl Fn(&str) -> bool) -> Vec<std::ops::Range<usize>> {
    let mut edits = Vec::new();
    let mut end = 0;
    for id in refs_in(text) {
        if !stale(id) {
            continue;
        }
        // refs_in возвращает точные срезы исходной строки.
        let start = id.as_ptr() as usize - text.as_ptr() as usize + id.len();
        if start < end {
            continue;
        }
        let Some(title) = text[start..].strip_prefix(" «") else {
            continue;
        };
        let line = title.split(['\n', '\r']).next().unwrap_or("");
        // The server may clip an inner quote. Stop before the next record
        // and use the outer closing quote, even for an abbreviated title.
        let next = line
            .match_indices(" · ")
            .find_map(|(i, sep)| {
                let rest = &line[i + sep.len()..];
                let id = rest.get(..2 + REF_ID_LEN)?;
                (refs_in(id).first() == Some(&id)).then_some(i)
            })
            .unwrap_or(line.len());
        let Some(close) = line[..next].rfind('»') else {
            continue;
        };
        end = start + " «".len() + close + '»'.len_utf8();
        edits.push(start..end);
    }
    edits
}

/// Событие `/recall` подсказки к вводу пользователя (D142): значение аргумента `event`
/// эффекта `memory.prompt`.
pub const PROMPT_EVENT: &str = "prompt";

/// Non-content metadata carried by the receipt, including during replay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryEffect {
    pub op: String,
    /// Явная смена статуса задачи. Владение подтверждается сервером перед автозаписью.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_progress: Option<bool>,
    pub kind: Option<String>,
    pub reference: Option<String>,
    pub rev: Option<u64>,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<za_protocol::run::MemoryRefusal>,
    pub write: bool,
    pub warnings: Vec<String>,
    pub tokens: Option<u32>,
    pub ms: u64,
    pub task_revs: std::collections::BTreeMap<String, u64>,
    /// Прочитанные записи активного решения. Используются только для явной оценки после ответа.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub read_revs: std::collections::BTreeMap<String, u64>,
}
/// Событие `/recall` подсказки к ошибке инструмента (D142): значение аргумента `event`
/// эффекта `memory.tool_error`.
pub const POST_TOOL_EVENT: &str = "post_tool";

/// Уровень доступной памяти (часть 04, §3; D136): L0 — офлайн или не ZeroAIMemory, L1 —
/// сервер без `features` (`0.0.10-m5.7`), L2 — `features` с `m6` (уровни L2 и L3 части 04
/// на `0.0.11-m6` слились).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MemoryLevel {
    L0,
    L1,
    L2,
}

/// Итог чтения памяти: «пусто», «недоступна», «не успели» и «потолок» различаются
/// (MEM-002, MEM-034, MEM-122; D168).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Recall {
    /// Текст в пределах переданного бюджета.
    Hits(String),
    /// Текст есть, но сервер предупредил `recall timeout` (D168): текст показывается
    /// сразу, ставится один отложенный повтор (D140).
    Partial(String),
    /// Память ответила, но нечего показать: текста в промпте нет (MEM-030).
    Empty,
    /// Память недоступна (L0, ошибка соединения, отозванный токен): явный отказ.
    Unavailable,
    /// Ответ не пришёл в срок (MEM-024) или пришёл с `recall timeout` без текста: один
    /// отложенный повтор вне горячего пути (MEM-034).
    Timeout,
    /// Места нет — запроса к памяти не было: потолок подсказок эпохи исчерпан (D168) или
    /// первое сообщение уже заполнено дайджестом (подсказка к задаче шага 0 без остатка
    /// бюджета, D140).
    Capped,
}

/// Значения поля `state` (D140).
const HITS: &str = "hits";
const PARTIAL: &str = "partial";
const EMPTY: &str = "empty";
const UNAVAILABLE: &str = "unavailable";
const TIMEOUT: &str = "timeout";
const CAPPED: &str = "capped";

impl Recall {
    /// Текст для промпта: у `Hits` и `Partial`, не из одних пробельных символов.
    pub fn text(&self) -> Option<&str> {
        match self {
            Recall::Hits(t) | Recall::Partial(t) if !t.trim().is_empty() => Some(t),
            _ => None,
        }
    }

    /// Поле `state` значения эффекта (D140): `hits`, `partial`, `empty`, `unavailable`,
    /// `timeout`, `capped`.
    pub fn state(&self) -> &'static str {
        match self {
            Recall::Hits(_) => HITS,
            Recall::Partial(_) => PARTIAL,
            Recall::Empty => EMPTY,
            Recall::Unavailable => UNAVAILABLE,
            Recall::Timeout => TIMEOUT,
            Recall::Capped => CAPPED,
        }
    }

    /// Нужен ли отложенный повтор (D140, D168): `timeout` и `partial`.
    pub fn needs_retry(&self) -> bool {
        matches!(self, Recall::Timeout | Recall::Partial(_))
    }

    /// Тот же итог с текстом `f(text)` (очистка и маска до квитанции, D140).
    pub fn map_text(self, f: impl FnOnce(String) -> String) -> Recall {
        match self {
            Recall::Hits(t) => Recall::Hits(f(t)),
            Recall::Partial(t) => Recall::Partial(f(t)),
            other => other,
        }
    }

    /// Значение эффекта `{text, state}` (D140); у итогов без текста `text` — `null`.
    pub fn to_value(&self) -> Value {
        let text = match self {
            Recall::Hits(t) | Recall::Partial(t) => Value::String(t.clone()),
            _ => Value::Null,
        };
        json!({ "text": text, "state": self.state() })
    }

    /// Итог из значения эффекта. Без `state` (квитанция R1-B): текст — `Hits`, `null` —
    /// `Unavailable`. Незнакомое состояние и не объект — `Unavailable`: без текста, а не
    /// догадка.
    pub fn from_value(v: &Value) -> Recall {
        let text = || {
            v.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match v.get("state").and_then(Value::as_str) {
            None => match v.get("text").and_then(Value::as_str) {
                Some(t) => Recall::Hits(t.to_owned()),
                None => Recall::Unavailable,
            },
            Some(HITS) => Recall::Hits(text()),
            Some(PARTIAL) => Recall::Partial(text()),
            Some(EMPTY) => Recall::Empty,
            Some(TIMEOUT) => Recall::Timeout,
            Some(CAPPED) => Recall::Capped,
            Some(_) => Recall::Unavailable,
        }
    }
}

/// Признак режима идей в ответе памяти (D169): `review` — разбор идей агентом включён,
/// `propose` — выключен. Нейтральный тип: режим `IdeasMode` выводит `za-memory`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeasSignal {
    Review,
    Propose,
}

impl IdeasSignal {
    /// Значение поля `ideas` (D169).
    pub fn as_str(self) -> &'static str {
        match self {
            IdeasSignal::Review => "review",
            IdeasSignal::Propose => "propose",
        }
    }

    /// Признак из значения поля; незнакомое — `None`.
    pub fn parse(s: &str) -> Option<IdeasSignal> {
        match s {
            "review" => Some(IdeasSignal::Review),
            "propose" => Some(IdeasSignal::Propose),
            _ => None,
        }
    }
}

/// Ответ памяти на `session_start`, `prompt` и `recovery`. Необязательные данные сохраняются
/// в квитанции для повтора без сети. Модель получает только текст.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecallReply {
    pub recall: Recall,
    pub ideas: Option<IdeasSignal>,
    /// Первая показанная ревизия каждой задачи. Ноль означает, что сверка невозможна.
    pub task_revs: std::collections::BTreeMap<String, u64>,
}

impl From<Recall> for RecallReply {
    fn from(recall: Recall) -> Self {
        Self {
            recall,
            ideas: None,
            task_revs: Default::default(),
        }
    }
}

impl RecallReply {
    /// Значение эффекта `{text, state, ideas?, task_revs?}`.
    pub fn to_value(&self) -> Value {
        let mut v = self.recall.to_value();
        if let Some(s) = self.ideas {
            v["ideas"] = json!(s.as_str());
        }
        if !self.task_revs.is_empty() {
            v["task_revs"] = json!(self.task_revs);
        }
        v
    }

    /// Ответ из значения эффекта: [`Recall::from_value`] и необязательный признак.
    pub fn from_value(v: &Value) -> RecallReply {
        RecallReply {
            recall: Recall::from_value(v),
            task_revs: serde_json::from_value(v["task_revs"].clone()).unwrap_or_default(),
            ideas: v
                .get("ideas")
                .and_then(Value::as_str)
                .and_then(IdeasSignal::parse),
        }
    }
}

/// Сверка одной ссылки с уже разрешённым чтением в этом запуске.
/// В квитанции только идентификатор карточки и отпечатки, без пути и текста.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadCheck {
    pub reference: String,
    pub target: String,
    pub basis: String,
}

/// Команда оболочки run для снимка сессии (D149): текст и итог.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandNote {
    pub cmd: String,
    pub failed: bool,
}

/// A runtime-owned card, never a task inferred from search results.
pub struct WorkTask {
    pub run: RunId,
    pub title: String,
    pub next: String,
    pub current: Option<(String, u64)>,
    pub status: &'static str,
}

/// A model turn in the project journal. No reasoning, shell arguments or raw tool output.
pub struct JournalTurn {
    pub run: RunId,
    pub root: RunId,
    pub scope: String,
    pub prompt: Option<String>,
    pub answer: Option<String>,
    pub calls: Vec<(String, String, bool)>,
    pub partial: bool,
}

/// Нейтральный снимок сессии (D138, D149): собирает `za-agent` (или бинарник для
/// `catch_up`), отправляет порт.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionNote {
    /// Повод — константа `za_protocol::snapshot_trigger`.
    pub trigger: &'static str,
    /// Статус run.
    pub status: &'static str,
    pub summary: Option<String>,
    pub prompts: Vec<String>,
    pub files: Vec<String>,
    pub commands: Vec<CommandNote>,
    /// Единственная подходящая задача, её известная ревизия и следующий шаг.
    pub task_step: Option<TaskStep>,
    pub taken_at: Option<jiff::Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskStep {
    pub task: String,
    pub rev: u64,
    pub next: String,
}

/// Итог отправки снимка сессии: отправлен ли, предупреждения сервера, поправленные
/// записи.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteOutcome {
    pub sent: bool,
    pub warnings: Vec<String>,
    pub patched: Vec<String>,
    pub revisions: std::collections::BTreeMap<String, u64>,
}

/// Диагностика продолжения существующей сессии. В отчёте нет содержимого блоков,
/// идентификаторов и строк с сервера. Получение ответа не означает доставку модели.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContextShadow {
    Disabled,
    Unbound,
    Unsupported,
    Unavailable,
    Denied,
    NoSession,
    InvalidResponse,
    Observed {
        blocks: usize,
        required: usize,
        latest_step: u64,
        gap_ranges: usize,
        missing: usize,
        estimated_bytes: u64,
        budget_bytes: u32,
        required_overflow: bool,
        server_ms: u64,
        /// Уже существующие квитанции сессии. None — счётчик недоступен.
        session_receipts: Option<u64>,
    },
}

/// Порт памяти для цикла (D138). Новые моменты обмена с памятью добавляются методами с
/// реализацией по умолчанию («недоступна» или «ничего»): прежние реализации не ломаются.
///
/// **Режим идей укладки** (D169, I3 ревью задачи 4 R1-M): чтения, в ответ на которые сервер
/// может прислать раздел разбора идей или строку плана (`snapshot`, `after_compaction`,
/// `prompt_hint`, `retry_digest`), получают аргументом `ideas` последний признак run —
/// `MemoryState.ideas` драйвера. Порт состояния режима не хранит: признак выводится из журнала,
/// поэтому после resume он тот же. В аргументы эффектов признак не входит (D161): ключи и
/// аргументы прежних эффектов не меняются.
pub trait MemoryPort: Send + Sync {
    /// Сверка версий показанных задач перед работой исполнителя и фиксацией результата.
    fn work_versions<'a>(
        &'a self,
        versions: &'a std::collections::BTreeMap<String, u64>,
    ) -> BoxFuture<'a, Option<bool>> {
        Box::pin(async move { versions.is_empty().then_some(true) })
    }

    /// Для каждой из двух версий файла проверяем, входит ли другой
    /// в список возможных потребителей. Карта не даёт прав на запись.
    fn work_links<'a>(
        &'a self,
        _paths: &'a [String; 2],
        _hashes: &'a [String; 2],
    ) -> BoxFuture<'a, Option<[bool; 2]>> {
        Box::pin(async { None })
    }

    /// Project records that may already resolve a pending clarification.
    fn question_history<'a>(
        &'a self,
        _run: RunId,
        _topic: &'a str,
        // Local ranking only. The draft must never be sent as a search.
        _local: Option<(&'a str, &'a str)>,
        _budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(async { Recall::Empty })
    }

    /// Повтор актуальных правил и ловушек на длинном отрезке без компакции.
    fn reminders<'a>(&'a self, _run: RunId, _task: &'a str, _budget: u32) -> BoxFuture<'a, Recall> {
        Box::pin(async { Recall::Empty })
    }

    /// Родитель запрашивает разовую справку. Порт памяти исполнителю не передаётся.
    fn worker_brief<'a>(
        &'a self,
        _parent: RunId,
        _worker: RunId,
        _task: &'a str,
        _budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(async { Recall::Unavailable })
    }

    fn end_worker(&self, _parent: RunId, _worker: RunId) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Команды проверяются локально. Для путей из опубликованной карты
    /// порт может дополнительно проверить влияние правки.
    fn before_tools<'a>(
        &'a self,
        _project: &'a std::path::Path,
        _calls: &'a [(&'a str, &'a str)],
        _shown: &'a std::collections::BTreeSet<String>,
        _budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(async { Recall::Empty })
    }

    /// Ожидания из уже полученного индекса. Не читать диск и не ходить в сеть.
    fn read_checks(
        &self,
        _run: RunId,
        _project: &std::path::Path,
        _calls: &[(&str, &str)],
    ) -> Vec<ReadCheck> {
        Vec::new()
    }

    /// Уровень памяти; L0 — цикл пишет `memory.unavailable` на шаге 0 (D24).
    fn level(&self) -> MemoryLevel;

    /// Явная проверка вне цикла. Не регистрирует сессию и не меняет запрос модели.
    fn context_shadow(&self, _run: RunId, _budget_bytes: u32) -> BoxFuture<'_, ContextShadow> {
        Box::pin(async { ContextShadow::Unsupported })
    }

    /// Диагностика конкретной эпохи истории. Старый адаптер знает только исходное окно.
    fn context_shadow_at(
        &self,
        run: RunId,
        budget_bytes: u32,
        epoch: u32,
    ) -> BoxFuture<'_, ContextShadow> {
        if epoch == 0 {
            self.context_shadow(run, budget_bytes)
        } else {
            Box::pin(async { ContextShadow::Unsupported })
        }
    }

    /// Замороженный снимок для первого сообщения (MEM-031): `recall` события
    /// `session_start` в пределах `budget_tokens` ([`memory_budget`], MEM-060) и признак
    /// режима идей (D169); `ideas` — признак run до этого ответа.
    fn snapshot(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply>;

    /// Явное продолжение в новом доверенном диалоге. Порт может дочитать
    /// обрезанный шаг в том же бюджете и в той же квитанции снимка.
    fn resume_snapshot(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        self.snapshot(run, budget_tokens, ideas)
    }

    /// CTX-013 перед компакцией: `next_step`, очередь файлов, снимок сессии.
    fn before_compaction<'a>(&'a self, run: RunId, next_step: &'a str) -> BoxFuture<'a, ()>;

    /// MEM-050: `recall` события `recovery` после компакции, не больше `budget_tokens`;
    /// `ideas` — признак режима идей run (строка плана из идей приходит и в `recovery`).
    fn after_compaction(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, Recall>;

    /// Восстановление с метаданными для повторной сверки. Старым портам
    /// достаточно реализовать только текстовое чтение.
    fn recovery_reply(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(async move {
            self.after_compaction(run, budget_tokens, ideas)
                .await
                .into()
        })
    }

    /// Подсказка к вводу пользователя (D142, событие [`PROMPT_EVENT`]) в пределах
    /// `budget` и признак режима идей (D169); `ideas` — признак run до этого ответа.
    fn prompt_hint<'a>(
        &'a self,
        _run: RunId,
        _text: &'a str,
        _budget: u32,
        _ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'a, RecallReply> {
        Box::pin(async { Recall::Unavailable.into() })
    }

    /// Подсказка к ошибке инструмента `tool` (D142, событие [`POST_TOOL_EVENT`]).
    fn tool_error_hint<'a>(
        &'a self,
        _run: RunId,
        _tool: &'a str,
        _error: &'a str,
        _budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(async { Recall::Unavailable })
    }

    /// Отложенный повтор дайджеста шага 0 (D140, MEM-034): тот же `session_start`, поэтому и
    /// признак режима идей (D169; Minor 6 ревью задачи 4 — признак повтора не теряется).
    fn retry_digest(
        &self,
        _run: RunId,
        _budget: u32,
        _ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(async { Recall::Unavailable.into() })
    }

    /// Persist the safe projection separately from the execution journal.
    fn journal_turn(&self, _turn: JournalTurn) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn sync_work(&self, _card: WorkTask) -> BoxFuture<'_, NoteOutcome> {
        Box::pin(async { NoteOutcome::default() })
    }

    /// Снимок сессии (D149).
    fn session_note(&self, _run: RunId, _note: SessionNote) -> BoxFuture<'_, NoteOutcome> {
        Box::pin(async { NoteOutcome::default() })
    }

    /// true только после подтверждения всех хешей в `files/changed`.
    fn files_changed(&self, _run: RunId, _paths: Vec<(String, String)>) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }

    /// Конец сессии run: `ended` — run завершён, а не на паузе (D139).
    fn end_session(&self, _run: RunId, _ended: bool) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }

    fn can_write(&self) -> bool {
        false
    }
}

/// L0: память недоступна (N-16). Чтения — [`Recall::Unavailable`] (MEM-122), признака
/// режима идей нет; прочие методы — умолчания порта.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoMemory;

impl MemoryPort for NoMemory {
    fn level(&self) -> MemoryLevel {
        MemoryLevel::L0
    }

    fn snapshot(
        &self,
        _run: RunId,
        _budget_tokens: u32,
        _ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(async { Recall::Unavailable.into() })
    }

    fn before_compaction<'a>(&'a self, _run: RunId, _next_step: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn after_compaction(
        &self,
        _run: RunId,
        _budget_tokens: u32,
        _ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, Recall> {
        Box::pin(async { Recall::Unavailable })
    }
}

/// Бюджет снимка памяти по окну контекста (MEM-030), токены:
/// меньше 16384 — 200, меньше 32768 — 400, меньше 65536 — 800, иначе 1500.
pub fn memory_budget(n_ctx: u32) -> u32 {
    match n_ctx {
        0..16_384 => 200,
        16_384..32_768 => 400,
        32_768..65_536 => 800,
        _ => 1500,
    }
}
