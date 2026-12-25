//! Карта, сверка ссылок и отчёты только с согласия пользователя. Модель не
//! выбирает программу, аргументы, каталог, сервер или учетные данные.
use super::{JournalAccess, ProjectAccess, checked_binding_with_reader, project_access, setup};
use crate::{
    home,
    run::{RunError, canonical_project},
};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_memory::{SolutionState, TokenState};
use za_protocol::audit_action;
use za_store::{AuditNew, ProjectStore};

pub mod publish;

const ROOT: &str = "для синхронизации нужна основная рабочая копия с каталогом .git в корне";
const ZAM: &str = "нужен установленный zam в PATH вне проекта";
const TRUST: &str = "проверьте доверие к проекту, настройки и привязку /memory status";
const REF: &str =
    "нужен относительный путь к обычному файлу проекта вне служебных папок и без ссылок";

#[derive(Clone, Copy)]
enum Job<'a> {
    Sync,
    Check,
    Verify(&'a str),
}

impl Job<'_> {
    fn args(self, solution: &str) -> Vec<OsString> {
        let sub = match self {
            Self::Sync => return ["code", "sync", "--json"].map(OsString::from).to_vec(),
            Self::Check => "check",
            Self::Verify(_) => "verify",
        };
        let mut args = ["refs", sub, "--json", "--solution", solution]
            .map(OsString::from)
            .to_vec();
        if let Self::Verify(file) = self {
            args.extend(["--".into(), file.into()]);
        }
        args
    }
}

pub(super) fn plain(p: &Path, dir: bool) -> bool {
    let Ok(meta) = fs::symlink_metadata(p) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if dir { meta.is_dir() } else { meta.is_file() }
}

pub(crate) fn root_check(project: &Path) -> Result<(), RunError> {
    let git = project.join(".git");
    if !plain(&git, true) || git.join("commondir").try_exists()? || !plain(&git.join("HEAD"), false)
    {
        return Err(RunError::Recall(ROOT));
    }
    if !plain(&project.join(".zeroaimemory"), true)
        || !plain(&project.join(super::SOLUTION_FILE), false)
    {
        return Err(RunError::Recall(TRUST));
    }
    for file in [
        "config.toml",
        "cache",
        "cache/code-state.json",
        "cache/code-sync.json",
        "cache/code-parsing.json",
        "cache/code-sync.lock",
    ] {
        let p = project.join(".zeroaimemory").join(file);
        match fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Ok(_) if plain(&p, file == "cache") => (),
            _ => return Err(RunError::Recall(TRUST)),
        }
    }
    Ok(())
}

// Отбрасываем пустые, относительные и проектные элементы PATH, включая
// символьные ссылки на проект. Внутреннему git передаём тот же список.
fn command_path(
    project: &Path,
    path: OsString,
    git: bool,
) -> Result<(PathBuf, OsString), RunError> {
    outside_program(project, path, "zam", git, ZAM)
}

pub(super) fn outside_program(
    project: &Path,
    path: OsString,
    program: &str,
    git: bool,
    missing: &'static str,
) -> Result<(PathBuf, OsString), RunError> {
    let base = project.canonicalize()?;
    let outside = |p: &Path| {
        let Ok(real) = p.canonicalize() else {
            return false;
        };
        !real.ancestors().any(|a| {
            a == base || (cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(base.as_os_str()))
        })
    };
    let dirs: Vec<_> = env::split_paths(&path)
        .filter(|p| p.is_absolute() && outside(p) && p.is_dir())
        .collect();
    let find = |name: &str| {
        dirs.iter()
            .map(|dir| dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
            .find(|f| f.is_file())
    };
    let exe = find(program)
        .filter(|p| outside(p))
        .ok_or(RunError::Recall(missing))?;
    if git && find("git").filter(|p| outside(p)).is_none() {
        return Err(RunError::Recall("нужен git в PATH вне проекта"));
    }
    let path = env::join_paths(&dirs).map_err(|_| RunError::Recall(missing))?;
    Ok((exe.canonicalize()?, path))
}

pub(super) async fn writable(
    home: &Path,
    project: &Path,
) -> Result<(za_memory::RunBinding, crate::trust::TrustSet), RunError> {
    writable_with_reader(home, project, None).await
}

pub(super) async fn writable_with_reader(
    home: &Path,
    project: &Path,
    reader: Option<&ProjectStore>,
) -> Result<(za_memory::RunBinding, crate::trust::TrustSet), RunError> {
    let (b, set) =
        checked_binding_with_reader(home, project, JournalAccess::ReadOnly, None, reader).await?;
    let set = set.ok_or(RunError::Recall(TRUST))?;
    if !b.trusted
        || !b.binding.writable
        || !matches!(project_access(project, &set)?, ProjectAccess::Enabled)
    {
        return Err(RunError::Recall(TRUST));
    }
    Ok((b.binding, set))
}

async fn solution(home: &Path, project: &Path) -> Result<String, RunError> {
    let (b, set) = writable(home, project).await?;
    let binding = super::read_trusted(project, &set, super::SOLUTION_FILE)?
        .and_then(|s| toml::from_str::<toml::Table>(&s).ok())
        .ok_or(RunError::Recall(TRUST))?;
    if binding
        .get("name")
        .and_then(toml::Value::as_str)
        .is_none_or(|v| v.trim().is_empty())
    {
        return Err(RunError::Recall(
            "для zam добавьте поле name с именем решения в .zeroaimemory/solution.toml и повторно подтвердите доверие",
        ));
    }
    b.solution.ok_or(RunError::Recall(TRUST))
}

pub async fn sync_code(home: &Path, project: &Path) -> Result<String, RunError> {
    run_job(home, project, Job::Sync).await
}

pub async fn check_refs(home: &Path, project: &Path) -> Result<String, RunError> {
    run_job(home, project, Job::Check).await
}

pub async fn verify_refs(home: &Path, project: &Path, file: &str) -> Result<String, RunError> {
    let file = file.replace('\\', "/");
    run_job(home, project, Job::Verify(&file)).await
}

// Отсутствующий файл нужен check для сообщения об удалении. Verify требует
// существующий читаемый файл. В обоих случаях не идём по ссылкам и junction.
fn validate_file(
    roots: &za_core::paths::Roots,
    file: &str,
    required: bool,
) -> Result<Option<fs::File>, RunError> {
    use za_core::{Access, paths};
    let bad = || RunError::Recall(REF);
    if file.trim() != file
        || file.chars().any(za_core::text::hidden_char)
        || file.contains(['\\', ':'])
        || file.split('/').any(|p| {
            matches!(p, "" | "." | "..")
                || [".git", ".zero-agent", ".zeroaimemory"]
                    .iter()
                    .any(|d| p.eq_ignore_ascii_case(d))
        })
    {
        return Err(bad());
    }
    let lex = paths::classify(&roots.project, file).map_err(|_| bad())?;
    let mut path = roots.project.clone();
    let mut parts = file.split('/').peekable();
    while let Some(p) = parts.next() {
        path.push(p);
        match fs::symlink_metadata(&path) {
            Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => break,
            Ok(_) if plain(&path, parts.peek().is_some()) => (),
            _ => return Err(bad()),
        }
    }
    let r = paths::resolve(roots, &lex, Access::Write).map_err(|_| bad())?;
    if !r.inside || r.protected {
        return Err(bad());
    }
    required
        .then(|| paths::open_checked(&r, false).map_err(|_| bad()))
        .transpose()
}

pub(super) async fn checked_client(
    home: &Path,
    id: &str,
) -> Result<za_memory::ZamClient, RunError> {
    let client = setup::client(home)?;
    if !client.has_token() {
        return Err(super::connection_error("не задан ZA_MEMORY_TOKEN агента"));
    }
    let s = za_memory::status(&client, Some(id)).await;
    if !matches!(s.token, TokenState::Accepted)
        || !matches!(s.solution, SolutionState::Bound {access, ..} if access=="rw")
    {
        return Err(RunError::Recall("не подтверждено право записи в решение"));
    }
    Ok(client)
}

async fn run_job(home: &Path, project: &Path, job: Job<'_>) -> Result<String, RunError> {
    let project = canonical_project(project)?;
    let id = solution(home, &project).await?;
    root_check(&project)?;
    let client = checked_client(home, &id).await?;
    if !matches!(job, Job::Sync) {
        let roots = home::with_user_home(za_core::paths::Roots::canonical(&project, home)?)
            .map_err(|e| e.source)?;
        if let Job::Verify(file) = job {
            validate_file(&roots, file, true)?;
        } else {
            // Источник путей — сервер. До вызова клиента проверяем также
            // промежуточные каталоги каждого пути из индекса.
            let ctx = za_memory::Ctx {
                solution: Some(&id),
                ..Default::default()
            };
            let index = client
                .get_json(
                    &format!("/api/v1/file-refs?solution={id}"),
                    &ctx,
                    Duration::from_secs(10),
                )
                .await
                .map_err(|_| RunError::Recall("не удалось получить ссылки решения"))?;
            for row in index["refs"]
                .as_array()
                .ok_or(RunError::Recall("неизвестный ответ file-refs"))?
            {
                validate_file(
                    &roots,
                    row["path"].as_str().ok_or(RunError::Recall(REF))?,
                    false,
                )?;
            }
        }
    }
    if solution(home, &project).await? != id {
        return Err(RunError::Recall(TRUST));
    }
    launch(&project, &client, paths(&project)?, job, &id).await
}

fn paths(project: &Path) -> Result<(PathBuf, OsString), RunError> {
    command_path(project, env::var_os("PATH").unwrap_or_default(), true)
}

async fn run_zam(
    project: &Path,
    client: &za_memory::ZamClient,
    (exe, path): (PathBuf, OsString),
    args: Vec<OsString>,
    tmp: PathBuf,
) -> Result<za_jail::Output, RunError> {
    let token = crate::ui::dialog::sync_token(client.base())
        .unwrap_or_else(|| env::var(za_memory::config::TOKEN_ENV).ok())
        .filter(|_| client.has_token())
        .ok_or_else(|| super::connection_error("не задан ZA_MEMORY_TOKEN агента"))?;
    let profile = home::user_home()
        .filter(|p| p.is_absolute())
        .ok_or(RunError::Recall("нет домашнего каталога для настроек zam"))?;
    let mut spec = CommandSpec::new(exe, project, Duration::from_secs(300));
    spec.env_mode = EnvMode::Clear;
    spec.capture_limit = 1024 * 1024;
    spec.tmp_dir = Some(tmp);
    spec.args = args;
    spec.env_set = vec![
        ("PATH".into(), path),
        (home::user_home_var().into(), profile.into_os_string()),
        ("ZAM_AGENT".into(), "1".into()),
        ("ZAM_URL".into(), client.base().into()),
        ("ZAM_TOKEN".into(), token.trim().into()),
        (
            "ZAM_CEILING_DIRECTORIES".into(),
            project.parent().ok_or(RunError::Recall(ROOT))?.into(),
        ),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
    ];
    let out = DirectRunner
        .run(spec)
        .await
        .map_err(|_| RunError::Recall("не удалось запустить zam"))?;
    if out.exit == Exit::Timeout {
        return Err(RunError::Recall(
            "время ожидания zam истекло, проверьте состояние памяти",
        ));
    }
    Ok(out)
}

async fn launch(
    project: &Path,
    client: &za_memory::ZamClient,
    paths: (PathBuf, OsString),
    job: Job<'_>,
    solution: &str,
) -> Result<String, RunError> {
    root_check(project)?;
    let tmp = za_core::paths::work_dir(project, "tmp/code-sync")?;
    let out = run_zam(project, client, paths, job.args(solution), tmp).await?;
    if !matches!(job, Job::Sync) {
        if out.exit != Exit::Code(0) || out.stdout_truncated {
            return Err(RunError::Recall(
                "zam refs не подтвердил операцию, проверьте состояние ссылок",
            ));
        }
        return ref_report(job, &out.stdout);
    }
    if out.exit != Exit::Code(0) || out.stdout_truncated {
        return Err(RunError::Recall(
            "zam code sync не подтвердил обновление карты, проверьте настройки [code] и сервер",
        ));
    }
    if out.stdout.trim().is_empty() {
        return Err(RunError::Recall(
            "синхронизация пропущена, проверьте code.enabled и другие запуски zam",
        ));
    }
    report(&out.stdout)
}

// Не сохраняем адрес сервера и PATH в журнале. Изменение доверия,
// привязки, сервера или пути к программе отменяет согласие.
async fn target(
    store: &ProjectStore,
    project: &Path,
    client: &za_memory::ZamClient,
    exe: &Path,
) -> Result<String, RunError> {
    let grant = store
        .last_audit("trust.")
        .await?
        .filter(|g| g.action == audit_action::TRUST_GRANTED)
        .ok_or(RunError::Recall(TRUST))?;
    let row = serde_json::json!([grant.hash, project, client.base(), client.machine(), exe]);
    Ok(blake3::hash(row.to_string().as_bytes())
        .to_hex()
        .to_string())
}

pub(crate) async fn set_auto(home: &Path, project: &Path, enable: bool) -> Result<(), RunError> {
    let project = canonical_project(project)?;
    if enable {
        solution(home, &project).await?;
        root_check(&project)?;
    }
    let store = crate::run::open_existing(home, &project).await?;
    let value = if enable {
        let client = setup::client(home)?;
        if !client.has_token() || !super::trust_check(&store, &project).await?.trusted {
            return Err(RunError::Recall(TRUST));
        }
        target(&store, &project, &client, &paths(&project)?.0).await?
    } else {
        String::new()
    };
    store
        .append_audit(AuditNew {
            actor: "user".into(),
            action: audit_action::CODE_SYNC.into(),
            target: value,
            payload: serde_json::json!({"enabled":enable}),
        })
        .await?;
    Ok(())
}

pub(super) async fn allowed(
    store: &ProjectStore,
    project: &Path,
    client: &za_memory::ZamClient,
) -> Result<Option<(PathBuf, OsString)>, RunError> {
    let Some(row) = store.last_audit(audit_action::CODE_SYNC).await? else {
        return Ok(None);
    };
    if row.action != audit_action::CODE_SYNC
        || row.actor != "user"
        || row.payload["enabled"] != true
    {
        return Ok(None);
    }
    let paths = paths(project)?;
    if row.target != target(store, project, client, &paths.0).await?
        || !super::trust_check(store, project).await?.trusted
    {
        return Ok(None);
    }
    Ok(Some(paths))
}

// Ограничение для чтения служебного кэша. При ошибке остаются обычные
// подсказки памяти. Сервер и решение из кэша сверяются с привязкой запуска.
async fn cache(project: &Path, key: &str, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let path = project.join(".zeroaimemory/cache").join(key);
    tokio::task::spawn_blocking(move || {
        if !plain(&path, false) || fs::metadata(&path).ok()?.len() > max {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take(max + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() <= max as usize).then_some(bytes)
    })
    .await
    .ok()?
}

async fn code_hints(project: &Path, port: &za_memory::ZamMemory) {
    if let Some(bytes) = cache(project, "code-state.json", 16 << 20).await {
        port.enable_code_hints(&bytes);
    }
}

async fn recent(project: &Path, server: &str, id: &str) -> bool {
    if let Some(bytes) = cache(project, "code-sync.json", 16 << 10).await
        && let Ok(mark) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && mark["server"] == server
        && mark["solution"] == id
    {
        return fs::metadata(project.join(".zeroaimemory/cache/code-sync.json"))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(1800));
    }
    false
}

/// Для назначения исполнителей используем только готовый кэш с действующим
/// согласием. Обход или загрузка файлов не запускаются.
pub(crate) async fn load_for_work(
    store: &ProjectStore,
    project: &Path,
    port: &za_memory::ZamMemory,
) {
    let link = port.link();
    let client = link.client();
    if let (Some((_, true)), Some(id)) = (port.access(), port.solution_guid())
        && matches!(allowed(store, project, client).await, Ok(Some(_)))
        && root_check(project).is_ok()
        && recent(project, client.base(), id).await
    {
        code_hints(project, port).await;
    }
}

pub(crate) async fn background(store: &ProjectStore, project: &Path, port: &za_memory::ZamMemory) {
    let (Some((_, true)), Some(id)) = (port.access(), port.solution_guid()) else {
        return;
    };
    let link = port.link();
    let client = link.client();
    let result: Result<_, RunError> = async {
        let Some(paths) = allowed(store, project, client).await? else {
            return Ok(None);
        };
        if !port.automatic_code_map().await {
            return Ok(None);
        }
        root_check(project)?;
        // Ручное обновление всегда доступно сразу. Для автоматического
        // используем метку последнего успешного запуска штатного клиента.
        if recent(project, client.base(), id).await {
            code_hints(project, port).await;
            return Ok(None);
        }
        let result = launch(project, client, paths, Job::Sync, id).await?;
        code_hints(project, port).await;
        Ok(Some(result))
    }
    .await;
    match result {
        Ok(Some(summary)) => eprintln!("{summary}"),
        Ok(None) => (),
        Err(e) => eprintln!("Обновление карты пропущено. {e}"),
    }
}

// Не выводим сырые потоки CLI, имена файлов или сигнатуры.
fn ref_report(job: Job<'_>, text: &str) -> Result<String, RunError> {
    let bad = || RunError::Recall("неизвестный ответ zam refs, проверьте состояние ссылок");
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| bad())?;
    let n = |k: &str| v[k].as_u64().ok_or_else(bad);
    match job {
        Job::Verify(_) => Ok(format!("Подтверждено ссылок · {}", n("verified")?)),
        Job::Check => Ok(format!(
            "Ссылки · проверено файлов {} · изменилось {} · помечено устаревшими {}",
            n("checked")?,
            n("changed")?,
            n("stale")?
        )),
        Job::Sync => Err(bad()),
    }
}

fn report(text: &str) -> Result<String, RunError> {
    let bad = || RunError::Recall("неизвестный ответ zam code sync, проверьте состояние карты");
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| bad())?;
    let n = |k: &str| v[k].as_u64().ok_or_else(bad);
    let warnings = v["warnings"].as_array().map(Vec::len).ok_or_else(bad)?;
    let skipped = v["skipped"]
        .as_object()
        .ok_or_else(bad)?
        .values()
        .try_fold(0u64, |sum, n| sum.checked_add(n.as_u64()?))
        .ok_or_else(bad)?;
    Ok(format!(
        "Карта кода · файлов {} · загружено {} · удалено {} · пропуски разбора {} · устаревшие ссылки {} · предупреждения {}",
        n("files")?,
        n("uploaded")?,
        n("removed")?,
        skipped,
        n("stale_refs")?,
        warnings
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_do_not_accept_escapes_or_internal_paths() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let roots = za_core::paths::Roots::boundary(project).unwrap();
        for path in [
            "",
            ".",
            "../Cargo.toml",
            "src/../Cargo.toml",
            ".git/config",
            "/etc/x",
            "d:/tmp",
            r"\\server\file",
            ".zero-agent/work/a",
            ".zeroaimemory/config.toml",
            "src//main.rs",
            "src",
            "src/\u{202e}main.rs",
        ] {
            assert!(validate_file(&roots, path, false).is_err(), "{path:?}");
        }
        assert!(validate_file(&roots, "src/main.rs", true).is_ok());
        assert!(validate_file(&roots, "src/non-existent-check.py", false).is_ok());
        assert!(validate_file(&roots, "src/non-existent-check.py", true).is_err());
    }

    #[test]
    fn references_quote_paths_and_ignore_free_form_output() {
        assert_eq!(
            Job::Verify("--url a b").args("id"),
            [
                "refs",
                "verify",
                "--json",
                "--solution",
                "id",
                "--",
                "--url a b"
            ]
            .map(OsString::from)
        );
        let s = ref_report(
            Job::Check,
            r#"{"checked":3,"changed":2,"stale":1,"paths":["secret"]}"#,
        )
        .unwrap();
        assert!(!s.contains("secret") && s.ends_with("устаревшими 1"));
        assert!(ref_report(Job::Verify("a"), r#"{"verified":-1}"#).is_err());
        assert!(ref_report(Job::Check, "{}").is_err());
    }

    #[test]
    fn only_counts_are_shown() {
        let s=report(r#"{"files":2,"uploaded":1,"removed":0,"stale_refs":0,"skipped":{"unknown":1},"warnings":["private"]}"#).unwrap();
        assert!(s.contains("пропуски разбора 1") && s.ends_with("предупреждения 1"));
        assert!(!s.contains("private"));
        assert!(report("{}").is_err());
    }
}
