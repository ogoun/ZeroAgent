//! Два последовательных исполнителя. Только пользователь указывает файлы.
//! Шина управляет арендой, карта может поменять порядок, но не права.
use super::{Review, coordinate, create_running, reader_deps, settle};
use crate::{ControlRx, LoopDeps, LoopError, LoopOutcome, RunSpec};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::{io::Read, path::Path, sync::Arc, time::Duration};
use za_core::{
    Access, BoxFuture, RiskClass, Subjects, Tool, ToolCx, ToolKind, ToolOutput, ToolSpec, paths,
};
use za_protocol::{EffectClass, EffectKey, EventKind, RunId, RunMode, Seq};
use za_store::{
    StoreError,
    bus::{Address, Constraints, FileResult, Kind, Mailbox, Work},
};

mod evidence;

pub(super) struct Targets {
    pub paths: [String; 2],
    pub hashes: [String; 2],
    pub goal: String,
}

fn valid(path: &str) -> bool {
    !path.contains(['\\', ':', '*', '?', '~', '|', '"', '<', '>'])
        && path.len() <= 512
        && !path
            .chars()
            .any(|c| c.is_control() || za_core::text::hidden_char(c))
        && path
            .split('/')
            .all(|p| !p.is_empty() && p.trim() == p && !p.starts_with('.') && !p.ends_with('.'))
}

fn hash(roots: &paths::Roots, path: &str) -> Option<String> {
    let lex = paths::classify(&roots.project, path).ok()?;
    let r = paths::resolve(roots, &lex, Access::Write).ok()?;
    if !r.inside
        || r.protected
        || r.path != roots.project.join(path)
        || !paths::stat_checked(&r).ok()?.is_file()
    {
        return None;
    }
    let file = paths::open_checked(&r, false).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut limited = file.take((8 << 20) + 1);
    hasher.update_reader(&mut limited).ok()?;
    (limited.limit() > 0).then(|| hasher.finalize().to_hex().to_string())
}

pub async fn start_work(
    deps: &LoopDeps,
    run: RunId,
    mut spec: RunSpec,
    ctl: ControlRx,
    paths: [String; 2],
) -> Result<LoopOutcome, LoopError> {
    if !spec.trusted || !matches!(spec.run_mode, RunMode::AcceptEdits | RunMode::Auto) {
        return Err(LoopError::Graph(
            "для /work нужны доверие и режим accept-edits или auto".into(),
        ));
    }
    if spec.budget.steps.is_some_and(|s| s < 7) {
        return Err(LoopError::Graph(
            "для /work нужно не менее семи шагов".into(),
        ));
    }
    let bad = || {
        LoopError::Graph("для /work укажите два разных обычных файла проекта до 8 МиБ каждый, через /, без ссылок и скрытых путей".into())
    };
    if paths[0].to_lowercase() == paths[1].to_lowercase()
        || paths.iter().any(|p| {
            !valid(p)
                || deps.masker.as_ref().is_some_and(|m| {
                    m.mask(p) != *p || m.mask(&p.to_lowercase()) != p.to_lowercase()
                })
        })
    {
        return Err(bad());
    }
    let roots = deps.roots_for(&spec.project_dir);
    let inputs = paths.clone();
    let [a, b] = tokio::task::spawn_blocking(move || inputs.map(|p| hash(&roots, &p)))
        .await
        .map_err(|_| bad())?;
    let hashes = [a.ok_or_else(bad)?, b.ok_or_else(bad)?];
    let goal = spec.task;
    spec.task = format!(
        "{}\n\nTwo workers are assigned one file each ({} and {}). Verify the resulting files by reading them. Report actual changes, gaps and missing reports. Do not edit or run commands.",
        goal, paths[0], paths[1]
    );
    coordinate(
        deps,
        run,
        spec,
        ctl,
        None,
        Some(Targets {
            paths,
            hashes,
            goal,
        }),
    )
    .await
}

pub(super) fn order(links: Option<[bool; 2]>) -> [usize; 2] {
    if links == Some([false, true]) {
        [1, 0]
    } else {
        [0, 1]
    }
}

pub(super) fn mailbox(deps: &LoopDeps, run: RunId) -> Mailbox {
    let masker = deps.masker.clone();
    deps.journal.store().mailbox(run, move |s| {
        masker
            .as_ref()
            .map_or_else(|| s.to_owned(), |m| m.mask(s).into_owned())
    })
}

// Версии берутся только из структурированных карточек координатора. Инструмент
// исполнителя может проверить их, но не может обновить задачу или снять запрет.
pub(super) struct TaskGuard {
    git: bool,
    checks: AtomicU32,
    port: Arc<dyn za_core::memory::MemoryPort>,
    versions: BTreeMap<String, u64>,
    files: Targets,
    store: za_store::ProjectStore,
    parent: RunId,
    roots: paths::Roots,
    version_conflict: AtomicBool,
    file_conflict: AtomicBool,
    missing_read: AtomicBool,
}

impl TaskGuard {
    pub(super) fn new(deps: &LoopDeps, st: &crate::state::LoopState, files: Targets) -> Arc<Self> {
        Arc::new(Self {
            git: has_git(&st.setup.project_dir),
            checks: AtomicU32::new(0),
            port: deps.memory.clone(),
            versions: st.memory.task_revs.clone(),
            files,
            store: deps.journal.store().clone(),
            parent: st.run,
            roots: deps.roots_for(&st.setup.project_dir),
            version_conflict: AtomicBool::new(false),
            file_conflict: AtomicBool::new(false),
            missing_read: AtomicBool::new(false),
        })
    }

    pub(super) fn record(&self, payload: &mut Value) {
        if self.git {
            payload["worktree_checks"] = self.checks.load(Ordering::Acquire).into();
        }
        if self.version_conflict.load(Ordering::Acquire) {
            payload["version_conflict"] = Value::Bool(true);
        }
        if self.file_conflict.load(Ordering::Acquire) {
            payload["file_conflict"] = Value::Bool(true);
        }
        if self.missing_read.load(Ordering::Acquire) {
            payload["missing_read"] = Value::Bool(true);
        }
    }

    fn conflict(&self) -> bool {
        self.version_conflict.load(Ordering::Acquire) || self.file_conflict.load(Ordering::Acquire)
    }

    // Включая уже принятый результат и ещё не начатый файл. После своей
    // правки эталон берётся только из file.changed штатного инструмента.
    async fn verify(&self) -> Option<[FileResult; 2]> {
        if self.conflict() {
            return None;
        }
        if !self.versions.is_empty() && self.port.work_versions(&self.versions).await != Some(true)
        {
            self.version_conflict.store(true, Ordering::Release);
            return None;
        }
        let mut summary = Summary::default();
        let read = collect(&self.store, self.parent, &mut summary).await;
        let files = std::array::from_fn(|i| {
            let path = self.files.paths[i].clone();
            let before = self.files.hashes[i].clone();
            let file = self.roots.project.join(&path);
            let after = summary
                .changes
                .iter()
                .find(|(p, _)| p == &file)
                .map_or_else(|| before.clone(), |(_, h)| h.clone());
            FileResult {
                path,
                before,
                after,
                read_receipt: None,
            }
        });
        if read.is_err() || !matches_disk(self.roots.clone(), files.to_vec()).await {
            self.file_conflict.store(true, Ordering::Release);
            return None;
        }
        Some(files)
    }
}

async fn matches_disk(roots: paths::Roots, files: Vec<FileResult>) -> bool {
    tokio::task::spawn_blocking(move || {
        files
            .iter()
            .all(|f| valid(&f.path) && hash(&roots, &f.path).as_ref() == Some(&f.after))
    })
    .await
    .unwrap_or(false)
}

impl Review<'_> {
    pub(super) async fn write_pair(
        &self,
        children: [RunId; 2],
        order: [usize; 2],
        completed: &mut u8,
        guard: &Arc<TaskGuard>,
    ) -> Result<(), LoopError> {
        let mut previous = None;
        for i in order {
            if self.signals.stop_children() || guard.verify().await.is_none() {
                break;
            }
            // Сверка версии в памяти может занять время.
            if self.signals.stop_children() {
                break;
            }
            let child = children[i];
            let generation = create_running(self.deps, child, &self.worker).await?;
            let result = self
                .write_one(child, generation, &guard.files.paths[i], previous, guard)
                .await;
            let checked = if self.signals.stop_children() {
                None
            } else {
                guard.verify().await
            };
            let mut completion = result
                .as_ref()
                .ok()
                .copied()
                .flatten()
                .zip(checked.map(|files| files[i].clone()));
            let mut proof_error = None;
            if let Some((lease, file)) = completion.as_mut() {
                let path = evidence::target(&guard.roots.project, &file.path);
                match evidence::final_read(&guard.store, child, lease.id, &path, &file.after).await
                {
                    Ok(Some(seq)) => file.read_receipt = Some(seq),
                    Ok(None) => {
                        guard.missing_read.store(true, Ordering::Release);
                        completion = None;
                    }
                    Err(err) => {
                        proof_error = Some(err);
                        completion = None;
                    }
                }
            }
            let done = settle(
                self.deps,
                self.parent,
                child,
                completion,
                Some(self.signals),
                guard.conflict(),
            )
            .await?;
            if let Some(err) = proof_error {
                return Err(err.into());
            }
            previous = result?.map(|lease| (lease.id, guard.files.paths[i].as_str()));
            if !done {
                break;
            }
            *completed += 1;
        }
        Ok(())
    }

    // Исполнитель уже закончил работу. Координатор сообщает следующему только
    // имя файла из назначения и номер задания, если правка подтверждена.
    async fn notify_change(
        &self,
        queue: &Mailbox,
        child: RunId,
        completed: Seq,
        path: &str,
    ) -> Result<(), LoopError> {
        let mut summary = Summary::default();
        collect(self.deps.journal.store(), self.parent, &mut summary).await?;
        let roots = self.deps.roots_for(&self.worker.project_dir);
        let file = roots.project.join(path);
        let Some((_, expected)) = summary.changes.into_iter().find(|(p, _)| p == &file) else {
            return Ok(());
        };
        let input = path.to_owned();
        let current = tokio::task::spawn_blocking(move || hash(&roots, &input))
            .await
            .ok()
            .flatten();
        if current.as_ref() == Some(&expected) {
            let body = serde_json::json!({"completed":completed,"changed_file":path});
            queue
                .send(
                    EffectKey::derive(child, 0, u64::MAX - 2),
                    Address::Run(child),
                    Kind::ChangeNotice,
                    &body.to_string(),
                )
                .await?;
        }
        Ok(())
    }

    async fn write_one(
        &self,
        child: RunId,
        generation: u64,
        path: &str,
        previous: Option<(Seq, &str)>,
        guard: &Arc<TaskGuard>,
    ) -> Result<Option<Work>, LoopError> {
        let queue = mailbox(self.deps, self.parent);
        let worker = mailbox(self.deps, child);
        // Само сообщение не даёт прав. Только координатор создаёт условия
        // из проверенных путей пользователя, независимо от тела сообщения.
        let id = worker
            .send(
                EffectKey::derive(child, 0, u64::MAX - 1),
                Address::Run(self.parent),
                Kind::WorkItem,
                "file edit",
            )
            .await?;
        queue.ack(id).await?;
        let initial = queue.work_item(id).await?;
        let draft = queue
            .configure(
                id,
                initial.version,
                Constraints {
                    deps: previous.map(|(seq, _)| seq).into_iter().collect(),
                    writes: vec![path.to_string()],
                    ..Default::default()
                },
            )
            .await?;
        if self.signals.stop_children() {
            return Ok(None);
        }
        let ready = queue.approve(id, draft.version).await?;
        let lease = match queue.assign(id, ready.version, child).await {
            Ok(lease) => lease,
            // Срочное уточнение может отозвать одобрение между двумя COMMIT.
            Err(StoreError::Bus(_))
                if queue.work_item(id).await?.state == za_store::bus::WorkState::Draft =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        };
        if let Some((completed, file)) = previous {
            self.notify_change(&queue, child, completed, file).await?;
        }
        let mut deps = reader_deps(self.deps)?;
        deps.checkpointer = self.deps.checkpointer.clone();
        deps.trust_set = self.deps.trust_set.clone();
        let tool = super::run_registry(self.deps)?
            .get("edit")
            .filter(|tool| {
                let s = tool.spec();
                s.kind == ToolKind::Edit
                    && s.risk == RiskClass::LocalWrite
                    && s.class == EffectClass::Idempotent
            })
            .ok_or_else(|| LoopError::Graph("недоступен инструмент edit".into()))?;
        Arc::make_mut(&mut deps.tools)
            .register(Arc::new(ScopedEdit {
                tool: tool.clone(),
                checkpointer: deps.checkpointer.clone(),
                path: path.into(),
                lease,
                worker: worker.clone(),
                guard: guard.clone(),
            }))
            .map_err(|e| LoopError::Graph(e.0))?;
        let focus = "Read your assigned file, use edit if needed, then read the file again after the last edit before finish. Use the memory section below for requested facts. Report only your file to the parent.";
        let mut task = Box::pin(self.execute(child, focus, &deps, generation, Some(path)));
        let mut timer = tokio::time::interval(Duration::from_secs(15));
        timer.tick().await;
        loop {
            tokio::select! {
                result = &mut task => {
                    // Приёмка сверяет квитанцию чтения с итоговым хэшем после проверки диска.
                    return Ok(result?.then_some(lease));
                },
                _ = timer.tick() => { worker.heartbeat(id,lease.lease_epoch).await?; }
            }
        }
    }
}

fn has_git(root: &Path) -> bool {
    let meta = std::fs::symlink_metadata(root.join(".git"));
    !matches!(meta, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

// Только локальное штатное edit, с исходными предметами политики, проверкой
// чтения, чекпоинтом и квитанцией. Нельзя подменить путь даже внутри проекта.
struct ScopedEdit {
    checkpointer: Option<Arc<dyn za_core::Checkpointer>>,
    tool: Arc<dyn Tool>,
    path: String,
    lease: Work,
    worker: Mailbox,
    guard: Arc<TaskGuard>,
}

impl Tool for ScopedEdit {
    fn scope_denial(&self, args: &Value) -> Option<&'static str> {
        if args["path"].as_str() != Some(&self.path) {
            return Some("edit requires an active lease on the assigned file");
        }
        self.tool.scope_denial(args)
    }
    fn spec(&self) -> &ToolSpec {
        self.tool.spec()
    }
    fn subjects(&self, args: &Value) -> Subjects {
        self.tool.subjects(args)
    }
    fn read_basis(&self, run: RunId, path: &Path) -> Option<String> {
        self.tool.read_basis(run, path)
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        self.call_with_basis(args, cx, None)
    }
    fn call_with_basis(
        &self,
        args: Value,
        cx: ToolCx,
        basis: Option<String>,
    ) -> BoxFuture<'static, ToolOutput> {
        let ok = self.scope_denial(&args).is_none()
            && self.lease.worker == Some(cx.run)
            && matches!(cx.paths.as_slice(), [p] if p.inside && !p.protected && p.path == cx.roots.project.join(&self.path));
        let worker = self.worker.clone();
        let lease = self.lease;
        let tool = self.tool.clone();
        let cp = self.checkpointer.clone();
        let guard = self.guard.clone();
        let rel = self.path.clone();
        Box::pin(async move {
            if ok && guard.verify().await.is_none() {
                return ToolOutput::error(
                    "denied: task or file version changed or unavailable. Stop and report blocked.",
                );
            }
            if !ok || worker.heartbeat(lease.id, lease.lease_epoch).await.is_err() {
                return ToolOutput::error(
                    "denied: edit requires an active lease on the assigned file",
                );
            }
            if guard.git || has_git(&cx.project_dir) {
                let Some(cp) = cp else {
                    return ToolOutput::error("denied: worker needs a Git checkpoint");
                };
                let path = &cx.paths[0].path;
                let Some(read) = basis.or_else(|| tool.read_basis(cx.run, path)) else {
                    return ToolOutput::error("read your assigned file before edit");
                };
                let request = za_core::CheckpointRequest {
                    project_dir: cx.project_dir.clone(),
                    run: cx.run,
                    effect_key: cx.effect_key.clone(),
                    kind: ToolKind::Edit,
                    paths: vec![path.clone()],
                    trusted: true,
                };
                let expected = match cp
                    .check_worker_edit(request, args.clone(), read.clone())
                    .await
                {
                    Ok(digest) => digest,
                    Err(reason) => return ToolOutput::error(reason),
                };
                if guard.verify().await.is_none()
                    || worker.heartbeat(lease.id, lease.lease_epoch).await.is_err()
                    || tool
                        .read_basis(cx.run, path)
                        .is_some_and(|latest| latest != read)
                {
                    return ToolOutput::error("denied: worker scope changed during Git checks");
                }
                let out = tool.call_with_basis(args, cx, Some(read)).await;
                if !out.is_error {
                    let roots = guard.roots.clone();
                    let actual = tokio::task::spawn_blocking(move || hash(&roots, &rel)).await;
                    if matches!(actual, Ok(Some(digest)) if digest == expected) {
                        guard.checks.fetch_add(1, Ordering::AcqRel);
                    } else {
                        // Keep the tool's real write receipt. Block every
                        // subsequent edit and acceptance of this result.
                        guard.file_conflict.store(true, Ordering::Release);
                    }
                }
                return out;
            }
            tool.call_with_basis(args, cx, basis).await
        })
    }
}

/// В квитанцию первой границы попадают только фактические изменения
/// из журнала инструментов, даже после аварии до общего отчёта.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Summary {
    pub completed: Option<u8>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub version_conflict: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file_conflict: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing_read: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    pub changes: Vec<(std::path::PathBuf, String)>,
}

struct Pending {
    files: Vec<FileResult>,
    conflict: bool,
    missing_read: bool,
}

/// Восстановление только в разрыве между work.planned и work.measured.
/// Событие done и его хэши записаны вместе. Незавершённое поручение
/// нельзя принять по отчёту.
async fn pending(
    store: &za_store::ProjectStore,
    run: RunId,
    mut after: Seq,
    project: &Path,
) -> Result<Option<Pending>, StoreError> {
    use za_protocol::Actor;
    let mut planned = false;
    let mut verify_reads = false;
    let mut missing_read = false;
    let mut results = Vec::new();
    let mut conflict = false;
    let queue = store.mailbox(run, str::to_owned);
    let children = super::ids(run);
    loop {
        let page = store.read_run(run, after, 64).await?;
        for e in &page {
            after = e.seq;
            if e.actor != Actor::Runtime || e.tainted || e.schema_v != za_protocol::SCHEMA_V {
                continue;
            }
            match e.kind {
                EventKind::WorkPlanned => {
                    verify_reads = e.payload["file_results"] == 2;
                    planned = verify_reads || e.payload["file_results"] == 1;
                }
                EventKind::WorkMeasured => return Ok(None),
                EventKind::WorkChanged if planned && e.payload["state"] == "done" => {
                    let Some(id) = e.parent_seq else {
                        conflict = true;
                        continue;
                    };
                    let current = queue.work_item(id).await?;
                    let result = serde_json::from_value::<FileResult>(e.payload["result"].clone());
                    if let Ok(file) = result
                        && current.state == za_store::bus::WorkState::Done
                        && let Some(worker) = current.worker
                        && children.contains(&worker)
                        && valid(&file.path)
                        && e.payload["worker"] == serde_json::json!(current.worker)
                        && e.payload["version"] == current.version
                        && e.payload["lease_epoch"] == current.lease_epoch
                        && e.payload["id"] == id.0
                        && !results.iter().any(|(worker, _)| *worker == current.worker)
                    {
                        if verify_reads {
                            let path = evidence::target(project, &file.path);
                            let read =
                                evidence::final_read(store, worker, id, &path, &file.after).await?;
                            if read.is_none_or(|seq| seq >= e.seq)
                                || read != file.read_receipt
                                || !queue.confirms_file(current, file.clone()).await?
                            {
                                missing_read = true;
                                continue;
                            }
                        }
                        results.push((current.worker, file));
                    } else {
                        conflict = true;
                    }
                }
                _ => {}
            }
        }
        if page.len() < 64 {
            break;
        }
    }
    Ok(planned.then(|| Pending {
        files: results.into_iter().map(|(_, f)| f).collect(),
        conflict,
        missing_read,
    }))
}

async fn measurement(
    store: &za_store::ProjectStore,
    run: RunId,
    completed: usize,
) -> Result<Value, StoreError> {
    let (usage, cost, workers) = store.budget_usage(run, super::ids(run)).await?;
    let (requests, elapsed_ms) = cost.unwrap_or_default();
    Ok(
        serde_json::json!({"workers":workers,"completed":completed,"interrupted":true,
        "requests":requests,"elapsed_ms":elapsed_ms,"metered":usage.metered,"input":usage.input,"output":usage.output}),
    )
}

/// Отказ при сверке версии в CLI происходит до запуска цикла. Завершаем
/// осиротевшие назначения без модели, исполнения инструментов и чтения файлов.
pub async fn reject_stale_work(
    store: &za_store::ProjectStore,
    port: &dyn za_core::memory::MemoryPort,
    run: RunId,
    after: Seq,
    project: &Path,
) -> Result<(), StoreError> {
    use za_protocol::{Actor, NewEvent, RunRole, RunStatus};
    let Some(parent) = store.get_run(run).await? else {
        return Ok(());
    };
    if parent.role != RunRole::Top || parent.status.is_terminal() {
        return Ok(());
    }
    let Some(state) = pending(store, run, after, project).await? else {
        return Ok(());
    };
    let queue = store.mailbox(run, str::to_owned);
    for child in super::ids(run) {
        if super::stop_worker(store, run, child).await?.is_some() {
            queue.withdraw_worker(child).await?;
            port.end_worker(run, child).await;
        }
    }
    if matches!(parent.status, RunStatus::Running | RunStatus::Pausing) {
        store
            .set_status_with_reason(
                run,
                RunStatus::Paused,
                parent.generation,
                Some("task_version"),
            )
            .await?;
    }
    let mut payload = measurement(store, run, state.files.len()).await?;
    payload["version_conflict"] = Value::Bool(true);
    if state.missing_read {
        payload["missing_read"] = Value::Bool(true);
    }
    if state.conflict {
        payload["file_conflict"] = Value::Bool(true);
    }
    store
        .append_durable(NewEvent {
            run_id: run,
            parent_seq: None,
            actor: Actor::Runtime,
            kind: EventKind::WorkMeasured,
            payload,
            tainted: false,
        })
        .await?;
    Ok(())
}

pub(crate) async fn recover(
    deps: &LoopDeps,
    st: &crate::state::LoopState,
) -> Result<(), StoreError> {
    use za_protocol::Actor;
    let store = deps.journal.store();
    let Some(Pending {
        mut files,
        mut conflict,
        missing_read,
    }) = pending(store, st.run, Seq(st.inbox_after), &st.setup.project_dir).await?
    else {
        return Ok(());
    };
    let mut payload = measurement(store, st.run, files.len()).await?;
    if missing_read {
        payload["missing_read"] = Value::Bool(true);
    }
    let roots = deps.roots_for(&st.setup.project_dir);
    let mut summary = Summary::default();
    collect(store, st.run, &mut summary).await?;
    for (path, after) in summary.changes {
        let Some(rel) = path
            .strip_prefix(&roots.project)
            .ok()
            .and_then(Path::to_str)
        else {
            conflict = true;
            continue;
        };
        files.push(FileResult {
            path: rel.replace('\\', "/"),
            before: String::new(),
            after,
            read_receipt: None,
        });
    }
    let versions = &st.memory.task_revs;
    if !versions.is_empty()
        && (!st.trusted || deps.memory.work_versions(versions).await != Some(true))
    {
        payload["version_conflict"] = Value::Bool(true);
    }
    if conflict || !st.trusted || !matches_disk(roots, files).await {
        payload["file_conflict"] = Value::Bool(true);
    }
    crate::driver::append(
        &deps.journal,
        st.run,
        Actor::Runtime,
        EventKind::WorkMeasured,
        payload,
    )
    .await?;
    Ok(())
}

pub(crate) async fn collect(
    store: &za_store::ProjectStore,
    parent: RunId,
    summary: &mut Summary,
) -> Result<(), StoreError> {
    for child in super::ids(parent) {
        let mut after = Seq(0);
        loop {
            let page = store.read_run(child, after, 64).await?;
            for e in &page {
                after = e.seq;
                if e.kind == EventKind::FileChanged
                    && e.actor == za_protocol::Actor::Tool
                    && e.schema_v == za_protocol::SCHEMA_V
                    && !e.tainted
                    && let (Some(path), Some(hash)) =
                        (e.payload["path"].as_str(), e.payload["blake3"].as_str())
                {
                    let path = std::path::PathBuf::from(path);
                    summary.changes.retain(|(old, _)| old != &path);
                    summary.changes.push((path, hash.to_owned()));
                }
            }
            if page.len() < 64 {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_one_way_dependency_reorders() {
        for links in [
            None,
            Some([false, false]),
            Some([true, true]),
            Some([true, false]),
        ] {
            assert_eq!(order(links), [0, 1]);
        }
        assert_eq!(order(Some([false, true])), [1, 0]);
    }

    #[test]
    fn require_unambiguous_project_paths() {
        for p in ["A file.py", "src/test.rs", "пример/цвет.py"] {
            assert!(valid(p));
        }
        for p in [
            "",
            ".git/config",
            "../src",
            "x/.env",
            "C:/Users",
            "a/",
            r"a\b",
            "x:y",
            "a//b",
            "src/~1",
            "a\nb",
            "x.",
            "a/ foo",
        ] {
            assert!(!valid(p), "{p}");
        }
    }
}
