//! Чекпоинт git и восстановление из него — в **собственном** голом репозитории агента
//! `ZA_HOME/projects/<project_id>/checkpoints/repo.git` (D89 после ревью задачи 9,
//! раунд 2). Репозиторий пользователя и `.git` проекта git не читает и не меняет: каждый
//! вызов идёт с `GIT_DIR` на свой репозиторий и `GIT_WORK_TREE` на проект, из каталога
//! агента, и получает только те файлы, что агент передал сам.
//!
//! Создание: список файлов проекта строит агент (`crate::fs::project_files`: правила
//! игнорирования читаются через `open_checked`, без ссылок и junction, без `.git` и
//! `.zero-agent`) → stat сверяется с кэшем проекта (`stat.json`: `size`, `mtime`, режим,
//! на Unix ещё `ctime` и `ino`; запись моложе 2 с до сохранения кэша не доверяется) →
//! для изменившихся `hash-object --no-filters --stdin-paths` без записи и
//! `cat-file --batch-check`: в хранилище пишутся только **новые** объекты, их объём
//! ограничен `CHECKPOINT_MAX_TOTAL` (N5) → `hash-object -w` для новых →
//! `update-index -z --index-info` в свой индекс → `write-tree` → `commit-tree` →
//! `update-ref <ref> <commit> ""`. Сообщение коммита несёт `zero-agent-project:
//! <project_id>`, `zero-agent-skipped: <путь>` для файлов сверх [`CHECKPOINT_MAX_FILE`] и
//! `zero-agent-skipped-secret: <путь>` для секретных файлов (D103: проверка имени и фильтра
//! — до кэша stat и до `hash-object`, их байты в хранилище не попадают). Восстановление
//! не пишет и не удаляет файлы с именем секрета, даже из чекпоинтов до R1-C2.
//!
//! Восстановление: `ls-tree -r -z -l --full-tree`, мелкие объекты — `cat-file --batch`
//! порциями, крупные (больше [`STREAM_FROM`]) — `cat-file blob` прямо во временный файл.
//!
//! Каждый вызов: `EnvMode::Clear`, `GIT_CONFIG_NOSYSTEM=1`, пустой глобальный конфиг, свой
//! `HOME`, `GIT_NO_LAZY_FETCH=1`, `GIT_PROTOCOL_FROM_USER=0`, `--no-pager` и опции `-c`:
//! fsmonitor выключен, хуки — несуществующий путь, сеть запрещена (`protocol.allow` и
//! `protocol.<вид>.allow`), помощников учётных данных нет, `core.excludesFile` и
//! `core.attributesFile` — пустой файл, журнал ссылок и разделённый индекс выключены.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use za_core::paths::{Roots, display, remove_checked, sealed_place};
use za_core::{Checkpoint, CheckpointRequest};
use za_jail::{CommandSpec, EnvMode, Exit, Runner, RunnerError};
use za_protocol::{RunId, checkpoint_kind, checkpoint_reason};

use super::home::{agent_dir, is_missing, private, read_private, write_private};
use super::write::{Mode, Target, Tmp, fill, finish, target};
use super::{
    CHECKPOINT_MAX_FILE, CHECKPOINT_REF_PREFIX, RestoreError, Restored, SecretScan, blocking,
    is_oid, join_rel, sort_key, valid_id,
};
use crate::AgentHome;

mod worker;

/// Предел вывода git со списками файлов и ссылок.
const LIST_CAPTURE: usize = 64 << 20;
/// Сколько байт содержимого мелких объектов читается одним `cat-file --batch`.
const BATCH_BYTES: u64 = 32 << 20;
/// Объект больше этого восстанавливается потоком в файл.
const STREAM_FROM: u64 = 1 << 20;
/// Запись кэша stat моложе этого (до сохранения кэша) не доверяется («racy git»).
pub(super) const RACY: Duration = Duration::from_secs(2);
/// Версия кэша stat. 4 (R1-C2 D103): кэш R1-C1 мог хранить oid секретного файла.
const STAT_V: u32 = 4;
/// Кэш stat проекта (объекты своего репозитория живут дольше run).
const STAT_FILE: &str = "stat.json";
/// Свой голый репозиторий в каталоге чекпоинтов проекта.
pub(super) const REPO_DIR: &str = "repo.git";
/// Сколько новых байт самое большее пишет за вызов наполнение базового снимка (N11):
/// порция укладывается в предел времени вызова и на медленном диске.
const BASE_PORTION: u64 = 32 << 20;
/// Файлов в одном `hash-object -w` наполнения: между порциями проверяется дедлайн.
const BASE_CHUNK_FILES: usize = 64;
/// Идентичность коммитов чекпоинтов (Ruling 5.4).
const IDENTITY: &str = "zero-agent";
/// Строки сообщения коммита.
const PROJECT_TRAILER: &str = "zero-agent-project: ";
const SKIPPED_TRAILER: &str = "zero-agent-skipped: ";
const SECRET_TRAILER: &str = "zero-agent-skipped-secret: ";
/// Файловые режимы git.
const MODE_FILE: &str = "100644";
const MODE_EXEC: &str = "100755";

/// Проект: корень рабочего дерева (канонический) и корни, по которым обход файлов
/// проекта пропускает защищённые места (R1-M D157).
pub(super) struct Repo {
    pub top: PathBuf,
    pub roots: Arc<Roots>,
}

impl Repo {
    /// Проект корней `roots`: корень рабочего дерева — `roots.project`.
    pub fn new(roots: Roots) -> Self {
        Self {
            top: roots.project.clone(),
            roots: Arc::new(roots),
        }
    }
}

/// Сделанный (или найденный) чекпоинт git и пути, вошедшие в его дерево.
pub(super) struct Made {
    pub cp: Checkpoint,
    pub included: HashSet<String>,
}

/// Пропуск чекпоинта git с причиной (`checkpoint_reason`).
pub(super) struct Skip(pub &'static str);

/// Итог вызова git.
struct GitOut {
    stdout: Vec<u8>,
}

/// Отказ вызова git.
enum GitFail {
    /// Запуск не удался.
    Spawn(String),
    /// Каталоги агента недоступны (M2).
    Io(String),
    /// Предел вызова.
    Timeout,
    /// Git explicitly rejected the private repository during the health probe.
    NotRepository(String),
    /// Ненулевой код или сигнал.
    Failed(String),
}

impl GitFail {
    fn reason(&self) -> &'static str {
        match self {
            GitFail::Spawn(_) => checkpoint_reason::GIT_NOT_FOUND,
            GitFail::Io(_) => checkpoint_reason::IO_ERROR,
            GitFail::Timeout => checkpoint_reason::SLOW,
            GitFail::Failed(e) if e.contains("dubious ownership") => {
                checkpoint_reason::GIT_UNSAFE_DIRECTORY
            }
            GitFail::NotRepository(_) | GitFail::Failed(_) => checkpoint_reason::GIT_ERROR,
        }
    }

    fn text(&self) -> String {
        match self {
            GitFail::Spawn(e) | GitFail::Io(e) | GitFail::NotRepository(e) | GitFail::Failed(e) => {
                e.clone()
            }
            GitFail::Timeout => "превышен предел времени".into(),
        }
    }
}

impl From<GitFail> for Skip {
    fn from(f: GitFail) -> Self {
        tracing::warn!(error = %f.text(), "чекпоинт git не сделан");
        Skip(f.reason())
    }
}

impl From<GitFail> for RestoreError {
    fn from(f: GitFail) -> Self {
        RestoreError::Git(f.text())
    }
}

impl From<io::Error> for Skip {
    fn from(e: io::Error) -> Self {
        tracing::warn!(error = %e, "каталог чекпоинтов недоступен");
        Skip(checkpoint_reason::IO_ERROR)
    }
}

/// Пути агента для вызовов git: каталог чекпоинтов проекта (cwd), свой репозиторий,
/// пустой конфиг и файл правил, несуществующий каталог хуков, `HOME`.
#[derive(Clone)]
struct SafePaths {
    root: PathBuf,
    git_dir: PathBuf,
    empty: PathBuf,
    hooks: PathBuf,
    home: PathBuf,
}

/// Опции вызова git.
#[derive(Default)]
struct Call {
    stdin: Option<Vec<u8>>,
    /// Свой индекс (`GIT_INDEX_FILE`).
    index: Option<PathBuf>,
    capture: Option<usize>,
    /// stdout — в этот файл.
    stdout_file: Option<Arc<std::fs::File>>,
    /// Создание своего репозитория (`init --bare <путь>`): без `GIT_DIR` и
    /// `GIT_WORK_TREE`.
    init: bool,
}

/// Сеанс вызовов git одного чекпоинта или восстановления.
pub(super) struct Session {
    runner: Arc<dyn Runner>,
    program: PathBuf,
    home: AgentHome,
    base_env: Vec<(OsString, OsString)>,
    timeout: Duration,
    /// Предел новых байт на чекпоинт.
    max_total: u64,
    /// Проверка секретов (D103): имя и фильтр по содержимому с кэшем итогов.
    scan: SecretScan,
    safe: Option<SafePaths>,
    /// Свой репозиторий уже создан в этом сеансе.
    ready: bool,
}

/// Чекпоинт из скрытой ссылки этого проекта.
pub(super) struct RefCp {
    pub cp: Checkpoint,
    /// Пропущенные как секреты пути (трейлер сообщения).
    pub secret: HashSet<String>,
}

impl Session {
    pub(super) fn new(
        runner: Arc<dyn Runner>,
        program: PathBuf,
        home: AgentHome,
        base_env: Vec<(OsString, OsString)>,
        timeout: Duration,
        max_total: u64,
        scan: SecretScan,
    ) -> Self {
        Self {
            runner,
            program,
            home,
            base_env,
            timeout,
            max_total,
            scan,
            safe: None,
            ready: false,
        }
    }

    /// Каталоги агента (один раз на сеанс): все — закрытые (0700 на Unix), свои.
    async fn safe(&mut self) -> io::Result<SafePaths> {
        if let Some(s) = &self.safe {
            return Ok(s.clone());
        }
        let home = self.home.clone();
        let s = blocking(move || {
            let root = agent_dir(&home, None)?;
            let git_dir = agent_dir(&home, Some(REPO_DIR))?;
            // Хуки — несуществующий путь внутри своего закрытого каталога (M1).
            let hooks = agent_dir(&home, Some("no-hooks"))?.join("none");
            let git_home = agent_dir(&home, Some("home"))?;
            let empty = root.join("empty.gitconfig");
            if read_private(&empty, 1).map_or(true, |b| !b.is_empty()) {
                write_private(&empty, b"")?;
            }
            Ok(SafePaths {
                root,
                git_dir,
                empty,
                hooks,
                home: git_home,
            })
        })
        .await?;
        self.safe = Some(s.clone());
        Ok(s)
    }

    /// Свой голый репозиторий: создаётся при первом обращении (`init --bare` в закрытом
    /// каталоге агента).
    async fn ready(&mut self, repo: &Repo) -> Result<(), GitFail> {
        if self.ready {
            return Ok(());
        }
        let safe = self.safe().await.map_err(|e| GitFail::Io(e.to_string()))?;
        // A timeout during backup must never move the very repository we
        // need to restore. Only a missing HEAD or a confirmed invalid repo
        // permits reinitialization. Propagate transient errors to the caller.
        let healthy = match std::fs::symlink_metadata(safe.git_dir.join("HEAD")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(GitFail::Io(e.to_string())),
            Ok(_) => match self
                .exec(repo, &["rev-parse", "--git-dir"], Call::default(), &[])
                .await
            {
                Ok(_) => true,
                Err(GitFail::NotRepository(_)) => false,
                Err(e) => return Err(e),
            },
        };
        if !healthy {
            let empty = std::fs::read_dir(&safe.git_dir)
                .and_then(|mut d| d.next().transpose())
                .map_err(|e| GitFail::Io(e.to_string()))?
                .is_none();
            if !empty {
                // Повреждённое хранилище (N12): в сторону, не удаляется молча.
                let aside = safe
                    .git_dir
                    .with_file_name(format!("{REPO_DIR}.broken-{}", now_ns()));
                tracing::warn!(from = %safe.git_dir.display(), to = %aside.display(), "своё хранилище чекпоинтов повреждено, отложено в сторону");
                std::fs::rename(&safe.git_dir, &aside)
                    .map_err(|e| GitFail::Io(format!("хранилище не отложено: {e}")))?;
                self.safe = None;
            }
            let safe = self.safe().await.map_err(|e| GitFail::Io(e.to_string()))?;
            reset_cache(&safe);
            let dir = safe.git_dir.to_string_lossy().into_owned();
            let call = Call {
                init: true,
                ..Call::default()
            };
            self.exec(repo, &["init", "--bare", "-q", &dir], call, &[])
                .await?;
        }
        self.ready = true;
        Ok(())
    }

    async fn run(
        &mut self,
        repo: &Repo,
        args: &[&str],
        call: Call,
        ok: &[i32],
    ) -> Result<GitOut, GitFail> {
        self.ready(repo).await?;
        self.exec(repo, args, call, ok).await
    }

    async fn exec(
        &mut self,
        repo: &Repo,
        args: &[&str],
        call: Call,
        ok: &[i32],
    ) -> Result<GitOut, GitFail> {
        let safe = self.safe().await.map_err(|e| GitFail::Io(e.to_string()))?;
        let mut spec = CommandSpec::new(&self.program, &safe.root, self.timeout);
        let mut full: Vec<OsString> = vec!["--no-pager".into()];
        let opts: [(&str, OsString); 27] = [
            ("core.fsmonitor", "false".into()),
            ("core.useBuiltinFSMonitor", "false".into()),
            ("core.hooksPath", safe.hooks.clone().into_os_string()),
            ("core.untrackedCache", "false".into()),
            ("core.splitIndex", "false".into()),
            ("core.logAllRefUpdates", "false".into()),
            ("gc.auto", "0".into()),
            ("maintenance.auto", "false".into()),
            ("commit.gpgSign", "false".into()),
            ("core.autocrlf", "false".into()),
            ("core.safecrlf", "false".into()),
            ("core.attributesFile", safe.empty.clone().into_os_string()),
            ("core.excludesFile", safe.empty.clone().into_os_string()),
            ("submodule.recurse", "false".into()),
            // Сеть и ленивая догрузка объектов (C1, N4).
            ("protocol.allow", "never".into()),
            ("protocol.ext.allow", "never".into()),
            ("protocol.file.allow", "never".into()),
            ("protocol.ssh.allow", "never".into()),
            ("protocol.git.allow", "never".into()),
            ("protocol.http.allow", "never".into()),
            ("protocol.https.allow", "never".into()),
            ("core.sshCommand", "".into()),
            ("core.askPass", "".into()),
            ("credential.helper", "".into()),
            ("fetch.recurseSubmodules", "false".into()),
            // Объекты переживают сбой питания вместе с кэшем stat (N12).
            ("core.fsync", "loose-object,reference".into()),
            ("core.fsyncMethod", "batch".into()),
        ];
        for (k, v) in opts {
            let mut kv = OsString::from(k);
            kv.push("=");
            kv.push(v);
            full.push("-c".into());
            full.push(kv);
        }
        full.extend(args.iter().map(OsString::from));
        spec.args = full;
        spec.env_mode = EnvMode::Clear;
        let mut env = self.base_env.clone();
        let home = safe.home.clone().into_os_string();
        let vars: Vec<(&str, OsString)> = vec![
            // Свой репозиторий и проект как рабочее дерево: `.git` проекта не читается.
            ("GIT_DIR", safe.git_dir.clone().into_os_string()),
            ("GIT_WORK_TREE", repo.top.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", safe.empty.clone().into_os_string()),
            ("HOME", home.clone()),
            ("XDG_CONFIG_HOME", home),
            ("GIT_NO_LAZY_FETCH", "1".into()),
            ("GIT_PROTOCOL_FROM_USER", "0".into()),
            ("GIT_ASKPASS", "".into()),
            ("SSH_ASKPASS", "".into()),
            ("GIT_OPTIONAL_LOCKS", "0".into()),
            ("GIT_TERMINAL_PROMPT", "0".into()),
            ("GIT_PAGER", "cat".into()),
            ("PAGER", "cat".into()),
            ("GIT_NO_REPLACE_OBJECTS", "1".into()),
            ("GIT_LITERAL_PATHSPECS", "1".into()),
            ("GIT_ADVICE", "0".into()),
            ("LC_ALL", "C".into()),
            ("LANG", "C".into()),
            ("GIT_AUTHOR_NAME", IDENTITY.into()),
            ("GIT_AUTHOR_EMAIL", IDENTITY.into()),
            ("GIT_COMMITTER_NAME", IDENTITY.into()),
            ("GIT_COMMITTER_EMAIL", IDENTITY.into()),
        ];
        for (k, v) in vars {
            env.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
            if call.init && (k == "GIT_DIR" || k == "GIT_WORK_TREE") {
                continue;
            }
            env.push((k.into(), v));
        }
        if let Some(i) = &call.index {
            env.push(("GIT_INDEX_FILE".into(), i.clone().into_os_string()));
        }
        spec.env_set = env;
        spec.stdin = call.stdin;
        spec.raw_stdout = true;
        spec.stdout_file = call.stdout_file;
        if let Some(c) = call.capture {
            spec.capture_limit = c;
        }
        let out = self.runner.run(spec).await.map_err(|e| match e {
            RunnerError::Spawn { program, source } => {
                GitFail::Spawn(format!("{program}: {source}"))
            }
            RunnerError::Io(e) => GitFail::Failed(e.to_string()),
        })?;
        let shown = || args.first().copied().unwrap_or_default();
        let code = match out.exit {
            Exit::Code(c) => c,
            Exit::Timeout => return Err(GitFail::Timeout),
            Exit::Signal(s) => {
                return Err(GitFail::Failed(format!(
                    "git {} убит сигналом {s}",
                    shown()
                )));
            }
        };
        if out.stdout_truncated {
            return Err(GitFail::Failed(format!(
                "git {}: вывод больше предела",
                shown()
            )));
        }
        if code != 0 && !ok.contains(&code) {
            // LC_ALL=C above. Exit 128 alone also covers access and I/O errors.
            if code == 128
                && args == ["rev-parse", "--git-dir"]
                && out.stderr.starts_with("fatal: not a git repository:")
                && !out.stderr_truncated
            {
                return Err(GitFail::NotRepository(out.stderr.trim().into()));
            }
            return Err(GitFail::Failed(format!(
                "git {} (код {code}): {}",
                shown(),
                out.stderr.trim()
            )));
        }
        Ok(GitOut {
            stdout: out.stdout_raw.unwrap_or_default(),
        })
    }

    async fn simple(&mut self, repo: &Repo, args: &[&str]) -> Result<GitOut, GitFail> {
        self.run(repo, args, Call::default(), &[]).await
    }

    async fn listing(&mut self, repo: &Repo, args: &[&str]) -> Result<GitOut, GitFail> {
        let call = Call {
            capture: Some(LIST_CAPTURE),
            ..Call::default()
        };
        self.run(repo, args, call, &[]).await
    }

    /// Файлы проекта (от корня, через `/`) — обход агента, не git.
    async fn project_rels(&self, repo: &Repo) -> Result<Vec<String>, Skip> {
        let (top, roots, timeout) = (repo.top.clone(), Arc::clone(&repo.roots), self.timeout);
        let (files, stopped) = blocking(move || {
            let walk = crate::fs::project_files(&roots, Instant::now() + timeout);
            Ok((
                walk.files
                    .iter()
                    .map(|p| display(&top, p))
                    .collect::<Vec<String>>(),
                (walk.stopped, walk.over_budget),
            ))
        })
        .await?;
        if stopped.0 {
            return Err(Skip(checkpoint_reason::SLOW));
        }
        if stopped.1 {
            // Правила игнорирования не загружены целиком: список неполон (N15).
            tracing::warn!("правила игнорирования сверх бюджета: чекпоинт git не делается");
            return Err(Skip(checkpoint_reason::GIT_ERROR));
        }
        Ok(files)
    }

    /// oid файлов `paths` (абсолютные пути) без записи в хранилище.
    async fn hash_paths(
        &mut self,
        repo: &Repo,
        paths: &[String],
        write: bool,
    ) -> Result<Vec<String>, GitFail> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut stdin = Vec::new();
        for p in paths {
            stdin.extend_from_slice(p.as_bytes());
            stdin.push(b'\n');
        }
        let mut args = vec!["hash-object", "--no-filters"];
        if write {
            args.push("-w");
        }
        args.push("--stdin-paths");
        let call = Call {
            stdin: Some(stdin),
            capture: Some(LIST_CAPTURE),
            ..Call::default()
        };
        let out = self.run(repo, &args, call, &[]).await?;
        let text = String::from_utf8_lossy(&out.stdout);
        let got: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        if got.len() != paths.len() || !got.iter().all(|o| is_oid(o)) {
            return Err(GitFail::Failed("hash-object: неожиданный вывод".into()));
        }
        Ok(got)
    }

    /// Какие из `oids` уже есть в своём хранилище.
    async fn present(&mut self, repo: &Repo, oids: &[String]) -> Result<HashSet<String>, GitFail> {
        if oids.is_empty() {
            return Ok(HashSet::new());
        }
        let mut stdin = Vec::new();
        for o in oids {
            stdin.extend_from_slice(o.as_bytes());
            stdin.push(b'\n');
        }
        let call = Call {
            stdin: Some(stdin),
            capture: Some(LIST_CAPTURE),
            ..Call::default()
        };
        let out = self
            .run(repo, &["cat-file", "--batch-check"], call, &[])
            .await?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.ends_with(" missing"))
            .filter_map(|l| l.split(' ').next())
            .map(str::to_owned)
            .collect())
    }

    /// Чекпоинт git (D89) в своём репозитории.
    pub(super) async fn checkpoint(
        mut self,
        repo: &Repo,
        req: &CheckpointRequest,
        id: &str,
        stem: &str,
        deadline: Instant,
    ) -> Result<Made, Skip> {
        let git_ref = format!("{CHECKPOINT_REF_PREFIX}/{id}");
        // Затронутые вызовом пути: секретные из них — в `secret_skipped` (D103).
        let touched: HashSet<String> = req
            .paths
            .iter()
            .filter(|p| za_core::paths::within(&repo.top, p) && **p != repo.top)
            .map(|p| display(&repo.top, p))
            .collect();
        // Повтор после сбоя: ссылка уже есть.
        if let Some(found) = self.existing(repo, id, &git_ref, &touched).await? {
            return Ok(found);
        }
        let safe = self.safe().await?;
        let run_dir = {
            let (home, run) = (self.home.clone(), req.run.to_string());
            blocking(move || agent_dir(&home, Some(&run))).await?
        };

        // 1. Список файлов строит агент; правимые файлы — явно, даже игнорируемые (N10).
        let mut rels = self.project_rels(repo).await?;
        let mut seen: HashSet<String> = rels.iter().cloned().collect();
        for p in &req.paths {
            if za_core::paths::within(&repo.top, p) && *p != repo.top {
                let rel = display(&repo.top, p);
                if seen.insert(rel.clone()) {
                    rels.push(rel);
                }
            }
        }
        // 2. stat, кэш проекта и пределы.
        let (top, cache_path) = (repo.top.clone(), safe.root.join(STAT_FILE));
        let scan = self.scan.clone();
        let mut plan = blocking(move || plan_entries(&top, &cache_path, rels, &scan)).await?;
        // Объекты из кэша должны быть в хранилище (N12): нет — хэшируются заново.
        let known_oids: Vec<String> = plan.known.values().map(|(_, o)| o.clone()).collect();
        let known_have = self.present(repo, &known_oids).await?;
        let lost: Vec<String> = plan
            .known
            .iter()
            .filter(|(_, (_, o))| !known_have.contains(o))
            .map(|(r, _)| r.clone())
            .collect();
        if !lost.is_empty() {
            tracing::warn!(
                lost = lost.len(),
                "объектов из кэша stat нет в хранилище: хэшируются заново"
            );
        }
        for rel in lost {
            if let Some((st, _)) = plan.known.remove(&rel) {
                let abs = join_rel(&repo.top, &rel).to_string_lossy().into_owned();
                plan.hash.push((rel, abs, st));
            }
        }
        let mut oids = std::mem::take(&mut plan.known);
        let paths: Vec<String> = plan.hash.iter().map(|(_, abs, _)| abs.clone()).collect();
        let hashed = self.hash_paths(repo, &paths, false).await?;
        let have = self.present(repo, &hashed).await?;
        // 3. Новые объекты: объём — только их (N5).
        let mut fresh: Vec<usize> = Vec::new();
        let mut new_bytes = 0u64;
        for (i, oid) in hashed.iter().enumerate() {
            if !have.contains(oid) {
                fresh.push(i);
                new_bytes += plan.hash[i].2.size;
            }
        }
        if new_bytes > self.max_total {
            // Базовый снимок (N11): порция новых объектов в пределах объёма и времени
            // вызова, кэш — для записанных; следующие чекпоинты продолжат.
            let base = !self.has_checkpoints(repo).await?;
            if !base {
                tracing::warn!(new_bytes, "новых байт больше предела чекпоинта");
                return Err(Skip(checkpoint_reason::TOO_LARGE));
            }
            let budget = self.max_total.min(BASE_PORTION);
            let mut part: Vec<usize> = Vec::new();
            let mut taken = 0u64;
            for &i in &fresh {
                let size = plan.hash[i].2.size;
                if taken + size > budget {
                    continue;
                }
                taken += size;
                part.push(i);
            }
            let mut done: Vec<(String, Stat, String)> = Vec::new();
            for chunk in part.chunks(BASE_CHUNK_FILES) {
                if Instant::now() >= deadline {
                    break;
                }
                let ps: Vec<String> = chunk.iter().map(|&i| paths[i].clone()).collect();
                let w = self.hash_paths(repo, &ps, true).await?;
                for (&i, oid) in chunk.iter().zip(w) {
                    done.push((plan.hash[i].0.clone(), plan.hash[i].2.clone(), oid));
                }
            }
            tracing::info!(
                written = done.len(),
                new_bytes,
                "базовый снимок наполняется порциями"
            );
            let mut entries: BTreeMap<String, StatEntry> = oids
                .into_iter()
                .map(|(rel, (st, oid))| (rel, StatEntry { st, oid }))
                .collect();
            for (rel, st, oid) in done {
                entries.insert(rel, StatEntry { st, oid });
            }
            save_cache(&safe, entries).await;
            return Err(Skip(checkpoint_reason::BASE_PENDING));
        }
        let fresh_paths: Vec<String> = fresh.iter().map(|&i| paths[i].clone()).collect();
        let written = self.hash_paths(repo, &fresh_paths, true).await?;
        let mut final_oids = hashed;
        for (&i, oid) in fresh.iter().zip(written) {
            final_oids[i] = oid;
        }
        for ((rel, _, st), oid) in plan.hash.into_iter().zip(final_oids) {
            oids.insert(rel, (st, oid));
        }

        // 4. Свой индекс и дерево.
        let index = run_dir.join(format!("{stem}.index"));
        {
            let i = index.clone();
            blocking(move || {
                for p in [i.clone(), i.with_extension("index.lock")] {
                    match remove_checked(&private(p)) {
                        Ok(()) => {}
                        Err(e) if is_missing(&e) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            })
            .await?;
        }
        let mut info = Vec::new();
        for (rel, (st, oid)) in &oids {
            info.extend_from_slice(format!("{} {oid}\t{rel}", st.mode).as_bytes());
            info.push(0);
        }
        if !info.is_empty() {
            let call = Call {
                stdin: Some(info),
                index: Some(index.clone()),
                ..Call::default()
            };
            self.run(repo, &["update-index", "-z", "--index-info"], call, &[])
                .await?;
        }
        // Что индекс принял: git молча отвергает некоторые пути (`GIT~1`, `.GIT`, N13).
        let call = Call {
            index: Some(index.clone()),
            capture: Some(LIST_CAPTURE),
            ..Call::default()
        };
        let listed = self.run(repo, &["ls-files", "-z", "-c"], call, &[]).await?;
        let included: HashSet<String> = listed
            .stdout
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
            .filter_map(|r| std::str::from_utf8(r).ok())
            .map(str::to_owned)
            .collect();
        for rel in oids.keys() {
            if !included.contains(rel) {
                tracing::warn!(path = %rel, "git отверг путь: в чекпоинт не входит");
                plan.skipped.push(rel.clone());
            }
        }
        let call = Call {
            index: Some(index.clone()),
            ..Call::default()
        };
        let tree = match self.run(repo, &["write-tree"], call, &[]).await {
            Ok(t) => t,
            Err(e) => {
                // Хранилище и кэш разошлись: кэш сбрасывается, следующий чекпоинт
                // строит снимок заново (N12).
                reset_cache(&safe);
                return Err(e.into());
            }
        };
        let tree = String::from_utf8_lossy(&tree.stdout).trim().to_owned();
        if !is_oid(&tree) {
            return Err(GitFail::Failed("write-tree: неожиданный вывод".into()).into());
        }

        // 5. Коммит и ссылка (только создание).
        let parent = self.last_of_run(repo, req.run).await?;
        let mut msg = format!(
            "zero-agent checkpoint {id}\n\n{PROJECT_TRAILER}{}\n",
            self.home.project_id
        );
        for s in &plan.skipped {
            msg.push_str(SKIPPED_TRAILER);
            msg.push_str(s);
            msg.push('\n');
        }
        for s in &plan.secret {
            msg.push_str(SECRET_TRAILER);
            msg.push_str(s);
            msg.push('\n');
        }
        let mut args = vec!["commit-tree", tree.as_str()];
        if let Some(p) = &parent {
            args.extend(["-p", p.as_str()]);
        }
        args.extend(["-m", msg.as_str()]);
        let commit = self.simple(repo, &args).await?;
        let commit = String::from_utf8_lossy(&commit.stdout).trim().to_owned();
        if !is_oid(&commit) {
            return Err(GitFail::Failed("commit-tree: неожиданный вывод".into()).into());
        }
        if let Err(e) = self
            .simple(repo, &["update-ref", &git_ref, &commit, ""])
            .await
        {
            if let Some(found) = self.existing(repo, id, &git_ref, &touched).await? {
                return Ok(found);
            }
            return Err(e.into());
        }

        // Кэш stat проекта и свой индекс.
        save_cache(
            &safe,
            oids.into_iter()
                .map(|(rel, (st, oid))| (rel, StatEntry { st, oid }))
                .collect(),
        )
        .await;
        let _ = blocking(move || remove_checked(&private(index))).await;
        let mut cp = git_cp(id, git_ref, commit);
        cp.secret_skipped = touched_secrets(&plan.secret, &touched);
        Ok(Made { cp, included })
    }

    /// Существующий чекпоинт `id` этого проекта; ссылка с тем же именем от другого
    /// проекта — ошибка.
    async fn existing(
        &mut self,
        repo: &Repo,
        id: &str,
        git_ref: &str,
        touched: &HashSet<String>,
    ) -> Result<Option<Made>, Skip> {
        let out = self
            .simple(repo, &["for-each-ref", "--format=%(objectname)", git_ref])
            .await?;
        if !String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| is_oid(l.trim()))
        {
            return Ok(None);
        }
        match self.refs(repo, Some(id)).await {
            Ok(v) => match v.into_iter().next() {
                Some(r) => {
                    let commit = r.cp.commit.clone().unwrap_or_default();
                    let included = self.tree_names(repo, &commit).await.map_err(|e| {
                        tracing::warn!(error = %e, "дерево чекпоинта не прочитано");
                        Skip(checkpoint_reason::GIT_ERROR)
                    })?;
                    let mut cp = r.cp;
                    let secret: Vec<String> = r.secret.into_iter().collect();
                    cp.secret_skipped = touched_secrets(&secret, touched);
                    Ok(Some(Made { cp, included }))
                }
                None => {
                    tracing::warn!(id, "ссылка чекпоинта занята другим проектом");
                    Err(Skip(checkpoint_reason::GIT_ERROR))
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "ссылка чекпоинта не прочитана");
                Err(Skip(checkpoint_reason::GIT_ERROR))
            }
        }
    }

    /// Есть ли в своём хранилище хоть один чекпоинт (иначе идёт базовый снимок, N11).
    async fn has_checkpoints(&mut self, repo: &Repo) -> Result<bool, GitFail> {
        let out = self
            .simple(
                repo,
                &[
                    "for-each-ref",
                    "--count=1",
                    "--format=%(objectname)",
                    &format!("{CHECKPOINT_REF_PREFIX}/"),
                ],
            )
            .await?;
        Ok(!out.stdout.is_empty())
    }

    /// Последний (по шагу и номеру) чекпоинт run.
    async fn last_of_run(&mut self, repo: &Repo, run: RunId) -> Result<Option<String>, GitFail> {
        let prefix = format!("{CHECKPOINT_REF_PREFIX}/{run}/");
        let out = self
            .simple(
                repo,
                &["for-each-ref", "--format=%(refname) %(objectname)", &prefix],
            )
            .await?;
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text
            .lines()
            .filter_map(|l| {
                let (name, oid) = l.trim().split_once(' ')?;
                let id = name.strip_prefix(&format!("{CHECKPOINT_REF_PREFIX}/"))?;
                is_oid(oid).then(|| (sort_key(id), oid.to_owned()))
            })
            .max()
            .map(|(_, oid)| oid))
    }

    /// Чекпоинты git этого проекта (по строке проекта в сообщении); `only` — один id.
    /// Объекты читаются без догрузки (`GIT_NO_LAZY_FETCH`): отсутствующий — пропуск.
    pub(super) async fn refs(
        &mut self,
        repo: &Repo,
        only: Option<&str>,
    ) -> Result<Vec<RefCp>, RestoreError> {
        let pattern = match only {
            Some(id) => format!("{CHECKPOINT_REF_PREFIX}/{id}"),
            None => format!("{CHECKPOINT_REF_PREFIX}/"),
        };
        let out = self
            .listing(
                repo,
                &[
                    "for-each-ref",
                    "--format=%(refname) %(objectname)",
                    &pattern,
                ],
            )
            .await?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut refs = Vec::new();
        for l in text.lines() {
            let Some((name, oid)) = l.trim().split_once(' ') else {
                continue;
            };
            let Some(id) = name.strip_prefix(&format!("{CHECKPOINT_REF_PREFIX}/")) else {
                continue;
            };
            if valid_id(id) && is_oid(oid) && only.is_none_or(|o| o == id) {
                refs.push((id.to_owned(), name.to_owned(), oid.to_owned()));
            }
        }
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let mut stdin = Vec::new();
        for (_, _, oid) in &refs {
            stdin.extend_from_slice(oid.as_bytes());
            stdin.push(b'\n');
        }
        let call = Call {
            stdin: Some(stdin),
            capture: Some(LIST_CAPTURE),
            ..Call::default()
        };
        let out = self.run(repo, &["cat-file", "--batch"], call, &[]).await?;
        let objects = parse_batch(&out.stdout).map_err(RestoreError::Git)?;
        let mut res = Vec::new();
        for ((id, name, oid), body) in refs.into_iter().zip(objects) {
            let Some(body) = body else { continue };
            let Some(meta) = parse_message(&body) else {
                continue;
            };
            if meta.project.as_deref() == Some(self.home.project_id.as_str()) {
                res.push(RefCp {
                    cp: git_cp(&id, name, oid),
                    secret: meta.secret,
                });
            }
        }
        Ok(res)
    }

    /// Fetch one ordinary blob by verified object id. No checkout or filters.
    pub(super) async fn preview_blob(
        &mut self,
        repo: &Repo,
        commit: &str,
        path: &str,
        limit: usize,
    ) -> Option<Vec<u8>> {
        let meta = self.message_of(repo, commit).await.ok()?;
        if meta.skipped.iter().chain(&meta.secret).any(|p| p == path) {
            return None;
        }
        let tree = self
            .listing(
                repo,
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    "-l",
                    "--full-tree",
                    commit,
                    "--",
                    path,
                ],
            )
            .await
            .ok()?;
        let entries = parse_tree(&tree.stdout).ok()?;
        let [entry] = entries.as_slice() else {
            return None;
        };
        if entry.rel != path
            || !is_oid(&entry.oid)
            || entry.size > limit as u64
            || !(entry.mode == MODE_FILE || entry.mode == MODE_EXEC)
        {
            return None;
        }
        let call = Call {
            capture: Some(limit + 1),
            ..Call::default()
        };
        let bytes = self
            .run(repo, &["cat-file", "blob", &entry.oid], call, &[])
            .await
            .ok()?
            .stdout;
        (bytes.len() as u64 == entry.size).then_some(bytes)
    }

    /// Сведения сообщения чекпоинта `commit`: пропущенные сверх предела и секреты.
    async fn message_of(&mut self, repo: &Repo, commit: &str) -> Result<Message, RestoreError> {
        let out = self.listing(repo, &["cat-file", "commit", commit]).await?;
        parse_message(&out.stdout)
            .ok_or_else(|| RestoreError::Git(format!("коммит {commit} не чекпоинт")))
    }

    /// Что тронет восстановление `commit` ([`RestoreSet`]). Секрет не пишется и не
    /// удаляется (D103; ревью задачи 2: I1, I2): пропущенный чекпоинтом (трейлер), с
    /// именем секрета (и блоб чекпоинта R1-C1) и файл, который секрет сейчас по
    /// содержимому. Запись дерева в защищённом месте корней проекта (R1-M D157:
    /// `~/.zeroaimemory/` в дереве чекпоинта, сделанного до R1-M или без домашнего
    /// каталога) отбрасывается сразу: её нет ни в наборе изменений, ни в копии «до»
    /// (Minor 3 повторного ревью fix-1 задачи 1).
    async fn restore_set(
        &mut self,
        repo: &Repo,
        commit: &str,
        delete_new: bool,
    ) -> Result<RestoreSet, RestoreError> {
        let tree = self
            .listing(repo, &["ls-tree", "-r", "-z", "-l", "--full-tree", commit])
            .await?;
        let all = parse_tree(&tree.stdout)?;
        let msg = self.message_of(repo, commit).await?;
        let in_cp: HashSet<String> = all.iter().map(|e| e.rel.clone()).collect();
        let files: Vec<TreeEntry> = all
            .into_iter()
            .filter(|e| {
                if sealed_place(&repo.roots, &join_rel(&repo.top, &e.rel)) {
                    tracing::warn!(path = %e.rel, "защищённое место: восстановление не трогает");
                    return false;
                }
                let ok = e.mode == MODE_FILE || e.mode == MODE_EXEC;
                if !ok {
                    tracing::warn!(path = %e.rel, mode = %e.mode, "ссылка или подмодуль не восстанавливается");
                }
                ok
            })
            .collect();
        let mut candidates = Vec::new();
        if delete_new {
            let rels = self.project_rels(repo).await.map_err(|Skip(r)| {
                RestoreError::Git(format!("обход файлов проекта не завершён: {r}"))
            })?;
            for rel in rels {
                if !rel.chars().any(char::is_control)
                    && !in_cp.contains(&rel)
                    && !msg.skipped.contains(&rel)
                    && !msg.secret.contains(&rel)
                {
                    candidates.push(rel);
                }
            }
        }
        let (top, scan) = (repo.top.clone(), self.scan.clone());
        let mut secret: BTreeSet<String> = msg.secret.into_iter().collect();
        let (entries, extra, now) = blocking(move || {
            let mut now = Vec::new();
            let mut keep = |rel: &str| {
                if scan.now(rel, &join_rel(&top, rel)) {
                    tracing::warn!(path = %rel, "секрет: восстановление не трогает");
                    now.push(rel.to_owned());
                    false
                } else {
                    true
                }
            };
            let entries: Vec<TreeEntry> = files.into_iter().filter(|e| keep(&e.rel)).collect();
            let extra: Vec<String> = candidates.into_iter().filter(|r| keep(r)).collect();
            Ok((entries, extra, now))
        })
        .await?;
        secret.extend(now);
        Ok(RestoreSet {
            entries,
            extra,
            secret: secret.into_iter().collect(),
        })
    }

    /// Пути (от корня проекта), которые восстановление `commit` действительно изменит:
    /// файлы, чьё содержимое или бит исполнения отличается от чекпоинта, отсутствующие
    /// (будут созданы) и удаляемые (`delete_new`). Это и только это должен покрыть
    /// чекпоинт «до» (N5, N6).
    pub(super) async fn change_set(
        &mut self,
        repo: &Repo,
        commit: &str,
        delete_new: bool,
    ) -> Result<Vec<String>, RestoreError> {
        let RestoreSet { entries, extra, .. } = self.restore_set(repo, commit, delete_new).await?;
        let top = repo.top.clone();
        let rels: Vec<(String, String, bool)> = entries
            .iter()
            .map(|e| (e.rel.clone(), e.oid.clone(), e.mode == MODE_EXEC))
            .collect();
        // Существующие обычные файлы — на сверку oid; отсутствующие — в набор сразу.
        let (present, mut out) = blocking(move || {
            let mut present = Vec::new();
            let mut out = Vec::new();
            for (rel, oid, exec) in rels {
                let abs = join_rel(&top, &rel);
                match std::fs::symlink_metadata(&abs) {
                    Ok(m) if m.is_file() => {
                        if file_mode(&m) == MODE_EXEC && !exec
                            || file_mode(&m) == MODE_FILE && exec && cfg!(unix)
                        {
                            out.push(rel);
                        } else {
                            present.push((rel, abs.to_string_lossy().into_owned(), oid));
                        }
                    }
                    // Нет файла, каталог или ссылка на месте файла: восстановление тронет.
                    _ => out.push(rel),
                }
            }
            Ok((present, out))
        })
        .await?;
        let paths: Vec<String> = present.iter().map(|(_, abs, _)| abs.clone()).collect();
        let now = self.hash_paths(repo, &paths, false).await?;
        for ((rel, _, want), got) in present.into_iter().zip(now) {
            if want != got {
                out.push(rel);
            }
        }
        out.extend(extra);
        Ok(out)
    }

    /// Пути дерева чекпоинта `commit`.
    pub(super) async fn tree_names(
        &mut self,
        repo: &Repo,
        commit: &str,
    ) -> Result<HashSet<String>, RestoreError> {
        let out = self
            .listing(
                repo,
                &["ls-tree", "-r", "-z", "--name-only", "--full-tree", commit],
            )
            .await?;
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
            .filter_map(|r| std::str::from_utf8(r).ok())
            .map(str::to_owned)
            .collect())
    }

    /// Восстановление рабочей копии из `commit`.
    pub(super) async fn restore(
        &mut self,
        repo: &Repo,
        roots: Roots,
        commit: &str,
        delete_new: bool,
    ) -> Result<Restored, RestoreError> {
        let RestoreSet {
            entries,
            extra,
            secret,
        } = self.restore_set(repo, commit, delete_new).await?;
        // Проверка всех целей до записи.
        let roots = Arc::new(roots);
        let (r2, rels) = (
            roots.clone(),
            entries.iter().map(|e| e.rel.clone()).collect::<Vec<_>>(),
        );
        let (targets, deletes) = blocking(move || {
            let mut t = BTreeMap::new();
            for rel in rels {
                if let Some(x) = target(&r2, &rel)? {
                    t.insert(rel, x);
                }
            }
            let mut d = Vec::new();
            for rel in extra {
                if let Some(x) = target(&r2, &rel)?
                    && x.exists
                {
                    d.push(x);
                }
            }
            Ok((t, d))
        })
        .await?;
        let wanted: Vec<&TreeEntry> = entries
            .iter()
            .filter(|e| targets.contains_key(&e.rel))
            .collect();
        let mut changed = Vec::new();
        let mut n = 0usize;

        // Крупные — потоком в файл по одному.
        for e in wanted.iter().filter(|e| e.size > STREAM_FROM) {
            let Some(t) = targets.get(&e.rel).cloned() else {
                continue;
            };
            let (root, t2, i) = (roots.project.clone(), t.clone(), n);
            n += 1;
            let tmp = blocking(move || Tmp::new(&root, &t2, i)).await?;
            let handle = match tmp.handle() {
                Ok(h) => h,
                Err(err) => {
                    tmp.discard();
                    return Err(err.into());
                }
            };
            let call = Call {
                stdout_file: Some(Arc::new(handle)),
                capture: Some(usize::try_from(e.size).unwrap_or(usize::MAX)),
                ..Call::default()
            };
            let r = self
                .run(repo, &["cat-file", "blob", e.oid.as_str()], call, &[])
                .await;
            if let Err(err) = r {
                tmp.discard();
                return Err(err.into());
            }
            let (size, exec) = (e.size, e.mode == MODE_EXEC);
            let wrote = blocking(move || {
                let len = tmp.file.metadata()?.len();
                if len != size {
                    tmp.discard();
                    return Err(io::Error::other(format!(
                        "объект: {len} байт вместо {size}"
                    )));
                }
                finish(&t, tmp, Some(Mode::Git(exec)), i)
            })
            .await?;
            if wrote {
                changed.push(targets[&e.rel].r.path.clone());
            }
        }

        // Мелкие — порциями `cat-file --batch`.
        let mut chunks: Vec<Vec<&TreeEntry>> = Vec::new();
        let mut batch: Vec<&TreeEntry> = Vec::new();
        let mut bytes = 0u64;
        for e in wanted.iter().copied().filter(|e| e.size <= STREAM_FROM) {
            if !batch.is_empty() && bytes + e.size > BATCH_BYTES {
                chunks.push(std::mem::take(&mut batch));
                bytes = 0;
            }
            bytes += e.size;
            batch.push(e);
        }
        if !batch.is_empty() {
            chunks.push(batch);
        }
        for chunk in chunks {
            let mut stdin = Vec::new();
            let mut cap = 4096usize;
            for e in &chunk {
                stdin.extend_from_slice(e.oid.as_bytes());
                stdin.push(b'\n');
                cap = cap
                    .saturating_add(usize::try_from(e.size).unwrap_or(usize::MAX))
                    .saturating_add(128);
            }
            let call = Call {
                stdin: Some(stdin),
                capture: Some(cap),
                ..Call::default()
            };
            let out = self.run(repo, &["cat-file", "--batch"], call, &[]).await?;
            let objects = parse_batch(&out.stdout).map_err(RestoreError::Git)?;
            if objects.len() != chunk.len() {
                return Err(RestoreError::Git("cat-file: не все объекты".into()));
            }
            let mut jobs: Vec<(Target, Vec<u8>, bool, usize)> = Vec::new();
            for (e, body) in chunk.iter().zip(objects) {
                let body =
                    body.ok_or_else(|| RestoreError::Git(format!("объекта {} нет", e.oid)))?;
                if let Some(t) = targets.get(&e.rel) {
                    jobs.push((t.clone(), body, e.mode == MODE_EXEC, n));
                    n += 1;
                }
            }
            let root = roots.project.clone();
            let written = blocking(move || {
                let mut w = Vec::new();
                for (t, body, exec, i) in jobs {
                    let mut tmp = Tmp::new(&root, &t, i)?;
                    if let Err(e) = fill(&mut tmp, &mut body.as_slice()) {
                        tmp.discard();
                        return Err(e);
                    }
                    if finish(&t, tmp, Some(Mode::Git(exec)), i)? {
                        w.push(t.r.path.clone());
                    }
                }
                Ok(w)
            })
            .await?;
            changed.extend(written);
        }
        if !deletes.is_empty() {
            let removed = blocking(move || {
                let mut v = Vec::new();
                for d in deletes {
                    remove_checked(&d.r)?;
                    v.push(d.r.path);
                }
                Ok(v)
            })
            .await?;
            changed.extend(removed);
        }
        Ok(Restored {
            changed,
            secret_untouched: secret,
        })
    }
}

/// Что тронет восстановление: записи дерева, удаляемые пути (`delete_new`) и пути, не
/// тронутые как секрет (по возрастанию).
struct RestoreSet {
    entries: Vec<TreeEntry>,
    extra: Vec<String>,
    secret: Vec<String>,
}

fn git_cp(id: &str, git_ref: String, commit: String) -> Checkpoint {
    Checkpoint {
        id: id.to_owned(),
        kind: checkpoint_kind::GIT.into(),
        git_ref: Some(git_ref),
        commit: Some(commit),
        reason: None,
        secret_skipped: Vec::new(),
    }
}

/// Секретные пути `secret`, затронутые вызовом, по возрастанию.
fn touched_secrets(secret: &[String], touched: &HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = secret
        .iter()
        .filter(|s| touched.contains(*s))
        .cloned()
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Сведения из сообщения коммита чекпоинта.
struct Message {
    project: Option<String>,
    /// Пропущенные сверх предела и по управляющему символу.
    skipped: HashSet<String>,
    /// Пропущенные как секреты (D103).
    secret: HashSet<String>,
}

/// Разбор объекта коммита: заголовки до пустой строки, затем сообщение.
fn parse_message(body: &[u8]) -> Option<Message> {
    let text = std::str::from_utf8(body).ok()?;
    let (_, msg) = text.split_once("\n\n")?;
    let mut m = Message {
        project: None,
        skipped: HashSet::new(),
        secret: HashSet::new(),
    };
    for line in msg.lines() {
        if let Some(p) = line.strip_prefix(PROJECT_TRAILER) {
            m.project = Some(p.to_owned());
        } else if let Some(s) = line.strip_prefix(SECRET_TRAILER) {
            m.secret.insert(s.to_owned());
        } else if let Some(s) = line.strip_prefix(SKIPPED_TRAILER) {
            m.skipped.insert(s.to_owned());
        }
    }
    Some(m)
}

// ---- stat ----

/// Сохраняет кэш stat проекта; сбой — `warn`.
async fn save_cache(safe: &SafePaths, entries: BTreeMap<String, StatEntry>) {
    let cache = StatCache {
        v: STAT_V,
        at_ns: now_ns(),
        entries,
    };
    let root = safe.root.clone();
    if let Err(e) = blocking(move || {
        let json = serde_json::to_vec(&cache).map_err(io::Error::other)?;
        write_private(&root.join(STAT_FILE), &json)
    })
    .await
    {
        tracing::warn!(error = %e, "кэш stat чекпоинтов не сохранён");
    }
}

/// Сбрасывает кэш stat проекта (хранилище пересоздано или разошлось с кэшем, N12).
fn reset_cache(safe: &SafePaths) {
    match remove_checked(&private(safe.root.join(STAT_FILE))) {
        Ok(()) => tracing::warn!("кэш stat чекпоинтов сброшен"),
        Err(e) if is_missing(&e) => {}
        Err(e) => tracing::warn!(error = %e, "кэш stat чекпоинтов не сброшен"),
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StatCache {
    v: u32,
    /// Когда кэш записан (нс от эпохи).
    at_ns: u64,
    entries: BTreeMap<String, StatEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StatEntry {
    #[serde(flatten)]
    st: Stat,
    oid: String,
}

/// stat обычного файла.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stat {
    mode: String,
    size: u64,
    mtime_ns: u64,
    /// Unix: `ctime` и `ino` (M4); прочие ОС — 0.
    ctime_ns: u64,
    ino: u64,
}

/// План: известные oid (кэш), файлы на хэширование `(rel, абсолютный путь, stat)`,
/// пропущенные сверх предела и пропущенные как секреты (D103).
struct Plan {
    known: BTreeMap<String, (Stat, String)>,
    hash: Vec<(String, String, Stat)>,
    skipped: Vec<String>,
    secret: Vec<String>,
}

pub(super) fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

pub(super) fn mtime_ns(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

#[cfg(unix)]
pub(super) fn ctime_ino(m: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let ns = u64::try_from(m.ctime())
        .unwrap_or(0)
        .saturating_mul(1_000_000_000)
        .saturating_add(u64::try_from(m.ctime_nsec()).unwrap_or(0));
    (ns, m.ino())
}

#[cfg(not(unix))]
pub(super) fn ctime_ino(_m: &std::fs::Metadata) -> (u64, u64) {
    (0, 0)
}

/// План по файлам обхода `rels`: обычный файл (не ссылка — её обход не выдаёт, но файл
/// мог смениться с тех пор), stat, предел файла, секрет (D103: имя и `filter`, до кэша —
/// кэш мог запомнить oid секрета), кэш проекта.
fn plan_entries(
    top: &Path,
    cache_path: &Path,
    rels: Vec<String>,
    scan: &SecretScan,
) -> io::Result<Plan> {
    let cache: StatCache = read_private(cache_path, 256 << 20)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|c: &StatCache| c.v == STAT_V)
        .unwrap_or_default();
    let trusted_before = cache
        .at_ns
        .saturating_sub(u64::try_from(RACY.as_nanos()).unwrap_or(0));
    let mut plan = Plan {
        known: BTreeMap::new(),
        hash: Vec::new(),
        skipped: Vec::new(),
        secret: Vec::new(),
    };
    for rel in rels {
        if rel.chars().any(char::is_control) {
            // `--stdin-paths` снимает `\r` и режет по `\n` (N14).
            tracing::warn!(path = %rel, "имя с управляющим символом: в чекпоинт не входит");
            plan.skipped.push(rel);
            continue;
        }
        let abs = join_rel(top, &rel);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if meta.len() > CHECKPOINT_MAX_FILE {
            tracing::warn!(path = %rel, size = meta.len(), "файл больше предела: в чекпоинт не входит");
            plan.skipped.push(rel);
            continue;
        }
        if scan.is_secret(&rel, &abs, &meta) {
            tracing::info!(path = %rel, "похоже на секрет: в чекпоинт не входит");
            plan.secret.push(rel);
            continue;
        }
        let (ctime_ns, ino) = ctime_ino(&meta);
        let st = Stat {
            mode: file_mode(&meta).into(),
            size: meta.len(),
            mtime_ns: mtime_ns(&meta),
            ctime_ns,
            ino,
        };
        if let Some(c) = cache.entries.get(&rel)
            && c.st == st
            && st.mtime_ns < trusted_before
            && (st.ctime_ns == 0 || st.ctime_ns < trusted_before)
            && is_oid(&c.oid)
        {
            let oid = c.oid.clone();
            plan.known.insert(rel, (st, oid));
            continue;
        }
        plan.hash
            .push((rel, abs.to_string_lossy().into_owned(), st));
    }
    Ok(plan)
}

/// Режим обычного файла: Unix — бит исполнения владельца (`S_IXUSR`, как у git, M6);
/// прочие ОС — обычный файл (без индекса пользователя режим неизвестен).
fn file_mode(meta: &std::fs::Metadata) -> &'static str {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o100 != 0 {
            return MODE_EXEC;
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    MODE_FILE
}

// ---- разбор вывода ----

/// Запись `ls-tree -r -z -l`.
struct TreeEntry {
    mode: String,
    oid: String,
    size: u64,
    rel: String,
}

fn parse_tree(out: &[u8]) -> Result<Vec<TreeEntry>, RestoreError> {
    let mut v = Vec::new();
    for rec in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let rec = std::str::from_utf8(rec)
            .map_err(|_| RestoreError::Git("ls-tree: путь не UTF-8".into()))?;
        let (meta, path) = rec
            .split_once('\t')
            .ok_or_else(|| RestoreError::Git("ls-tree: неожиданный вывод".into()))?;
        let mut it = meta.split_whitespace();
        let (Some(mode), Some(_kind), Some(oid), Some(size)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            return Err(RestoreError::Git("ls-tree: неожиданный вывод".into()));
        };
        v.push(TreeEntry {
            mode: mode.to_owned(),
            oid: oid.to_owned(),
            size: size.parse().unwrap_or(0),
            rel: path.to_owned(),
        });
    }
    Ok(v)
}

/// Разбор вывода `cat-file --batch`: содержимое по порядку запросов (`None` —
/// `missing`).
fn parse_batch(out: &[u8]) -> Result<Vec<Option<Vec<u8>>>, String> {
    let mut res = Vec::new();
    let mut pos = 0;
    while pos < out.len() {
        let nl = out[pos..]
            .iter()
            .position(|b| *b == b'\n')
            .ok_or("cat-file: обрыв заголовка")?;
        let header = String::from_utf8_lossy(&out[pos..pos + nl]).into_owned();
        pos += nl + 1;
        let parts: Vec<&str> = header.split(' ').collect();
        if parts.len() == 2 && parts[1] == "missing" {
            res.push(None);
            continue;
        }
        let size: usize = parts
            .get(2)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("cat-file: заголовок {header:?}"))?;
        let end = pos
            .checked_add(size)
            .filter(|e| out.get(*e) == Some(&b'\n'))
            .ok_or("cat-file: обрыв содержимого")?;
        res.push(Some(out[pos..end].to_vec()));
        pos = end + 1;
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_parsing() {
        let out = b"aa blob 3\nx\ny\nbb missing\ncc blob 0\n\n";
        let v = parse_batch(out).unwrap();
        assert_eq!(v, vec![Some(b"x\ny".to_vec()), None, Some(Vec::new())]);
        assert!(parse_batch(b"aa blob 5\nxy\n").is_err());
    }

    #[test]
    fn message_trailers() {
        let body = b"tree x\nauthor a\n\nzero-agent checkpoint r/1-1\n\nzero-agent-project: abc\nzero-agent-skipped: big.bin\nzero-agent-skipped-secret: .env\n";
        let m = parse_message(body).unwrap();
        assert_eq!(m.project.as_deref(), Some("abc"));
        assert!(m.skipped.contains("big.bin"));
        assert!(m.secret.contains(".env") && !m.skipped.contains(".env"));
    }
}
