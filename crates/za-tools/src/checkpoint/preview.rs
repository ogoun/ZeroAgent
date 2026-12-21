//! SEC-039. Только чтение в доверенном обычном репозитории. Не используем shell,
//! аргументы модели, хуки, фильтры, внешние diff, ленивую загрузку и глобальный конфиг.
use super::GitCheckpointer;
use std::io::Read;
use std::time::Duration;
use za_core::{
    Access, GitImpact, GitOperation,
    paths::{self, Roots},
};
use za_jail::{CommandSpec, EnvMode, Exit};

// Не пытаться оценивать worktree, подмодули, частичный клон, внешние конфиги
// и произвольные драйверы. Конфигурация проверяется до каждого вызова Git.
fn config(roots: &Roots) -> Option<Vec<u8>> {
    let base = &roots.project;
    for name in [
        ".git/commondir",
        ".git/config.worktree",
        ".git/index.lock",
        ".git/info/sparse-checkout",
        ".git/objects/info/alternates",
        ".git/shallow",
        ".git/info/grafts",
        ".gitmodules",
    ] {
        match std::fs::symlink_metadata(base.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return None,
        }
    }
    let lex = paths::classify(base, ".git/config").ok()?;
    let file = paths::resolve(roots, &lex, Access::Read).ok()?;
    if !file.inside || file.protected || file.path != lex.as_path() {
        return None;
    }
    let mut buf = Vec::new();
    paths::open_checked(&file, false)
        .ok()?
        .take(65537)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > 65536 {
        return None;
    }
    let lower = std::str::from_utf8(&buf).ok()?.to_ascii_lowercase();
    if lower.contains(['\0', '\\'])
        || [
            "include",
            "filter",
            "submodule",
            "worktree",
            "promisor",
            "partialclone",
            "sparsecheckout",
            "fsmonitor",
            "hookspath",
            "attributesfile",
            "excludesfile",
        ]
        .iter()
        .any(|key| lower.contains(key))
    {
        return None;
    }
    Some(buf)
}

async fn read(cp: &GitCheckpointer, args: &[&str], expected: &[u8]) -> Option<Vec<u8>> {
    if config(&cp.run_roots)? != expected {
        return None;
    }
    let project = &cp.run_roots.project;
    let mut spec = CommandSpec::new(cp.git.as_ref()?, project, Duration::from_secs(3));
    spec.env_mode = EnvMode::Clear;
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    spec.env_set = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", null),
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_NO_REPLACE_OBJECTS", "1"),
        ("GIT_PROTOCOL_FROM_USER", "0"),
        ("LANG", "C"),
        ("LC_ALL", "C"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    spec.env_set
        .push(("GIT_DIR".into(), project.join(".git").into_os_string()));
    spec.env_set
        .push(("GIT_WORK_TREE".into(), project.clone().into_os_string()));
    spec.args = [
        "--no-pager",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
        "-c",
        "core.hooksPath",
        "-c",
        "core.quotePath=false",
        "-c",
        "protocol.allow=never",
        "-c",
        "submodule.recurse=false",
        "-c",
        "maintenance.auto=false",
        "-c",
        "gc.auto=0",
        "-c",
        "color.ui=false",
    ]
    .into_iter()
    .map(|s| {
        if s == "core.hooksPath" {
            format!("{s}={null}").into()
        } else {
            s.into()
        }
    })
    .chain(args.iter().map(Into::into))
    .collect();
    spec.capture_limit = 1024 * 1024;
    spec.raw_stdout = true;
    let out = cp.runner.run(spec).await.ok()?;
    if !matches!(out.exit, Exit::Code(0))
        || out.stdout_truncated
        || !out.stderr.is_empty()
        || out.stderr_truncated
    {
        return None;
    }
    out.stdout_raw
}

fn local_config(cp: &GitCheckpointer) -> Option<Vec<u8>> {
    // У оболочки есть окружение оператора, а у измерителя нет. При переопределении
    // места хранения репозитория, индекса или настроек нельзя сравнить их цели.
    if std::env::vars_os().any(|(key, _)| {
        let name = key.to_string_lossy().to_ascii_uppercase();
        name.starts_with("GIT_")
            && !matches!(
                name.as_str(),
                "GIT_PAGER"
                    | "GIT_TERMINAL_PROMPT"
                    | "GIT_CEILING_DIRECTORIES"
                    | "GIT_OPTIONAL_LOCKS"
                    | "GIT_CONFIG_NOSYSTEM"
            )
    }) {
        return None;
    }
    config(&cp.run_roots)
}

/// Заголовок коммита локальной ветки. Перед показом нужно замаскировать секреты.
#[derive(Debug)]
pub struct CommitSummary {
    pub id: String,
    pub unix_seconds: i64,
    pub subject: String,
}

fn commit_rows(bytes: &[u8]) -> Option<Vec<CommitSummary>> {
    let mut rows = Vec::new();
    if bytes.is_empty() {
        return Some(rows);
    }
    let mut fields = bytes.strip_suffix(&[0])?.split(|&b| b == 0);
    while let Some(id) = fields.next() {
        if rows.len() >= 21 || !matches!(id.len(), 40 | 64) || !id.iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let timestamp = fields.next()?;
        if !timestamp.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let unix_seconds = std::str::from_utf8(timestamp).ok()?.parse().ok()?;
        if !(0..=253_402_300_799).contains(&unix_seconds) {
            return None;
        }
        let subject = std::str::from_utf8(fields.next()?)
            .ok()
            .filter(|s| s.len() <= 512 && !s.chars().any(|c| {
                c.is_control() || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            }))
            .unwrap_or("Заголовок скрыт");
        rows.push(CommitSummary {
            id: std::str::from_utf8(id).ok()?.to_owned(),
            unix_seconds,
            subject: subject.to_owned(),
        });
    }
    Some(rows)
}

#[test]
fn log_has_strict_fields_and_bounded_titles() {
    let id = "a".repeat(40);
    let entry = |t: &str, s: &str| format!("{id}\0{t}\0{s}\0");
    let one = entry("1797600000", "Проверка");
    assert!(commit_rows(b"").unwrap().is_empty());
    let rows = commit_rows(format!("{one}{}", entry("0", "")).as_bytes()).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].subject, "Проверка");
    assert_eq!(rows[1].subject, "");
    for bad in ["\u{202e}text", "raw\ntext", &"x".repeat(513)] {
        assert_eq!(
            commit_rows(entry("1", bad).as_bytes()).unwrap()[0].subject,
            "Заголовок скрыт"
        );
    }
    for bad in [
        entry("x", ""),
        entry("253402300800", ""),
        entry("1", "a\0b"),
        one.repeat(22),
    ] {
        assert!(commit_rows(bad.as_bytes()).is_none());
    }
    assert!(commit_rows(&one.as_bytes()[1..]).is_none());
    assert!(commit_rows(one.trim_end_matches('\0').as_bytes()).is_none());
}

impl GitCheckpointer {
    /// До 21 коммита по точному текущему пути, от зафиксированной вершины HEAD.
    /// Вызывающий проверяет видимость файла и доверие к проекту.
    pub async fn file_commits(&self, name: &str) -> Option<Vec<CommitSummary>> {
        let (_, _, rows) = self.path_log(name).await?;
        Some(rows)
    }

    async fn path_log(&self, name: &str) -> Option<(Vec<u8>, String, Vec<CommitSummary>)> {
        if name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
            || name
                .split('/')
                .any(|p| p.is_empty() || p.starts_with('.') || super::secret_name(p))
        {
            return None;
        }
        let conf = local_config(self)?;
        let id = tip(self, "HEAD", &conf).await?;
        let bytes = read(
            self,
            &[
                "--literal-pathspecs",
                "log",
                "--no-show-signature",
                "--no-notes",
                "--no-patch",
                "--no-ext-diff",
                "--no-textconv",
                "--no-decorate",
                "--no-renames",
                "--no-follow",
                "--encoding=UTF-8",
                "--max-count=21",
                "-z",
                "--format=%H%x00%ct%x00%s",
                &id,
                "--",
                name,
            ],
            &conf,
        )
        .await?;
        if config(&self.run_roots)? != conf || tip(self, "HEAD", &conf).await? != id {
            return None;
        }
        Some((conf, id, commit_rows(&bytes)?))
    }

    /// Only the exact path in one of the visible local commits. Rebuild the
    /// list here so that a caller cannot request unrelated blobs or old refs.
    pub async fn file_revision(&self, name: &str, reference: &str) -> Option<String> {
        if !matches!(reference.len(), 40 | 64) || !reference.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let (conf, head, rows) = self.path_log(name).await?;
        let entry = rows.iter().take(20).find(|row| row.id == reference)?;
        let meta = read(
            self,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "-l",
                "-z",
                &entry.id,
                "--",
                name,
            ],
            &conf,
        )
        .await?;
        let (oid, size) = regular_blob(&meta, name)?;
        let data = read(self, &["cat-file", "blob", oid], &conf).await?;
        if data.len() != size
            || self.scan.matches(&data)
            || config(&self.run_roots)? != conf
            || tip(self, "HEAD", &conf).await? != head
        {
            return None;
        }
        String::from_utf8(data).ok().filter(|s| !s.contains('\0'))
    }

    /// Состояние рабочей копии для локального просмотра доверенного проекта.
    /// Строки содержат коды XY и пути от корня. Вызывающий обязан ограничить
    /// выдачу видимыми файлами. При отказе нет сведений даже о чистых путях.
    pub async fn working_changes(&self) -> Option<Vec<(String, String)>> {
        let conf = local_config(self)?;
        let bytes = read(
            self,
            &[
                "status",
                "--porcelain=v1",
                "--no-renames",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=all",
            ],
            &conf,
        )
        .await?;
        if config(&self.run_roots)? != conf {
            return None;
        }
        let mut changes = Vec::new();
        for item in bytes.split(|&v| v == 0).filter(|s| !s.is_empty()) {
            let [x, y, b' ', name @ ..] = item else {
                return None;
            };
            if !b" MADTU?".contains(x) || !b" MADTU?".contains(y) || name.is_empty() {
                return None;
            }
            if let Ok(path) = std::str::from_utf8(name) {
                changes.push((path.to_owned(), String::from_utf8(vec![*x, *y]).ok()?));
            }
        }
        Some(changes)
    }
}

fn regular_blob<'a>(meta: &'a [u8], name: &str) -> Option<(&'a str, usize)> {
    let (fields, path) = std::str::from_utf8(meta)
        .ok()?
        .strip_suffix('\0')?
        .split_once('\t')?;
    if path != name {
        return None;
    }
    let mut fields = fields.split_ascii_whitespace();
    if !matches!(fields.next()?, "100644" | "100755") || fields.next()? != "blob" {
        return None;
    }
    let id = fields.next()?;
    let n = fields.next()?.parse::<usize>().ok()?;
    (fields.next().is_none()
        && n <= 65536
        && matches!(id.len(), 40 | 64)
        && id.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some((id, n))
}

#[test]
fn blob_must_be_one_bounded_ordinary_file_at_the_selected_path() {
    let id = "f".repeat(40);
    let row = |mode: &str, n: usize| format!("{mode} blob {id}  {n}\tA/[я].txt\0");
    for mode in ["100644", "100755"] {
        let good = row(mode, 65536);
        assert_eq!(
            regular_blob(good.as_bytes(), "A/[я].txt"),
            Some((id.as_str(), 65536))
        );
        assert!(regular_blob(good.as_bytes(), "A/я.txt").is_none());
    }
    for bad in [
        row("120000", 10),
        row("160000", 0),
        row("100644", 65537),
        row("100644", 5).repeat(2),
        row("100644", 5).replace(&id, "-p"),
    ] {
        assert!(regular_blob(bad.as_bytes(), "A/[я].txt").is_none());
    }
}

// Подмножество обычных имён. Не допускает опций, синтаксиса ревизий, URL и путей наружу.
fn branch_name(name: &str) -> bool {
    name.len() <= 240
        && !name.contains("..")
        && name.split('/').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
}

async fn tip(cp: &GitCheckpointer, name: &str, conf: &[u8]) -> Option<String> {
    let args = if name == "HEAD" {
        ["rev-parse", "--verify", "--end-of-options", "HEAD^{commit}"]
    } else {
        ["show-ref", "--hash", "--verify", name]
    };
    let output = read(cp, &args, conf).await?;
    let id = std::str::from_utf8(&output)
        .ok()?
        .trim_end_matches(['\r', '\n']);
    (matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| id.to_owned())
}

/// Сравниваем только две локальные вершины. Передаём в rev-list проверенные
/// идентификаторы, а не изменяемые имена или произвольные аргументы команды.
pub(super) async fn divergence(
    cp: &GitCheckpointer,
    remote: &str,
    source: &str,
    branch: &str,
) -> Option<za_core::GitDivergence> {
    if source.starts_with("refs/")
        || branch.starts_with("refs/")
        || remote.contains('/')
        || branch == "HEAD"
        || ![remote, source, branch].into_iter().all(branch_name)
    {
        return None;
    }
    let conf = local_config(cp)?;
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let source = if source == "HEAD" {
        source.to_owned()
    } else {
        format!("refs/heads/{source}")
    };
    let tracking_tip = tip(cp, &tracking, &conf).await?;
    let source_tip = tip(cp, &source, &conf).await?;
    let count = read(
        cp,
        &[
            "rev-list",
            "--count",
            &tracking_tip,
            "--not",
            &source_tip,
            "--",
        ],
        &conf,
    )
    .await?;
    let missing_commits = std::str::from_utf8(&count)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    if tip(cp, &tracking, &conf).await? != tracking_tip
        || tip(cp, &source, &conf).await? != source_tip
    {
        return None;
    }
    Some(za_core::GitDivergence {
        tracking_tip,
        source_tip,
        missing_commits,
    })
}

pub(super) async fn inspect(cp: &GitCheckpointer, operation: GitOperation) -> Option<GitImpact> {
    let conf = local_config(cp)?;
    let mut hash = blake3::Hasher::new();
    hash.update(&conf);
    let mut paths = Vec::new();
    let mut staged = 0;
    match operation {
        GitOperation::Clean { dirs, ignored } => {
            let mut args = vec!["clean", "-n", "-f"];
            if dirs {
                args.push("-d")
            }
            if ignored {
                args.push("-x")
            }
            let output = read(cp, &args, &conf).await?;
            hash.update(&output);
            for line in std::str::from_utf8(&output).ok()?.lines() {
                let name = line.strip_prefix("Would remove ")?.trim_end_matches('/');
                if name.starts_with('"') || name.is_empty() {
                    return None;
                }
                paths.push(name.to_owned());
            }
        }
        GitOperation::ResetHead
        | GitOperation::Restore
        | GitOperation::RestoreUnder(_)
        | GitOperation::RestoreFiles(_) => {
            let head = read(cp, &["rev-parse", "--verify", "HEAD"], &conf).await?;
            hash.update(&head);
            let index = read(cp, &["ls-files", "-v", "--stage", "-z"], &conf).await?;
            hash.update(&index);
            let mut tracked = std::collections::HashSet::new();
            for item in index.split(|&v| v == 0).filter(|s| !s.is_empty()) {
                // Пропуски skip-worktree и assume-unchanged скрывают правки от status.
                if !item.starts_with(b"H 100644 ") && !item.starts_with(b"H 100755 ") {
                    return None;
                }
                let tab = item.iter().position(|&b| b == b'\t')?;
                if !item[..tab].ends_with(b" 0") {
                    return None;
                }
                tracked.insert(&item[tab + 1..]);
            }
            if let GitOperation::RestoreUnder(ref prefix) = operation
                && (!prefix.ends_with('/')
                    || !tracked
                        .iter()
                        .any(|name| name.starts_with(prefix.as_bytes())))
            {
                return None;
            }
            if let GitOperation::RestoreFiles(ref selected) = operation {
                if selected.is_empty() || selected.iter().any(|p| !tracked.contains(p.as_bytes())) {
                    return None;
                }
                // Включаем каждый указанный файл даже при чистом статусе. Повтор
                // проверит содержимое и отсутствие файла перед самой командой.
                paths.clone_from(selected);
            }
            let status = read(
                cp,
                &[
                    "status",
                    "--porcelain=v1",
                    "--no-renames",
                    "-z",
                    "--untracked-files=no",
                    "--ignore-submodules=all",
                ],
                &conf,
            )
            .await?;
            hash.update(&status);
            for item in status.split(|&v| v == 0).filter(|s| !s.is_empty()) {
                let [x, y, b' ', name @ ..] = item else {
                    return None;
                };
                if !b" AMD".contains(x) || !b" MD".contains(y) || name.is_empty() {
                    return None;
                }
                if matches!(operation, GitOperation::RestoreFiles(_)) {
                    continue;
                }
                if matches!(operation, GitOperation::Restore) && *y == b' ' {
                    continue;
                }
                if let GitOperation::RestoreUnder(ref prefix) = operation
                    && (*y == b' ' || !name.starts_with(prefix.as_bytes()))
                {
                    continue;
                }
                if *x != b' ' && matches!(operation, GitOperation::ResetHead) {
                    staged += 1
                }
                paths.push(std::str::from_utf8(name).ok()?.to_owned());
            }
        }
    }
    if paths.len() > 4096 || config(&cp.run_roots)? != conf {
        return None;
    }
    Some(GitImpact {
        paths,
        fingerprint: hash.finalize().to_hex().to_string(),
        staged,
    })
}
