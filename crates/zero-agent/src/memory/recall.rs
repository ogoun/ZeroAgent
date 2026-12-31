//! Явные подсказки для обычного run. Режим и область сохраняются с первым снимком.
//! Текст подсказок обрабатывает цикл через штатные эффекты MemoryPort.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use za_memory::{TokioClock, ZamMemory, ZamParts};
use za_protocol::{RunId, audit_action};
use za_secrets::MaskCell;
use za_store::ProjectStore;

use super::{AREA_FILE, Memory, ProjectAccess, project_access, read_binding, trust_check};
use crate::config::AgentConfig;
use crate::run::RunError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemoryMode {
    #[default]
    Off,
    Hints,
    Read,
    Full,
}

impl MemoryMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "выключена",
            Self::Hints => "подсказки",
            Self::Read => "чтение",
            Self::Full => "полный доступ",
        }
    }

    pub fn from_scope(scope: Option<&str>) -> Self {
        match scope {
            None => Self::Off,
            Some(s) if s.starts_with("full:") => Self::Full,
            Some(s) if s.starts_with("read:") => Self::Read,
            Some(_) => Self::Hints,
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Hints => " --recall",
            Self::Read => " --memory-read",
            Self::Full => " --memory",
        }
    }
}

pub struct RunRecall {
    pub scope: String,
    pub port: Arc<ZamMemory>,
    queue: Option<Arc<za_memory::outbox::Outbox>>,
}

impl RunRecall {
    pub fn capability(
        &self,
        run: RunId,
        cfg: &AgentConfig,
        policy: &za_agent::PolicySnapshot,
        endpoint: Option<&za_llm::EndpointId>,
        n_ctx: u32,
        tracker: Arc<za_tools::ReadTracker>,
    ) -> Option<za_core::Capability> {
        let cloud = endpoint
            .and_then(|id| cfg.models.as_ref()?.endpoint(id))
            .is_none_or(|ep| ep.pool() == za_llm::PoolKind::Cloud);
        za_memory::tools::capability(
            self.port.clone(),
            self.queue.clone()?,
            run,
            cloud,
            n_ctx,
            policy.permits_plan_sync(),
            Arc::new(move |path| tracker.observed_hash(run, path)),
        )
    }

    pub fn report(self) {
        let reports = self.port.drain_reports();
        if crate::ui::dialog::connected() {
            let failed = reports
                .iter()
                .filter(|r| matches!(r.state, "unavailable" | "timeout"))
                .count();
            if failed > 0 {
                eprintln!(
                    "ZeroAIMemory · Не удалось получить подсказки по {failed} запросам. Подробности в /memory activity."
                );
            }
            return;
        }
        for r in reports {
            eprintln!(
                "bfg: память {} {} ({} ток., {} мс)",
                r.event, r.state, r.tokens, r.ms
            );
        }
    }
}

/// Сводка всей папки, без чтения конвертов и без повторной отправки.
/// Состояние очереди не меняет исход задачи или stdout команды run.
pub(crate) async fn report_delivery(store: &ProjectStore, interactive: bool) {
    let hint = if interactive {
        "Проверьте /memory outbox."
    } else {
        "Проверьте bfg memory outbox --project <каталог> list."
    };
    let text = match store.outbox_stats().await {
        Ok(s) if s.pending == 0 && s.failed == 0 => return,
        Ok(s) => format!(
            "Очередь памяти проекта · ожидают {} · ошибки {}{}\n{hint}",
            s.pending,
            s.failed,
            queue_warning(&s)
        ),
        Err(_) => format!("Не удалось проверить очередь памяти проекта. {hint}"),
    };
    if !crate::ui::dialog::output("delivery", format_args!("{text}")) {
        eprintln!("{text}");
    }
}

pub(crate) fn queue_warning(s: &za_store::outbox::Stats) -> String {
    let mut why = String::new();
    if s.overdue > 0 {
        why.push_str(&format!(" · ждут 30 дней и дольше {}", s.overdue));
    }
    if s.high_volume() {
        why.push_str(" · в очереди не менее 10 000 записей");
    }
    why
}

const TRUST: &str = "требуется доверие к текущему проекту (bfg trust)";
const BINDING: &str = "проверьте .zeroaimemory/solution.toml и привязку проекта";
const SCOPE: &str = "область памяти или доверие изменились. Начните новый запуск";
const ACCESS: &str =
    "не удалось подтвердить доступ к решению и сессии. Проверьте сервер, токен и права на решение";

fn bind_error(error: za_memory::port::BindError) -> RunError {
    use crate::interactive::copy;
    use za_memory::ErrorKind as Kind;
    use za_memory::port::{BindError::*, BindStage::*};
    let message = match error {
        NotReady => copy(
            "Memory is unavailable. Check /memory status.",
            "Память недоступна. Проверьте /memory status.",
        ),
        ProjectMismatch => copy(
            "The server did not confirm the project ID and permissions.",
            "Сервер не подтвердил ID проекта и права доступа.",
        ),
        SessionExists => copy(
            "This run ID already has a session. No changes were made.",
            "Сессия с этим ID запуска уже существует. Она не изменена.",
        ),
        SessionMismatch => copy(
            "The session does not match the run and project. Check /memory status.",
            "Сессия не соответствует запуску и проекту. Проверьте /memory status.",
        ),
        Probe(stage, kind, status) => {
            let label = match stage {
                Project => copy("Project access", "Проверка прав проекта"),
                Lookup => copy("Session lookup", "Поиск сессии"),
                Register => copy("Session creation", "Создание сессии"),
                Verify => copy("Session verification", "Проверка созданной сессии"),
            };
            let cause = match kind {
                Kind::Auth => copy("Token rejected.", "Сервер отклонил токен."),
                Kind::Forbidden => copy(
                    "Access denied. Check the token scope.",
                    "Сервер отказал в доступе. Проверьте область токена.",
                ),
                Kind::NotFound if stage == Project => copy(
                    "Project not visible to this token.",
                    "Проект не виден с этим токеном.",
                ),
                Kind::NotFound => copy(
                    "Session not found. Check the account and project.",
                    "Сессия не найдена. Проверьте аккаунт и проект.",
                ),
                Kind::Offline | Kind::Interrupted => copy(
                    "Connection lost. Retry after reconnecting.",
                    "Нет связи с сервером. Повторите после восстановления соединения.",
                ),
                Kind::Timeout | Kind::RequestTimeout => copy(
                    "Server response timed out. Retry later.",
                    "Сервер не ответил вовремя. Повторите позже.",
                ),
                Kind::Server | Kind::Busy | Kind::RateLimited => copy(
                    "Server unavailable or busy. Retry later.",
                    "Сервер недоступен или занят. Повторите позже.",
                ),
                _ => copy(
                    "Unexpected response. Check /memory status.",
                    "Неожиданный ответ. Проверьте /memory status.",
                ),
            };
            let code = status.map(|s| format!(" · HTTP {s}")).unwrap_or_default();
            return RunError::MemorySession(format!("{label}{code} · {cause}"));
        }
    };
    RunError::Recall(message)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_recall(
    mode: MemoryMode,
    requested: Option<Memory>,
    cfg: &AgentConfig,
    cell: &Arc<MaskCell>,
    store: &ProjectStore,
    project: &Path,
    run: RunId,
    snapshot: Option<&Value>,
) -> Result<Option<RunRecall>, RunError> {
    let saved = snapshot.and_then(|s| s.pointer("/memory/recall_scope"));
    if let Some(value) = saved {
        let previous = MemoryMode::from_scope(value.as_str());
        if previous != mode {
            return Err(RunError::Recall(match previous {
                MemoryMode::Full => "для продолжения этого запуска повторите --memory",
                MemoryMode::Read => "для продолжения этого запуска повторите --memory-read",
                MemoryMode::Hints => "для продолжения этого запуска повторите --recall",
                MemoryMode::Off => SCOPE,
            }));
        }
    }
    let Some(mem) = requested else {
        return if saved.is_some() {
            Err(RunError::Recall(
                "для продолжения этого запуска повторите --recall",
            ))
        } else {
            Ok(None)
        };
    };
    if snapshot.is_some() && saved.is_none() {
        return Err(RunError::Recall(
            "запуск начат без --recall. Начните новый запуск с этим флагом",
        ));
    }
    let full = mode == MemoryMode::Full;
    let tools = full || mode == MemoryMode::Read;
    let (scope, port) = prepare_port(mode, mem, cfg, cell, store, project).await?;
    // У автономной задачи свой ключ истории. Чужая история и разрешения
    // онлайн-задач не должны попадать в запуск без подтверждённого доступа.
    let local_scope = format!("full:offline:{scope}");
    let local = full
        && match saved {
            Some(s) => s.as_str() == Some(&local_scope),
            None => port.unreachable_at_start(),
        };
    if local {
        if !port.unreachable_at_start() && !port.verify_write_access().await {
            return Err(RunError::Recall(ACCESS));
        }
        if !trust_check(store, project).await?.trusted {
            return Err(RunError::Recall(TRUST));
        }
        let port = Arc::new(port.into_deferred());
        let queue = za_memory::outbox::Outbox::new(store.clone(), &port, scope);
        let message = if saved.is_some() {
            crate::interactive::copy(
                "Resuming an offline task (L0). Start a new task for online memory reads.",
                "Продолжение автономной задачи (L0). Для чтения памяти начните новую задачу.",
            )
        } else {
            crate::interactive::copy(
                "Server unreachable after retries. Offline task (L0). Memory reads are unavailable.",
                "Сервер не ответил после повторных проверок. Автономная задача (L0). Чтение памяти недоступно.",
            )
        };
        eprintln!(
            "bfg: {message} {}",
            crate::interactive::copy(
                "New journal entries are queued until access is verified.",
                "Новые записи журнала сохраняются в очереди до проверки доступа."
            )
        );
        return Ok(Some(RunRecall {
            scope: local_scope,
            port,
            queue: Some(Arc::new(queue)),
        }));
    }
    let port = Arc::new(port.with_recall_journal(store.clone()));
    if saved.is_some_and(|s| s.as_str() != Some(&scope)) {
        return Err(RunError::Recall(SCOPE));
    }
    port.bind_recall(run, snapshot.is_some())
        .await
        .map_err(bind_error)?;
    if mode == MemoryMode::Read {
        port.restrict_to_read();
    }
    let queue = if tools {
        let (_, rw) = port.access().ok_or(RunError::Recall(ACCESS))?;
        let q = Arc::new(za_memory::outbox::Outbox::new(
            store.clone(),
            &port,
            scope.clone(),
        ));
        if full && rw && trust_check(store, project).await?.trusted {
            let sent = drain(&q, 3).await?;
            if sent > 0 {
                eprintln!("bfg: отправлено записей из очереди памяти {sent}");
            }
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(3), port.drain_turns(&scope))
                    .await;
            super::setup::catch_up(store, &port, run, &scope).await?;
            if snapshot.is_none()
                && let Some((id, memory)) = store.pending_files(run, scope.clone()).await?
            {
                port.sync_snapshot_files(id, &memory).await;
            }
        }
        Some(q)
    } else {
        None
    };
    check_tasks(store, run, &port, snapshot, project).await?;
    if !trust_check(store, project).await?.trusted {
        return Err(RunError::Recall(TRUST));
    }
    if full {
        port.load_triggers(run, snapshot).await;
    }
    Ok(Some(RunRecall { scope, port, queue }))
}

/// Read task revisions without binding the old run, delivering outbox
/// entries, asking for Vault credentials or changing its session.
pub(crate) async fn pause_port(
    home: &Path,
    project: &Path,
    cfg: &AgentConfig,
    store: &ProjectStore,
) -> Result<(String, ZamMemory), RunError> {
    let (bound, _) = super::checked_binding_with_reader(
        home,
        project,
        super::JournalAccess::ReadOnly,
        None,
        Some(store),
    )
    .await?;
    if !bound.trusted {
        return Err(RunError::Recall(TRUST));
    }
    let token = crate::config::memory_token_from_env();
    let cell = Arc::new(za_memory::process_mask(token.as_ref()));
    let vault = bound.vault();
    let mem = super::memory_runtime(cfg, bound.binding, vault, token, &cell).await;
    prepare_port(MemoryMode::Full, mem, cfg, &cell, store, project).await
}

pub(super) async fn prepare_port(
    mode: MemoryMode,
    mem: Memory,
    cfg: &AgentConfig,
    cell: &Arc<MaskCell>,
    store: &ProjectStore,
    project: &Path,
) -> Result<(String, ZamMemory), RunError> {
    let Memory::On(rt) = mem else {
        return Err(super::connection_error(
            "настройте [memory] в ZA_HOME/config.toml",
        ));
    };
    if !rt.client.has_token() {
        return Err(super::connection_error("не задан ZA_MEMORY_TOKEN агента"));
    }
    let check = trust_check(store, project).await?;
    if !check.trusted {
        return Err(RunError::Recall(TRUST));
    }
    let grant = store
        .last_audit("trust.")
        .await?
        .filter(|e| e.action == audit_action::TRUST_GRANTED)
        .ok_or(RunError::Recall(TRUST))?;
    let set = check.set;
    let project_dir = project.to_owned();
    let project_id = rt.binding.project_id.clone();
    let binding = tokio::task::spawn_blocking(move || {
        match project_access(&project_dir, &set)? {
            ProjectAccess::Enabled => {}
            ProjectAccess::Disabled => return Err(RunError::Recall("память выключена проектом")),
            ProjectAccess::Unbound => return Err(RunError::Recall(TRUST)),
        }
        let b = read_binding(&project_dir, Some(&set), &project_id);
        if b.solution.is_none() || (set.files.contains_key(AREA_FILE) && b.area.is_none()) {
            return Err(RunError::Recall(BINDING));
        }
        Ok(b)
    })
    .await
    .map_err(|_| RunError::Recall(BINDING))??;
    if binding != rt.binding {
        return Err(RunError::Recall(SCOPE));
    }
    let config = cfg.memory.as_ref().ok_or(RunError::Recall(ACCESS))?;
    let identity = json!([
        config.url,
        config.machine,
        binding.project_id,
        binding.solution,
        binding.area,
        grant.hash
    ]);
    let tools = matches!(mode, MemoryMode::Read | MemoryMode::Full);
    let scope = if tools {
        format!(
            "{}:{}",
            if mode == MemoryMode::Read {
                "read"
            } else {
                "full"
            },
            blake3::hash(
                json!([identity, rt.client.machine()])
                    .to_string()
                    .as_bytes()
            )
            .to_hex()
        )
    } else {
        blake3::hash(identity.to_string().as_bytes())
            .to_hex()
            .to_string()
    };
    let port = ZamMemory::new(ZamParts {
        client: rt.client,
        discovery: rt.discovery,
        binding,
        masker: Arc::clone(cell),
        store: tools.then(|| store.clone()),
        clock: Arc::new(TokioClock),
    });
    Ok((scope, port))
}

async fn check_tasks(
    store: &ProjectStore,
    run: RunId,
    port: &ZamMemory,
    snapshot: Option<&Value>,
    project: &Path,
) -> Result<(), RunError> {
    if let Some(saved) = snapshot.and_then(|s| s.pointer("/memory/task_revs")) {
        let versions =
            serde_json::from_value(saved.clone()).map_err(|_| RunError::Recall(SCOPE))?;
        match port.tasks_unchanged(&versions).await {
            Some(true) => {}
            Some(false) => {
                if let Some(after) = snapshot.and_then(|s| s["inbox_after"].as_u64()) {
                    za_agent::reject_stale_work(store, port, run, za_protocol::Seq(after), project)
                        .await?;
                }
                return Err(RunError::Recall(crate::interactive::copy(
                    "The saved task revision no longer matches memory. The old run was not replayed. Type Continue to check the current task.",
                    "Версия задачи в паузе не совпадает с памятью. Старые действия не повторялись. Напишите «Продолжай» для проверки текущего шага.",
                )));
            }
            None => {
                return Err(RunError::Recall(
                    "не удалось сверить версии задач. Проверьте доступ к памяти и повторите продолжение.",
                ));
            }
        }
    }
    Ok(())
}

async fn drain(q: &za_memory::outbox::Outbox, secs: u64) -> Result<u32, RunError> {
    q.drain(std::time::Duration::from_secs(secs))
        .await
        .map_err(|_| RunError::Recall("не удалось проверить очередь ZeroAIMemory"))
}

pub enum OutboxAction {
    List,
    Retry,
    Drop(i64),
}

pub(crate) async fn queue_reader(
    home: &Path,
    project: &Path,
) -> Result<Option<ProjectStore>, RunError> {
    let project = crate::run::canonical_project(project)?;
    let dir = match crate::run::existing_journal(home, &project) {
        Ok(d) => d,
        Err(RunError::NoJournal(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(crate::journal::open_read_only_async(&dir).await?))
}

/// Только счётчики проекта. Не читаем конверты и не подключаемся к серверу.
pub(crate) async fn queue_stats(
    home: &Path,
    project: &Path,
) -> Result<za_store::outbox::Stats, RunError> {
    let Some(store) = queue_reader(home, project).await? else {
        return Ok(Default::default());
    };
    Ok(store.outbox_stats().await?)
}

pub async fn outbox(home: &Path, project: &Path, action: OutboxAction) -> Result<(), RunError> {
    let project = crate::run::canonical_project(project)?;
    let retry = if matches!(action, OutboxAction::Retry) {
        let cfg = crate::config::load_config(home).map_err(crate::models::CommandError::from)?;
        let (mem, cell) = super::command_memory(home, &cfg, Some(&project)).await;
        Some((cfg, mem, cell))
    } else {
        None
    };
    let store = crate::run::open_existing(home, &project).await?;
    if let Some((cfg, mem, cell)) = retry {
        let (scope, port) =
            prepare_port(MemoryMode::Full, mem, &cfg, &cell, &store, &project).await?;
        if !port.verify_write_access().await || !trust_check(&store, &project).await?.trusted {
            return Err(RunError::Recall(ACCESS));
        }
        let sent = drain(
            &za_memory::outbox::Outbox::new(store.clone(), &port, scope),
            30,
        )
        .await?;
        eprintln!("Отправлено из очереди {sent}");
    }
    match action {
        OutboxAction::List => {
            for r in store.outbox_list().await? {
                println!(
                    "{}  {}  {}  {}  {}",
                    r.id,
                    r.created,
                    r.state,
                    r.attempts,
                    r.error.unwrap_or_default()
                );
            }
        }
        OutboxAction::Drop(id) if !store.outbox_mark(id, "dropped", None, None).await? => {
            return Err(RunError::Recall("нет такой записи в очереди"));
        }
        _ => {}
    }
    let stats = store.outbox_stats().await?;
    eprintln!(
        "ZeroAIMemory · ожидают {} · ошибки {}{}",
        stats.pending,
        stats.failed,
        queue_warning(&stats)
    );
    Ok(())
}
