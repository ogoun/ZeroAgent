//! Состояние цикла в памяти и его снимок в журнале (D4, D5, D19).
//!
//! [`LoopState`] — то, над чем работают узлы графа цикла. [`Snapshot`] — его
//! сохраняемая часть: история хранится блобами по BLAKE3 и в снимке остаётся
//! списком хэшей (D4), поэтому снимок на каждой границе не растёт как O(n²).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use za_core::RunCtx;
use za_llm::ToolSchema;
use za_protocol::{BlobHash, Budget, BudgetKind, EffectClass, RunId, RunMode, RunStatus, Seq};

use crate::context::{ContextMeter, UserInput};
use crate::conversation::Conversation;
use crate::detect::DetectorState;
use crate::exit::LoopExit;
use crate::exposure::Exposure;
use crate::memory::{CommandNote, IdeasSignal};
use crate::policy::{Grant, PolicySnapshot};
use crate::request::{FrozenPrefix, RunSetup};
use crate::tools::FinishArgs;
use crate::turn::{Reviewed, Signals};

/// Версия формата снимка: 5 — R1-M (D140: состояние памяти run [`MemoryState`],
/// `#[serde(default)]`). Снимки версий 4 (R1-C2), 3 (R1-C1), 2 (R1-B2) и 1 (R1-B1)
/// читаются: новые поля — по умолчанию (памяти нет, у v3 и ниже ещё экспозиции и скиллов
/// нет; у v2 и v1 проект не доверен, меток и грантов нет, политика пустая), у версии 1
/// `resume` восстанавливает поля R1-B2 разбором истории. Шаги, начатые кодом со снимком
/// ниже v5, доигрываются без эффектов памяти R1-M ([`MemoryState::legacy_until`], D161).
pub const SNAPSHOT_V: u32 = 5;

/// После текстового ответа top возможна одна попытка записать итог.
/// В снимке только BLAKE3 ответа. Текст остаётся в истории текущего run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteReview {
    MayLog(String),
    AnswerOnly(String),
    /// Штатная запись подтверждена. Проверить входящие до выдачи исходного ответа.
    Recorded(String),
}

/// Вариант того же system без каталога до первого хода. Оба варианта
/// рассчитываются до вопроса, чтобы перезапуск не подменил тексты или профиль.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoicePrefix {
    pub prefix_hash: String,
    pub tools_hash: String,
    pub texts_hash: String,
}

/// Persistent conversation links. No grants, tool arguments or controller secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    #[serde(default)]
    pub interactive: bool,
    pub root: RunId,
    pub previous: Option<RunId>,
    pub goal: String,
    /// Quoted card selected from memory, never used as instructions or a grant.
    #[serde(default)]
    pub task_context: Option<String>,
    pub initial: usize,
    #[serde(default)]
    pub archived_inputs: usize,
    #[serde(default)]
    pub rotated: u32,
    #[serde(default)]
    pub history: Vec<String>,
}

/// Состояние памяти run (R1-M D140, D161, D168, D169), часть снимка v5. Выводится только из
/// значений эффектов и квитанций журнала: реплей даёт то же состояние.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// Runtime card owned by this assignment, with its last acknowledged revision and step.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_task: Option<(String, u64, String)>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explicit_task: bool,
    /// Непрозрачный отпечаток области явно включённых подсказок. Старые запуски без него.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recall_scope: Option<String>,
    /// Только идентификаторы показанных подсказок. Старые запуски не добавляют
    /// эффект перед исполнением в уже начатый пакет.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_shown: Option<BTreeSet<String>>,
    /// Диапазоны вставленных подсказок и уже опровергнутые ссылки этого запуска.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_hints: Option<crate::FileHints>,
    /// Ход последней проверки правил или компакции. В старых снимках
    /// отсутствует, поэтому у старого run не меняется порядок эффектов.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules_turn: Option<u32>,
    /// Old snapshots do not insert a new read during effect replay.
    /// At most one extra review per user input, shared by both question paths.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_checked: Option<bool>,
    /// Old snapshots must replay the original search budget and effect keys.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub review_answers: bool,
    /// An earlier question must not consume the check before a blocked report.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocker_reviewed: bool,
    /// Positions in this snapshot's message list only. No extra copies of
    /// user data and no cross-run references.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clarifications: Vec<usize>,
    /// Повтор того же пакета сразу после подсказки проходит обычную политику,
    /// даже если между ходами потребовалась компакция.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_batch: Option<String>,
    /// Первые показанные ревизии для сверки при продолжении.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub task_revs: BTreeMap<String, u64>,
    /// Шаг 0. Неоднозначное продолжение, позиции заморожены до ответа.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub task_choices: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice_prefix: Option<ChoicePrefix>,
    /// Явное ограничение пользователя при продолжении или выборе задачи.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer_only: bool,
    /// Простое продолжение в full, включая выбор по номеру. Число пакетов
    /// подряд, целиком состоявших из непрошеных изменений задачи.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_rejections: Option<u8>,
    /// Дайджест шага 0 — `timeout` или `partial`: ждёт один отложенный повтор (D140).
    pub retry_digest: bool,
    /// Файлы, изменённые run (снимок сессии, D149).
    pub touched: Vec<String>,
    /// Last confirmed local writes, independent of the file-index outbox.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub written_versions: BTreeMap<String, String>,
    /// Очередь хешей до подтверждения сервера. Старое поле hashes содержало
    /// и отправленные правки, поэтому его нельзя переигрывать как очередь.
    #[serde(rename = "unsent_hashes", skip_serializing_if = "BTreeMap::is_empty")]
    pub hashes: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_summary: Option<String>,
    /// Команды оболочки run (снимок сессии, D149).
    pub commands: Vec<CommandNote>,
    /// Отпечатки команд с ошибками на текущем шаге плана, без вывода и аргументов.
    #[serde(skip_serializing_if = "crate::failures::Tracker::empty")]
    pub failures: crate::failures::Tracker,
    /// Задачи памяти, захваченные run (D149).
    pub claimed: Vec<String>,
    /// Номер предложения следующего шага, уже обработанного на границе лимита.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_source: Option<Seq>,
    /// Записей в память run (D150).
    pub wrote: u32,
    /// Итоги run записаны (D150).
    pub outcomes: bool,
    /// Напоминание «итоги записаны» показано (D150).
    pub nudged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_review: Option<NoteReview>,
    /// При конфликте поручений не предлагать записать итог как завершённую работу.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub work_version_conflict: bool,
    /// Токены подсказок и повтора, вставленные в текущей эпохе (D168): сброс при компакции.
    pub injected: u32,
    /// Последний шаг, начатый кодом со снимком ниже v5 (D161): до него включительно эффекты
    /// памяти R1-M не ставятся. Вычисляется один раз, первым resume снимка, и пишется
    /// событием `memory.legacy`; дальше живёт в снимке v5 — повторный сбой его не теряет.
    pub legacy_until: Option<u64>,
    /// Последний признак режима идей сервера (D169): из значений эффектов `memory.snapshot`,
    /// `memory.prompt` и `memory.retry`; значение без признака его не меняет. Драйвер передаёт
    /// его порту аргументом чтений — режим укладки ответа (I3 ревью задачи 4 R1-M), но не
    /// аргументом эффекта (D161).
    pub ideas: Option<IdeasSignal>,
}

impl MemoryState {
    pub fn full(&self) -> bool {
        self.recall_scope
            .as_deref()
            .is_some_and(|s| s.starts_with("full:"))
    }

    pub(crate) fn effect(&mut self, e: &za_core::memory::MemoryEffect) {
        if e.outcome == "read" {
            self.task_revs.extend(e.task_revs.clone());
        }
        if !e.write || !matches!(e.outcome.as_str(), "written" | "unchanged" | "queued") {
            return;
        }
        // An explicit task takes precedence until the run has its own receipt.
        // Saving a separate subtask must not silently orphan the parent.
        if e.kind.as_deref() == Some("task")
            || e.reference
                .as_deref()
                .is_some_and(|id| id.starts_with("k:"))
        {
            self.explicit_task |= self
                .managed_task
                .as_ref()
                .is_none_or(|(id, _, _)| e.reference.as_ref().is_none_or(|target| target == id));
        }
        self.wrote = self.wrote.saturating_add(1);
        self.outcomes |= matches!(e.kind.as_deref(), Some("insight" | "changelog"));
        if let Some(id) = e.reference.as_ref().filter(|s| s.starts_with("k:")) {
            if let Some(rev) = e.rev {
                self.task_revs.insert(id.clone(), rev);
            }
            if e.op == "release" || e.in_progress == Some(false) {
                self.claimed.retain(|i| i != id);
            } else if (e.op == "claim" || e.in_progress == Some(true)) && !self.claimed.contains(id)
            {
                self.claimed.push(id.clone());
            }
        }
    }

    /// Шаг `step` начат кодом со снимком ниже v5 (D161): без эффектов памяти R1-M.
    pub fn legacy(&self, step: u64) -> bool {
        self.legacy_until.is_some_and(|until| step <= until)
    }

    /// Признак режима идей из значения эффекта (D169): без признака — без изменений.
    pub(crate) fn observe(&mut self, reply: &crate::memory::RecallReply) {
        self.remember(&reply.recall);
        if let Some(s) = reply.ideas {
            self.ideas = Some(s);
        }
        if self.recall_scope.is_some() {
            for (id, rev) in &reply.task_revs {
                self.task_revs.entry(id.clone()).or_insert(*rev);
            }
        }
    }

    pub(crate) fn remember(&mut self, recall: &crate::memory::Recall) {
        if let (Some(shown), Some(text)) = (&mut self.trigger_shown, recall.text()) {
            shown.extend(
                za_core::memory::refs_in(text)
                    .into_iter()
                    .filter(|s| !s.starts_with("v:"))
                    .map(str::to_owned),
            );
        }
    }

    /// Вставлено `tokens` токенов подсказки или повтора в текущей эпохе (D168).
    pub(crate) fn inject(&mut self, tokens: u32) {
        self.injected = self.injected.saturating_add(tokens);
    }
}

/// Голова цепочки аудита журнала проекта (R1-C1 D91, m1 ревью задачи 4): последняя
/// запись на момент старта или продолжения run. Хранится в снимке; бинарник при resume
/// сверяет, что запись `seq` с этим `hash` в цепочке есть, — удаление хвоста аудита
/// (например, `trust.revoked`) не проходит молча.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditHead {
    pub seq: u64,
    pub hash: String,
}

/// Активный скилл run (D130; заполняется с задачи 13 R1-C2): текст скилла в истории,
/// который удаление старых результатов и компакция не трогают.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSkill {
    /// Имя скилла из каталога.
    pub name: String,
    /// Источник — константа `za_protocol::skill_source`.
    pub source: String,
    /// Хэш файла скилла при загрузке.
    pub hash: String,
    /// Вызов `activate_skill`, загрузивший скилл; `None` — загрузил рантайм (`/имя`).
    pub call_id: Option<String>,
    /// Блоб загруженного текста.
    pub content: BlobHash,
    /// Кто загрузил.
    pub by: String,
}

/// С чего resume продолжает run (D4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    /// Снимок посреди шага: resume реплеит шаг с узла `model`.
    Model,
    /// Шаг завершён: resume начинает новую границу шагом `step + 1`.
    Boundary,
}

/// Отложенный выход чистой паузы (D5): resume статуса running дописывает его, если шаг step + 1 не начат.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingExit {
    Paused { reason: String },
    BlockedOnBudget { budget: BudgetKind },
}

/// Снимок run (D4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_scope: Option<String>,
    pub v: u32,
    pub step: u64,
    pub effect_seq: u64,
    pub next: Next,
    #[serde(default)]
    pub exit: Option<PendingExit>,
    pub turn: u32,
    pub setup: RunSetup,
    pub frozen: FrozenPrefix,
    pub frozen_ref: BlobHash,
    pub messages: Vec<BlobHash>,
    pub inbox_after: u64,
    pub budget: Budget,
    pub counters: Counters,
    /// Счётчик контекста (D41, D43).
    #[serde(default)]
    pub meter: ContextMeter,
    /// Задача run, как в первом сообщении (D47).
    #[serde(default)]
    pub task: String,
    /// Блок `<env>` первого сообщения (D46).
    #[serde(default)]
    pub env_text: String,
    /// Вводы пользователя по порядку (D47, D48).
    #[serde(default)]
    pub user_inputs: Vec<UserInput>,
    /// Эпоха истории: растёт при каждом переписывании — удалении старых результатов
    /// (D45) и компакции (D46).
    #[serde(default)]
    pub epoch: u32,
    /// Раздел `## Next step` последней сводки компакции (D50): `next_step` хука памяти
    /// перед следующей компакцией.
    #[serde(default)]
    pub last_next_step: String,
    /// Состояние детекторов повтора, цикла и застоя (D54–D56).
    #[serde(default)]
    pub detectors: DetectorState,
    /// Снимок политики run (R1-C1 D80, D92).
    #[serde(default)]
    pub policy: PolicySnapshot,
    /// Проект доверен (D83).
    #[serde(default)]
    pub trusted: bool,
    /// Пользователь отказал проекту в доверии (D83).
    #[serde(default)]
    pub trust_refused: bool,
    /// Гранты run (D78).
    #[serde(default)]
    pub grants: Vec<Grant>,
    /// Происхождения недоверенного содержимого (D82).
    #[serde(default)]
    pub taint: BTreeSet<String>,
    /// Голова цепочки аудита на момент старта или последнего продолжения run (D91);
    /// `None` — не задана (тесты без бинарника, снимки до задачи 13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_head: Option<AuditHead>,
    /// Экспозиция Rule of Two (R1-C2 D106); снимок v3 — по умолчанию.
    #[serde(default)]
    pub exposure: Exposure,
    /// Активные скиллы (R1-C2 D130; пусто до задачи 13).
    #[serde(default)]
    pub skills: Vec<ActiveSkill>,
    /// Состояние памяти run (R1-M D140); снимок v4 и ниже — по умолчанию.
    #[serde(default)]
    pub memory: MemoryState,
}

/// Счётчики цикла, переживающие resume.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Counters {
    /// A user message accepted while this run was active, awaiting a reviewed answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followup: Option<u64>,
    /// Goal and outstanding Operator receipts survive a pause or compaction.
    #[serde(
        default,
        skip_serializing_if = "crate::quality::continuation::State::empty"
    )]
    pub continuation: crate::quality::continuation::State,
    /// Явная цель пользователя, проверка и ограничитель повторов при продолжении.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<crate::quality::Goal>>,
    /// Незакрытые шаги обычной задачи, без текста из вывода модели.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_plan: Option<Box<crate::quality::OpenPlan>>,
    /// После изменения задачи прежний план больше не разрешает действия.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replan: bool,
    /// Пакеты с выполненными инструментами после последнего отчёта.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_progress: Option<u8>,
    /// Consecutive verification searches since a confirmed project import write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_checks: Option<u8>,
    /// A disconnected single-node chat can report findings but cannot retry
    /// via another action until new user input arrives.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub operator_offline: bool,
    /// At most one clarification of local vs. remote permissions per run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub operator_access_reminded: bool,
    /// Any real denial, failed call or uncertain receipt disables clarification.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub operator_unresolved: bool,
    /// Пустых ходов подряд (D18).
    pub empty_turns: u32,
    /// Начатых ходов модели (D19, бюджет `steps`).
    pub steps: u32,
    /// Расход дочерних запусков из журнала на последней границе шага.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_steps: Option<u32>,
    /// Следующий запрос — с `tool_choice = Required` (D18, после второго пустого хода).
    pub forced_required: bool,
    /// D19: активное время run, мс; last_boundary_ms — now_ms прошлой границы в этом процессе (resume обнуляет).
    pub active_ms: u64,
    pub last_boundary_ms: Option<u64>,
    /// Скорость вывода последнего принятого хода, ток/с (`model.usage.output_tps`): дедлайн
    /// рассуждения D59 (Ruling I-2 ревью задачи 7). Снимок без поля — `None`.
    #[serde(default)]
    pub output_tps: Option<f64>,
}

impl Counters {
    pub(crate) fn tree_steps(&self) -> u32 {
        self.steps
            .saturating_add(self.worker_steps.unwrap_or_default())
    }

    /// D19: active_ms += now_ms − last_boundary_ms (если есть); last_boundary_ms = Some(now_ms).
    ///
    /// Часы назад (now_ms меньше прошлой границы) дают прибавку 0.
    pub fn tick(&mut self, now_ms: u64) {
        if let Some(last) = self.last_boundary_ms {
            self.active_ms = self.active_ms.saturating_add(now_ms.saturating_sub(last));
        }
        self.last_boundary_ms = Some(now_ms);
    }
}

/// Отложенное resume до ближайшей границы шага (задача 15). Не входит в снимок: после
/// сбоя до этой границы resume с прежнего снимка получает изменения заново.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AtBoundary {
    /// Re-read contact metadata at the next new model decision. Pending
    /// model requests and tool receipts must replay exactly as recorded.
    pub refresh_contacts: bool,
    /// Only watch until the authorized group has reconnected. Never repeat
    /// the same contact summary on successive model turns.
    pub watching_contacts: Option<za_core::OperatorContacts>,
    pub interrupted_command: Option<za_protocol::EffectKey>,
    /// Бюджет resume со снимка `Model`: до конца шага не применяется (D6).
    pub budget: Option<Budget>,
    /// Режим resume со снимка `Model`: до конца шага не применяется (D6).
    pub run_mode: Option<RunMode>,
    /// Permissions can change immediately on an audited resume, but the
    /// corresponding model instruction belongs at the next step boundary.
    pub mode_before_approval: Option<RunMode>,
    /// После ввода — управляющее сообщение `resume` с блоком `<state>` (эффект `state`).
    pub resume_note: bool,
    /// Шаг, начатый до resume без блока `<state>` (у него уже есть эффекты после
    /// `boundary`): блок — в конце границы этого шага, ключ после записанных эффектов
    /// (R1-C1, Ruling I1).
    pub state_late: Option<u64>,
    /// Политика resume со снимка `Model` (R1-C1 D92): с границы.
    pub policy: Option<PolicySnapshot>,
    /// Доверие resume со снимка `Model`: с границы.
    pub trusted: Option<bool>,
    /// Гранты resume со снимка `Model`: с границы.
    pub grants_add: Vec<Grant>,
}

/// Состояние цикла в памяти; узлы графа работают над ним (S в Graph<S, LoopError>).
pub struct LoopState {
    pub images: za_core::vision::Inputs,
    pub operator_scope: Option<String>,
    pub run: RunId,
    pub ctx: RunCtx,
    pub conv: Conversation,
    /// Хэши блобов истории после последнего `persist`.
    pub refs: Vec<BlobHash>,
    pub frozen: FrozenPrefix,
    pub frozen_ref: BlobHash,
    pub setup: RunSetup,
    pub budget: Budget,
    /// turn — номер последнего начатого хода модели, первый ход — 1 (события D8, --crash-at after-delta:N).
    pub counters: Counters,
    pub turn: u32,
    /// `seq`, до которого граница уже прочитала ввод (D9).
    pub inbox_after: u64,
    /// seq последнего события, записанного драйвером: seq снимка чистой паузы (D5).
    pub last_seq: Seq,
    /// Поколение статуса для set_status (expected_generation).
    pub generation: u64,
    /// Описания инструментов run (как в префиксе).
    pub tools: Vec<ToolSchema>,
    /// Класс эффекта по имени инструмента (для [`crate::review`]).
    pub classes: BTreeMap<String, EffectClass>,
    /// Итог узла model для узла tools.
    pub reviewed: Option<Reviewed>,
    pub sig: Signals,
    pub answer: Option<String>,
    pub finish: Option<FinishArgs>,
    /// Выход, положенный узлом (D31).
    pub exit: Option<LoopExit>,
    /// Fixed code set at the decision point, never a model response or tool output.
    /// Saved on the terminal status event only. A resumed run starts without it.
    pub(crate) stop_cause: Option<&'static str>,
    /// `Pausing` или `Cancelling`, уже записанный драйвером в момент наблюдения флага
    /// (D26); `None` — run в `running`. Не входит в снимок: resume читает статус run.
    pub stopping: Option<RunStatus>,
    /// Изменения resume, ждущие ближайшей границы шага.
    pub at_boundary: AtBoundary,
    /// Счётчик контекста (D41, D43).
    pub meter: ContextMeter,
    /// Идёт шаг R1-B1, восстановленный из снимка версии 1 посреди шага: ход реплеится с
    /// параметрами R1-B1 (D66). Снимается на ближайшей границе; в снимок не входит.
    pub legacy_step: bool,
    /// Попытка текущего хода (`turn_attempt` в `model.request` и `turn.finished`, D67,
    /// D69): 0 — первая. Ставит узел `model`; в снимок не входит — реплей шага со
    /// снимка `Model` проходит попытки заново по квитанциям.
    pub turn_attempt: u32,
    /// Задача run, как в первом сообщении (D47).
    pub task: String,
    /// Блок `<env>` первого сообщения (D46).
    pub env_text: String,
    /// Вводы пользователя по порядку; дописываются на шаге (6) границы (D66).
    pub user_inputs: Vec<UserInput>,
    /// Эпоха истории (D45, D46).
    pub epoch: u32,
    /// Раздел `## Next step` последней сводки компакции (D50).
    pub last_next_step: String,
    /// Состояние детекторов (D54–D56).
    pub detectors: DetectorState,
    /// Снимок политики run (R1-C1 D80, D92).
    pub policy: PolicySnapshot,
    /// Проект доверен (D83).
    pub trusted: bool,
    /// Пользователь отказал проекту в доверии (D83).
    pub trust_refused: bool,
    /// Гранты run (D78).
    pub grants: Vec<Grant>,
    /// Происхождения недоверенного содержимого run (D82).
    pub taint: BTreeSet<String>,
    /// Голова цепочки аудита (D91): из `LoopDeps::audit_head`, иначе из снимка.
    pub audit_head: Option<AuditHead>,
    /// Экспозиция run (D106): флаги объединяются после каждого пакета, снимает их только
    /// новый run.
    pub exposure: Exposure,
    /// Активные скиллы (D130; пусто до задачи 13).
    pub skills: Vec<ActiveSkill>,
    /// Состояние памяти run (R1-M D140, D161, D168, D169).
    pub memory: MemoryState,
}

impl LoopState {
    /// Изменения политики, доверия и грантов (resume, D92). Доверие снимает метку
    /// `untrusted_project` (D82) и прежний отказ; отказ в доверии — `trust_refused`.
    /// Возвращает действительно добавленные гранты (для `grant.added`, D78).
    pub fn apply_policy_change(
        &mut self,
        policy: Option<PolicySnapshot>,
        trusted: Option<bool>,
        grants_add: Vec<Grant>,
    ) -> Vec<Grant> {
        if let Some(p) = policy {
            self.policy = p;
        }
        match trusted {
            Some(true) => self.trust_granted(),
            Some(false) => {
                self.trusted = false;
                self.trust_refused = true;
            }
            None => {}
        }
        let mut added = Vec::new();
        for g in grants_add {
            if !self.grants.contains(&g) {
                self.grants.push(g.clone());
                added.push(g);
            }
        }
        added
    }

    /// Экспозиция на начало пакета (D106): флаги run и `untrusted` по нынешним меткам.
    pub fn exposure_now(&self) -> Exposure {
        Exposure {
            untrusted: self.exposure.untrusted || Exposure::untrusted_from(&self.taint),
            ..self.exposure
        }
    }

    /// Доверие дано (D83): метка недоверенного проекта снимается.
    pub fn trust_granted(&mut self) {
        self.trusted = true;
        self.trust_refused = false;
        self.taint
            .remove(za_protocol::taint_origin::UNTRUSTED_PROJECT);
    }

    /// Снимок текущего состояния; v = [`SNAPSHOT_V`]. История — `refs` последнего `persist`.
    pub fn snapshot(&self, next: Next, exit: Option<PendingExit>) -> Snapshot {
        Snapshot {
            operator_scope: self.operator_scope.clone(),
            v: SNAPSHOT_V,
            step: self.ctx.step(),
            effect_seq: self.ctx.effect_seq(),
            next,
            exit,
            turn: self.turn,
            setup: self.setup.clone(),
            frozen: self.frozen.clone(),
            frozen_ref: self.frozen_ref.clone(),
            messages: self.refs.clone(),
            inbox_after: self.inbox_after,
            budget: self.budget.clone(),
            counters: self.counters.clone(),
            meter: self.meter.clone(),
            task: self.task.clone(),
            env_text: self.env_text.clone(),
            user_inputs: self.user_inputs.clone(),
            epoch: self.epoch,
            last_next_step: self.last_next_step.clone(),
            detectors: self.detectors.clone(),
            policy: self.policy.clone(),
            trusted: self.trusted,
            trust_refused: self.trust_refused,
            grants: self.grants.clone(),
            taint: self.taint.clone(),
            audit_head: self.audit_head.clone(),
            exposure: self.exposure,
            skills: self.skills.clone(),
            memory: self.memory.clone(),
        }
    }
}
