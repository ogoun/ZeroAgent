//! Порт памяти ZeroAIMemory для цикла: `ZamMemory: za_core::memory::MemoryPort` (R1-M D138,
//! D136, D139–D142, D168, D169).
//!
//! - **Сессия run** регистрируется перед первым запросом run (D139). Регистрация не блокирует
//!   `/recall`: без неё сервер создаёт сессию неявно по `X-Zam-Session`
//!   (`api/sessions.rs:197-209@v0.0.12-m6.5`), теряются только метаданные (`agent`, `solution`,
//!   `area`, `agent_type`). Итог регистрации (I2 ревью задачи 4):
//!   - временная ошибка со статусом (`Busy`, `Server`, `RateLimited`, 408 `RequestTimeout`) —
//!     `/recall` идёт, регистрация повторяется при следующем вызове порта, но не раньше
//!     `Retry-After`;
//!   - срок вышел (`Timeout`) — итог `Timeout` без `/recall` (сервер молчит — второй запрос
//!     ждал бы ещё срок), повтор при следующем вызове;
//!   - нет соединения, обрыв, «не ZAM» — L0 и `Unavailable`, повтор после пробы;
//!   - прочий отказ (4xx, нарушение протокола) — без повтора, `/recall` идёт, предупреждение
//!     [`WARN_SESSION_NOT_REGISTERED`] — в отчёте `memory.recall` этого запроса.
//! - **Чтения** — `/recall` ([`crate::recall`]): дайджест шага 0 и его повтор, пакет
//!   восстановления, подсказки к вводу и к ошибке инструмента. Текст укладывается в бюджет
//!   ([`crate::fit`]); ввод подсказок маскируется до отправки. Очистку невидимых символов, маску
//!   ответа и экранирование делает драйвер (`za_agent::memory`): здесь текст ответа второй раз
//!   не чистится.
//! - **Режим идей укладки** (D169, I3 ревью задачи 4): без флага `idea_review` у сервера —
//!   всегда `Wait`; признак того же ответа (элемент `items[]` с `reason: idea_review`) —
//!   `Review`; иначе — признак run, который передал драйвер (аргумент `ideas` методов порта,
//!   `MemoryState.ideas`); нет и его — `Wait`. Порт режим не хранит: признак выводится из
//!   журнала, после resume он тот же. Признак ответа порт отдаёт полем `ideas` значения эффекта.
//!   Подсказка к ошибке инструмента (`post_tool`) идей не несёт (на теге `v0.0.12-m6.5`
//!   `idea_cand` есть только у дайджеста, `prompt` и пакета `idea_review`) — её режим `Wait`.
//! - **Без повторов ссылок** (D140): порт помнит ссылки, показанные в текущей эпохе контекста,
//!   и не показывает их снова — между дайджестом, подсказками и повтором. Дайджест шага 0
//!   (первое сообщение run) и пакет восстановления начинают новую эпоху: прежний текст уже вне
//!   контекста. Память — только в процессе: после resume порт её не знает (повтор может
//!   показать строку ещё раз).
//! - **Уровень** — `watch` ([`ZamMemory::level_watch`]): нет соединения, обрыв или «не ZAM» —
//!   L0; три `Timeout` подряд без ответа сервера (хост за фильтром, который молча отбрасывает
//!   пакеты; Minor 7 ревью задачи 4) — тоже L0, любой ответ сервера счёт сбрасывает. После L0 —
//!   проба `/api/v1/health` не чаще раза в 30 с при следующем обращении (D136), время —
//!   [`Clock`] (D165). Ошибка со статусом уровень не меняет. Уровень, флаги и проба — в
//!   [`Link`], общей с шлюзом записи (задача 6): [`ZamMemory::link`].
//! - **Отчёты** `memory.recall` (D153) копятся в порту ([`ZamMemory::drain_reports`]).
//!   С подключённым журналом порт сразу фиксирует числовую сводку без текста.
//! - Снимок, хеши правок и завершение сессии подключаются только в полном режиме.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use tokio::sync::watch;
use za_core::BoxFuture;
use za_core::memory::{ContextShadow, IdeasSignal, MemoryLevel, MemoryPort, Recall, RecallReply};
use za_protocol::RunId;
use za_secrets::MaskCell;
use za_store::ProjectStore;

use crate::clock::Clock;
use crate::discovery::{Discovery, Level};
use crate::error::{ErrorKind, ZamError};
use crate::fit::fit_with;
use crate::ideas::{IdeasMode, ideas_mode};
use crate::link::Link;
use crate::recall::{
    Answer, Ask, DIGEST_TIMEOUT_MS, FEATURE_RECALL_TIMEOUT, RECALL_PATH, RETRY_TIMEOUT_MS,
    RecallReport, error_field, outcome, prompt_field,
};
use crate::session::{RunBinding, WARN_SESSION_NOT_REGISTERED, register, session_id};
use crate::transport::{Ctx, Method, ZamClient};

mod answers;
mod impact;
mod worker;

/// Сколько отчётов `memory.recall` порт держит до [`ZamMemory::drain_reports`]; старые
/// вытесняются.
const REPORTS_MAX: usize = 256;

/// Части порта памяти, которые собирает бинарник (задачи 5, 12).
pub struct ZamParts {
    pub client: Arc<ZamClient>,
    /// Обнаружение на старте команды (D136).
    pub discovery: Discovery,
    pub binding: RunBinding,
    /// Маска процесса (D142, D160): ввод подсказок до отправки. Ячейка, а не снимок: порт
    /// берёт `current()` при каждом запросе и видит значения, раскрытые после его сборки.
    pub masker: Arc<MaskCell>,
    /// Хранилище проекта: outbox записей (задача 7); чтениям не нужно.
    pub store: Option<ProjectStore>,
    pub clock: Arc<dyn Clock>,
}

/// Изменяемое состояние порта (уровень, флаги и проба — в [`Link`]).
#[derive(Debug)]
struct State {
    /// Сессии run, регистрация которых закончена: успехом или отказом без повтора (D139).
    registered: BTreeSet<String>,
    guarded_session: Option<String>,
    /// Совпадение имени до POST или ошибка проверки запрещают и PATCH.
    refused_workers: BTreeSet<String>,
    access: Option<(String, bool)>,
    review: bool,
    /// Повтор регистрации сессии — не раньше (`Retry-After` временной ошибки).
    register_after: BTreeMap<String, Instant>,
    /// Ссылки, показанные в текущей эпохе контекста (D140).
    shown: BTreeSet<String>,
    // Display metadata for fitted references, never part of memory.recall events.
    sources: BTreeMap<String, Vec<serde_json::Value>>,
    triggers: Option<crate::triggers::Index>,
    impact: impact::Index,
    /// Ошибка отправки хешей запрещает чтение индекса до успешной синхронизации.
    files_unsent: BTreeSet<String>,
    hooks_known: bool,
    /// Выключенные типы подсказок по последнему `session_start`.
    hooks_off: Vec<String>,
    reports: VecDeque<RecallReport>,
}

impl State {
    fn disabled(&self, hook: &str) -> bool {
        self.hooks_off.iter().any(|key| key == hook)
    }

    fn automatic_impact(&self) -> bool {
        self.hooks_known
            && !self.disabled("pre_tool")
            && !self.disabled("file_context")
            && !self.disabled("code_map")
    }
}

/// Итог регистрации сессии для запроса `/recall`.
enum Registration {
    /// Запрос идёт; `Some` — предупреждение в отчёт этого запроса.
    Go(Option<String>),
    /// Запроса не будет: итог вызова.
    Stop(Recall),
}

/// No remote text, IDs or credentials cross this boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindStage {
    Project,
    Lookup,
    Register,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindError {
    NotReady,
    ProjectMismatch,
    SessionExists,
    SessionMismatch,
    Probe(BindStage, ErrorKind, Option<u16>),
}

impl BindStage {
    fn failed(self, e: &ZamError) -> BindError {
        BindError::Probe(self, e.kind, e.status)
    }
}

/// Порт памяти ZeroAIMemory.
pub struct ZamMemory {
    parts: ZamParts,
    recall_journal: Option<ProjectStore>,
    link: Arc<Link>,
    state: Mutex<State>,
}

mod journal;

fn without_other_sessions(text: &str) -> Option<String> {
    let mut drop = false;
    let mut changed = false;
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if let Some(title) = line.trim_start().strip_prefix("### ") {
            drop = title.starts_with("Прошлая работа")
                || title.starts_with("Previous work")
                || title.starts_with("Past work");
            changed |= drop;
        }
        if !drop {
            out.push_str(line);
        }
    }
    changed.then_some(out)
}

impl ZamMemory {
    /// Before the first recall, verify the live project and exact top-level
    /// session. Resume only reads. Never reopen an existing ID on a new run.
    pub async fn bind_recall(&self, run: RunId, resume: bool) -> Result<(), BindError> {
        use crate::session::{AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding};
        use BindStage as Stage;
        let b = &self.parts.binding;
        let client = &self.parts.client;
        let solution = b
            .solution
            .as_deref()
            .filter(|s| crate::scope::is_guid(s))
            .ok_or(BindError::ProjectMismatch)?;
        if !b.writable || !client.has_token() || !self.available().await {
            return Err(BindError::NotReady);
        }
        let path = format!("/api/v1/solutions/{solution}");
        let access = client
            .probe_json(&path, &Ctx::default(), SESSION_LIMIT, true)
            .await
            .map_err(|e| Stage::Project.failed(&e))?;
        let level = crate::discovery::solution_access(&access, solution)
            .ok_or(BindError::ProjectMismatch)?;
        let space = access["id"]
            .as_str()
            .or_else(|| access["space_id"].as_str())
            .filter(|s| !s.is_empty())
            .ok_or(BindError::ProjectMismatch)?;
        let sid = session_id(&b.project_id, run);
        let path = format!("{SESSIONS_PATH}/{sid}");
        // No session header on reads: a probe must not create the session.
        let cx = Ctx {
            session: None,
            solution: Some(solution),
            area: b.area.as_deref(),
        };
        let read = |after_write| client.probe_json(&path, &cx, SESSION_LIMIT, after_write);
        let session = match read(false).await {
            Ok(session) if resume => session,
            Ok(_) => return Err(BindError::SessionExists),
            Err(e) if !resume && e.kind == ErrorKind::NotFound => {
                let mut result = register(client, &sid, b, &cx).await;
                // Offline means no connection was established. Once a request
                // could have reached the server, reconcile by GET only.
                if result.as_ref().is_err_and(|e| e.kind == ErrorKind::Offline) {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    result = register(client, &sid, b, &cx).await;
                }
                if let Err(e) = &result
                    && (e.retry_after.is_some() || !crate::transport::transient(e))
                {
                    return Err(Stage::Register.failed(e));
                }
                read(true).await.map_err(|e| match result {
                    Err(write) if e.kind == ErrorKind::NotFound => Stage::Register.failed(&write),
                    _ => Stage::Verify.failed(&e),
                })?
            }
            Err(e) => return Err(Stage::Lookup.failed(&e)),
        };
        if !matches_binding(&session, &sid, b)
            || session["agent_type"] != AGENT_TYPE_TOP
            || (!resume && !session["ended_at"].is_null())
        {
            return Err(BindError::SessionMismatch);
        }
        let mut st = self.state();
        st.guarded_session = Some(sid.clone());
        st.access = Some((space.to_owned(), level == "rw"));
        st.registered.insert(sid);
        Ok(())
    }

    /// Синтетический опыт. Выдача сама по себе не подтверждает доставку.
    #[cfg(feature = "test-hooks")]
    pub async fn context_trial(
        &self,
        run: RunId,
        budget: u32,
        revision: u64,
        epoch: u32,
    ) -> Result<crate::ContextTrial<'_>, crate::TrialError> {
        crate::context::trial::prepare(
            &self.link,
            &self.parts.binding,
            run,
            budget,
            revision,
            epoch,
        )
        .await
    }

    pub fn new(p: ZamParts) -> Self {
        Self::build(p, false)
    }

    /// Отдельный приёмник статистики. Наличие parts.store включает ряд
    /// инструментов, поэтому в режиме подсказок подменять его нельзя.
    pub fn with_recall_journal(mut self, store: ProjectStore) -> Self {
        self.recall_journal = Some(store);
        self
    }

    /// Доступ к серверным данным не подтверждён. Только локальные записи
    /// через проверку аргументов, маскирование и очередь текущего проекта.
    pub fn into_deferred(self) -> Self {
        Self::build(self.parts, true)
    }

    fn build(p: ZamParts, deferred: bool) -> Self {
        let mut link = Link::new(p.client.clone(), &p.discovery, p.clock.clone());
        if deferred {
            link.defer();
        }
        let link = Arc::new(link);
        let state = State {
            registered: BTreeSet::new(),
            guarded_session: None,
            refused_workers: BTreeSet::new(),
            access: None,
            review: false,
            register_after: BTreeMap::new(),
            shown: BTreeSet::new(),
            sources: BTreeMap::new(),
            triggers: None,
            impact: impact::Index::default(),
            files_unsent: BTreeSet::new(),
            hooks_known: false,
            hooks_off: Vec::new(),
            reports: VecDeque::new(),
        };
        Self {
            parts: p,
            recall_journal: None,
            link,
            state: Mutex::new(state),
        }
    }

    /// Подписка на уровень памяти: смену видит бинарник (D137).
    pub fn level_watch(&self) -> watch::Receiver<Level> {
        self.link.subscribe()
    }

    /// Индексы на границе доверенного full-запуска. У resume отсутствует
    /// session_start, поэтому заново сверяем настройки без отметки показа.
    pub async fn load_triggers(&self, run: RunId, saved: Option<&serde_json::Value>) {
        let b = &self.parts.binding;
        let Some(solution) = b.solution.as_deref().filter(|s| crate::scope::is_guid(s)) else {
            return;
        };
        let sid = session_id(&b.project_id, run);
        if self.state().guarded_session.as_ref() != Some(&sid) {
            return;
        }
        if let Some(snapshot) = saved {
            let Some(seen) = snapshot
                .pointer("/memory/trigger_shown")
                .and_then(|v| v.as_array())
            else {
                return;
            };
            let Ok(off) = crate::discovery::check_hooks(&self.parts.client).await else {
                return;
            };
            let mut st = self.state();
            st.hooks_off = off;
            st.hooks_known = true;
            st.shown
                .extend(seen.iter().filter_map(|v| v.as_str().map(str::to_owned)));
        }
        let cx = Ctx {
            session: Some(&sid),
            solution: Some(solution),
            area: b.area.as_deref(),
        };
        let path = format!("/api/v1/triggers?solution={solution}");
        let rows = self
            .parts
            .client
            .get_json(&path, &cx, std::time::Duration::from_secs(1))
            .await;
        let mut index = rows
            .as_ref()
            .map(crate::triggers::Index::from_response)
            .unwrap_or_default();
        index.mask_titles(&self.parts.masker.current());
        self.state().triggers = Some(index);
        if let Some(snapshot) = saved {
            self.sync_snapshot_files(run, &snapshot["memory"]).await;
            self.refresh_file_refs(run).await;
        }
    }

    /// Используем только хеши из проверенного снимка этого проекта.
    /// Пути из памяти и журнала никогда не открываются повторно.
    pub async fn sync_snapshot_files(&self, run: RunId, memory: &serde_json::Value) {
        let Some(hashes) = memory["unsent_hashes"]
            .as_object()
            .filter(|v| !v.is_empty())
        else {
            return;
        };
        let paths: Vec<_> = hashes
            .iter()
            .take(256)
            .filter_map(|(p, hash)| Some((p.clone(), hash.as_str()?.to_owned())))
            .collect();
        if paths.len() != hashes.len() {
            self.state().files_unsent.insert(run.to_string());
            return;
        }
        self.files_changed(run, paths).await;
    }

    async fn refresh_file_refs(&self, run: RunId) {
        let b = &self.parts.binding;
        let Some(solution) = b.solution.as_deref().filter(|s| crate::scope::is_guid(s)) else {
            return;
        };
        let sid = session_id(&b.project_id, run);
        {
            let mut st = self.state();
            let Some(index) = &mut st.triggers else {
                return;
            };
            index.clear_files();
            if !st.files_unsent.is_empty()
                || !st.hooks_known
                || st.guarded_session.as_ref() != Some(&sid)
                || st
                    .hooks_off
                    .iter()
                    .any(|k| matches!(k.as_str(), "pre_tool" | "file_context"))
            {
                return;
            }
        }
        if self.current() == Level::L0 {
            return;
        }
        let cx = Ctx {
            session: Some(&sid),
            solution: Some(solution),
            area: b.area.as_deref(),
        };
        let path = format!("/api/v1/file-refs?solution={solution}");
        let Ok(rows) = self
            .parts
            .client
            .get_json(&path, &cx, std::time::Duration::from_secs(1))
            .await
        else {
            return;
        };
        let mut st = self.state();
        if st.files_unsent.is_empty()
            && let Some(index) = &mut st.triggers
        {
            index.replace_files(&rows);
            index.mask_titles(&self.parts.masker.current());
        }
    }

    pub async fn previous_session(&self, run: RunId) -> bool {
        let b = &self.parts.binding;
        let sid = session_id(&b.project_id, run);
        let cx = Ctx {
            session: None,
            solution: b.solution.as_deref(),
            area: b.area.as_deref(),
        };
        self.parts
            .client
            .probe_json(
                &format!("{}/{sid}", crate::session::SESSIONS_PATH),
                &cx,
                crate::session::SESSION_LIMIT,
                false,
            )
            .await
            .is_ok_and(|v| {
                crate::session::matches_binding(&v, &sid, b)
                    && v["agent_type"] == crate::session::AGENT_TYPE_TOP
                    && v["ended_at"].is_null()
            })
    }

    pub async fn verify_write_access(&self) -> bool {
        let b = &self.parts.binding;
        let Some(id) = b.solution.as_deref().filter(|s| crate::scope::is_guid(s)) else {
            return false;
        };
        b.writable
            && self.available().await
            && self
                .parts
                .client
                .probe_json(
                    &format!("/api/v1/solutions/{id}"),
                    &Ctx::default(),
                    crate::session::SESSION_LIMIT,
                    true,
                )
                .await
                .is_ok_and(|v| crate::discovery::solution_access(&v, id) == Some("rw"))
    }

    /// Только временный сбой обнаружения, до любых запросов с токеном.
    pub fn unreachable_at_start(&self) -> bool {
        self.parts.discovery.level == Level::L0
            && matches!(
                self.parts.discovery.error,
                Some(
                    ErrorKind::Offline
                        | ErrorKind::Interrupted
                        | ErrorKind::Timeout
                        | ErrorKind::Server
                        | ErrorKind::Busy
                        | ErrorKind::RequestTimeout
                )
            )
    }

    pub(crate) fn parts(&self) -> &ZamParts {
        &self.parts
    }
    pub(crate) fn review_enabled(&self) -> bool {
        self.state().review
    }
    pub fn access(&self) -> Option<(String, bool)> {
        self.state().access.clone()
    }

    // Even the "manual" snapshot is emitted by budget and quota checks.
    // Explicit memory_update_entry writes take a separate path.
    pub(crate) fn note_permissions(&self) -> (bool, bool) {
        let st = self.state();
        (
            st.hooks_known && !st.disabled("session_journal"),
            st.hooks_known && !st.disabled("checkpoint"),
        )
    }

    // Catch-up and background indexing may start before the first digest.
    // Never overwrite settings learned from a concurrent session_start.
    pub(crate) async fn ensure_hooks(&self) -> bool {
        if self.state().hooks_known {
            return true;
        }
        let Ok(off) = crate::discovery::check_hooks(&self.parts.client).await else {
            return self.state().hooks_known;
        };
        let mut st = self.state();
        if !st.hooks_known {
            st.hooks_off = off;
            st.hooks_known = true;
        }
        true
    }

    /// Автоматическая отправка карты требует также локального согласия в bfg.
    pub async fn automatic_code_map(&self) -> bool {
        self.ensure_hooks().await && !self.state().disabled("code_map")
    }

    pub(crate) fn was_shown(&self, reference: &str) -> bool {
        self.state().shown.contains(reference)
    }

    /// После проверки прав на сервере можно только сузить их для этого запуска.
    pub fn restrict_to_read(&self) {
        if let Some((_, write)) = &mut self.state().access {
            *write = false;
        }
    }

    pub fn context_sources(&self, run: RunId) -> Vec<serde_json::Value> {
        self.state()
            .sources
            .get(&run.to_string())
            .cloned()
            .unwrap_or_default()
    }

    fn record_sources(&self, run: RunId, reply: &serde_json::Value, refs: &[String]) {
        if refs.is_empty() {
            return;
        }
        let masker = self.parts.masker.current();
        let mut state = self.state();
        let rows = state.sources.entry(run.to_string()).or_default();
        for row in reply["items"].as_array().into_iter().flatten() {
            if rows.len() >= 20 {
                break;
            }
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            if id.len() != 28
                || !refs.iter().any(|r| r == id)
                || crate::fit::refs_in(id) != [id]
                || rows.iter().any(|item| item["id"] == id)
            {
                continue;
            }
            let title = row["title"].as_str().unwrap_or("");
            let title: String = masker
                .mask(title)
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect();
            rows.push(serde_json::json!({"id":id,"title":title,"age":row["age_days"].as_u64()}));
        }
    }

    pub fn solution_guid(&self) -> Option<&str> {
        self.parts
            .binding
            .solution
            .as_deref()
            .filter(|s| crate::scope::is_guid(s))
    }

    /// Связь с сервером (уровень, флаги, проба): её же берёт шлюз записи (задача 6), чтобы
    /// чтения и записи видели один уровень.
    pub fn link(&self) -> Arc<Link> {
        self.link.clone()
    }

    /// Накопленные отчёты `memory.recall` (D153), порт их забывает.
    pub fn drain_reports(&self) -> Vec<RecallReport> {
        self.state().reports.drain(..).collect()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn current(&self) -> Level {
        self.link.level()
    }

    /// Можно ли обращаться к серверу: при L0 — проба не чаще раза в [`crate::link::PROBE_INTERVAL`].
    async fn available(&self) -> bool {
        self.link.available().await
    }

    /// Нет соединения, обрыв, «не ZAM» или мёртвый хост — L0 с повторной пробой через
    /// [`crate::link::PROBE_INTERVAL`].
    fn drop_to_l0(&self, e: &ZamError) {
        self.link.drop_to_l0(e);
    }

    /// Счёт мёртвого хоста по итогу запроса ([`Link::note_outcome`]). Нет соединения, обрыв,
    /// «не ZAM» переводят в L0 сами ([`Self::failed`]).
    fn note_outcome(&self, e: Option<&ZamError>) {
        self.link.note_outcome(e);
    }

    /// Итог ошибки запроса: срок вышел — `Timeout`; сервер недоступен — `Unavailable` и L0;
    /// ошибка со статусом — `Unavailable`, уровень прежний.
    fn failed(&self, event: &str, e: &ZamError) -> Recall {
        match e.kind {
            ErrorKind::Timeout => Recall::Timeout,
            ErrorKind::Offline | ErrorKind::Interrupted | ErrorKind::NotZam => {
                self.drop_to_l0(e);
                Recall::Unavailable
            }
            _ => {
                tracing::warn!(event, error = %e, "память: /recall не удался");
                Recall::Unavailable
            }
        }
    }

    /// Регистрация сессии `sid` (D139, I2 ревью задачи 4): до успеха или отказа без повтора,
    /// временная ошибка — повтор при следующем вызове (не раньше `Retry-After`).
    async fn ensure_session(&self, sid: &str, cx: &Ctx<'_>) -> Registration {
        {
            let st = self.state();
            if st.registered.contains(sid) {
                return Registration::Go(None);
            }
            if st
                .register_after
                .get(sid)
                .is_some_and(|at| self.parts.clock.now() < *at)
            {
                return Registration::Go(None);
            }
        }
        let r = register(&self.parts.client, sid, &self.parts.binding, cx).await;
        self.note_outcome(r.as_ref().err());
        let e = match r {
            Ok(()) => {
                let mut st = self.state();
                st.register_after.remove(sid);
                st.registered.insert(sid.to_owned());
                return Registration::Go(None);
            }
            Err(e) => e,
        };
        match e.kind {
            ErrorKind::Timeout => Registration::Stop(Recall::Timeout),
            ErrorKind::Offline | ErrorKind::Interrupted | ErrorKind::NotZam => {
                self.drop_to_l0(&e);
                Registration::Stop(Recall::Unavailable)
            }
            // 408 `/problems/timeout` (тело не дошло в срок) — тоже временная: повтор безопасен
            // (сомнение 3 fix-4, Carry в задачу 5).
            ErrorKind::Busy
            | ErrorKind::Server
            | ErrorKind::RateLimited
            | ErrorKind::RequestTimeout => {
                tracing::warn!(error = %e, "память: сессия run не зарегистрирована, повтор при следующем запросе");
                if let Some(d) = e.retry_after {
                    let at = self.parts.clock.now() + d;
                    self.state().register_after.insert(sid.to_owned(), at);
                }
                Registration::Go(None)
            }
            _ => {
                tracing::warn!(error = %e, "память: сервер отказал в регистрации сессии run");
                let mut st = self.state();
                st.register_after.remove(sid);
                st.registered.insert(sid.to_owned());
                let warning = match e.status {
                    Some(s) => format!("{WARN_SESSION_NOT_REGISTERED}: {s} {}", e.kind.as_str()),
                    None => format!("{WARN_SESSION_NOT_REGISTERED}: {}", e.kind.as_str()),
                };
                Registration::Go(Some(warning))
            }
        }
    }

    async fn journal_event(
        &self,
        run: RunId,
        kind: za_protocol::EventKind,
        payload: serde_json::Value,
    ) {
        let Some(store) = &self.recall_journal else {
            return;
        };
        let event = za_protocol::NewEvent {
            run_id: run,
            parent_seq: None,
            actor: za_protocol::Actor::Runtime,
            kind,
            payload,
            tainted: false,
        };
        if store.append(event).await.is_err() {
            tracing::warn!(%run, "не удалось сохранить статистику памяти");
        }
    }

    // Вне доверенной границы находятся и строки health. Берём известные
    // признаки и числовую часть версии, без суффикса и адреса сервера.
    async fn report_connection(&self, run: RunId) {
        let discovery = &self.parts.discovery;
        let Some(info) = discovery.info.as_ref() else {
            return;
        };
        let base = info.version.split(['-', '+']).next().unwrap_or_default();
        let version = (base.split('.').count() == 3
            && base
                .split('.')
                .all(|n| !n.is_empty() && n.len() <= 5 && n.bytes().all(|b| b.is_ascii_digit())))
        .then_some(base);
        let features = [
            crate::discovery::FEATURE_M6,
            FEATURE_RECALL_TIMEOUT,
            crate::ideas::FEATURE_IDEA_REVIEW,
            crate::gateway::FEATURE_IDEMPOTENT_NODES,
        ]
        .into_iter()
        .filter(|f| info.has(f))
        .collect::<Vec<_>>();
        self.journal_event(
            run,
            za_protocol::EventKind::MemoryConnected,
            serde_json::json!({
                "level": discovery.level.as_str(), "version": version, "features": features,
                "session_hash":crate::session::web_session(self.parts.client.base(),
                    &self.parts.binding.project_id,run).map(|(_,hash)| hash)
            }),
        )
        .await;
    }

    /// Отчёт `memory.recall` с выключенными типами подсказок и предупреждением клиента.
    async fn report(&self, run: RunId, mut r: RecallReport, warning: Option<String>) {
        r.hooks_off = self.state().hooks_off.clone();
        r.warnings.extend(warning);
        // Произвольный текст сервера (в том числе warnings) не переносим
        // в журнал. Повтор по квитанции не вызывает порт второй раз.
        self.journal_event(
            run,
            za_protocol::EventKind::MemoryRecall,
            serde_json::json!({
                "event":r.event,"state":r.state,"tokens":r.tokens,"ms":r.ms,
                "rules_tokens":r.rules_tokens,"warnings_count":r.warnings.len(),
                "omitted_count":r.omitted.len(),"hooks_off_count":r.hooks_off.len()
            }),
        )
        .await;
        let mut st = self.state();
        if st.reports.len() >= REPORTS_MAX {
            st.reports.pop_front();
        }
        st.reports.push_back(r);
    }

    /// Запрос `/recall` run в бюджете `budget` и укладка ответа; `ideas` — признак режима
    /// идей run от драйвера.
    async fn ask(
        &self,
        run: RunId,
        ask: Ask,
        budget: u32,
        ideas: Option<IdeasSignal>,
    ) -> RecallReply {
        if budget == 0 {
            return Recall::Capped.into();
        }
        if !self.available().await {
            return Recall::Unavailable.into();
        }
        let b = &self.parts.binding;
        let sid = session_id(&b.project_id, run);
        let cx = Ctx {
            session: Some(&sid),
            solution: b.solution.as_deref(),
            area: b.area.as_deref(),
        };
        let warning = match self.ensure_session(&sid, &cx).await {
            Registration::Go(w) => w,
            Registration::Stop(r) => return r.into(),
        };
        let features = self.link.features();
        let mut body = ask.body(&sid, b, budget, features.contains(FEATURE_RECALL_TIMEOUT));
        if ask.event == crate::recall::RECOVERY_EVENT && self.state().disabled("code_map") {
            body["code_map"] = serde_json::json!(false);
        }
        let started = self.parts.clock.now();
        let res = self
            .parts
            .client
            .send_json(
                Method::POST,
                RECALL_PATH,
                &body,
                &cx,
                None,
                None,
                ask.limit(),
            )
            .await;
        let elapsed_ms = || {
            u64::try_from(
                self.parts
                    .clock
                    .now()
                    .saturating_duration_since(started)
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        };
        self.note_outcome(res.as_ref().err());
        let answer = res.as_ref().ok().and_then(|(_, v)| Answer::parse(v));
        if let Some(off) = answer.as_ref().and_then(|a| a.hooks_off.as_ref()) {
            let mut st = self.state();
            st.hooks_off.clone_from(off);
            st.hooks_known = true;
        }
        let history = matches!(ask.event, "session_start" | "recovery");
        if history {
            self.refresh_file_refs(run).await;
        }
        let v = match res {
            Ok((_, v)) => v,
            Err(e) => {
                let recall = self.failed(ask.event, &e);
                self.report(
                    run,
                    RecallReport::new(ask.event, recall.state(), elapsed_ms()),
                    warning,
                )
                .await;
                return recall.into();
            }
        };
        let Some(mut answer) = answer else {
            tracing::warn!(event = ask.event, "память: ответ /recall без text");
            self.report(
                run,
                RecallReport::new(ask.event, Recall::Unavailable.state(), elapsed_ms()),
                warning,
            )
            .await;
            return Recall::Unavailable.into();
        };
        // Project recall may include the current work of another conversation.
        // Its journal remains available on demand. Only explicit resumption
        // should prime a request with the cross-session history section.
        if history
            && !ask.resume
            && self.access().is_some()
            && let Some(text) = without_other_sessions(&answer.text)
        {
            answer.text = text;
            answer.tokens = None;
        }
        let mode = fit_mode(&features, &answer, ideas);
        self.state().review = mode == IdeasMode::Review;
        let mut fitted = {
            let mut st = self.state();
            if let Some(index) = &st.triggers {
                let old = crate::fit::approx_tokens(&answer.text);
                index.guard_recall(&mut answer.text);
                let extra = crate::fit::approx_tokens(&answer.text).saturating_sub(old);
                answer.tokens = answer.tokens.map(|n| n.saturating_add(extra));
            }
            let mut f = fit_with(
                &answer.text,
                budget,
                answer.tokens,
                mode,
                &answer.review_refs,
                &st.shown,
            );
            if !ask.resume {
                st.shown.extend(f.refs.iter().cloned());
            }
            if matches!(ask.event, "prompt" | "post_tool")
                && st.hooks_known
                && !st.hooks_off.iter().any(|k| k == ask.event)
                && let Some(index) = &st.triggers
            {
                let used = f.tokens.max(crate::fit::approx_tokens(&f.text));
                let remaining =
                    budget.saturating_sub(used.saturating_add(u32::from(!f.text.is_empty())));
                let lines = index.supplement(&body, &st.shown, remaining);
                if !lines.is_empty() {
                    if !f.text.is_empty() {
                        f.text.push('\n');
                    }
                    f.text.push_str(&lines);
                    f.tokens = crate::fit::approx_tokens(&f.text);
                    for id in crate::fit::refs_in(&lines) {
                        if st.shown.insert(id.to_owned()) {
                            f.refs.push(id.to_owned());
                        }
                    }
                }
            }
            f
        };
        let guarded = self.state().guarded_session.as_ref() == Some(&sid);
        let mut task_revs =
            if guarded && matches!(ask.event, "session_start" | "prompt" | "recovery") {
                crate::task_versions::capture(&self.parts, &v, &fitted.refs).await
            } else {
                BTreeMap::new()
            };
        if guarded
            && ask.resume
            && let Some((space, _)) = self.access()
        {
            crate::task_versions::complete_step(
                &self.parts,
                &cx,
                &space,
                &mut task_revs,
                &mut fitted,
                &answer,
                (budget, mode),
            )
            .await;
        }
        if ask.resume {
            self.state().shown.extend(fitted.refs.iter().cloned());
        }
        if !fitted.text.trim().is_empty() {
            self.record_sources(run, &v, &fitted.refs);
        }
        let recall = outcome(&fitted, answer.timed_out());
        self.report(
            run,
            RecallReport::new(ask.event, recall.state(), elapsed_ms())
                .with_answer(&fitted, &answer),
            warning,
        )
        .await;
        RecallReply {
            recall,
            task_revs,
            ideas: (!answer.review_refs.is_empty()).then_some(IdeasSignal::Review),
        }
    }
}

/// Режим укладки ответа (D169): признак того же ответа (`items[].reason: idea_review`) важнее
/// признака run `ideas`; без флага `idea_review` у сервера — `Wait` ([`ideas_mode`]).
fn fit_mode(features: &BTreeSet<String>, answer: &Answer, ideas: Option<IdeasSignal>) -> IdeasMode {
    let visible = if answer.review_refs.is_empty() {
        ideas
    } else {
        Some(IdeasSignal::Review)
    };
    ideas_mode(features, visible.map(IdeasSignal::as_str))
}

impl ZamMemory {
    async fn initial_snapshot(
        &self,
        run: RunId,
        budget: u32,
        ideas: Option<IdeasSignal>,
        resume: bool,
    ) -> RecallReply {
        self.state().shown.clear();
        self.report_connection(run).await;
        let mut ask = Ask::digest(DIGEST_TIMEOUT_MS);
        ask.resume = resume;
        self.ask(run, ask, budget, ideas).await
    }

    /// One batched, read-only view for the paused-task picker. This is
    /// advisory only. The actual run still checks its own frozen revisions.
    pub async fn current_task_versions(
        &self,
        tasks: &BTreeMap<String, u64>,
    ) -> Option<BTreeMap<String, u64>> {
        crate::task_versions::read(&self.parts, tasks).await
    }

    /// Сверка до воспроизведения ответов и выполнения действий.
    pub async fn tasks_unchanged(&self, versions: &BTreeMap<String, u64>) -> Option<bool> {
        crate::task_versions::unchanged(&self.parts, versions).await
    }
}

impl MemoryPort for ZamMemory {
    fn question_history<'a>(
        &'a self,
        run: RunId,
        topic: &'a str,
        local: Option<(&'a str, &'a str)>,
        budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(worker::question_history(self, run, topic, local, budget))
    }

    fn work_versions<'a>(
        &'a self,
        versions: &'a BTreeMap<String, u64>,
    ) -> BoxFuture<'a, Option<bool>> {
        Box::pin(self.tasks_unchanged(versions))
    }

    fn reminders<'a>(&'a self, run: RunId, task: &'a str, budget: u32) -> BoxFuture<'a, Recall> {
        Box::pin(worker::reminders(self, run, task, budget))
    }

    fn work_links<'a>(
        &'a self,
        paths: &'a [String; 2],
        hashes: &'a [String; 2],
    ) -> BoxFuture<'a, Option<[bool; 2]>> {
        Box::pin(impact::links(self, paths, hashes))
    }

    fn worker_brief<'a>(
        &'a self,
        parent: RunId,
        worker: RunId,
        task: &'a str,
        budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(worker::brief(self, parent, worker, task, budget))
    }

    fn end_worker(&self, parent: RunId, worker: RunId) -> BoxFuture<'_, ()> {
        Box::pin(worker::end(self, parent, worker))
    }

    fn before_tools<'a>(
        &'a self,
        project: &'a std::path::Path,
        calls: &'a [(&'a str, &'a str)],
        shown: &'a BTreeSet<String>,
        budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(impact::before(self, project, calls, shown, budget))
    }

    fn read_checks(
        &self,
        run: RunId,
        project: &std::path::Path,
        calls: &[(&str, &str)],
    ) -> Vec<za_core::memory::ReadCheck> {
        if self.current() == Level::L0 {
            return Vec::new();
        }
        let st = self.state();
        if !st.hooks_known
            || !st.files_unsent.is_empty()
            || st.guarded_session.as_ref() != Some(&session_id(&self.parts.binding.project_id, run))
            || st
                .hooks_off
                .iter()
                .any(|k| matches!(k.as_str(), "pre_tool" | "file_context"))
        {
            return Vec::new();
        }
        st.triggers.as_ref().map_or_else(Vec::new, |index| {
            index.read_checks(run, project, calls, &st.shown)
        })
    }

    fn context_shadow(&self, run: RunId, budget_bytes: u32) -> BoxFuture<'_, ContextShadow> {
        self.context_shadow_at(run, budget_bytes, 0)
    }

    fn context_shadow_at(
        &self,
        run: RunId,
        budget_bytes: u32,
        epoch: u32,
    ) -> BoxFuture<'_, ContextShadow> {
        Box::pin(crate::context::shadow(
            &self.link,
            &self.parts.binding,
            run,
            budget_bytes,
            epoch,
        ))
    }

    fn level(&self) -> MemoryLevel {
        match self.current() {
            Level::L0 => MemoryLevel::L0,
            Level::L1 => MemoryLevel::L1,
            Level::L2 => MemoryLevel::L2,
        }
    }

    fn can_write(&self) -> bool {
        self.access().is_some_and(|(_, rw)| rw)
    }

    fn journal_turn(&self, turn: za_core::memory::JournalTurn) -> BoxFuture<'_, ()> {
        Box::pin(self.queue_turn(turn))
    }

    fn sync_work(
        &self,
        card: za_core::memory::WorkTask,
    ) -> BoxFuture<'_, za_core::memory::NoteOutcome> {
        Box::pin(crate::snapshot::sync_work(self, card))
    }

    fn session_note(
        &self,
        run: RunId,
        note: za_core::memory::SessionNote,
    ) -> BoxFuture<'_, za_core::memory::NoteOutcome> {
        Box::pin(crate::snapshot::send(self, run, note))
    }

    fn files_changed(&self, run: RunId, paths: Vec<(String, String)>) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            if paths.is_empty() {
                return true;
            }
            let expected: serde_json::Value = paths
                .iter()
                .cloned()
                .map(|(p, h)| (p, serde_json::Value::String(h)))
                .collect();
            let sent = crate::snapshot::changed(self, run, paths).await;
            if sent
                && let Some(store) = &self.parts.store
                && let Err(e) = store.acknowledge_files(run, expected).await
            {
                tracing::warn!(%run, error = %e, "не сохранено подтверждение хешей");
            }
            let mut st = self.state();
            if sent {
                st.files_unsent.remove(&run.to_string());
            } else {
                st.files_unsent.insert(run.to_string());
                if let Some(index) = &mut st.triggers {
                    index.clear_files();
                }
            }
            sent
        })
    }

    fn end_session(&self, run: RunId, ended: bool) -> BoxFuture<'_, bool> {
        Box::pin(crate::snapshot::end(self, run, ended))
    }

    fn snapshot(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(self.initial_snapshot(run, budget_tokens, ideas, false))
    }

    fn resume_snapshot(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(self.initial_snapshot(run, budget_tokens, ideas, true))
    }

    /// Драйвер уже отправил pre_compact через session_note. Ключ старого эффекта сохраняется.
    fn before_compaction<'a>(&'a self, _run: RunId, _next_step: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn after_compaction(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, Recall> {
        Box::pin(async move { self.recovery_reply(run, budget_tokens, ideas).await.recall })
    }

    fn recovery_reply(
        &self,
        run: RunId,
        budget_tokens: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(async move {
            // Новая эпоха: показанное до компакции уже вне контекста.
            self.state().shown.clear();
            if self.state().disabled("recovery") {
                self.report(
                    run,
                    RecallReport::new("recovery", Recall::Empty.state(), 0),
                    None,
                )
                .await;
                self.refresh_file_refs(run).await;
                Recall::Empty.into()
            } else {
                self.ask(run, Ask::recovery(), budget_tokens, ideas).await
            }
        })
    }

    fn prompt_hint<'a>(
        &'a self,
        run: RunId,
        text: &'a str,
        budget: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'a, RecallReply> {
        Box::pin(async move {
            let prompt = prompt_field(&self.parts.masker.current(), text);
            self.ask(run, Ask::prompt(prompt), budget, ideas).await
        })
    }

    fn tool_error_hint<'a>(
        &'a self,
        run: RunId,
        tool: &'a str,
        error: &'a str,
        budget: u32,
    ) -> BoxFuture<'a, Recall> {
        Box::pin(async move {
            let error = error_field(&self.parts.masker.current(), error);
            // `post_tool` идей не несёт: режим укладки — `Wait`.
            self.ask(run, Ask::post_tool(tool, error), budget, None)
                .await
                .recall
        })
    }

    fn retry_digest(
        &self,
        run: RunId,
        budget: u32,
        ideas: Option<IdeasSignal>,
    ) -> BoxFuture<'_, RecallReply> {
        Box::pin(async move {
            self.ask(run, Ask::digest(RETRY_TIMEOUT_MS), budget, ideas)
                .await
        })
    }
}
