//! У каждого ответа ровно один получатель. Идентификатор запроса равен номеру события.
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use super::replay::Archive;
use axum::response::sse::Event;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::sync::{mpsc as channel, oneshot};
use za_agent::{InputMode, RunControl};

const MAX_EVENTS: usize = 32768;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Item {
    pub(super) id: u64,
    pub(super) kind: String,
    pub(super) text: String,
    /// UTF-16 length of the masked user text, excluding any attachment label.
    /// Absent on older events, menu commands, confirmations and form replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) recall: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) since: Option<i64>,
}

pub(crate) struct UserLine {
    pub text: String,
    pub attachment: Option<Box<za_agent::TextAttachment>>,
}

#[derive(Default)]
struct Log {
    reset_requested: bool,
    counters: super::metrics::Counters,
    id: u64,
    bytes: usize,
    events: VecDeque<Item>,
    home: Option<PathBuf>,
    project: Option<PathBuf>,
    catalog_root: Option<PathBuf>,
    pending: Option<&'static str>,
    automatic: Option<crate::schedule::daemon::Service>,
    conversation: Option<Vec<u8>>,
    restored: Option<(PathBuf, Vec<u8>)>,
    memory_mode: crate::memory::MemoryMode,
    edit_mode: Option<za_protocol::RunMode>,
    selected_mode: Option<(za_protocol::RunMode, u64)>,
    archive: Option<Archive>,
    waiting: Option<(u64, mpsc::Sender<UserLine>)>,
    active: Option<(u64, RunControl)>,
    resource_config: za_res::ResourcesConfig,
    resource_gateway: Option<(za_llm::Gateway, std::time::Instant)>,
    models: BTreeMap<String, String>,
    connections: serde_json::Value,
    helper: Option<(String, bool)>,
    inputs: Option<channel::Sender<Input>>,
    // Active task only. The HTTP waiter can disappear after journal commit.
    // Keep the receipt and payload fingerprint, never another copy of the input.
    deliveries: BTreeMap<uuid::Uuid, (blake3::Hash, watch::Receiver<Option<bool>>)>,
    stops: Option<channel::Sender<Stop>>,
    closed: bool,
}

impl Log {
    // A view follows the local run, or the current prompt while it waits for input.
    // Only the ready prompt grants edit access.
    fn can_view(&self, id: u64) -> bool {
        if self.closed {
            return false;
        }
        match &self.active {
            Some((seq, _)) => self.project.is_some() && *seq == id,
            None => self
                .current_prompt(id)
                .is_some_and(|kind| kind == "ready" || self.project.is_some()),
        }
    }

    fn current_prompt(&self, id: u64) -> Option<&str> {
        let (prompt, _) = self.waiting.as_ref()?;
        let event = self.events.iter().rev().find(|e| e.id == id)?;
        (!self.closed && *prompt == id).then_some(event.kind.as_str())
    }

    fn ready_for(&self, id: u64) -> bool {
        self.current_prompt(id) == Some("ready")
    }

    fn push(&mut self, kind: &'static str, text: String) -> u64 {
        self.push_event(kind, text, None)
    }

    fn push_event(&mut self, kind: &'static str, text: String, recall: Option<usize>) -> u64 {
        self.id += 1;
        self.bytes += text.len();
        self.events.push_back(Item {
            id: self.id,
            kind: kind.into(),
            text,
            recall,
            since: matches!(kind, "question" | "confirm" | "form")
                .then(|| jiff::Timestamp::now().as_millisecond()),
        });
        while (self.bytes > MAX_BYTES || self.events.len() > MAX_EVENTS) && self.events.len() > 1 {
            let mut page = Vec::new();
            let mut size = 0;
            while self.events.len() > 1 && page.len() < 256 && size < 65536 {
                let old = self.events.pop_front().expect("nonempty");
                size += old.text.len();
                page.push(old);
            }
            self.bytes -= size;
            if let Some(home) = &self.home {
                if self.archive.is_none() {
                    self.archive = Archive::create(home).ok();
                }
                if !self
                    .archive
                    .as_mut()
                    .is_some_and(|a| a.append(&page).is_ok())
                {
                    self.home = None;
                    std::eprintln!(
                        "{}",
                        crate::interactive::copy(
                            "Could not save part of the session history. Some events may be missing on reconnect.",
                            "Не удалось сохранить часть истории UI. При переподключении возможен пропуск."
                        )
                    );
                }
            }
        }
        self.id
    }

    fn pending(&self, after: u64) -> Option<Item> {
        let start = self.events.front()?.id;
        self.events
            .get(usize::try_from(after.checked_sub(start - 1)?).ok()?)
            .cloned()
    }

    fn replay(&mut self, after: u64) -> VecDeque<Item> {
        if let Some(items) = self.archive.as_mut().and_then(|a| a.read(after + 1).ok()) {
            return items;
        }
        let text = crate::interactive::copy(
            "Some events could not be restored. Check /history and the current task status.",
            "Не удалось восстановить часть событий. Проверьте /history и текущее состояние задачи.",
        );
        VecDeque::from([Item {
            id: self.events.front().expect("hot tail").id - 1,
            kind: "gap".into(),
            text: text.into(),
            recall: None,
            since: None,
        }])
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Restart {
    #[serde(default)]
    pub(super) thread: Option<String>,
    pub(super) project: PathBuf,
    conversation: String,
    events: Vec<Item>,
    ru: bool,
}

#[derive(Clone)]
pub(super) struct Session {
    pub(super) thread: Option<String>,
    russian: Arc<std::sync::atomic::AtomicBool>,
    pub(super) memory: Arc<super::memory::Profile>,
    pub(super) preferences: Arc<Mutex<super::settings::Profile>>,
    pub(super) scheduler: Option<crate::schedule::daemon::Service>,
    pub(super) metrics_enabled: bool,
    log: Arc<Mutex<Log>>,
    changed: watch::Sender<u64>,
    reading_tree: Arc<tokio::sync::Mutex<()>>,
    pub(super) reading_resources: Arc<tokio::sync::Mutex<()>>,
    pub(super) reading_journal: Arc<tokio::sync::Mutex<()>>,
}

tokio::task_local!(static CURRENT: Session);
// Only the interactive conversation has this capability. Background jobs,
// peer requests and auxiliary models never inherit the owner's UI.
tokio::task_local!(static CONTROLLER: std::sync::Weak<super::App>);

pub(super) fn controller() -> Option<std::sync::Weak<super::App>> {
    CONTROLLER.try_with(Clone::clone).ok()
}
// HTTP and relay tasks may use the paired page's memory connection
// for session links, Vault and masking, without receiving the conversation.
tokio::task_local!(static PEER_MEMORY: Arc<super::memory::Profile>);

pub(super) async fn with_memory_profile<F: Future>(session: &Session, f: F) -> F::Output {
    PEER_MEMORY.scope(session.memory.clone(), f).await
}

pub(crate) fn peer_worker<F: Future>(f: F) -> impl Future<Output = F::Output> {
    let profile = PEER_MEMORY.try_with(Arc::clone).ok();
    async move {
        match profile {
            Some(profile) => PEER_MEMORY.scope(profile, f).await,
            None => f.await,
        }
    }
}

/// Publish only the safe model fields for this prompt.
pub(crate) fn connections(
    cfg: &crate::config::AgentConfig,
    current: Option<&str>,
    general: bool,
    project: &std::path::Path,
    helper: Option<&str>,
) {
    let _ = CURRENT.try_with(|session| {
        let mut rows = super::settings::connections(cfg, current, general);
        rows["helper"] = serde_json::json!(helper);
        let mut log = session.lock();
        log.connections = rows;
        log.resource_config = cfg.resources.clone();
        // Keep the catalogue visible in general chat without enabling workspace access.
        log.catalog_root = Some(project.to_owned());
    });
}

/// The browser supplies a ready-event ID only. Never accept a path over HTTP.
pub(crate) fn journal_project(
    project: Option<&std::path::Path>,
    memory_mode: crate::memory::MemoryMode,
    mode: za_protocol::RunMode,
) {
    let _ = CURRENT.try_with(|session| {
        let mut log = session.lock();
        log.project = project.map(std::path::Path::to_path_buf);
        log.memory_mode = memory_mode;
        log.edit_mode = project.and_then(|_| {
            (!matches!(
                mode,
                za_protocol::RunMode::ReadOnly | za_protocol::RunMode::Plan
            ))
            .then_some(mode)
        });
    });
}

/// Keep the same ready prompt reserved until a local edit finishes, including
/// when the HTTP client disconnects. No user line is sent to the model.
pub(super) struct EditPermit {
    session: Session,
    prompt: Option<(u64, mpsc::Sender<UserLine>)>,
    pub mode: za_protocol::RunMode,
}

impl Drop for EditPermit {
    fn drop(&mut self) {
        let mut log = self.session.lock();
        if !log.closed && log.waiting.is_none() {
            log.waiting = self.prompt.take();
        }
    }
}

impl Session {
    pub(super) fn is_russian(&self) -> bool {
        self.russian.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn set_language(&self, headers: &axum::http::HeaderMap) {
        if let Some(value) = headers.get("x-zeroagent-lang")
            && (value == "en" || value == "ru")
        {
            self.russian
                .store(value == "ru", std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub fn new(home: PathBuf) -> Self {
        Self {
            thread: None,
            russian: Arc::default(),
            memory: Arc::new(super::memory::Profile::open(&home)),
            preferences: Arc::new(Mutex::new(super::settings::Profile::open(&home))),
            scheduler: None,
            metrics_enabled: false,
            log: Arc::new(Mutex::new(Log {
                home: Some(home),
                ..Log::default()
            })),
            changed: watch::channel(0).0,
            reading_tree: Arc::default(),
            reading_resources: Arc::default(),
            reading_journal: Arc::default(),
        }
    }

    pub fn valid_cursor(&self, after: u64) -> bool {
        after <= self.lock().id
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn metrics(&self) -> super::metrics::Snapshot {
        let log = self.lock();
        super::metrics::Snapshot {
            counters: log.counters,
            events: log.id,
            bytes: log.bytes,
            waiting: log.waiting.is_some(),
            active: log.active.is_some(),
        }
    }

    pub(super) fn emit(&self, kind: &'static str, text: String) {
        let mut log = self.lock();
        let id = log.push(kind, text);
        self.changed.send_replace(id);
    }

    // The calling operation selects the event type. Translated labels and
    // untrusted question text cannot change what the browser may submit.
    fn ready(&self, prompt: &str) -> mpsc::Receiver<UserLine> {
        self.wait_for_line("ready", prompt)
    }

    fn question(&self, prompt: &str) -> mpsc::Receiver<UserLine> {
        self.wait_for_line("question", prompt)
    }

    fn confirm(&self, prompt: &str) -> mpsc::Receiver<UserLine> {
        self.wait_for_line("confirm", prompt)
    }

    fn form(&self, prompt: &str) -> mpsc::Receiver<UserLine> {
        self.wait_for_line("form", prompt)
    }

    fn wait_for_line(&self, kind: &'static str, prompt: &str) -> mpsc::Receiver<UserLine> {
        let (tx, rx) = mpsc::channel();
        let mut log = self.lock();
        if !log.closed {
            let id = log.push(kind, prompt.trim().to_owned());
            log.waiting = Some((id, tx));
            self.changed.send_replace(id);
        }
        rx
    }

    /// Dropping the sender means cancellation. An empty line would accept a default.
    pub(super) fn dismiss(&self, id: u64) -> bool {
        let mut log = self.lock();
        if log.closed
            || log.waiting.as_ref().map(|w| w.0) != Some(id)
            || log.current_prompt(id) != Some("form")
        {
            return false;
        }
        log.waiting.take();
        let seq = log.push("accepted", String::new());
        self.changed.send_replace(seq);
        true
    }

    pub fn accept(
        &self,
        id: u64,
        text: String,
        attachment: Option<Box<za_agent::TextAttachment>>,
        composer: bool,
    ) -> bool {
        let mut log = self.lock();
        if log.closed || log.waiting.as_ref().map(|w| w.0) != Some(id) {
            return false;
        }
        let ready = log.ready_for(id);
        if (attachment.is_some() && !ready) || (ready && text.trim().starts_with("/memory setup")) {
            return false;
        }
        let Some((_, tx)) = log.waiting.take() else {
            return false;
        };
        // Не повторяем в истории данные формы подключения и ответы на вопросы.
        let mut echo = if ready {
            za_memory::process_mask(self.memory.token().as_ref())
                .current()
                .mask(&text)
                .into_owned()
        } else {
            String::new()
        };
        let recall =
            (ready && composer && !echo.trim().is_empty()).then(|| echo.encode_utf16().count());
        if let Some(file) = &attachment {
            let (label, unit) = if !file.images().is_empty() {
                if self.is_russian() {
                    ("Вложения с изображениями", "Б")
                } else {
                    ("Image attachments", "B")
                }
            } else if self.is_russian() {
                ("Текстовое вложение", "Б")
            } else {
                ("Text attachment", "B")
            };
            echo.push_str(&format!("\n[{label} · {} {unit}]", file.bytes()));
        }
        if tx
            .send(UserLine {
                text: text.trim().to_owned(),
                attachment,
            })
            .is_err()
        {
            return false;
        }
        let seq = log.push_event("accepted", echo, recall);
        self.changed.send_replace(seq);
        true
    }

    /// Settings are permitted only between turns. Commit and consume the same ready ID
    /// under one lock, even if a different tab answered while the server was probing.
    pub(super) fn with_ready<T>(
        &self,
        id: u64,
        update: impl FnOnce(&std::path::Path) -> (T, bool),
    ) -> Result<T, super::Code> {
        self.with_update(id, "/memory setup", update)
    }

    pub(super) fn with_update<T>(
        &self,
        id: u64,
        command: &'static str,
        update: impl FnOnce(&std::path::Path) -> (T, bool),
    ) -> Result<T, super::Code> {
        let mut log = self.lock();
        if log.closed
            || log.project.is_none()
            || log.waiting.as_ref().map(|w| w.0) != Some(id)
            || !log.ready_for(id)
        {
            return Err(super::Code::CONFLICT);
        }
        let (result, changed) = update(log.project.as_deref().ok_or(super::Code::CONFLICT)?);
        if changed {
            let (_, tx) = log.waiting.take().ok_or(super::Code::CONFLICT)?;
            tx.send(UserLine {
                text: command.into(),
                attachment: None,
            })
            .map_err(|_| super::Code::CONFLICT)?;
            let seq = log.push("accepted", String::new());
            self.changed.send_replace(seq);
        }
        Ok(result)
    }

    pub(super) fn current_project(&self, id: u64) -> Option<(PathBuf, PathBuf)> {
        let log = self.lock();
        if !log.ready_for(id) {
            return None;
        }
        Some((log.home.clone()?, log.project.clone()?))
    }

    pub(super) fn visible_project(&self, id: u64) -> Option<(PathBuf, PathBuf)> {
        let log = self.lock();
        if !log.can_view(id) {
            return None;
        }
        Some((log.home.clone()?, log.project.clone()?))
    }

    // The active run owns journal.lock. Reuse its store only for read-only panels
    // of this exact project and run, including while an approval is pending.
    pub(super) fn view_store(&self, id: u64) -> Option<za_store::ProjectStore> {
        let log = self.lock();
        let (seq, ctl) = log.active.as_ref()?;
        (*seq == id && log.can_view(id) && log.project.is_some()).then(|| ctl.store().clone())
    }

    pub(super) fn viewed_run(&self, id: u64) -> Option<za_protocol::RunId> {
        let log = self.lock();
        log.active
            .as_ref()
            .filter(|(seq, _)| *seq == id)
            .map(|(_, ctl)| ctl.run_id())
    }

    pub(super) fn catalog(&self, id: u64) -> Option<(PathBuf, PathBuf, bool)> {
        let log = self.lock();
        if !log.can_view(id) {
            return None;
        }
        Some((
            log.home.clone()?,
            log.catalog_root.clone()?,
            log.project.is_none(),
        ))
    }

    pub(super) fn resource_source(&self, id: u64) -> Option<super::resources::Source> {
        let log = self.lock();
        if log.active.is_none() && log.can_view(id) {
            return Some(super::resources::Source::Idle(
                za_res::MonitorConfig::from_resources(
                    &log.resource_config,
                    log.home.clone()?,
                    Vec::new(),
                    None,
                ),
            ));
        }
        if log.closed || log.project.is_none() || log.active.as_ref()?.0 != id {
            return None;
        }
        let (gateway, start) = log.resource_gateway.as_ref()?;
        Some(super::resources::Source::Task(
            gateway.clone(),
            start.elapsed(),
        ))
    }

    pub(super) fn model_choices(&self, id: u64) -> Option<serde_json::Value> {
        let log = self.lock();
        if !log.can_view(id) {
            return None;
        }
        Some(log.connections.clone())
    }

    pub(super) fn can_edit(&self, id: u64) -> bool {
        self.current_project(id).is_some() && self.lock().edit_mode.is_some()
    }

    pub(super) fn reserve_edit(&self, id: u64) -> Option<EditPermit> {
        let mut log = self.lock();
        if !log.ready_for(id) {
            return None;
        }
        let mode = log.edit_mode?;
        Some(EditPermit {
            session: self.clone(),
            prompt: log.waiting.take(),
            mode,
        })
    }

    /// Keep the file browser out of pending user decisions.
    pub(super) fn workspace_project(&self, id: u64) -> Option<(PathBuf, PathBuf)> {
        if let Some(pair) = self.current_project(id) {
            return Some(pair);
        }
        let log = self.lock();
        if log.closed || log.waiting.is_some() || log.active.as_ref()?.0 != id {
            return None;
        }
        Some((log.home.clone()?, log.project.clone()?))
    }

    pub(super) fn workspace_store(&self, id: u64) -> Option<za_store::ProjectStore> {
        let log = self.lock();
        let (seq, ctl) = log.active.as_ref()?;
        (*seq == id && log.project.is_some() && !log.closed && log.waiting.is_none())
            .then(|| ctl.store().clone())
    }

    pub(super) fn current_memory_mode(&self) -> crate::memory::MemoryMode {
        self.lock().memory_mode
    }

    // Closing a panel can cancel HTTP while its blocking SQLite read is still
    // running. Let the next view wait briefly without starting concurrent reads.
    pub(super) async fn journal_reader(
        &self,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, super::Code> {
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.reading_journal.clone().lock_owned(),
        )
        .await
        .map_err(|_| super::Code::TOO_MANY_REQUESTS)
    }

    pub(super) async fn timeline(&self, id: u64) -> Result<Vec<u8>, super::Code> {
        let current = || self.visible_project(id);
        let (home, project) = current().ok_or(super::Code::CONFLICT)?;
        let guard = self.journal_reader().await?;
        let bytes = tokio::task::spawn_blocking(move || {
            // Hold the limit even if the client disconnects during the SQLite read.
            let _guard = guard;
            let dir = match crate::run::existing_journal(&home, &project) {
                Ok(dir) => dir,
                Err(crate::run::RunError::NoJournal(_)) => return Ok(b"[false,[]]".to_vec()),
                Err(_) => return Err(super::Code::SERVICE_UNAVAILABLE),
            };
            let page =
                za_store::progress::timeline(&dir).map_err(|_| super::Code::SERVICE_UNAVAILABLE)?;
            // Explicit field allowlist, including lossless sequence numbers for JS.
            let headers = page
                .items
                .into_iter()
                .map(|r| (r.seq.to_string(), r.ts, r.kind, r.agent))
                .collect::<Vec<_>>();
            serde_json::to_vec(&(page.before.is_some(), headers))
                .map_err(|_| super::Code::INTERNAL_SERVER_ERROR)
        })
        .await
        .map_err(|_| super::Code::SERVICE_UNAVAILABLE)??;
        current().ok_or(super::Code::CONFLICT)?;
        Ok(bytes)
    }

    pub(super) async fn tree(&self, id: u64) -> Result<LiveView, super::Code> {
        let _reader = self
            .reading_tree
            .try_lock()
            .map_err(|_| super::Code::TOO_MANY_REQUESTS)?;
        let active = || {
            let log = self.lock();
            if log.closed {
                return None;
            }
            log.active
                .as_ref()
                .filter(|(seq, _)| *seq == id)
                .map(|(_, ctl)| (ctl.clone(), log.models.clone(), log.helper.clone()))
        };
        let (ctl, labels, selected) = active().ok_or(super::Code::CONFLICT)?;
        let helper = if let Some((profile, enabled)) = selected {
            let run = ctl.run_id();
            let usage = ctl
                .store()
                .endpoint_usage(run, za_agent::reviewer_ids(run), profile.clone())
                .await
                .ok();
            Some(
                serde_json::json!({"profile":profile,"model":labels.get(&profile),"enabled":enabled,
                "usage":usage.map(|(calls,input,output,missing)|serde_json::json!({
                "calls":calls,"input":input,"output":output,"missing":missing}))}),
            )
        } else {
            None
        };
        let mut tree = ctl
            .store()
            .live_tree_named(ctl.run_id(), labels)
            .await
            .map_err(|_| super::Code::SERVICE_UNAVAILABLE)?;
        if active().is_none() {
            return Err(super::Code::CONFLICT);
        }
        for row in &mut tree.agents {
            row.can_correct = ctl.can_correct(row.id);
        }
        Ok(LiveView { tree, helper })
    }

    pub(super) async fn control(
        &self,
        id: u64,
        action: za_store::StopAction,
        worker: Option<WorkerTarget>,
        correction: Option<(String, InputMode)>,
    ) -> bool {
        let (ack, rx) = oneshot::channel();
        {
            let log = self.lock();
            if log.closed || log.active.as_ref().map(|(seq, _)| *seq) != Some(id) {
                return false;
            }
            let Some(tx) = &log.stops else {
                return false;
            };
            if tx
                .try_send(Stop {
                    action,
                    worker,
                    correction,
                    ack,
                })
                .is_err()
            {
                return false;
            }
        }
        rx.await.unwrap_or(false)
    }

    pub(super) async fn input(&self, id: u64, mode: Steering, text: String) -> bool {
        let (ack, rx) = oneshot::channel();
        {
            let log = self.lock();
            if log.closed || log.active.as_ref().map(|(seq, _)| *seq) != Some(id) {
                return false;
            }
            let Some(tx) = &log.inputs else { return false };
            if tx.try_send(Input { mode, text, ack }).is_err() {
                return false;
            }
        }
        rx.await.unwrap_or(false)
    }

    pub(super) async fn deliver(
        &self,
        id: u64,
        mode: Steering,
        text: String,
        key: uuid::Uuid,
        hash: blake3::Hash,
    ) -> bool {
        let mut receipt = {
            let mut log = self.lock();
            if log.closed || log.active.as_ref().map(|(seq, _)| *seq) != Some(id) {
                return false;
            }
            if let Some((saved, rx)) = log.deliveries.get(&key) {
                if saved != &hash {
                    return false;
                }
                rx.clone()
            } else {
                let Some(tx) = &log.inputs else { return false };
                let (ack, result) = oneshot::channel();
                if tx.try_send(Input { mode, text, ack }).is_err() {
                    return false;
                }
                let (finish, rx) = watch::channel(None);
                log.deliveries.insert(key, (hash, rx.clone()));
                tokio::spawn(async move {
                    finish.send_replace(Some(result.await.unwrap_or(false)));
                });
                rx
            }
        };
        receipt
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|v| *v == Some(true))
    }

    pub(super) fn restart(&self, id: u64) -> Option<Restart> {
        let mut log = self.lock();
        if !log.ready_for(id) || log.active.is_some() {
            return None;
        }
        let mut events = Vec::new();
        // Archived pages remain encrypted on disk. Send their plain events
        // directly through the same anonymous pipe as the hot tail.
        let start = log.events.front()?.id;
        let mut next = 1;
        while next < start {
            let page = log.archive.as_mut()?.read(next).ok()?;
            if page.is_empty() {
                return None;
            }
            for event in page {
                if event.id != next || next >= start {
                    return None;
                }
                next += 1;
                events.push(event);
            }
        }
        events.extend(log.events.iter().cloned());
        events.retain(|e| e.id != id);
        for (i, e) in events.iter_mut().enumerate() {
            e.id = i as u64 + 1;
        }
        Some(Restart {
            thread: self.thread.clone(),
            project: log.catalog_root.clone()?,
            conversation: String::from_utf8(log.conversation.clone()?).ok()?,
            events,
            ru: self.is_russian(),
        })
    }
    pub(super) fn install(&self, saved: Restart) {
        self.russian
            .store(saved.ru, std::sync::atomic::Ordering::Relaxed);
        let mut log = self.lock();
        for row in saved.events {
            log.id += 1;
            log.bytes += row.text.len();
            log.events.push_back(row);
        }
        log.restored = Some((saved.project, saved.conversation.into_bytes()));
    }
    pub(super) fn idle(&self) -> bool {
        let log = self.lock();
        log.waiting.as_ref().is_some_and(|w| log.ready_for(w.0)) && log.active.is_none()
    }

    pub(super) fn reset_idle(&self, cursor: u64) -> Result<(), super::Code> {
        let mut log = self.lock();
        if log.id != cursor
            || log.active.is_some()
            || !log.waiting.as_ref().is_some_and(|w| log.ready_for(w.0))
        {
            return Err(super::Code::CONFLICT);
        }
        let (_, tx) = log.waiting.take().ok_or(super::Code::CONFLICT)?;
        log.reset_requested = true;
        tx.send(UserLine {
            text: "/new".into(),
            attachment: None,
        })
        .map_err(|_| super::Code::CONFLICT)?;
        let seq = log.push("reset_dialog", String::new());
        self.changed.send_replace(seq);
        Ok(())
    }

    // Consume this exact prompt under the same lock as submit. If a browser
    // already started a task, leave both the worker and its bookmark alone.
    pub(super) fn remove_idle(
        &self,
        cursor: u64,
        remove: impl FnOnce() -> Result<(), super::Code>,
    ) -> Result<(), super::Code> {
        let mut log = self.lock();
        if log.id != cursor
            || log.active.is_some()
            || !log.waiting.as_ref().is_some_and(|w| log.ready_for(w.0))
        {
            return Err(super::Code::CONFLICT);
        }
        remove()?;
        log.closed = true;
        log.waiting.take();
        Ok(())
    }

    pub(super) fn ready_id(&self) -> Option<u64> {
        let log = self.lock();
        let id = log.waiting.as_ref()?.0;
        (log.ready_for(id) && log.active.is_none()).then_some(id)
    }

    pub(super) fn room_status(
        &self,
    ) -> (
        &'static str,
        Option<String>,
        u64,
        Option<&'static str>,
        Option<i64>,
    ) {
        let log = self.lock();
        let state = if log.closed {
            "closed"
        } else if let Some((id, _)) = &log.waiting {
            match log.current_prompt(*id) {
                Some("ready") if log.pending.is_some() => "paused",
                Some("ready") => "ready",
                Some("confirm") => "approval",
                _ => "input",
            }
        } else {
            "running"
        };
        let model = log
            .events
            .iter()
            .rev()
            .find(|e| e.kind == "state")
            .and_then(|e| serde_json::from_str::<serde_json::Value>(&e.text).ok())
            .and_then(|v| v["model"].as_str().map(str::to_owned));
        (
            state,
            model,
            log.id,
            if state == "paused" { log.pending } else { None },
            log.waiting
                .as_ref()
                .and_then(|(id, _)| log.events.iter().rev().find(|e| e.id == *id)?.since),
        )
    }

    pub(super) fn root(&self) -> Option<PathBuf> {
        self.lock().catalog_root.clone()
    }

    /// Selecting a project in the tree also leaves its general chat. Never
    /// answer a pending prompt, even if another tab acts between the checks.
    pub(super) fn focus_project(&self) {
        let Some(id) = self.ready_id() else { return };
        if self.lock().project.is_none() {
            self.accept(id, "/back".to_owned(), None, false);
        }
    }

    pub(super) fn chat_scheduler(&self) -> Option<crate::schedule::daemon::Service> {
        self.lock().automatic.clone()
    }
    pub(super) fn sibling(&self, home: PathBuf) -> Self {
        let mut next = Self::new(home);
        next.memory = self.memory.clone();
        next.preferences = self.preferences.clone();
        next.russian
            .store(self.is_russian(), std::sync::atomic::Ordering::Relaxed);
        next.metrics_enabled = self.metrics_enabled;
        next
    }
    pub fn stop(&self) {
        if let Some(service) = &self.scheduler {
            service.stop();
        }
        let mut log = self.lock();
        if let Some((_, ctl)) = &log.active {
            ctl.pause()
        }
        log.closed = true;
        log.waiting.take();
    }

    pub fn stream(
        &self,
        after: u64,
        ru: bool,
    ) -> impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>> + Send + 'static
    {
        let state = (
            self.clone(),
            self.changed.subscribe(),
            after,
            VecDeque::<Item>::new(),
        );
        futures_util::stream::unfold(
            state,
            move |(session, mut rx, after, mut page)| async move {
                loop {
                    let item = page.pop_front().or_else(|| session.lock().pending(after));
                    if let Some(mut item) = item {
                        // Reopening runs before any tab has connected. Localize only
                        // controller notices, for the tab reading this stream.
                        let notice = match (item.kind.as_str(), ru) {
                            ("history_reopened", true) => {
                                "Последний диалог проекта · /new начнёт новый"
                            }
                            ("history_reopened", false) => {
                                "Last project conversation · /new starts a new one"
                            }
                            ("history_outside", true) => {
                                "В команде был путь вне проекта. В восстановленном диалоге ответ скрыт."
                            }
                            ("history_outside", false) => {
                                "The command used a path outside the project. Its response is hidden in the restored chat."
                            }
                            _ => "",
                        };
                        if !notice.is_empty() {
                            item.kind = "note".into();
                            item.text = notice.into();
                        }
                        let event = Event::default()
                            .id(item.id.to_string())
                            .data(serde_json::to_string(&item).ok()?);
                        return Some((Ok(event), (session, rx, item.id, page)));
                    }
                    if session
                        .lock()
                        .events
                        .front()
                        .is_some_and(|e| after < e.id - 1)
                    {
                        let log = session.log.clone();
                        page = tokio::task::spawn_blocking(move || {
                            with_language(ru, || {
                                log.lock().unwrap_or_else(|e| e.into_inner()).replay(after)
                            })
                        })
                        .await
                        .ok()?;
                        continue;
                    }
                    rx.changed().await.ok()?;
                }
            },
        )
    }

    pub(super) fn start(
        &self,
        home: PathBuf,
        controller: std::sync::Weak<super::App>,
        selection: Option<crate::interactive::Selection>,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        let session = self.clone();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("bfg-dialog".to_owned())
            .spawn(move || {
                let result = rt.block_on(CONTROLLER.scope(
                    controller,
                    CURRENT.scope(
                        session.clone(),
                        crate::interactive::start_selected(&home, selection),
                    ),
                ));
                if let Err(e) = result {
                    session.emit("note", e.to_string());
                }
                session.stop();
                session.emit(
                    "exit",
                    if session.is_russian() {
                        "Сеанс завершён. Для нового подключения выполните bfg ui."
                    } else {
                        "Session ended. Run bfg ui to reconnect."
                    }
                    .into(),
                );
                rt.shutdown_timeout(Duration::from_secs(2));
            })
    }
}

pub(crate) fn scheduler_notice() -> Option<Arc<dyn Fn(String) + Send + Sync>> {
    let session = CURRENT.try_with(Clone::clone).ok()?;
    Some(Arc::new(move |text| session.emit("note", text)))
}

pub(crate) fn watch_scheduler(service: crate::schedule::daemon::Service) {
    let _ = CURRENT.try_with(|s| s.lock().automatic = Some(service));
}

pub(crate) fn scheduler() -> Option<crate::schedule::daemon::Service> {
    CURRENT
        .try_with(|s| s.scheduler.clone())
        .ok()
        .flatten()
        .or_else(|| {
            controller()?
                .upgrade()?
                .parent
                .as_ref()?
                .upgrade()?
                .session
                .scheduler
                .clone()
        })
}

pub(crate) fn upgrade_gate() -> Option<Arc<tokio::sync::RwLock<()>>> {
    Some(controller()?.upgrade()?.updates.gate.clone())
}

pub(crate) fn opened_from_tree() -> bool {
    controller()
        .and_then(|c| c.upgrade())
        .is_some_and(|app| app.parent.is_some())
}

pub(crate) fn connected() -> bool {
    CURRENT.try_with(|_| ()).is_ok()
}

pub(crate) fn thread_id() -> Option<String> {
    CURRENT.try_with(|s| s.thread.clone()).ok().flatten()
}

pub(crate) fn take_selected_mode() -> Option<(za_protocol::RunMode, u64)> {
    CURRENT
        .try_with(|s| s.lock().selected_mode.take())
        .ok()
        .flatten()
}

pub(crate) fn take_reset() -> bool {
    CURRENT
        .try_with(|s| std::mem::take(&mut s.lock().reset_requested))
        .unwrap_or(false)
}

static LIVE: Mutex<Vec<za_protocol::RunId>> = Mutex::new(Vec::new());

pub(crate) fn run_active(run: za_protocol::RunId) -> bool {
    LIVE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&run)
}

pub(crate) fn claim_run(run: za_protocol::RunId) -> Result<impl Drop, crate::run::RunError> {
    struct Claim(za_protocol::RunId);
    impl Drop for Claim {
        fn drop(&mut self) {
            LIVE.lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|r| *r != self.0);
        }
    }
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if live.contains(&run) {
        return Err(crate::run::RunError::Dialogue(
            "Run is already active in another conversation",
        ));
    }
    live.push(run);
    Ok(Claim(run))
}

tokio::task_local! {
    static WORKER_RUSSIAN: bool;
}

/// Scope a diagnostic report to a language without changing process-wide settings.
pub async fn in_language<T>(ru: bool, future: impl std::future::Future<Output = T>) -> T {
    WORKER_RUSSIAN.scope(ru, future).await
}

pub(crate) fn with_language<T>(ru: bool, f: impl FnOnce() -> T) -> T {
    WORKER_RUSSIAN.sync_scope(ru, f)
}

pub(crate) fn russian() -> bool {
    CURRENT
        .try_with(Session::is_russian)
        .or_else(|_| WORKER_RUSSIAN.try_with(|ru| *ru))
        .unwrap_or_else(|_| std::env::var("ZA_LANG").as_deref() == Ok("ru"))
}

pub(crate) fn count(update: impl FnOnce(&mut super::metrics::Counters)) {
    let _ = CURRENT.try_with(|s| {
        if s.metrics_enabled {
            update(&mut s.lock().counters);
        }
    });
}

pub(crate) fn memory_token() -> Option<Option<za_memory::Token>> {
    CURRENT
        .try_with(|s| s.memory.token())
        .or_else(|_| PEER_MEMORY.try_with(|p| p.token()))
        .ok()
}

pub(crate) fn sync_token(base: &str) -> Option<Option<String>> {
    CURRENT.try_with(|s| s.memory.for_sync(base)).ok()
}

pub(crate) fn apply_memory(home: &std::path::Path, cfg: &mut Option<za_memory::MemoryConfig>) {
    if CURRENT.try_with(|s| s.memory.apply(home, cfg)).is_err() {
        let _ = PEER_MEMORY.try_with(|p| p.apply(home, cfg));
    }
}

pub(crate) fn apply_settings(
    home: &std::path::Path,
    cfg: &mut crate::config::AgentConfig,
) -> Result<(), crate::config::AppConfigError> {
    CURRENT
        .try_with(|s| {
            if s.lock().home.as_deref() == Some(home) {
                s.preferences
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .apply(cfg)?;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

pub(crate) fn read(prompt: &str) -> Option<Option<String>> {
    CURRENT
        .try_with(|s| s.question(prompt).recv().ok().map(|r| r.text))
        .ok()
}

pub(crate) fn permission(prompt: &str) -> Option<Option<String>> {
    CURRENT
        .try_with(|s| s.confirm(prompt).recv().ok().map(|r| r.text))
        .ok()
}

pub(crate) fn form(prompt: &str) -> Option<Option<String>> {
    CURRENT
        .try_with(|s| s.form(prompt).recv().ok().map(|r| r.text))
        .ok()
}

#[test]
fn handoff_needs_the_current_ready_prompt_and_preserves_a_paused_conversation() {
    let s = Session::new(std::env::temp_dir());
    let _rx = s.confirm("approve");
    assert!(s.restart(1).is_none());
    {
        let mut log = s.lock();
        log.catalog_root = Some("test".into());
        log.conversation = Some(b"{}".to_vec());
    }
    assert!(s.restart(1).is_none());
    let _rx = s.ready("go");
    assert!(s.restart(1).is_none());
    let snapshot = s.restart(2).unwrap();
    let next = Session::new(std::env::temp_dir());
    next.install(snapshot);
    assert_eq!(next.lock().events.len(), 1);
    assert!(!next.idle());
    assert_eq!(next.lock().restored.as_ref().unwrap().1, b"{}");
}

pub(crate) fn restart_project() -> Option<PathBuf> {
    CURRENT
        .try_with(|s| s.lock().restored.as_ref().map(|(p, _)| p.clone()))
        .ok()
        .flatten()
}
pub(crate) fn restore_conversation() -> Option<Vec<u8>> {
    CURRENT
        .try_with(|s| s.lock().restored.take().map(|(_, data)| data))
        .ok()
        .flatten()
}
pub(crate) fn save_conversation(make: impl FnOnce() -> Option<Vec<u8>>) {
    let _ = CURRENT.try_with(|s| s.lock().conversation = make());
}

/// At turn boundaries attach a saved prompt only to its own conversation.
pub(crate) fn refresh_attention(
    home: &std::path::Path,
    project: Option<&std::path::Path>,
    current: Option<za_protocol::RunId>,
) {
    let _ = CURRENT.try_with(|s| {
        let pending = project
            .and_then(|path| crate::run::existing_journal(home, path).ok())
            .and_then(|dir| za_store::progress::project_status(&dir).ok().flatten())
            .filter(|status| current.is_none_or(|id| id == status.root))
            .and_then(|status| status.attention);
        s.lock().pending = pending;
    });
}

pub(crate) fn user_line(prompt: &str) -> Option<Option<UserLine>> {
    CURRENT.try_with(|s| s.ready(prompt).recv().ok()).ok()
}

pub(crate) fn output(kind: &'static str, text: std::fmt::Arguments<'_>) -> bool {
    // У фонового задания свой журнал. Текст ответа и диагностику нельзя
    // отправлять в открытую вкладку другого проекта или в stdout службы.
    crate::schedule::daemon::background()
        || CURRENT.try_with(|s| s.emit(kind, text.to_string())).is_ok()
        || crate::terminal::output(kind, text)
}
pub(crate) fn model_unavailable(text: std::fmt::Arguments<'_>) {
    if connected() {
        output("model_unavailable", text);
    } else {
        note(text);
    }
}
pub(crate) fn number_warning() {
    let message = crate::interactive::copy(
        "The number in the reply differs from local OCR. Check the digits against the original image.",
        "Число в ответе расходится с локальным OCR. Сверьте цифры с исходным изображением.",
    );
    note(format_args!("{message}"));
}

pub(crate) fn note(text: std::fmt::Arguments<'_>) {
    if !output("note", text) {
        std::eprintln!("{text}");
    }
}

pub(super) enum Steering {
    Message(InputMode),
    Correction(InputMode),
    TaskMode(za_protocol::RunMode, za_protocol::RunMode),
}

fn mode_name(mode: za_protocol::RunMode) -> String {
    serde_json::json!(mode).as_str().unwrap_or_default().into()
}

pub(crate) struct Input {
    mode: Steering,
    text: String,
    ack: oneshot::Sender<bool>,
}

impl Input {
    pub async fn submit(
        self,
        ctl: &RunControl,
        masker: &za_secrets::SecretMasker,
        corrections: &mut Corrections,
        running_secs: Option<u64>,
    ) {
        let text = masker.mask(self.text.trim());
        let queued = match self.mode {
            Steering::TaskMode(from, to) => {
                let choice = if let Some(project) = CURRENT.with(|s| s.lock().project.clone()) {
                    crate::run::switch_task_mode(ctl, &project, from, to).await.unwrap_or(None)
                } else {
                    None
                };
                let accepted = choice.is_some();
                if let Some(seq) = choice {
                    CURRENT.with(|s| s.lock().selected_mode = Some((to, seq)));
                    output("steer", format_args!("{}", mode_name(to)));
                    let label = crate::interactive::show_mode(to);
                    let message = crate::interactive::message!(
                        "This conversation will use “{label}” from the next batch of commands. Explicit node and group rules still apply.",
                        "Для этого диалога со следующей группы команд — «{label}». Явные правила узлов и групп сохраняются."
                    );
                    note(format_args!("{message}"));
                } else {
                    let message = crate::interactive::copy(
                        "The mode did not change. Check the current task, folder trust and journal.",
                        "Режим не изменён. Проверьте текущую задачу, доверие к папке и журнал.",
                    );
                    note(format_args!("{message}"));
                }
                let _ = self.ack.send(accepted);
                return;
            }
            Steering::Message(mode) => ctl.input(&text, mode).await.map(|seq| {
                serde_json::json!({"seq":seq.0,"text":text,"mode":mode})
            }),
            Steering::Correction(mode) => ctl.correct_with_mode(&text, mode).await.map(|(seq, command)| {
                corrections.0.insert(command.clone(),seq);
                serde_json::json!({"seq":seq.0,"text":text,"mode":mode,"command":command,"source":ctl.run_id()})
            }),
        };
        let Ok(data) = queued else {
            let _ = self.ack.send(false);
            return;
        };
        output("queued", format_args!("{data}"));
        if let Some(seconds) = running_secs {
            let message = crate::interactive::message!(
                "Message received. A tool has been running for {seconds} s. Your message will be processed at the next safe step.",
                "Сообщение принято. Инструмент работает {seconds} с. Агент прочтёт сообщение на ближайшем безопасном шаге."
            );
            note(format_args!("{message}"));
        }
        let _ = self.ack.send(true);
    }
}

/// Квитанции не публикуются по шине. Восстанавливаем ожидание при /resume
/// и сверяем команды после COMMIT даже при потере событий подписчиком.
#[derive(Default)]
pub(crate) struct Corrections(std::collections::HashMap<String, za_protocol::Seq>);

impl Corrections {
    pub fn pending(&self) -> bool {
        !self.0.is_empty()
    }

    pub async fn restore(&mut self, ctl: &RunControl) {
        if let Ok(rows) = ctl.store().pending_top_corrections(ctl.run_id()).await {
            self.0.extend(rows);
        }
    }

    pub async fn confirm(&mut self, ctl: &RunControl) {
        let Some(first) = self.0.values().min_by_key(|s| s.0).copied() else {
            return;
        };
        let Ok(rows) = ctl.store().correction_receipts(ctl.run_id(), first).await else {
            return;
        };
        for row in rows {
            if row.status != za_store::StopStatus::PendingSafePoint
                && self.0.remove(&row.request.command).is_some()
            {
                let data = serde_json::json!({"command":row.request.command,"source":ctl.run_id(),"status":row.status});
                output("corrected", format_args!("{data}"));
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkerTarget {
    id: za_protocol::RunId,
    generation: u64,
}

pub(crate) struct Stop {
    action: za_store::StopAction,
    worker: Option<WorkerTarget>,
    correction: Option<(String, InputMode)>,
    ack: oneshot::Sender<bool>,
}

pub(crate) type SavedStop = (za_protocol::RunId, za_store::StopRequest);

fn emit_stop(
    kind: &'static str,
    root: za_protocol::RunId,
    run: za_protocol::RunId,
    mut payload: serde_json::Value,
) {
    if root != run {
        payload["worker"] = serde_json::json!(run);
    }
    output(kind, format_args!("{payload}"));
}

impl Stop {
    pub async fn submit(
        self,
        ctl: &RunControl,
        masker: &za_secrets::SecretMasker,
    ) -> Option<SavedStop> {
        let action = self.action;
        let (run, request) = match self.worker {
            Some(target) => (
                target.id,
                match self.correction {
                    Some((text, mode)) => ctl
                        .correct_worker(
                            target.id,
                            target.generation,
                            masker.mask(text.trim()).to_string(),
                            mode,
                        )
                        .await
                        .ok(),
                    None => ctl
                        .control_worker(target.id, target.generation, action)
                        .await
                        .ok(),
                },
            ),
            None if action == za_store::StopAction::Pause => {
                (ctl.run_id(), ctl.request_interactive_pause().await.ok())
            }
            None => (ctl.run_id(), ctl.request_stop(action).await.ok()),
        };
        if let Some(saved) = &request {
            emit_stop("stopping", ctl.run_id(), run, serde_json::json!(saved));
        }
        let _ = self.ack.send(request.is_some());
        request.map(|saved| (run, saved))
    }
}

/// Сверяем только команды этого подключения к запуску. Квитанции пишутся
/// в транзакции смены статуса и могут не попасть на шину событий.
pub(crate) async fn confirm_stops(
    store: &za_store::ProjectStore,
    root: za_protocol::RunId,
    requests: &mut Vec<SavedStop>,
) {
    let runs = requests
        .iter()
        .map(|(run, _)| *run)
        .collect::<std::collections::HashSet<_>>();
    for run in runs {
        let Ok(receipts) = store.stop_receipts(run).await else {
            continue;
        };
        for receipt in receipts {
            if receipt.status != za_store::StopStatus::PendingSafePoint
                && let Some(i) = requests
                    .iter()
                    .position(|(target, request)| *target == run && request == &receipt.request)
            {
                requests.swap_remove(i);
                emit_stop("stop_ack", root, run, serde_json::json!(receipt));
            }
        }
    }
}

pub(crate) enum Command {
    Stop(Stop),
    Input(Input),
}

pub(crate) struct Active {
    stops: channel::Receiver<Stop>,
    rx: channel::Receiver<Input>,
    tx: Option<channel::Sender<Input>>,
    terminal: bool,
}

/// Each pair belongs to just one run. Dropping Active closes both receivers,
/// so late keystrokes cannot be routed to a subsequent run.
pub(crate) struct TerminalControl {
    stops: channel::Sender<Stop>,
    inputs: channel::Sender<Input>,
}

impl TerminalControl {
    pub fn pause(&self) -> Option<oneshot::Receiver<bool>> {
        let (ack, rx) = oneshot::channel();
        self.stops
            .try_send(Stop {
                action: za_store::StopAction::Pause,
                worker: None,
                correction: None,
                ack,
            })
            .ok()?;
        Some(rx)
    }
    pub fn message(&self, text: String, mode: InputMode) -> Option<oneshot::Receiver<bool>> {
        let (ack, rx) = oneshot::channel();
        self.inputs
            .try_send(Input {
                mode: Steering::Message(mode),
                text,
                ack,
            })
            .ok()?;
        Some(rx)
    }
}

impl Active {
    pub fn enable(&mut self) {
        if let Some(tx) = self.tx.take() {
            if self.terminal {
                crate::terminal::enable_input();
                return;
            }
            let _ = CURRENT.try_with(|s| {
                let mut log = s.lock();
                if log.closed {
                    return;
                }
                log.inputs = Some(tx);
                let mode = log.active.as_ref().and_then(|(_, ctl)| ctl.task_mode());
                let seq = log.push("steer", mode.map(mode_name).unwrap_or_default());
                s.changed.send_replace(seq);
            });
        }
    }
    pub async fn next(active: &mut Option<Self>) -> Option<Command> {
        match active {
            Some(a) => tokio::select! {
                biased;
                Some(stop)=a.stops.recv()=>Some(Command::Stop(stop)),
                Some(input)=a.rx.recv()=>Some(Command::Input(input)),
                else => None,
            },
            None => std::future::pending().await,
        }
    }
}

// Не показывать адрес подключения, путь к файлу весов или другую
// произвольную строку из ответа сервера моделей.
fn model_label(name: &str, masker: &za_secrets::SecretMasker) -> Option<String> {
    let valid = !name.is_empty()
        && name.len() <= 120
        && name.split('/').count() <= 2
        && name.split('/').all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphanumeric())
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        });
    (valid && masker.mask_counted(name).1 == 0).then(|| name.to_owned())
}

#[derive(Debug, Serialize)]
pub(crate) struct LiveView {
    #[serde(flatten)]
    tree: za_store::progress::LiveTree,
    #[serde(skip_serializing_if = "Option::is_none")]
    helper: Option<serde_json::Value>,
}

pub(crate) fn active(
    ctl: &RunControl,
    steer: bool,
    gateway: &za_llm::Gateway,
    masker: &za_secrets::SecretMasker,
    helper: Option<&crate::split::Choice>,
) -> Option<Active> {
    if !connected() && crate::terminal::enabled() {
        let (inputs, rx) = channel::channel(8);
        let (stop_tx, stops) = channel::channel(4);
        let tx = steer.then(|| inputs.clone());
        crate::terminal::running(TerminalControl {
            stops: stop_tx,
            inputs,
        });
        return Some(Active {
            rx,
            stops,
            tx,
            terminal: true,
        });
    }
    CURRENT
        .try_with(|s| {
            let models = gateway
                .endpoints()
                .into_iter()
                .filter_map(|view| {
                    let label = model_label(view.model.as_deref()?, masker)?;
                    Some((view.id.0, label))
                })
                .collect();
            let mut log = s.lock();
            if log.closed {
                ctl.pause()
            }
            // A targeted @question owns another journal. Do not associate its
            // stream with the selected workspace, even on a later SSE replay.
            let local_run = if steer {
                ctl.run_id().to_string()
            } else {
                log.project = None;
                String::new()
            };
            let id = log.push("running", local_run);
            log.active = Some((id, ctl.clone()));
            log.resource_gateway = steer.then(|| (gateway.clone(), std::time::Instant::now()));
            log.helper = if steer {
                helper
                    .map(|h| h.id.0.as_str())
                    .or_else(|| log.connections["helper"].as_str())
                    .and_then(|name| model_label(name, masker))
                    .map(|name| (name, helper.is_some()))
            } else {
                None
            };
            log.models = models;
            s.changed.send_replace(id);
            let (tx, rx) = channel::channel(8);
            let (stop_tx, stops) = channel::channel(4);
            log.stops = Some(stop_tx);
            Active {
                stops,
                rx,
                tx: steer.then_some(tx),
                terminal: false,
            }
        })
        .ok()
}

impl Drop for Active {
    fn drop(&mut self) {
        if self.terminal {
            crate::terminal::ended();
            return;
        }
        let _ = CURRENT.try_with(|s| {
            let mut log = s.lock();
            log.active.take();
            log.deliveries.clear();
            log.resource_gateway.take();
            log.models.clear();
            log.helper = None;
            log.stops.take();
            log.inputs.take();
            let id = log.push("ended", String::new());
            s.changed.send_replace(id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_resume_cannot_take_a_live_run() {
        let id = za_protocol::RunId::new();
        let claim = claim_run(id).unwrap();
        assert!(run_active(id));
        assert!(claim_run(id).is_err());
        drop(claim);
        assert!(!run_active(id));
        assert!(claim_run(id).is_ok());
    }

    #[test]
    fn background_updates_preserve_the_prompt_and_do_not_accept_a_notice_as_input() {
        let session = Session::new(PathBuf::new());
        let line = session.ready(">");
        session.emit("note", "scheduled job completed".into());
        assert_eq!(session.ready_id(), Some(1));
        assert!(!session.accept(2, "wrong".into(), None, true));
        assert!(session.accept(1, "task".into(), None, true));
        assert_eq!(line.recv().unwrap().text, "task");
        let prompt = session.confirm("OK? [y/N]");
        session.emit("note", "other job".into());
        assert_eq!(session.room_status().0, "approval");
        assert!(session.accept(4, "n".into(), None, false));
        assert_eq!(prompt.recv().unwrap().text, "n");
    }

    #[tokio::test]
    async fn running_immediately_exposes_a_committed_tree() {
        use za_agent::{LoopOutcome, control_channel};
        use za_core::{EventBus, Journal};
        use za_protocol::{RunId, RunRole, RunStatus};
        let home = std::env::temp_dir().join(crate::ui::token().unwrap());
        std::fs::create_dir(&home).unwrap();
        let session = Session::new(home.clone());
        let mut changed = session.changed.subscribe();
        let result = CURRENT
            .scope(session.clone(), async {
                let cfg = crate::config::AgentConfig::default();
                let secrets = crate::secret::StoreSecrets::unrevealed(&cfg, None);
                let models = crate::models::start_gateway(&home, &cfg, false, Arc::new(secrets))
                    .await
                    .unwrap();
                let store = za_store::ProjectStore::open(&home.join("journal")).unwrap();
                let id = RunId::new();
                let (ctl, _rx) = control_channel(store.clone(), id);
                let bus = EventBus::new(8);
                let journal = Journal::new(store.clone(), bus.clone());
                let mut early = None;
                let work = async {
                    if changed.has_changed().unwrap() {
                        let cursor = *changed.borrow();
                        early = Some(session.tree(cursor).await.unwrap_err());
                    }
                    store
                        .create_run(za_store::NewRun {
                            id,
                            project_id: "example".into(),
                            parent_id: None,
                            role: RunRole::Top,
                            model_profile: None,
                        })
                        .await
                        .unwrap();
                    journal
                        .set_status(id, RunStatus::Running, 0, None)
                        .await
                        .unwrap();
                    changed.changed().await.unwrap();
                    let cursor = *changed.borrow_and_update();
                    assert_eq!(session.lock().pending(cursor - 1).unwrap().kind, "running");
                    assert!(session.workspace_project(cursor).is_none());
                    journal_project(
                        Some(&home),
                        crate::memory::MemoryMode::Off,
                        za_protocol::RunMode::Ask,
                    );
                    assert_eq!(session.workspace_project(cursor).unwrap().1, home);
                    assert_eq!(session.visible_project(cursor).unwrap().1, home);
                    assert!(session.visible_project(cursor - 1).is_none());
                    assert!(session.with_ready(cursor, |_| ((), false)).is_err());
                    assert!(!session.can_edit(cursor));
                    assert!(session.current_project(cursor).is_none());
                    assert!(session.workspace_project(cursor - 1).is_none());
                    journal_project(
                        None,
                        crate::memory::MemoryMode::Off,
                        za_protocol::RunMode::Ask,
                    );
                    assert!(session.workspace_project(cursor).is_none());
                    let tree = session.tree(cursor).await.unwrap().tree;
                    assert_eq!(tree.root, id);
                    assert_eq!(tree.agents[0].status, RunStatus::Running);
                    Ok(LoopOutcome::Cancelled)
                };
                tokio::time::timeout(
                    Duration::from_secs(5),
                    crate::run::drive(
                        &models.gateway,
                        &bus,
                        work,
                        &ctl,
                        crate::run::Printer::default(),
                        None,
                        None,
                    ),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(session.lock().active.is_none());
                early
            })
            .await;
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(result, None, "running was published before create_run");
    }

    #[test]
    fn model_labels_omit_paths_urls_and_secrets() {
        let known = ["test", "value", "1234"].join("-");
        let mask = za_secrets::SecretMasker::new(vec![("sample".into(), known.clone())]);
        assert_eq!(
            model_label("org/Model-Q4.1", &mask).as_deref(),
            Some("org/Model-Q4.1")
        );
        for value in [
            "",
            "/tmp/file",
            "../file",
            "a/b/c",
            "file\n",
            "https://local",
            "C:\\file",
            &known,
        ] {
            assert!(model_label(value, &mask).is_none());
        }
    }

    #[test]
    fn localized_prompts_cannot_change_the_browser_action() {
        for label in ["\nYou > ", "\nВы > ", "Approve? [y/N] "] {
            let session = Session::new(PathBuf::new());
            let _rx = session.ready(label);
            assert_eq!(session.lock().pending(0).unwrap().kind, "ready");
            let session = Session::new(PathBuf::new());
            let _rx = session.question(label);
            assert_eq!(session.lock().pending(0).unwrap().kind, "question");
        }
    }

    #[tokio::test]
    async fn journal_reader_waits_for_previous_dialog() {
        let session = Session::new(PathBuf::new());
        let first = session.reading_journal.clone().lock_owned().await;
        let pending = session.journal_reader();
        tokio::pin!(pending);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut pending)
                .await
                .is_err()
        );
        drop(first);
        let _next = pending.await.unwrap();
        assert!(session.reading_journal.try_lock().is_err());
    }

    #[test]
    fn uncertain_outcome_is_not_a_permission_with_a_default_denial() {
        let session = Session::new(PathBuf::new());
        let _rx = session.question("Was the action completed? [y/n] ");
        assert_ne!(session.lock().pending(0).unwrap().kind, "confirm");
    }

    #[test]
    fn dismiss_only_closes_the_selected_form_without_submitting_a_default() {
        let session = Session::new(PathBuf::new());
        for kind in ["ready", "question", "confirm"] {
            let rx = session.wait_for_line(kind, "Prompt");
            let id = session.lock().id;
            assert!(!session.dismiss(id));
            assert!(session.accept(id, "n".to_owned(), None, true));
            assert_eq!(
                session.lock().pending(id).unwrap().recall,
                (kind == "ready").then_some(1)
            );
            assert_eq!(rx.recv().unwrap().text, "n");
        }
        let rx = session.form("Часовой пояс [UTC] > ");
        let id = session.lock().id;
        assert_eq!(session.lock().pending(id - 1).unwrap().kind, "form");
        assert!(!session.dismiss(id - 1));
        assert!(session.dismiss(id));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert!(!session.accept(id, "UTC".to_owned(), None, false));
        let next = session.form("Дата");
        assert!(!session.dismiss(id));
        assert!(session.accept(id + 2, String::new(), None, false));
        assert_eq!(next.recv().unwrap().text, "");
    }

    #[test]
    fn editor_reserves_one_ready_prompt_and_releases_it_on_drop() {
        let session = Session::new(PathBuf::new());
        let line = session.ready("\nВы > ");
        assert!(session.reserve_edit(1).is_none());
        session.lock().project = Some("test".into());
        session.lock().edit_mode = Some(za_protocol::RunMode::Ask);
        assert!(session.reserve_edit(2).is_none());
        let permit = session.reserve_edit(1).unwrap();
        assert!(session.reserve_edit(1).is_none());
        assert!(!session.accept(1, "task".into(), None, true));
        assert!(session.current_project(1).is_none());
        drop(permit);
        assert!(session.accept(1, "task".into(), None, true));
        assert_eq!(line.recv().unwrap().text, "task");
        let _confirm = session.confirm("OK? [y/N] ");
        assert!(session.reserve_edit(3).is_none());
        assert!(session.lock().can_view(3));
        assert!(session.current_project(3).is_none());
        assert!(!session.lock().can_view(1));
    }

    #[test]
    fn replies_never_carry_over_and_disconnect_replays_only_unseen_events() {
        let s = Session::new(PathBuf::new());
        let first = s.ready("\nВы > ");
        assert!(!s.accept(2, "y".into(), None, false));
        assert!(s.accept(1, "/trust".into(), None, false));
        assert_eq!(s.lock().pending(1).unwrap().recall, None);
        assert_eq!(first.recv().unwrap().text, "/trust");
        let second = s.confirm("Доверять? [y/N] ");
        assert!(!s.accept(1, "y".into(), None, false));
        let file = za_agent::TextAttachment::new("info.txt".into(), "data".into()).unwrap();
        assert!(!s.accept(3, "y".into(), Some(Box::new(file)), false));
        assert_eq!(s.lock().pending(1).unwrap().kind, "accepted");
        assert_eq!(s.lock().pending(2).unwrap().kind, "confirm");
        assert!(s.lock().pending(3).is_none());
        assert!(!s.valid_cursor(4));
        s.stop();
        assert!(second.recv().is_err());
    }
    #[test]
    fn unavailable_archive_reports_gap_before_tail() {
        let mut log = Log::default();
        for _ in 0..MAX_EVENTS + 2 {
            log.push("delta", "x".into());
        }
        let gap = log.replay(0).pop_front().unwrap();
        assert_eq!(gap.kind, "gap");
        assert_eq!(log.pending(gap.id).unwrap().id, gap.id + 1);
        assert!(log.pending(u64::MAX).is_none());
    }

    #[test]
    fn arbitrary_cursor_recovers_across_pages_and_hot_tail() {
        let home = std::env::temp_dir().join(crate::ui::token().unwrap());
        std::fs::create_dir(&home).unwrap();
        let mut log = Log {
            home: Some(home.clone()),
            ..Log::default()
        };
        for n in 1..=MAX_EVENTS + 800 {
            log.push("delta", n.to_string());
        }
        log.push("note", "Я".repeat(MAX_BYTES / 2));
        log.push("confirm", "[y/N]".into());
        for mut after in [0, 1, 255, 256, 257, 1027, MAX_EVENTS as u64 + 800] {
            while after < log.id {
                let page = if let Some(item) = log.pending(after) {
                    VecDeque::from([item])
                } else {
                    log.replay(after)
                };
                for item in page {
                    after += 1;
                    assert_eq!(item.id, after);
                    match item.kind.as_str() {
                        "delta" => assert_eq!(item.text, after.to_string()),
                        "note" => assert_eq!(item.text.len(), MAX_BYTES),
                        "confirm" => assert_eq!(item.text, "[y/N]"),
                        other => panic!("unexpected {other}"),
                    }
                }
            }
        }
        drop(log);
        std::fs::remove_dir(home.join("ui-replay")).unwrap();
        std::fs::remove_dir(home).unwrap();
    }

    #[tokio::test]
    async fn sse_replays_from_the_middle_of_an_evicted_page_once() {
        use futures_util::StreamExt;
        let home = std::env::temp_dir().join(crate::ui::token().unwrap());
        std::fs::create_dir(&home).unwrap();
        let s = Session::new(home.clone());
        for n in 1..=MAX_EVENTS + 1 {
            s.emit("delta", n.to_string());
        }
        let mut events = Box::pin(s.stream(217, false));
        for _ in 218..=MAX_EVENTS + 1 {
            assert!(events.next().await.unwrap().is_ok());
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(25), events.next())
                .await
                .is_err()
        );
        let answer = s.confirm("Доверять? [y/N] ");
        assert!(events.next().await.unwrap().is_ok());
        assert!(!s.accept(218, "y".into(), None, false));
        assert!(s.accept(MAX_EVENTS as u64 + 2, "n".into(), None, false));
        assert_eq!(answer.recv().unwrap().text, "n");
        drop(events);
        drop(s);
        std::fs::remove_dir(home.join("ui-replay")).unwrap();
        std::fs::remove_dir(home).unwrap();
    }
}
