//! Чекпоинты рабочей копии (R1-C1 D89, TOOL-009; Ruling 7.15 «безопасный запуск git»):
//! plumbing без хуков, fsmonitor и фильтров, состояние репозитория пользователя не
//! меняется, восстановление байт в байт, повтор по ключу эффекта, слияние и подмодуль,
//! копия файлов без git и в недоверенном проекте, пропуски `git_not_found` и `slow`,
//! восстановление не идёт по ссылке, подменившей файл или каталог.
//!
//! Репозитории тестов — `<ZeroAgent>/.tmp/r1c1-git/checkpoint/<name>-<pid>-<n>/p` со своим
//! `git init` и `GIT_CEILING_DIRECTORIES=<ZeroAgent>/.tmp` (Global Constraints): git теста
//! не видит репозиторий ZeroAgent. `ZA_HOME` теста — соседний каталог `h`. Окружение
//! передаётся инъекцией (`with_base_env`, `Command::env`), не через `set_var`.

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use za_core::paths::Roots;
use za_core::{BoxFuture, Checkpoint, CheckpointRequest, Checkpointer, ToolKind};
use za_jail::{CommandSpec, DirectRunner, Output, Runner, RunnerError};
use za_protocol::{EffectKey, RunId, checkpoint_kind, checkpoint_reason};
use za_tools::{
    AgentHome, CHECKPOINT_MAX_FILE, CHECKPOINT_REF_PREFIX, CHECKPOINT_TIMEOUT, GitCheckpointer,
    RestoreError, SECRET_SCAN_MAX, SecretFilter, backup_before_restore, restore, secret_name,
};

#[path = "../../../test-support/unique_dir.rs"]
mod shared_dir;

// ---- помощники ----

/// Множитель тайм-аутов `ZA_TEST_TIME_SCALE` (целое 1–6).
fn scale() -> u32 {
    std::env::var("ZA_TEST_TIME_SCALE")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(1, |n| n.clamp(1, 6))
}

/// Ждёт `f` не дольше `base` × [`scale`]; иначе — паника.
async fn within<T>(base: Duration, what: &str, f: impl Future<Output = T>) -> T {
    let limit = base * scale();
    tokio::time::timeout(limit, f)
        .await
        .unwrap_or_else(|_| panic!("не дождались за {limit:?}: {what}"))
}

/// Корень репозитория ZeroAgent.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Потолок поиска репозитория для git тестов и чекпоинтера.
fn ceiling() -> OsString {
    repo_root().join(".tmp").into_os_string()
}

/// Каталог случая: `p` — проект, `h` — `ZA_HOME`; оба созданы.
struct Case {
    base: PathBuf,
    project: PathBuf,
    home: AgentHome,
}

fn case(name: &str) -> Case {
    let base = shared_dir::unique_dir_in(&repo_root().join(".tmp/r1c1-git/checkpoint"), name);
    let project = base.join("p");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(base.join("h")).unwrap();
    Case {
        home: AgentHome {
            za_home: base.join("h"),
            project_id: "0123456789abcdef".into(),
        },
        project,
        base,
    }
}

impl Case {
    /// Канонический корень проекта (как его подаёт пакет вызовов).
    fn root(&self) -> PathBuf {
        Roots::canonical(&self.project, &self.home.za_home)
            .unwrap()
            .project
    }

    fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let p = self.project.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.project.join(rel)).unwrap()
    }

    /// Корни run теста без домашнего каталога (граница проекта): защищён только `ZA_HOME`
    /// хранилища — как в run без домашнего каталога или до R1-M.
    fn run_roots(&self) -> Arc<Roots> {
        Arc::new(Roots::boundary(&self.project).unwrap())
    }

    /// Чекпоинтер на настоящем git с потолком поиска репозитория, корни run —
    /// [`Case::run_roots`].
    fn ck(&self) -> GitCheckpointer {
        self.ck_with(self.run_roots())
    }

    /// [`Case::ck`] с домашним каталогом пользователя `user` в корнях run (R1-M D157):
    /// `<user>/.zeroaimemory/` — защищённое место.
    fn ck_home(&self, user: &Path) -> GitCheckpointer {
        let roots = Roots::boundary(&self.project)
            .unwrap()
            .with_home(user)
            .unwrap();
        self.ck_with(Arc::new(roots))
    }

    /// Предел чекпоинта — 120 с × `ZA_TEST_TIME_SCALE`: 20 тестов параллельно запускают
    /// git на Windows, а `CHECKPOINT_TIMEOUT` (20 с) проверяет отдельный тест на заглушке.
    fn ck_with(&self, roots: Arc<Roots>) -> GitCheckpointer {
        GitCheckpointer::new(Arc::new(DirectRunner), self.home.clone(), roots)
            .with_base_env(vec![("GIT_CEILING_DIRECTORIES".into(), ceiling())])
            .with_create_timeout_for_tests(Duration::from_secs(120) * scale())
    }

    fn req(&self, kind: ToolKind, trusted: bool, run: RunId, step: u64) -> CheckpointRequest {
        CheckpointRequest {
            project_dir: self.root(),
            run,
            effect_key: EffectKey::derive(run, step, 1),
            kind,
            paths: Vec::new(),
            trusted,
        }
    }

    /// Запрос `Edit` с затронутыми файлами `rels` (канонические пути, как у пакета).
    fn req_edit(&self, rels: &[&str], trusted: bool, run: RunId) -> CheckpointRequest {
        let mut r = self.req(ToolKind::Edit, trusted, run, 1);
        r.paths = rels.iter().map(|rel| self.root().join(rel)).collect();
        r
    }

    /// git теста: явная идентичность, без autocrlf и подписи, без необязательных
    /// блокировок (`status` не переписывает индекс), с потолком поиска.
    fn git_out(&self, args: &[&str]) -> std::process::Output {
        let mut full = vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "protocol.file.allow=always",
        ];
        full.extend_from_slice(args);
        std::process::Command::new("git")
            .args(&full)
            .current_dir(&self.project)
            .env("GIT_CEILING_DIRECTORIES", ceiling())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .expect("git не запустился: нужен git в PATH")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Свой репозиторий агента `ZA_HOME/projects/<id>/checkpoints/repo.git`.
    fn own_repo(&self) -> PathBuf {
        self.home
            .za_home
            .join("projects")
            .join(&self.home.project_id)
            .join("checkpoints/repo.git")
    }

    /// git над своим репозиторием агента (там лежат чекпоинты).
    fn ours(&self, args: &[&str]) -> String {
        let mut full = vec![
            "--git-dir".to_owned(),
            self.own_repo().display().to_string(),
        ];
        full.extend(args.iter().map(|a| (*a).to_owned()));
        let out = std::process::Command::new("git")
            .args(&full)
            .current_dir(&self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git не запустился: нужен git в PATH");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn init(&self) {
        self.git(&["-c", "init.defaultBranch=main", "init", "-q"]);
        assert!(self.project.join(".git").is_dir());
    }

    fn index_bytes(&self) -> Vec<u8> {
        std::fs::read(self.project.join(".git/index")).unwrap_or_default()
    }

    /// Состояние пользователя: HEAD, индекс, stash, рабочее дерево, байты индекса.
    fn user_state(&self) -> (String, String, String, String, Vec<u8>) {
        (
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["diff", "--cached"]),
            self.git(&["stash", "list"]),
            self.git(&["status", "--porcelain"]),
            self.index_bytes(),
        )
    }
}

async fn create(ck: &GitCheckpointer, req: CheckpointRequest) -> Checkpoint {
    within(Duration::from_secs(180), "чекпоинт", ck.create(req)).await
}

/// Заглушка `Runner`: считает вызовы; `hang` — не отвечает никогда.
struct StubRunner {
    calls: AtomicUsize,
    hang: bool,
}

impl StubRunner {
    fn new(hang: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            hang,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Runner for StubRunner {
    fn run(&self, spec: CommandSpec) -> BoxFuture<'static, Result<Output, RunnerError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let hang = self.hang;
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            Err(RunnerError::Spawn {
                program: spec.program.display().to_string(),
                source: std::io::Error::other("stub"),
            })
        })
    }
}

/// Ссылка на каталог: junction на Windows (`mklink /J` прав не требует), символическая
/// ссылка на Unix. Не создалась — `None` и пропуск с сообщением.
fn dir_link(link: &Path, target: &Path) -> Option<()> {
    #[cfg(windows)]
    {
        let native = |p: &Path| p.components().collect::<PathBuf>();
        let out = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(native(link))
            .arg(native(target))
            .output()
            .expect("cmd не запустился");
        if !out.status.success() {
            if std::env::var("ZA_REQUIRE_LINK_TESTS").as_deref() == Ok("1") {
                panic!(
                    "ZA_REQUIRE_LINK_TESTS=1, а junction не создан: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            eprintln!(
                "ПРОПУСК: junction не создан: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            return None;
        }
        Some(())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
        Some(())
    }
}

// ---- git: состояние пользователя ----

#[tokio::test]
async fn git_checkpoint_leaves_user_state_untouched() {
    let c = case("untouched");
    c.init();
    c.write(".gitignore", "target/\n");
    c.write("a.txt", "one\n");
    c.write("b.txt", "bee\n");
    c.git(&["add", "-A"]);
    c.git(&["commit", "-q", "-m", "init"]);
    // stash, затем staged, unstaged, неотслеживаемый и игнорируемый файлы.
    c.write("a.txt", "stashed\n");
    c.git(&["stash", "-q"]);
    c.write("a.txt", "staged\n");
    c.git(&["add", "a.txt"]);
    c.write("b.txt", "unstaged\n");
    c.write("new.txt", "untracked\n");
    c.write("target/big.bin", "ignored\n");
    let before = c.user_state();

    let ck = c.ck();
    let run = RunId::new();
    let cp = create(&ck, c.req(ToolKind::Edit, true, run, 3)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let git_ref = cp.git_ref.clone().unwrap();
    assert!(
        git_ref.starts_with("refs/zero-agent/checkpoints/"),
        "{git_ref}"
    );
    assert!(git_ref.starts_with(CHECKPOINT_REF_PREFIX));
    assert!(!cp.id.contains(':'), "{}", cp.id);
    assert_eq!(cp.id, format!("{run}/3-1"));
    assert_eq!(git_ref, format!("{CHECKPOINT_REF_PREFIX}/{run}/3-1"));
    assert_eq!(before, c.user_state(), "состояние пользователя изменилось");

    let commit = cp.commit.clone().unwrap();
    let files = c.ours(&["ls-tree", "-r", "--name-only", &commit]);
    assert!(!files.contains("target/"), "{files}");
    for f in [".gitignore", "a.txt", "b.txt", "new.txt"] {
        assert!(
            files.lines().any(|l| l == f),
            "{f} нет в чекпоинте: {files}"
        );
    }
    // Содержимое — рабочее дерево, а не индекс и не HEAD.
    assert_eq!(c.ours(&["show", &format!("{commit}:a.txt")]), "staged\n");
    assert_eq!(c.ours(&["show", &format!("{commit}:b.txt")]), "unstaged\n");
    assert_eq!(
        c.ours(&["for-each-ref", "--format=%(objectname)", &git_ref])
            .trim(),
        commit
    );
    // Репозиторий пользователя не получил ни ссылки, ни объекта чекпоинта.
    assert!(c.git(&["for-each-ref", "refs/zero-agent"]).is_empty());
    assert!(!c.git_out(&["cat-file", "-e", &commit]).status.success());

    // Второй чекпоинт run: родитель — первый, состояние пользователя то же.
    c.write("b.txt", "second\n");
    let before2 = c.user_state();
    let cp2 = create(&ck, c.req(ToolKind::Exec, true, run, 4)).await;
    assert_eq!(cp2.kind, checkpoint_kind::GIT, "{cp2:?}");
    let commit2 = cp2.commit.clone().unwrap();
    assert_eq!(
        c.ours(&["rev-parse", &format!("{commit2}^")]).trim(),
        commit
    );
    assert_eq!(before2, c.user_state());
}

// ---- git: конфиг недоверенного содержимого не исполняет код ----

#[tokio::test]
async fn repo_hooks_fsmonitor_filters_not_executed() {
    let c = case("hooks");
    c.init();
    let markers = c.base.join("markers");
    std::fs::create_dir_all(&markers).unwrap();
    let scripts = c.base.join("scripts");
    std::fs::create_dir_all(scripts.join("hooks")).unwrap();
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    let script = |path: &Path, marker: &str| {
        std::fs::write(
            path,
            format!("#!/bin/sh\necho x > '{}'\n", fwd(&markers.join(marker))),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    script(&scripts.join("fsmonitor.sh"), "fsmonitor");
    for hook in ["post-index-change", "reference-transaction", "pre-auto-gc"] {
        script(&scripts.join("hooks").join(hook), hook);
    }
    c.git(&[
        "config",
        "core.fsmonitor",
        &fwd(&scripts.join("fsmonitor.sh")),
    ]);
    c.git(&["config", "core.hooksPath", &fwd(&scripts.join("hooks"))]);
    c.git(&[
        "config",
        "filter.x.clean",
        &format!("sh -c 'echo x > \"{}\"; cat'", fwd(&markers.join("clean"))),
    ]);
    c.git(&[
        "config",
        "filter.x.smudge",
        &format!("sh -c 'echo x > \"{}\"; cat'", fwd(&markers.join("smudge"))),
    ]);
    c.write(".gitattributes", "* filter=x\n");
    c.write("a.txt", "alpha\n");

    // Контроль: обычный git исполняет все три.
    c.git(&["add", "-A"]);
    let fired: Vec<String> = std::fs::read_dir(&markers)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    for m in ["fsmonitor", "post-index-change", "clean"] {
        assert!(
            fired.iter().any(|f| f == m),
            "контроль: {m} не сработал: {fired:?}"
        );
    }
    c.git(&["commit", "-q", "--no-verify", "-m", "init"]);
    for e in std::fs::read_dir(&markers).unwrap() {
        std::fs::remove_file(e.unwrap().path()).unwrap();
    }

    // Чекпоинт идёт в своём репозитории агента: конфиг проекта git не читает вовсе.
    let ck = c.ck();
    c.write("a.txt", "beta\n");
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    c.write("a.txt", "gamma\n");
    c.write("new.txt", "new\n");
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert!(!changed.changed.is_empty());
    assert_eq!(c.read("a.txt"), b"beta\n");
    let left: Vec<_> = std::fs::read_dir(&markers).unwrap().collect();
    assert!(left.is_empty(), "сработал код репозитория: {left:?}");
}

/// R1-M D157, Ruling I1 ревью задачи 1: проект — домашний каталог пользователя
/// (корни run с ним), `ZA_HOME` лежит в нём (как `%LOCALAPPDATA%\zero-agent` на Windows).
/// Чекпоинт git не берёт ни `~/.zeroaimemory/config.toml`, ни файлы `ZA_HOME` (там и сам
/// репозиторий чекпоинтов); восстановление с удалением новых файлов их не трогает.
#[tokio::test]
async fn checkpoint_skips_sealed_places() {
    let mut c = case("sealed_home");
    c.home.za_home = c.project.join("AppData/zero-agent");
    std::fs::create_dir_all(&c.home.za_home).unwrap();
    c.init();
    c.write("notes.txt", "one\n");
    c.write(".zeroaimemory/config.toml", "token = \"t\"\n");
    c.write("AppData/zero-agent/config.toml", "[llama]\n");
    c.git(&["add", "notes.txt"]);
    c.git(&["commit", "-q", "-m", "init"]);
    let ck = c.ck_home(&c.project);
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let names = c.ours(&[
        "ls-tree",
        "-r",
        "--name-only",
        cp.commit.as_deref().unwrap(),
    ]);
    assert!(names.lines().any(|l| l == "notes.txt"), "{names}");
    assert!(
        !names.contains(".zeroaimemory") && !names.contains("AppData"),
        "защищённое место в чекпоинте: {names}"
    );
    c.write("notes.txt", "two\n");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("notes.txt"), b"one\n");
    assert_eq!(c.read(".zeroaimemory/config.toml"), b"token = \"t\"\n");
    assert_eq!(c.read("AppData/zero-agent/config.toml"), b"[llama]\n");
}

/// R1-M D157, Minor 3 повторного ревью fix-1 задачи 1: проект — домашний каталог
/// пользователя, а старый чекпоинт (сделан до R1-M или в run без домашнего каталога)
/// содержит `.zeroaimemory/config.toml`. С тех пор токен сменился и изменён файл проекта.
/// Восстановление с домашним каталогом не берёт защищённое место ни в набор изменений, ни
/// в копию «до»: текущего токена нет нигде в хранилище чекпоинтов `ZA_HOME` (ни в файлах,
/// ни в объектах своего репозитория), а сам `config.toml` не переписан и не удалён. Обе
/// ветки: чекпоинт git и копия файлов.
#[tokio::test]
async fn restore_backup_skips_sealed_places() {
    for git in [true, false] {
        let c = case(if git {
            "sealed-restore-git"
        } else {
            "sealed-restore-files"
        });
        if git {
            c.init();
        }
        let old = format!(
            "token = \"{}\"\n",
            ["zam", "_", "Ol4dTk7nVa1uEq9wRt3yUi6oPa2sDf5gHj8kLz0x"].concat()
        );
        let now_body = ["Nw2eTk5nVa8uEq1wRt4yUi7o", "Pa3sDf6gHj9kLz0xC1vB"].concat();
        let now = format!("token = \"{}\"\n", ["zam", "_", &now_body].concat());
        c.write(".zeroaimemory/config.toml", &old);
        c.write("notes.txt", "one\n");
        // Старый чекпоинт: корни без домашнего каталога — защищённого места `~/.zeroaimemory/`
        // у них нет, файл токена входит в чекпоинт.
        let paths = [".zeroaimemory/config.toml", "notes.txt"];
        let cp = if git {
            create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await
        } else {
            create(&c.ck(), c.req_edit(&paths, false, RunId::new())).await
        };
        let kind = if git {
            checkpoint_kind::GIT
        } else {
            checkpoint_kind::FILES
        };
        assert_eq!(cp.kind, kind, "{cp:?}");
        if git {
            let (_, names) = commit_and_tree(&c, &cp);
            assert!(
                names.iter().any(|n| n == ".zeroaimemory/config.toml"),
                "предусловие: файл токена в дереве старого чекпоинта: {names:?}"
            );
        }
        c.write(".zeroaimemory/config.toml", &now);
        c.write("notes.txt", "two\n");

        let ck = c.ck_home(&c.project);
        let backup = within(
            Duration::from_secs(60),
            "чекпоинт перед восстановлением",
            backup_before_restore(&ck, &c.root(), &cp, false, git),
        )
        .await
        .expect("чекпоинт «до»");
        let r = within(
            Duration::from_secs(60),
            "восстановление",
            restore(&ck, &c.root(), &cp, false, git),
        )
        .await
        .expect("восстановление");
        assert_eq!(c.read("notes.txt"), b"one\n", "git={git}");
        assert_eq!(
            c.read(".zeroaimemory/config.toml"),
            now.as_bytes(),
            "git={git}: файл токена переписан"
        );
        assert_eq!(
            r.changed,
            vec![c.root().join("notes.txt")],
            "git={git}: {r:?}"
        );
        for f in files_under(&c.home.za_home) {
            assert!(
                !has(&std::fs::read(&f).unwrap(), now_body.as_bytes()),
                "git={git}: текущий токен в хранилище чекпоинтов ({backup:?}): {}",
                f.display()
            );
        }
        if git {
            let objects = c.ours(&["cat-file", "--batch-all-objects", "--batch"]);
            assert!(
                !objects.contains(&now_body),
                "текущий токен в объектах репозитория чекпоинтов"
            );
        }
    }
}

// ---- git: восстановление байт в байт ----

#[tokio::test]
async fn restore_round_trip_exact_bytes() {
    let c = case("roundtrip");
    c.init();
    let crlf: &[u8] = b"one\r\ntwo\r\n";
    let lf: &[u8] = b"one\ntwo\n";
    let bin: &[u8] = b"\x00\xff\r\n\x01";
    c.write("crlf.txt", crlf);
    c.write("lf.txt", lf);
    c.write("d/bin.dat", bin);
    // Крупный объект восстанавливается потоком в файл.
    let big: Vec<u8> = (0..(3 * 1024 * 1024u32)).map(|i| (i % 253) as u8).collect();
    c.write("big.dat", &big);
    c.git(&["add", "-A"]);
    c.git(&["commit", "-q", "-m", "init"]);
    // Фильтры перевода строк репозитория не должны ни на что влиять.
    c.git(&["config", "core.autocrlf", "true"]);
    c.write("untracked.txt", "u\r\n");

    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Edit, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");

    c.write("crlf.txt", "changed\n");
    c.write("lf.txt", "changed\r\n");
    std::fs::remove_file(c.project.join("d/bin.dat")).unwrap();
    c.write("big.dat", "small now");
    c.write("untracked.txt", "x");
    c.write("brand-new.txt", "new");
    c.write("d/also-new.txt", "new");

    // Без --delete-new новые файлы остаются.
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, false, true),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("crlf.txt"), crlf);
    assert_eq!(c.read("lf.txt"), lf);
    assert_eq!(c.read("d/bin.dat"), bin);
    assert_eq!(c.read("big.dat"), big);
    assert_eq!(c.read("untracked.txt"), b"u\r\n");
    assert!(c.project.join("brand-new.txt").exists());
    assert_eq!(changed.changed.len(), 5, "{changed:?}");

    // С --delete-new — удаляются; неизменившиеся файлы не переписываются.
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert!(!c.project.join("brand-new.txt").exists());
    assert!(!c.project.join("d/also-new.txt").exists());
    assert_eq!(changed.changed.len(), 2, "{changed:?}");
    assert_eq!(c.read("crlf.txt"), crlf);
}

// ---- повтор по ключу эффекта ----

#[tokio::test]
async fn same_effect_key_reuses_checkpoint() {
    let c = case("reuse");
    c.init();
    c.write("a.txt", "one\n");
    let ck = c.ck();
    let run = RunId::new();
    let first = create(&ck, c.req(ToolKind::Exec, true, run, 2)).await;
    assert_eq!(first.kind, checkpoint_kind::GIT, "{first:?}");
    // Повтор после сбоя: файлы уже другие, но чекпоинт тот же, ссылка не переписана.
    c.write("a.txt", "two\n");
    let again = create(
        &GitCheckpointer::new(Arc::new(DirectRunner), c.home.clone(), c.run_roots())
            .with_base_env(vec![("GIT_CEILING_DIRECTORIES".into(), ceiling())]),
        c.req(ToolKind::Exec, true, run, 2),
    )
    .await;
    assert_eq!(again, first);
    let git_ref = first.git_ref.unwrap();
    assert_eq!(
        c.ours(&["for-each-ref", "--format=%(objectname)", &git_ref])
            .trim(),
        first.commit.unwrap()
    );
    // То же для копии файлов: каталог чекпоинта уже есть.
    let files_run = RunId::new();
    let f1 = create(&ck, c.req_edit(&["a.txt"], false, files_run)).await;
    c.write("a.txt", "three\n");
    let f2 = create(&ck, c.req_edit(&["a.txt"], false, files_run)).await;
    assert_eq!(f1.kind, checkpoint_kind::FILES);
    assert_eq!(f1, f2);
    c.write("a.txt", "four\n");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &f2, false, false),
    )
    .await
    .unwrap();
    assert_eq!(c.read("a.txt"), b"two\n", "копия — первая, не перезаписана");
}

// ---- слияние и подмодуль ----

#[tokio::test]
async fn mid_merge_and_submodule() {
    let c = case("merge");
    // Репозиторий подмодуля — рядом с проектом.
    let sub = Case {
        base: c.base.clone(),
        project: c.base.join("sub"),
        home: c.home.clone(),
    };
    std::fs::create_dir_all(&sub.project).unwrap();
    sub.init();
    sub.write("s.txt", "sub\n");
    sub.git(&["add", "-A"]);
    sub.git(&["commit", "-q", "-m", "sub"]);

    c.init();
    c.write("f.txt", "base\n");
    c.git(&["add", "-A"]);
    c.git(&["commit", "-q", "-m", "base"]);
    c.git(&["submodule", "add", "-q", "../sub", "sub"]);
    c.git(&["commit", "-q", "-m", "submodule"]);
    c.git(&["checkout", "-q", "-b", "other"]);
    c.write("f.txt", "other\n");
    c.git(&["commit", "-q", "-am", "other"]);
    c.git(&["checkout", "-q", "main"]);
    c.write("f.txt", "main\n");
    c.git(&["commit", "-q", "-am", "main"]);
    let merge = c.git_out(&["merge", "other"]);
    assert!(!merge.status.success(), "ожидался конфликт слияния");
    let merge_head = std::fs::read(c.project.join(".git/MERGE_HEAD")).unwrap();
    let before = (c.git(&["status", "--porcelain"]), c.index_bytes());

    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    // Свой репозиторий агента: подмодуль — обычные файлы рабочего дерева, файл с
    // конфликтом — как в рабочем дереве.
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let commit = cp.commit.clone().unwrap();
    let names = c.ours(&["ls-tree", "-r", "--name-only", &commit]);
    assert!(names.lines().any(|l| l == "sub/s.txt"), "{names}");
    assert!(!names.lines().any(|l| l.ends_with(".git")), "{names}");
    let f = c.ours(&["show", &format!("{commit}:f.txt")]);
    assert!(f.contains("<<<<<<<"), "{f}");
    assert_eq!(
        std::fs::read(c.project.join(".git/MERGE_HEAD")).unwrap(),
        merge_head
    );
    assert_eq!(before, (c.git(&["status", "--porcelain"]), c.index_bytes()));
}

#[tokio::test]
async fn compare_reads_only_the_requested_copy_and_rechecks_secret_filters() {
    let c = case("compare");
    c.init();
    c.write("part/[a].txt", "version 1\r\n");
    c.write("part/a.txt", "other");
    c.write("big.txt", vec![b'a'; 65537]);
    let ck = c
        .ck()
        .with_secret_filter(value_filter("unrelated".to_owned()));
    let req = c.req_edit(&["part/[a].txt"], true, RunId::new());
    let cp = create(&ck, req).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    c.write("part/[a].txt", "version 2");
    let root = c.root();
    let path = "part/[a].txt";
    assert_eq!(
        ck.snapshot_text(&root, &cp.id, path, true).await.as_deref(),
        Some("version 1\r\n")
    );
    assert!(ck.snapshot_text(&root, &cp.id, path, false).await.is_none());
    for bad in [
        "part/../big.txt",
        "big.txt",
        "part/*.txt",
        ".env",
        "missing",
    ] {
        assert!(ck.snapshot_text(&root, &cp.id, bad, true).await.is_none());
    }
    let redact = c
        .ck()
        .with_secret_filter(value_filter("version 1".to_owned()));
    assert!(
        redact
            .snapshot_text(&root, &cp.id, path, true)
            .await
            .is_none()
    );
    assert_eq!(c.read(path), b"version 2");

    let req = c.req_edit(&[path], true, RunId::new());
    let id = ck
        .editor_snapshot(req, b"version 2".to_vec())
        .await
        .unwrap();
    assert_eq!(
        ck.snapshot_text(&root, &id, path, false).await.as_deref(),
        Some("version 2")
    );
    assert!(
        ck.snapshot_text(&root, &id, "part/a.txt", true)
            .await
            .is_none()
    );
    let dir = c
        .home
        .za_home
        .join("projects")
        .join(&c.home.project_id)
        .join("checkpoints")
        .join(&id);
    std::fs::hard_link(dir.join("0"), dir.join("other")).unwrap();
    assert!(ck.snapshot_text(&root, &id, path, false).await.is_none());
}

// ---- копия файлов: недоверенный проект и не git ----

#[tokio::test]
async fn manual_save_requires_one_exact_copy_and_can_restore_it_without_git() {
    let c = case("editor");
    let ck = c.ck();
    let bytes = "\u{feff}текст\r\n".as_bytes().to_vec();
    let request = |rel: &str| c.req_edit(&[rel], true, RunId::new());
    c.write("file.txt", &bytes);
    c.write("key.pem", &bytes);
    for name in ["missing.txt", "key.pem"] {
        assert!(
            ck.editor_snapshot(request(name), bytes.clone())
                .await
                .is_err()
        );
    }
    assert!(
        ck.editor_snapshot(request("file.txt"), vec![b'a'; bytes.len()])
            .await
            .is_err()
    );
    let (all, edits) = ck.list_with_editor(&c.root(), false).await.unwrap();
    assert!(all.is_empty() && edits.is_empty());
    let id = ck
        .editor_snapshot(request("file.txt"), bytes.clone())
        .await
        .unwrap();
    let (all, edits) = ck.list_with_editor(&c.root(), false).await.unwrap();
    assert_eq!((all.len(), edits.len()), (1, 1));
    assert_eq!(edits[0].id, id);
    assert_eq!(edits[0].path, "file.txt");
    assert!(edits[0].at > 0);
    assert_eq!(all[0].id, id);
    c.write("file.txt", "updated");
    restore(&ck, &c.root(), &all[0], false, false)
        .await
        .unwrap();
    assert_eq!(c.read("file.txt"), bytes);
}

#[tokio::test]
async fn untrusted_or_non_git_uses_files() {
    // Недоверенный репозиторий: git не вызывается совсем.
    let c = case("untrusted");
    c.init();
    c.write("a.txt", "before\r\n");
    let stub = StubRunner::new(false);
    let ck = GitCheckpointer::with_git(
        stub.clone(),
        c.home.clone(),
        Some("git".into()),
        c.run_roots(),
    );
    let cp = create(&ck, c.req_edit(&["a.txt", "new.txt"], false, RunId::new())).await;
    assert_eq!(cp.kind, checkpoint_kind::FILES, "{cp:?}");
    assert!(cp.git_ref.is_none() && cp.commit.is_none());
    assert!(!cp.id.contains(':'));
    assert_eq!(stub.calls(), 0, "git в недоверенном проекте не вызывается");
    // Копия лежит в ZA_HOME, а не в проекте.
    assert!(!c.project.join(".zero-agent/work/checkpoints").exists());
    let manifest = c
        .home
        .za_home
        .join("projects/0123456789abcdef/checkpoints")
        .join(&cp.id)
        .join("manifest.json");
    assert!(manifest.is_file(), "{}", manifest.display());

    // Восстановление по манифесту: прежние байты, созданный файл удаляется с delete_new.
    c.write("a.txt", "after\n");
    c.write("new.txt", "created\n");
    let backup = within(
        Duration::from_secs(60),
        "чекпоинт перед восстановлением",
        backup_before_restore(&ck, &c.root(), &cp, true, false),
    )
    .await
    .expect("чекпоинт «до»");
    assert_eq!(backup.kind, checkpoint_kind::FILES, "{backup:?}");
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, false),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("a.txt"), b"before\r\n");
    assert!(!c.project.join("new.txt").exists());
    assert_eq!(changed.changed.len(), 2, "{changed:?}");
    assert_eq!(stub.calls(), 0);
    // Чекпоинт перед восстановлением держит состояние «после».
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &backup, true, false),
    )
    .await
    .unwrap();
    assert_eq!(c.read("a.txt"), b"after\n");
    assert_eq!(c.read("new.txt"), b"created\n");

    // Не git: `Exec` — пропуск `no_git`, `Edit` — копия файлов.
    let n = case("non-git");
    n.write("a.txt", "x");
    let ck = n.ck();
    let s = create(&ck, n.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(
        (s.kind.as_str(), s.reason.as_deref()),
        (checkpoint_kind::SKIPPED, Some(checkpoint_reason::NO_GIT))
    );
    assert_eq!(s.reason.as_deref(), Some("no_git"));
    let f = create(&ck, n.req_edit(&["a.txt"], true, RunId::new())).await;
    assert_eq!(f.kind, checkpoint_kind::FILES, "{f:?}");
    // Недоверенный `Exec` — тоже `no_git`, без git.
    let stub = StubRunner::new(false);
    let ck = GitCheckpointer::with_git(
        stub.clone(),
        n.home.clone(),
        Some("git".into()),
        n.run_roots(),
    );
    let s = create(&ck, n.req(ToolKind::Exec, false, RunId::new(), 1)).await;
    assert_eq!(s.reason.as_deref(), Some(checkpoint_reason::NO_GIT));
    assert_eq!(stub.calls(), 0);
}

#[tokio::test]
async fn no_git_binary_skips() {
    let c = case("no-git-binary");
    c.init();
    c.write("a.txt", "x");
    let stub = StubRunner::new(false);
    let ck = GitCheckpointer::with_git(stub.clone(), c.home.clone(), None, c.run_roots());
    let s = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(
        (s.kind.as_str(), s.reason.as_deref()),
        ("skipped", Some("git_not_found"))
    );
    // `Edit` без git — копия файлов (D89: «не git»).
    let f = create(&ck, c.req_edit(&["a.txt"], true, RunId::new())).await;
    assert_eq!(f.kind, checkpoint_kind::FILES, "{f:?}");
    assert_eq!(stub.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn slow_git_skips_then_stays_skipped() {
    let c = case("slow");
    c.init();
    let stub = StubRunner::new(true);
    let ck = GitCheckpointer::with_git(
        stub.clone(),
        c.home.clone(),
        Some("git".into()),
        c.run_roots(),
    );
    let run = RunId::new();
    let started = tokio::time::Instant::now();
    let first = ck.create(c.req(ToolKind::Exec, true, run, 1)).await;
    assert_eq!(
        (first.kind.as_str(), first.reason.as_deref()),
        ("skipped", Some("slow"))
    );
    assert!(
        started.elapsed() >= CHECKPOINT_TIMEOUT,
        "{:?}",
        started.elapsed()
    );
    let calls = stub.calls();
    assert!(calls >= 1);
    let at = tokio::time::Instant::now();
    let second = ck.create(c.req(ToolKind::Exec, true, run, 2)).await;
    assert_eq!(second.reason.as_deref(), Some(checkpoint_reason::SLOW));
    assert_eq!(stub.calls(), calls, "второй чекпоинт run — без git");
    assert!(at.elapsed() < CHECKPOINT_TIMEOUT, "без ожидания");
    // Другой run — снова пробует git.
    let other = ck
        .create(c.req(ToolKind::Exec, true, RunId::new(), 1))
        .await;
    assert_eq!(other.reason.as_deref(), Some(checkpoint_reason::SLOW));
    assert!(stub.calls() > calls);
}

// ---- восстановление не идёт по ссылкам ----

#[tokio::test]
async fn restore_refuses_link_swapped_after_checkpoint() {
    for git in [true, false] {
        let c = case(if git { "swap-git" } else { "swap-files" });
        if git {
            c.init();
        }
        c.write("d/a.txt", "inside\n");
        let outside = c.base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("a.txt"), "outside\n").unwrap();

        let ck = c.ck();
        let cp = create(&ck, c.req_edit(&["d/a.txt"], git, RunId::new())).await;
        let want = if git {
            checkpoint_kind::GIT
        } else {
            checkpoint_kind::FILES
        };
        assert_eq!(cp.kind, want, "{cp:?}");
        // Каталог подменён ссылкой наружу с тем же именем файла.
        std::fs::remove_dir_all(c.project.join("d")).unwrap();
        if dir_link(&c.project.join("d"), &outside).is_none() {
            return;
        }
        let r = within(
            Duration::from_secs(60),
            "восстановление",
            restore(&ck, &c.root(), &cp, true, true),
        )
        .await;
        assert!(matches!(r, Err(RestoreError::Io(_))), "{r:?}");
        assert_eq!(
            std::fs::read(outside.join("a.txt")).unwrap(),
            b"outside\n",
            "запись прошла по ссылке наружу"
        );
    }
}

#[tokio::test]
async fn find_and_list_by_id() {
    let c = case("list");
    c.init();
    c.write("a.txt", "x");
    let ck = c.ck();
    let run = RunId::new();
    let g = create(&ck, c.req(ToolKind::Exec, true, run, 1)).await;
    let mut fr = c.req_edit(&["a.txt"], false, run);
    fr.effect_key = EffectKey::derive(run, 2, 1);
    let f = create(&ck, fr).await;
    assert_eq!(g.kind, checkpoint_kind::GIT);
    assert_eq!(f.kind, checkpoint_kind::FILES);
    let root = c.root();
    let all = within(Duration::from_secs(60), "список", ck.list(&root, true))
        .await
        .unwrap();
    assert!(all.contains(&g) && all.contains(&f), "{all:?}");
    let found = within(
        Duration::from_secs(60),
        "поиск",
        ck.find(&root, &g.id, true),
    )
    .await
    .unwrap();
    assert_eq!(found, g);
    for bad in ["nope", "../x/1-1", &format!("{run}/9-9"), "a:b/1-1"] {
        let r = within(Duration::from_secs(60), "поиск", ck.find(&root, bad, true)).await;
        assert!(matches!(r, Err(RestoreError::NotFound(_))), "{bad}: {r:?}");
    }
}

// ---- `.git` проекта git не читает (ревью задачи 9: C1, N1–N4) ----

/// Как испортить `.git` проекта.
enum Poison {
    /// Дописать в `.git/config`.
    Config(String),
    /// Записать `.git/objects/info/alternates`.
    Alternates(String),
    /// Заменить `.git` файлом с этим текстом.
    GitFile(String),
    /// `.git/refs/zero-agent` — ссылка на каталог вне проекта (N3).
    LinkedRefs,
    /// `.git` — ссылка на каталог вне проекта.
    LinkedDotGit,
}

/// Подготовка случая.
type Prepare = Box<dyn Fn(&Case, &str) -> Poison>;

/// Опыты обоих ревью над `.git` проекта: `include` и `includeIf`, промисор с
/// `core.sshCommand` и `ext::`, хуки, fsmonitor, фильтры, `excludesFile` в кавычках и UNC,
/// `alternates` наружу и на UNC, `gitdir:` с двумя пробелами и наружу, junction
/// `refs/zero-agent`, `.git`-ссылка, и битый конфиг. Каждый сработавший у git путь пишет
/// маркер или ломает команду. Чекпоинт идёт в своём репозитории агента: вид `git`,
/// восстановление проходит, маркеров нет, каталог вне проекта пуст.
#[tokio::test]
async fn project_git_dir_is_never_read() {
    let sh = |m: &str| format!("sh -c 'echo x > \"{m}\"; cat'");
    let cases: Vec<(&str, Prepare)> = vec![
        (
            "garbage",
            Box::new(|_, _| Poison::Config("[[[ not a config\n".into())),
        ),
        (
            "include",
            Box::new(|_, m| Poison::Config(format!("[include]\n\tpath = {m}.cfg\n"))),
        ),
        (
            "include-if",
            Box::new(|_, m| {
                Poison::Config(format!("[includeIf \"gitdir:/\"]\n\tpath = {m}.cfg\n"))
            }),
        ),
        (
            "promisor-ssh",
            Box::new(|_, m| {
                Poison::Config(format!(
                    "[core]\n\tsshCommand = \"sh -c 'echo x > {m}; exit 1' --\"\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = ssh://example.invalid/x\n\tpromisor = true\n"
                ))
            }),
        ),
        (
            "promisor-ext",
            Box::new(|_, m| {
                Poison::Config(format!(
                    "[protocol \"ext\"]\n\tallow = always\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = \"ext::sh -c echo% x% >% {m}\"\n\tpromisor = true\n"
                ))
            }),
        ),
        (
            "fsmonitor-filter",
            Box::new(move |_, m| {
                Poison::Config(format!(
                    "[core]\n\tfsmonitor = {m}.sh\n[filter \"x\"]\n\tclean = {}\n",
                    sh(m)
                ))
            }),
        ),
        (
            "excludes-quoted-unc",
            Box::new(|_, _| {
                Poison::Config("[core]\n\texcludesFile = \"/\"/localhost/C$/za-none\n".into())
            }),
        ),
        (
            "alternates-outside",
            Box::new(|c, _| Poison::Alternates(format!("{}/objects\n", outside(c)))),
        ),
        (
            "alternates-unc",
            Box::new(|_, _| Poison::Alternates("//localhost/C$/za-none/objects\n".into())),
        ),
        (
            "gitdir-two-spaces",
            Box::new(|_, _| Poison::GitFile("gitdir:  x\n".into())),
        ),
        (
            "gitdir-outside",
            Box::new(|c, _| Poison::GitFile(format!("gitdir: {}\n", outside(c)))),
        ),
        (
            "gitdir-unc",
            Box::new(|_, _| Poison::GitFile("gitdir: //localhost/C$/za-none\n".into())),
        ),
        ("refs-link", Box::new(|_, _| Poison::LinkedRefs)),
        ("dot-git-link", Box::new(|_, _| Poison::LinkedDotGit)),
    ];
    for (name, make) in cases {
        let c = case(&format!("poison-{name}"));
        c.init();
        c.write("a.txt", "one\n");
        let marker = c.base.join("marker");
        let m = marker.display().to_string().replace('\\', "/");
        // Если git прочитал бы `include`, этот файл исполнил бы fsmonitor.
        std::fs::write(
            format!("{m}.cfg"),
            format!("[core]\n\tfsmonitor = {m}.sh\n[alias]\n\tx = !true\n"),
        )
        .unwrap();
        std::fs::write(format!("{m}.sh"), format!("#!/bin/sh\necho x > '{m}'\n")).unwrap();
        match make(&c, &m) {
            Poison::Config(text) => {
                let p = c.project.join(".git/config");
                let mut cfg = std::fs::read_to_string(&p).unwrap();
                cfg.push_str(&text);
                std::fs::write(p, cfg).unwrap();
            }
            Poison::Alternates(text) => {
                let p = c.project.join(".git/objects/info");
                std::fs::create_dir_all(&p).unwrap();
                std::fs::write(p.join("alternates"), text).unwrap();
            }
            Poison::GitFile(text) => {
                std::fs::remove_dir_all(c.project.join(".git")).unwrap();
                std::fs::write(c.project.join(".git"), text).unwrap();
            }
            Poison::LinkedRefs => {
                let out = c.base.join("outside-refs");
                std::fs::create_dir_all(&out).unwrap();
                if dir_link(&c.project.join(".git/refs/zero-agent"), &out).is_none() {
                    continue;
                }
            }
            Poison::LinkedDotGit => {
                let real = c.base.join("real-git");
                std::fs::rename(c.project.join(".git"), &real).unwrap();
                if dir_link(&c.project.join(".git"), &real).is_none() {
                    continue;
                }
            }
        }
        let ck = c.ck();
        let run = RunId::new();
        let cp = create(&ck, c.req(ToolKind::Exec, true, run, 1)).await;
        assert_eq!(cp.kind, checkpoint_kind::GIT, "{name}: {cp:?}");
        c.write("a.txt", "two\n");
        let root = c.root();
        let all = within(Duration::from_secs(60), "список", ck.list(&root, true))
            .await
            .unwrap();
        assert!(all.contains(&cp), "{name}: {all:?}");
        let before = within(
            Duration::from_secs(60),
            "чекпоинт «до»",
            backup_before_restore(&ck, &root, &cp, true, true),
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(before.kind, checkpoint_kind::GIT, "{name}: {before:?}");
        within(
            Duration::from_secs(60),
            "восстановление",
            restore(&ck, &root, &cp, true, true),
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(c.read("a.txt"), b"one\n", "{name}");
        assert!(!marker.exists(), "{name}: сработал код из .git проекта");
        let outside_refs = c.base.join("outside-refs");
        if outside_refs.exists() {
            assert!(
                std::fs::read_dir(&outside_refs).unwrap().next().is_none(),
                "{name}: запись в ссылки вне проекта"
            );
        }
    }
}

/// Каталог вне проекта случая.
fn outside(c: &Case) -> String {
    let d = c.base.join("outside");
    std::fs::create_dir_all(d.join("objects")).unwrap();
    d.display().to_string().replace('\\', "/")
}

/// Битая скрытая ссылка в `.git` проекта не видна: чекпоинты живут в своём репозитории,
/// ленивая догрузка не запускается (маркер `core.sshCommand` не появляется).
#[tokio::test]
async fn lazy_fetch_never_runs() {
    let c = case("lazy");
    c.init();
    c.write("a.txt", "x");
    let marker = c.base.join("pwned");
    let fwd = marker.display().to_string().replace('\\', "/");
    let mut cfg = std::fs::read_to_string(c.project.join(".git/config")).unwrap();
    cfg = cfg.replace("repositoryformatversion = 0", "repositoryformatversion = 1");
    cfg.push_str(&format!(
        "[core]\n\tsshCommand = \"sh -c 'echo x > {fwd}; exit 1' --\"\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = ssh://example.invalid/x\n\tpromisor = true\n\tpartialclonefilter = blob:none\n"
    ));
    std::fs::write(c.project.join(".git/config"), cfg).unwrap();
    let run = "0190b6a0-0000-7000-8000-000000000001";
    let refs = c.project.join(".git/refs/zero-agent/checkpoints").join(run);
    std::fs::create_dir_all(&refs).unwrap();
    std::fs::write(refs.join("1-1"), format!("{}\n", "ab".repeat(20))).unwrap();
    let id = format!("{run}/1-1");
    let root = c.root();
    let ck = c.ck();
    let all = within(Duration::from_secs(60), "список", ck.list(&root, true))
        .await
        .unwrap();
    assert!(all.is_empty(), "{all:?}");
    let found = within(Duration::from_secs(60), "поиск", ck.find(&root, &id, true)).await;
    assert!(matches!(found, Err(RestoreError::NotFound(_))), "{found:?}");
    let cp = Checkpoint {
        id: id.clone(),
        kind: checkpoint_kind::GIT.into(),
        git_ref: Some(format!("{CHECKPOINT_REF_PREFIX}/{id}")),
        commit: Some("ab".repeat(20)),
        reason: None,
        secret_skipped: Vec::new(),
    };
    let r = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &root, &cp, true, true),
    )
    .await;
    assert!(r.is_err(), "{r:?}");
    assert!(
        !marker.exists(),
        "ленивая догрузка исполнила core.sshCommand"
    );
}

/// N5: предел считает только новые байты. Дерево больше предела уже лежит в своём
/// репозитории; следующий чекпоинт и чекпоинт «до» с малым пределом проходят.
#[tokio::test]
async fn limit_counts_only_new_bytes() {
    let c = case("new-bytes");
    c.init();
    for i in 0..4 {
        c.write(&format!("f{i}.txt"), "x".repeat(1000));
    }
    let cp = create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT);
    let small = c.ck().with_max_total_for_tests(100);
    // Всё дерево (4000 байт) больше предела, но новое — только правка одного файла.
    c.write("f0.txt", "changed");
    let next = create(&small, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(next.kind, checkpoint_kind::GIT, "{next:?}");
    let root = c.root();
    let before = within(
        Duration::from_secs(60),
        "чекпоинт «до»",
        backup_before_restore(&small, &root, &cp, false, true),
    )
    .await
    .expect("чекпоинт «до»");
    assert_eq!(before.kind, checkpoint_kind::GIT, "{before:?}");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&small, &root, &cp, false, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("f0.txt"), "x".repeat(1000).as_bytes());
    // Действительно новых байт больше предела — пропуск `too_large`.
    c.write("big.txt", "y".repeat(500));
    let s = create(&small, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(
        s.reason.as_deref(),
        Some(checkpoint_reason::TOO_LARGE),
        "{s:?}"
    );
}

/// N6: файл, который есть в дереве цели, но теперь игнорируется, попадает в чекпоинт «до»
/// (копией), и откат восстановления возвращает его.
#[tokio::test]
async fn backup_covers_files_ignored_now() {
    let c = case("ignored-now");
    c.init();
    c.write("out.log", "old log\n");
    c.write("a.txt", "a\n");
    let cp = create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT);
    c.write(".gitignore", "*.log\n");
    c.write("out.log", "new log\n");
    let ck = c.ck();
    let root = c.root();
    let before = within(
        Duration::from_secs(60),
        "чекпоинт «до»",
        backup_before_restore(&ck, &root, &cp, false, true),
    )
    .await
    .expect("чекпоинт «до»");
    assert_eq!(before.kind, checkpoint_kind::FILES, "{before:?}");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &root, &cp, false, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("out.log"), b"old log\n");
    within(
        Duration::from_secs(60),
        "откат",
        restore(&ck, &root, &before, false, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("out.log"), b"new log\n");
}

/// Недоверенный проект (I2): `list`, `find`, `restore` не вызывают git, даже если
/// чекпоинты git в репозитории есть.
#[tokio::test]
async fn untrusted_never_reads_git_checkpoints() {
    let c = case("untrusted-read");
    c.init();
    c.write("a.txt", "x");
    let g = create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(g.kind, checkpoint_kind::GIT);
    let stub = StubRunner::new(false);
    let ck = GitCheckpointer::with_git(
        stub.clone(),
        c.home.clone(),
        Some("git".into()),
        c.run_roots(),
    );
    let root = c.root();
    let all = within(Duration::from_secs(60), "список", ck.list(&root, false))
        .await
        .unwrap();
    assert!(all.is_empty(), "{all:?}");
    let r = within(
        Duration::from_secs(60),
        "поиск",
        ck.find(&root, &g.id, false),
    )
    .await;
    assert!(matches!(r, Err(RestoreError::NotFound(_))), "{r:?}");
    let r = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &root, &g, true, false),
    )
    .await;
    assert!(matches!(r, Err(RestoreError::Untrusted)), "{r:?}");
    let b = within(
        Duration::from_secs(60),
        "чекпоинт «до»",
        backup_before_restore(&ck, &root, &g, true, false),
    )
    .await;
    assert!(matches!(b, Err(RestoreError::Untrusted)), "{b:?}");
    assert_eq!(stub.calls(), 0);
}

/// A failed health probe must leave the last good checkpoint available for rollback.
#[tokio::test]
async fn failed_git_probe_preserves_checkpoint_history() {
    struct ProbeFailure(za_jail::Exit);
    impl Runner for ProbeFailure {
        fn run(&self, spec: CommandSpec) -> BoxFuture<'static, Result<Output, RunnerError>> {
            assert!(
                spec.args
                    .ends_with(&["rev-parse".into(), "--git-dir".into()])
            );
            let exit = self.0.clone();
            Box::pin(async move {
                Ok(Output {
                    exit,
                    stdout: String::new(),
                    stdout_raw: Some(Vec::new()),
                    stderr: "fatal: unable to access repository: Permission denied".into(),
                    stdout_truncated: false,
                    stderr_truncated: false,
                    background_killed: false,
                    duration: Duration::ZERO,
                })
            })
        }
    }

    let c = case("failed-probe");
    c.init();
    c.write("a.txt", "original\n");
    let cp = create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT);
    c.write("a.txt", "changed\n");
    for exit in [
        za_jail::Exit::Timeout,
        za_jail::Exit::Signal(9),
        za_jail::Exit::Code(128),
    ] {
        let failed =
            GitCheckpointer::new(Arc::new(ProbeFailure(exit)), c.home.clone(), c.run_roots());
        assert!(restore(&failed, &c.root(), &cp, true, true).await.is_err());
        assert_eq!(c.read("a.txt"), b"changed\n");
    }
    restore(&c.ck(), &c.root(), &cp, true, true).await.unwrap();
    assert_eq!(c.read("a.txt"), b"original\n");
}

/// Чекпоинт «до» (I1): git не успел — копии всех файлов, которые тронет восстановление;
/// по ней состояние возвращается целиком. Без возможности сделать «до» — отказ.
#[tokio::test]
async fn backup_falls_back_to_files_and_is_required() {
    let c = case("backup");
    c.init();
    c.write("a.txt", "one\n");
    c.write("b.txt", "bee\n");
    let cp = create(&c.ck(), c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT);
    c.write("a.txt", "two\n");
    c.write("new.txt", "new\n");
    let ck = c
        .ck()
        .with_backup_timeout_for_tests(Duration::from_nanos(1));
    let root = c.root();
    let before = within(
        Duration::from_secs(60),
        "чекпоинт «до»",
        backup_before_restore(&ck, &root, &cp, true, true),
    )
    .await
    .expect("чекпоинт «до»");
    assert_eq!(before.kind, checkpoint_kind::FILES, "{before:?}");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &root, &cp, true, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("a.txt"), b"one\n");
    assert!(!c.project.join("new.txt").exists());
    within(
        Duration::from_secs(60),
        "откат",
        restore(&ck, &root, &before, true, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("a.txt"), b"two\n");
    assert_eq!(c.read("new.txt"), b"new\n");

    // Файл сверх предела нельзя сохранить в «до»: восстановление не выполняется.
    let f = create(&c.ck(), c.req_edit(&["b.txt"], false, RunId::new())).await;
    assert_eq!(f.kind, checkpoint_kind::FILES);
    let big = std::fs::File::create(c.project.join("b.txt")).unwrap();
    big.set_len(CHECKPOINT_MAX_FILE + 1).unwrap();
    drop(big);
    let r = within(
        Duration::from_secs(60),
        "чекпоинт «до»",
        backup_before_restore(&ck, &root, &f, true, false),
    )
    .await;
    assert!(matches!(r, Err(RestoreError::NoBackup(_))), "{r:?}");
}

/// Пределы (I3): файл сверх предела не входит ни в чекпоинт git, ни в копию; такой файл
/// восстановление не трогает и не удаляет.
#[tokio::test]
async fn files_over_limit_are_skipped_and_kept() {
    let c = case("limits");
    c.init();
    c.write("a.txt", "x");
    let big_path = c.project.join("huge.bin");
    let big = std::fs::File::create(&big_path).unwrap();
    big.set_len(CHECKPOINT_MAX_FILE + 1).unwrap();
    drop(big);
    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let commit = cp.commit.clone().unwrap();
    let names = c.ours(&["ls-tree", "-r", "--name-only", &commit]);
    assert!(!names.contains("huge.bin"), "{names}");
    assert!(
        c.ours(&["cat-file", "commit", &commit])
            .contains("zero-agent-skipped: huge.bin")
    );
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .unwrap();
    assert!(big_path.exists(), "пропущенный файл удалён");

    let f = create(&ck, c.req_edit(&["huge.bin", "a.txt"], false, RunId::new())).await;
    assert_eq!(f.kind, checkpoint_kind::FILES, "{f:?}");
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &f, true, false),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::metadata(&big_path).unwrap().len(),
        CHECKPOINT_MAX_FILE + 1
    );
}

// ---- раунд 3: правимые файлы, базовый снимок, самовосстановление ----

/// N10: правимый файл попадает в снимок, даже если он игнорируется (в том числе
/// отслеживаемый); правку можно откатить. Не помещается в снимок (сверх предела) —
/// копия правимых файлов.
#[tokio::test]
async fn edited_ignored_file_is_always_restorable() {
    let c = case("edit-ignored");
    c.init();
    c.write(".gitignore", "secret.env\n");
    c.write("secret.env", "KEY=old\n");
    c.write("a.txt", "a\n");
    c.git(&["add", "-f", "secret.env", ".gitignore", "a.txt"]);
    c.git(&["commit", "-q", "-m", "init"]);
    let ck = c.ck();
    let cp = create(&ck, c.req_edit(&["secret.env"], true, RunId::new())).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let names = c.ours(&[
        "ls-tree",
        "-r",
        "--name-only",
        cp.commit.as_deref().unwrap(),
    ]);
    assert!(names.lines().any(|l| l == "secret.env"), "{names}");
    c.write("secret.env", "KEY=new\n");
    let root = c.root();
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &root, &cp, false, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("secret.env"), b"KEY=old\n");

    // Правимый файл сверх предела в снимок не входит — копия правимых файлов.
    let small = c.ck();
    let big = c.project.join("big.bin");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(CHECKPOINT_MAX_FILE + 1).unwrap();
    drop(f);
    let r = create(
        &small,
        c.req_edit(&["big.bin", "a.txt"], true, RunId::new()),
    )
    .await;
    assert_eq!(r.kind, checkpoint_kind::FILES, "{r:?}");
    let r = create(&small, c.req_edit(&["a.txt"], true, RunId::new())).await;
    assert_eq!(r.kind, checkpoint_kind::GIT, "{r:?}");
}

/// N11: проект больше предела. Пока базовый снимок наполняется, правка получает копию
/// (откатывается); через несколько чекпоинтов появляется снимок git.
#[tokio::test]
async fn base_snapshot_fills_gradually() {
    let c = case("base");
    c.init();
    for i in 0..6 {
        c.write(&format!("f{i}.txt"), format!("{i}").repeat(1000));
    }
    let ck = c.ck().with_max_total_for_tests(2500);
    let first = create(&ck, c.req_edit(&["f0.txt"], true, RunId::new())).await;
    assert_eq!(first.kind, checkpoint_kind::FILES, "{first:?}");
    let s = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(
        s.reason.as_deref(),
        Some(checkpoint_reason::BASE_PENDING),
        "{s:?}"
    );
    c.write("f0.txt", "edited");
    within(
        Duration::from_secs(60),
        "восстановление копии",
        restore(&ck, &c.root(), &first, false, true),
    )
    .await
    .unwrap();
    assert_eq!(c.read("f0.txt"), "0".repeat(1000).as_bytes());
    let mut got = None;
    for step in 2..10 {
        let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), step)).await;
        if cp.kind == checkpoint_kind::GIT {
            got = Some(cp);
            break;
        }
        assert_eq!(
            cp.reason.as_deref(),
            Some(checkpoint_reason::BASE_PENDING),
            "{cp:?}"
        );
    }
    let cp = got.expect("базовый снимок так и не собрался");
    let names = c.ours(&[
        "ls-tree",
        "-r",
        "--name-only",
        cp.commit.as_deref().unwrap(),
    ]);
    assert_eq!(
        names.lines().filter(|l| l.starts_with('f')).count(),
        6,
        "{names}"
    );
}

/// N12: объекты из кэша stat пропали (сбой питания), хранилище удалено или повреждено —
/// следующий чекпоинт успешен, повреждённое хранилище отложено в сторону.
#[tokio::test]
async fn store_self_heals() {
    let c = case("heal");
    c.init();
    c.write("a.txt", "one\n");
    c.write("b.txt", "bee\n");
    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT);
    let objects = c.own_repo().join("objects");
    // 1. Пропали все объекты, кэш stat остался.
    for e in std::fs::read_dir(&objects).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if name.len() == 2 {
            std::fs::remove_dir_all(&p).unwrap();
        }
    }
    let cp2 = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp2.kind, checkpoint_kind::GIT, "{cp2:?}");
    assert_eq!(
        c.ours(&["show", &format!("{}:a.txt", cp2.commit.as_deref().unwrap())]),
        "one\n"
    );
    // 2. Хранилище удалено целиком.
    std::fs::remove_dir_all(c.own_repo()).unwrap();
    let cp3 = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp3.kind, checkpoint_kind::GIT, "{cp3:?}");
    // 3. Хранилище повреждено: отложено в сторону, снимок строится заново.
    std::fs::write(c.own_repo().join("HEAD"), "garbage\n").unwrap();
    let cp4 = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp4.kind, checkpoint_kind::GIT, "{cp4:?}");
    let parent = c.own_repo().parent().unwrap().to_path_buf();
    let aside = std::fs::read_dir(&parent)
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("repo.git.broken-")
        });
    assert!(aside, "повреждённое хранилище не отложено");
    assert_eq!(
        c.ours(&["show", &format!("{}:b.txt", cp4.commit.as_deref().unwrap())]),
        "bee\n"
    );
}

// ---- R1-C2 D103: секретные файлы ----

/// Значение секрета теста: собрано из частей, целиком в исходнике не встречается.
fn secret_value() -> String {
    ["zeta", "-ckpt-", "value-91c4e2"].concat()
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Фильтр «как у бинарника»: известное значение в байтах файла.
fn value_filter(value: String) -> SecretFilter {
    let fp = *blake3::hash(value.as_bytes()).as_bytes();
    SecretFilter::new(fp, move |b: &[u8]| has(b, value.as_bytes()))
}

/// Все обычные файлы под `dir`.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let t = e.file_type().unwrap();
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

/// Сообщение коммита и имена дерева чекпоинта git.
fn commit_and_tree(c: &Case, cp: &Checkpoint) -> (String, Vec<String>) {
    let commit = cp.commit.clone().expect("чекпоинт git");
    let msg = c.ours(&["cat-file", "commit", &commit]);
    let names = c
        .ours(&["ls-tree", "-r", "--name-only", &commit])
        .lines()
        .map(str::to_owned)
        .collect();
    (msg, names)
}

#[test]
fn secret_names_table() {
    for p in [
        ".env",
        "app/.env.local",
        "certs/server.PEM",
        "id_ed25519",
        ".npmrc",
        "x/.git-credentials",
        "a\\b\\.ENV.production",
        "k/site.key",
        "store.p12",
        "db.kdbx",
        "_netrc",
        ".pypirc",
        // Ключ PuTTY (финальное ревью безопасности, Minor 2): обычен на Windows.
        "deploy/key.ppk",
        "keys/Server.PPK",
    ] {
        assert!(secret_name(p), "{p}");
    }
    for p in [
        ".env.example",
        ".env.sample",
        ".env.template",
        ".env.dist",
        "id_ed25519.pub",
        "envelope.rs",
        "keys.md",
        "pem.txt",
        "src/env.rs",
        "secret.env",
        ".envrc",
        ".pem/readme.md",
        "ppk.txt",
        "docs/ppk-format.md",
    ] {
        assert!(!secret_name(p), "{p}");
    }
}

/// `.env` не попадает в свой репозиторий агента: ни объект, ни сырые байты каталога;
/// в сообщении коммита — трейлер, `a.txt` в снимке есть.
#[tokio::test]
async fn env_file_not_in_checkpoint_repo() {
    let c = case("secret-env");
    c.init();
    let value = secret_value();
    c.write(".env", format!("TOKEN={value}\n"));
    c.write("a.txt", "plain\n");
    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    // `Exec` не трогает `.env`: в `secret_skipped` только затронутые вызовом файлы.
    assert!(cp.secret_skipped.is_empty(), "{cp:?}");
    let (msg, names) = commit_and_tree(&c, &cp);
    assert!(
        msg.lines().any(|l| l == "zero-agent-skipped-secret: .env"),
        "{msg}"
    );
    assert!(!msg.contains("zero-agent-skipped: .env"), "{msg}");
    assert!(names.contains(&"a.txt".to_owned()), "{names:?}");
    assert!(!names.contains(&".env".to_owned()), "{names:?}");
    // Распакованные объекты хранилища.
    let all = c.ours(&["cat-file", "--batch-all-objects", "--batch"]);
    assert!(all.contains("plain"), "объекты не прочитаны");
    assert!(!all.contains(&value), "значение секрета в объектах");
    // Сырые байты каталога чекпоинтов (объекты, индекс, кэш stat).
    let dir = c.own_repo().parent().unwrap().to_path_buf();
    for f in files_under(&dir) {
        let data = std::fs::read(&f).unwrap();
        assert!(!has(&data, value.as_bytes()), "секрет в {}", f.display());
    }

    // Правка `.env`: чекпоинт git без копии файлов, `secret_skipped == [".env"]`.
    let run = RunId::new();
    let e = create(&ck, c.req_edit(&[".env", "a.txt"], true, run)).await;
    assert_eq!(e.kind, checkpoint_kind::GIT, "{e:?}");
    assert_eq!(e.secret_skipped, vec![".env".to_owned()]);
    // Повтор с тем же ключом эффекта возвращает тот же чекпоинт с тем же признаком.
    let r = create(&ck, c.req_edit(&[".env", "a.txt"], true, run)).await;
    assert_eq!((r.commit, r.secret_skipped), (e.commit, e.secret_skipped));
}

/// Кэш stat R1-C1 (версия 3) хранит oid `.env`: новый чекпоинт `.env` не содержит, кэш
/// переписан версией 4 без `.env`.
#[tokio::test]
async fn env_file_skipped_despite_r1c1_stat_cache() {
    let c = case("secret-cache");
    c.init();
    c.write("a.txt", "plain\n");
    let ck = c.ck();
    // Хранилище создано первым чекпоинтом.
    let first = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(first.kind, checkpoint_kind::GIT, "{first:?}");
    // «Как в R1-C1»: объект `.env` в хранилище и его oid в кэше stat версии 3.
    c.write(".env", format!("TOKEN={}\n", secret_value()));
    let env_path = c.project.join(".env");
    let oid = c
        .ours(&[
            "hash-object",
            "-w",
            "--no-filters",
            &env_path.display().to_string(),
        ])
        .trim()
        .to_owned();
    let meta = std::fs::metadata(&env_path).unwrap();
    let mtime_ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    #[cfg(unix)]
    let (ctime_ns, ino) = {
        use std::os::unix::fs::MetadataExt;
        (
            meta.ctime() as u64 * 1_000_000_000 + meta.ctime_nsec() as u64,
            meta.ino(),
        )
    };
    #[cfg(not(unix))]
    let (ctime_ns, ino) = (0u64, 0u64);
    let stat_path = c.own_repo().parent().unwrap().join("stat.json");
    // Кэш «записан» позже файла с запасом больше 2 с (racy git).
    let at_ns = mtime_ns.max(ctime_ns) + 60_000_000_000;
    let cache = serde_json::json!({
        "v": 3,
        "at_ns": at_ns,
        "entries": {
            ".env": {
                "mode": "100644",
                "size": meta.len(),
                "mtime_ns": mtime_ns,
                "ctime_ns": ctime_ns,
                "ino": ino,
                "oid": oid,
            }
        }
    });
    std::fs::write(&stat_path, serde_json::to_vec(&cache).unwrap()).unwrap();

    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let (msg, names) = commit_and_tree(&c, &cp);
    assert!(!names.contains(&".env".to_owned()), "{names:?}");
    assert!(
        msg.lines().any(|l| l == "zero-agent-skipped-secret: .env"),
        "{msg}"
    );
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&stat_path).unwrap()).unwrap();
    assert_eq!(saved["v"], 4, "{saved}");
    assert!(saved["entries"].get(".env").is_none(), "{saved}");
    assert!(saved["entries"].get("a.txt").is_some(), "{saved}");
}

/// Файл с секретом по содержимому (фильтр бинарника) не сохраняется; файл больше
/// `SECRET_SCAN_MAX` фильтр не проверяет.
#[tokio::test]
async fn content_secret_skipped_by_filter() {
    let c = case("secret-content");
    c.init();
    let value = secret_value();
    c.write("config.txt", format!("db_password = {value}\n"));
    c.write("a.txt", "plain\n");
    let mut big = vec![b'x'; usize::try_from(SECRET_SCAN_MAX).unwrap()];
    big.extend_from_slice(value.as_bytes());
    c.write("big.log", &big);
    let calls = Arc::new(AtomicUsize::new(0));
    let (n, v) = (calls.clone(), value.clone());
    let filter = SecretFilter::new([7; 32], move |b: &[u8]| {
        n.fetch_add(1, Ordering::SeqCst);
        assert!(
            b.len() as u64 <= SECRET_SCAN_MAX,
            "фильтр получил {} байт",
            b.len()
        );
        has(b, v.as_bytes())
    });
    let ck = c.ck().with_secret_filter(filter);
    let cp = create(&ck, c.req_edit(&["config.txt"], true, RunId::new())).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    assert_eq!(cp.secret_skipped, vec!["config.txt".to_owned()]);
    let (msg, names) = commit_and_tree(&c, &cp);
    assert!(!names.contains(&"config.txt".to_owned()), "{names:?}");
    assert!(names.contains(&"a.txt".to_owned()), "{names:?}");
    assert!(names.contains(&"big.log".to_owned()), "{names:?}");
    assert!(
        msg.lines()
            .any(|l| l == "zero-agent-skipped-secret: config.txt"),
        "{msg}"
    );
    assert!(calls.load(Ordering::SeqCst) >= 2, "фильтр не вызывался");
    // Без фильтра тот же файл в снимок входит (имя не секретное).
    let plain = case("secret-content-plain");
    plain.init();
    plain.write("config.txt", format!("db_password = {value}\n"));
    let cp = create(
        &plain.ck(),
        plain.req(ToolKind::Exec, true, RunId::new(), 1),
    )
    .await;
    let (_, names) = commit_and_tree(&plain, &cp);
    assert!(names.contains(&"config.txt".to_owned()), "{names:?}");
}

/// Восстановление не трогает секретный файл: ни перезаписи, ни удаления (и созданного
/// после чекпоинта), прочие файлы восстановлены.
#[tokio::test]
async fn restore_leaves_secret_file_alone() {
    let c = case("secret-restore");
    c.init();
    c.write(".env", "TOKEN=old\n");
    c.write("a.txt", "one\n");
    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    c.write(".env", "TOKEN=new\n");
    c.write("a.txt", "two\n");
    c.write("app/.env.local", "LOCAL=1\n");
    c.write("brand-new.txt", "new\n");
    let backup = within(
        Duration::from_secs(60),
        "чекпоинт перед восстановлением",
        backup_before_restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("чекпоинт «до»");
    assert!(
        backup.kind == checkpoint_kind::GIT || backup.kind == checkpoint_kind::FILES,
        "{backup:?}"
    );
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("a.txt"), b"one\n");
    assert_eq!(c.read(".env"), b"TOKEN=new\n");
    assert_eq!(c.read("app/.env.local"), b"LOCAL=1\n");
    assert!(!c.project.join("brand-new.txt").exists());
    assert_eq!(changed.changed.len(), 2, "{changed:?}");
}

/// Каталог без git (`files::copy`): у секрета состояние `secret` в манифесте, копии нет;
/// восстановление его не трогает. Фильтр по содержимому — и для копии файлов.
#[tokio::test]
async fn files_snapshot_skips_secret() {
    let c = case("secret-files");
    let value = secret_value();
    c.write(".env", format!("TOKEN={value}\n"));
    c.write("conf.txt", format!("x = {value}\n"));
    c.write("a.txt", "one\n");
    let ck = c.ck().with_secret_filter(value_filter(value.clone()));
    let run = RunId::new();
    let rels = [".env", "conf.txt", "a.txt", "app/.env.local"];
    let cp = create(&ck, c.req_edit(&rels, true, run)).await;
    assert_eq!(cp.kind, checkpoint_kind::FILES, "{cp:?}");
    // Отсутствующий файл с именем секрета — тоже `secret`: восстановление его не удалит.
    assert_eq!(cp.secret_skipped, [".env", "app/.env.local", "conf.txt"]);
    let dir = c
        .home
        .za_home
        .join("projects/0123456789abcdef/checkpoints")
        .join(&cp.id);
    let m: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let state = |p: &str| {
        m["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == p)
            .unwrap_or_else(|| panic!("{p}: {m}"))
            .clone()
    };
    for p in [".env", "conf.txt", "app/.env.local"] {
        let f = state(p);
        assert_eq!(f["state"], "secret", "{m}");
        assert!(f.get("copy").is_none(), "{m}");
    }
    assert_eq!(state("a.txt")["state"], "file", "{m}");
    for f in files_under(&dir) {
        let data = std::fs::read(&f).unwrap();
        assert!(!has(&data, value.as_bytes()), "секрет в {}", f.display());
    }

    c.write(".env", "TOKEN=changed\n");
    c.write("conf.txt", "x = changed\n");
    c.write("a.txt", "two\n");
    c.write("app/.env.local", "LOCAL=1\n");
    let changed = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("a.txt"), b"one\n");
    assert_eq!(c.read(".env"), b"TOKEN=changed\n");
    assert_eq!(c.read("conf.txt"), b"x = changed\n");
    assert_eq!(c.read("app/.env.local"), b"LOCAL=1\n");
    assert_eq!(changed.changed.len(), 1, "{changed:?}");
    // Повтор по ключу эффекта: готовая копия, тот же признак.
    let again = create(&ck, c.req_edit(&rels, true, run)).await;
    assert_eq!(again.secret_skipped, cp.secret_skipped);
}

// ---- ревью задачи 2 R1-C2: I1, I2, кэш проверки по содержимому ----

impl Case {
    /// git над своим репозиторием агента со входом `stdin`.
    fn ours_in(&self, args: &[&str], stdin: &[u8]) -> String {
        use std::io::Write;
        let mut child = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(self.own_repo())
            .args(args)
            .current_dir(&self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("git не запустился: нужен git в PATH");
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Каталог копии файлов чекпоинта `id`.
    fn files_dir(&self, id: &str) -> PathBuf {
        self.home
            .za_home
            .join("projects")
            .join(&self.home.project_id)
            .join("checkpoints")
            .join(id)
    }

    /// Манифест копии файлов «как в R1-C1»: пути `from` переименованы в `to`.
    fn rename_in_manifest(&self, id: &str, renames: &[(&str, &str)]) {
        let path = self.files_dir(id).join("manifest.json");
        let mut m: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for f in m["files"].as_array_mut().unwrap() {
            for (from, to) in renames {
                if f["path"] == *from {
                    f["path"] = serde_json::json!(to);
                }
            }
        }
        std::fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
    }

    /// Чекпоинт git «как в R1-C1»: в дереве `cp` путь `from` переименован в `to`, ссылка
    /// указывает на новый коммит с тем же сообщением.
    fn rename_in_git_cp(&self, cp: &Checkpoint, from: &str, to: &str) -> Checkpoint {
        let commit = cp.commit.clone().unwrap();
        let tree = self.ours(&["ls-tree", "--full-tree", &commit]);
        let tree = tree.replace(&format!("\t{from}\n"), &format!("\t{to}\n"));
        let new_tree = self.ours_in(&["mktree"], tree.as_bytes());
        let raw = self.ours(&["cat-file", "commit", &commit]);
        let msg = raw.split_once("\n\n").unwrap().1;
        let new_commit = self.ours_in(
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit-tree",
                new_tree.trim(),
                "-F",
                "-",
            ],
            msg.as_bytes(),
        );
        let new_commit = new_commit.trim().to_owned();
        let git_ref = cp.git_ref.clone().unwrap();
        self.ours(&["update-ref", &git_ref, &new_commit]);
        Checkpoint {
            commit: Some(new_commit),
            ..cp.clone()
        }
    }
}

/// I1: копия файлов «как в R1-C1» с `.env` (`file` и `absent`) — восстановление с
/// `--delete-new` не перезаписывает и не удаляет текущие секретные файлы.
#[tokio::test]
async fn files_restore_of_r1c1_manifest_leaves_env() {
    let c = case("secret-r1c1-files");
    c.write("env.txt", "TOKEN=old\n");
    c.write("a.txt", "one\n");
    let ck = c.ck();
    let cp = create(
        &ck,
        c.req_edit(&["env.txt", "a.txt", "local.txt"], false, RunId::new()),
    )
    .await;
    assert_eq!(cp.kind, checkpoint_kind::FILES, "{cp:?}");
    c.rename_in_manifest(
        &cp.id,
        &[("env.txt", ".env"), ("local.txt", "app/.env.local")],
    );
    c.write(".env", "TOKEN=now\n");
    c.write("app/.env.local", "LOCAL=now\n");
    c.write("a.txt", "two\n");
    within(
        Duration::from_secs(60),
        "чекпоинт перед восстановлением",
        backup_before_restore(&ck, &c.root(), &cp, true, false),
    )
    .await
    .expect("чекпоинт «до»");
    let r = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, false),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("a.txt"), b"one\n");
    assert_eq!(c.read(".env"), b"TOKEN=now\n");
    assert_eq!(c.read("app/.env.local"), b"LOCAL=now\n");
    assert_eq!(r.changed, vec![c.root().join("a.txt")], "{r:?}");
    assert_eq!(r.secret_untouched, [".env", "app/.env.local"], "{r:?}");
}

/// Чекпоинт git «как в R1-C1» с блобом `.env` в дереве: восстановление не пишет его
/// поверх текущего `.env`.
#[tokio::test]
async fn git_restore_of_r1c1_tree_leaves_env() {
    let c = case("secret-r1c1-git");
    c.init();
    c.write("env.txt", "TOKEN=old\n");
    c.write("a.txt", "one\n");
    let ck = c.ck();
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    let cp = c.rename_in_git_cp(&cp, "env.txt", ".env");
    std::fs::remove_file(c.project.join("env.txt")).unwrap();
    c.write(".env", "TOKEN=now\n");
    c.write("a.txt", "two\n");
    within(
        Duration::from_secs(60),
        "чекпоинт перед восстановлением",
        backup_before_restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("чекпоинт «до»");
    let r = within(
        Duration::from_secs(60),
        "восстановление",
        restore(&ck, &c.root(), &cp, true, true),
    )
    .await
    .expect("восстановление");
    assert_eq!(c.read("a.txt"), b"one\n");
    assert_eq!(c.read(".env"), b"TOKEN=now\n");
    assert_eq!(r.changed, vec![c.root().join("a.txt")], "{r:?}");
    assert_eq!(r.secret_untouched, [".env"], "{r:?}");
}

/// I2: файл, который сейчас секрет по содержимому, восстановление не перезаписывает и
/// (новый) не удаляет — в обеих ветках.
#[tokio::test]
async fn content_secret_not_overwritten_by_restore() {
    for git in [true, false] {
        let c = case(if git {
            "secret-now-git"
        } else {
            "secret-now-files"
        });
        if git {
            c.init();
        }
        let value = secret_value();
        c.write("config.txt", "level = 1\n");
        c.write("a.txt", "one\n");
        let ck = c.ck().with_secret_filter(value_filter(value.clone()));
        let cp = create(
            &ck,
            c.req_edit(&["config.txt", "a.txt", "fresh.txt"], git, RunId::new()),
        )
        .await;
        let want = if git {
            checkpoint_kind::GIT
        } else {
            checkpoint_kind::FILES
        };
        assert_eq!(cp.kind, want, "{cp:?}");
        let now = format!("level = 2\ntoken = {value}\n");
        c.write("config.txt", &now);
        c.write("fresh.txt", format!("token = {value}\n"));
        c.write("a.txt", "two\n");
        within(
            Duration::from_secs(60),
            "чекпоинт перед восстановлением",
            backup_before_restore(&ck, &c.root(), &cp, true, git),
        )
        .await
        .expect("чекпоинт «до»");
        let r = within(
            Duration::from_secs(60),
            "восстановление",
            restore(&ck, &c.root(), &cp, true, git),
        )
        .await
        .expect("восстановление");
        assert_eq!(c.read("a.txt"), b"one\n", "git={git}");
        assert_eq!(c.read("config.txt"), now.as_bytes(), "git={git}");
        assert!(c.project.join("fresh.txt").exists(), "git={git}");
        assert_eq!(r.changed, vec![c.root().join("a.txt")], "git={git}: {r:?}");
        assert_eq!(
            r.secret_untouched,
            ["config.txt", "fresh.txt"],
            "git={git}: {r:?}"
        );
    }
}

/// Часы проверки секретов на 10 минут впереди системных (признак `test-hooks`).
#[cfg(feature = "test-hooks")]
fn ten_minutes_ahead() -> u64 {
    let now = std::time::SystemTime::now() + Duration::from_secs(600);
    let d = now.duration_since(std::time::UNIX_EPOCH).unwrap();
    u64::try_from(d.as_nanos()).unwrap()
}

/// Сомнение 2: итог проверки по содержимому кэшируется по stat и отпечатку набора
/// значений; имя проверяется до кэша; смена файла или фильтра — новая проверка.
///
/// Кэш не доверяет файлу, у которого `mtime` или `ctime` (Unix) моложе 2 с (racy).
/// `set_modified` здесь не помогает: на Unix он ставит `ctime` на «сейчас». Поэтому часы
/// проверки сдвинуты на 10 минут вперёд (`with_secret_clock_for_tests`, только с
/// признаком `test-hooks`, D128), и тест не ждёт по таймеру.
#[cfg(feature = "test-hooks")]
#[tokio::test]
async fn content_scan_cached_by_stat_and_fingerprint() {
    let c = case("secret-scan-cache");
    c.init();
    c.write("a.txt", "plain\n");
    c.write("b.txt", "other\n");
    c.write(".env", "MODE=dev\n");
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let filter = |fp: u8| {
        let seen = seen.clone();
        SecretFilter::new([fp; 32], move |b: &[u8]| {
            seen.lock().unwrap().push(b.to_vec());
            false
        })
    };
    let count = |what: &[u8]| seen.lock().unwrap().iter().filter(|b| *b == what).count();
    let ck = c
        .ck()
        .with_secret_clock_for_tests(ten_minutes_ahead)
        .with_secret_filter(filter(1));
    let cp = create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(cp.kind, checkpoint_kind::GIT, "{cp:?}");
    assert_eq!(count(b"plain\n"), 1);
    // `.env` отсекается по имени: фильтр его не видит.
    assert_eq!(count(b"MODE=dev\n"), 0);
    // Тот же stat и отпечаток — итог из кэша.
    create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(count(b"plain\n"), 1);
    // Файл изменился — проверка заново.
    c.write("b.txt", "changed\n");
    create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(count(b"changed\n"), 1);
    assert_eq!(count(b"plain\n"), 1);
    // Новый фильтр (другой набор значений) — новый кэш, проверка заново; часы прежние.
    // Сверку отпечатка в записи кэша проверяют модульные тесты `checkpoint::secret`.
    let ck = ck.with_secret_filter(filter(2));
    create(&ck, c.req(ToolKind::Exec, true, RunId::new(), 1)).await;
    assert_eq!(count(b"plain\n"), 2);
}

/// Чекпоинт «до» восстановления `cp` под пределом теста.
#[cfg(feature = "test-hooks")]
async fn backup_ok(ck: &GitCheckpointer, c: &Case, cp: &Checkpoint, git: bool) {
    within(
        Duration::from_secs(60),
        "чекпоинт перед восстановлением",
        backup_before_restore(ck, &c.root(), cp, false, git),
    )
    .await
    .expect("чекпоинт «до»");
}

/// Восстановление `cp` под пределом теста.
#[cfg(feature = "test-hooks")]
async fn restore_ok(
    ck: &GitCheckpointer,
    c: &Case,
    cp: &Checkpoint,
    git: bool,
) -> za_tools::Restored {
    within(
        Duration::from_secs(60),
        "восстановление",
        restore(ck, &c.root(), cp, false, git),
    )
    .await
    .expect("восстановление")
}

/// Время изменения файла `rel` проекта — `at`.
#[cfg(feature = "test-hooks")]
fn set_mtime(c: &Case, rel: &str, at: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(c.project.join(rel))
        .unwrap()
        .set_modified(at)
        .unwrap();
}

/// Повторное ревью задач 1–2, Minor 1: восстановление проверяет содержимое заново, без
/// кэша итогов. На Windows у файла нет `ctime` и `ino` в ключе, и файл, ставший секретом
/// с прежними размером и `mtime`, иначе прошёл бы по записи кэша «не секрет».
///
/// На Unix свежий `ctime` (его ставит и `set_modified`) не даёт записи кэша годиться, и
/// без подмены часов тест проходил бы, ничего не проверяя (отчёт исправления CI Linux,
/// fix-8). Поэтому часы проверки сдвинуты на 10 минут вперёд (`test-hooks`, D128), а
/// фильтр считает прочитанное:
/// 1. предусловие (git): повторный чекпоинт берёт итог о файле из кэша, не читая его;
/// 2. восстановление при том же stat всё равно читает файл фильтром — на обеих ОС;
/// 3. файл, ставший секретом с прежними размером и `mtime`, восстановлением не тронут.
#[cfg(feature = "test-hooks")]
#[tokio::test]
async fn restore_rescans_content_without_cache() {
    for git in [true, false] {
        let c = case(if git {
            "secret-rescan-git"
        } else {
            "secret-rescan-files"
        });
        if git {
            c.init();
        }
        let value = secret_value();
        let secret = format!("token = {value}\n");
        let plain = format!("{}\n", "p".repeat(secret.len() - 1));
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
        let filter = {
            let (seen, value) = (seen.clone(), value.clone());
            let fp = *blake3::hash(value.as_bytes()).as_bytes();
            SecretFilter::new(fp, move |b: &[u8]| {
                seen.lock().unwrap().push(b.to_vec());
                has(b, value.as_bytes())
            })
        };
        let reads = |what: &[u8]| seen.lock().unwrap().iter().filter(|b| *b == what).count();
        c.write("config.txt", "level = 1\n");
        c.write("a.txt", "one\n");
        let ck = c
            .ck()
            .with_secret_clock_for_tests(ten_minutes_ahead)
            .with_secret_filter(filter);
        let paths = ["config.txt", "a.txt"];
        let cp = create(&ck, c.req_edit(&paths, git, RunId::new())).await;
        let old = std::time::SystemTime::now() - Duration::from_secs(600);

        // 1. Файл не секрет; чекпоинт «до» запоминает итог «не секрет» по stat.
        c.write("config.txt", &plain);
        set_mtime(&c, "config.txt", old);
        c.write("a.txt", "two\n");
        backup_ok(&ck, &c, &cp, git).await;
        let before = reads(plain.as_bytes());
        if git {
            assert_eq!(before, 1, "чекпоинт «до» прочитал файл");
            create(&ck, c.req_edit(&paths, git, RunId::new())).await;
            assert_eq!(
                reads(plain.as_bytes()),
                before,
                "предусловие: запись кэша доверена, повторный чекпоинт файл не читает"
            );
        }
        // 2. Тот же stat, запись кэша годна — восстановление всё равно читает файл.
        let r = restore_ok(&ck, &c, &cp, git).await;
        assert_eq!(
            reads(plain.as_bytes()),
            before + 1,
            "git={git}: восстановление взяло итог из кэша"
        );
        assert_eq!(c.read("config.txt"), b"level = 1\n", "git={git}: {r:?}");

        // 3. Файл стал секретом с тем же размером и тем же `mtime`.
        c.write("config.txt", &plain);
        set_mtime(&c, "config.txt", old);
        c.write("a.txt", "two\n");
        backup_ok(&ck, &c, &cp, git).await;
        c.write("config.txt", &secret);
        set_mtime(&c, "config.txt", old);
        let r = restore_ok(&ck, &c, &cp, git).await;
        assert_eq!(c.read("config.txt"), secret.as_bytes(), "git={git}");
        assert_eq!(c.read("a.txt"), b"one\n", "git={git}");
        assert_eq!(r.secret_untouched, ["config.txt"], "git={git}: {r:?}");
        assert!(
            reads(secret.as_bytes()) >= 1,
            "git={git}: секрет не прочитан"
        );
    }
}
