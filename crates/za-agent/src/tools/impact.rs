//! SEC-039. Только буквальные цели удаления и фиксированные операции Git.
//! Оболочка для замера не запускается. В журнал не попадает содержимое файлов.
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use za_core::{
    Access, Checkpointer, GitOperation, Subjects,
    paths::{self, Roots},
};
use za_protocol::irreversible;

// Даже при совпадении локальных вершин отправка остаётся запрещённой.
// Только один явный refspec от корня проекта, без опций выбора репозитория.
fn forced_target(subjects: &Subjects) -> Option<(String, String, String)> {
    let [seg] = subjects.segments.as_slice() else {
        return None;
    };
    if seg.has_subst
        || seg.unparsed
        || !seg.redirects.is_empty()
        || subjects.cwd.as_deref().is_some_and(|p| p != ".")
        || subjects.irreversible.as_slice() != [irreversible::GIT_FORCE_PUSH]
    {
        return None;
    }
    let args: Vec<_> = seg.argv.iter().map(String::as_str).collect();
    let (remote, spec) = match args.as_slice() {
        [
            "git",
            "push",
            "-f" | "--force" | "--force-with-lease",
            remote,
            spec,
        ] => (*remote, *spec),
        ["git", "push", remote, spec] => (*remote, spec.strip_prefix('+')?),
        _ => return None,
    };
    let (src, dst) = spec.split_once(':').unwrap_or((spec, spec));
    if src.is_empty()
        || dst.is_empty()
        || dst == "HEAD"
        || src == "refs/heads/HEAD"
        || [src, dst]
            .iter()
            .any(|s| s.starts_with("refs/") && !s.starts_with("refs/heads/"))
    {
        return None;
    }
    let branch = |s: &str| s.strip_prefix("refs/heads/").unwrap_or(s).to_owned();
    Some((remote.to_owned(), branch(src), branch(dst)))
}

pub(super) async fn refusal(
    subjects: &Subjects,
    cp: Option<&dyn Checkpointer>,
    trusted: bool,
) -> String {
    if trusted
        && let Some(cp) = cp
        && let Some((remote, src, dst)) = forced_target(subjects)
        && let Some(info) = cp.tracking_divergence(true, remote, src, dst).await
    {
        return format!(
            "Command refused: local tracking estimate: {} commits at {:.12} absent from {:.12}. \
             The tracking ref may be stale, remote not contacted. Do not retry the push.",
            info.missing_commits, info.tracking_tip, info.source_tip,
        );
    }
    let detail = if subjects
        .irreversible
        .contains(&irreversible::GIT_FORCE_PUSH)
    {
        "cannot verify remote commits that would be lost."
    } else if subjects
        .irreversible
        .iter()
        .any(|&v| matches!(v, irreversible::SQL_DROP | irreversible::MIGRATION))
    {
        "database changes cannot be applied safely. Report the pending operation without applying it. For SQLx on local SQLite, the user can inspect pending versions with /migrations <relative-db>."
    } else if subjects.irreversible.contains(&irreversible::GIT_RESET) {
        "cannot verify affected Git paths. Use a simple trusted project repository and literal tracked paths."
    } else {
        "cannot verify affected files. Use a single command with literal project paths."
    };
    format!("Command refused: {detail}")
}
pub(super) const CHANGED: &str =
    "Command refused: the preview is missing or affected files changed. Request a new preview.";

pub(super) fn required(subjects: &Subjects) -> bool {
    subjects.irreversible.iter().any(|&v| {
        matches!(
            v,
            irreversible::DELETE
                | irreversible::GIT_RESET
                | irreversible::GIT_FORCE_PUSH
                | irreversible::SQL_DROP
                | irreversible::MIGRATION
        )
    })
}

// Измеритель работает от корня проекта, а команда может стартовать ниже.
// Вложенный репозиторий (в том числе gitfile, worktree или bare) поменял бы
// индекс. Повторяем проверку каждого предка и после согласия пользователя.
fn git_prefix(roots: &Roots, base: &Path) -> Option<String> {
    let relative = base.strip_prefix(&roots.project).ok()?;
    if relative.components().count() > 32 {
        return None;
    }
    let mut prefix = String::new();
    let mut dir = roots.project.clone();
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return None;
        };
        let name = name.to_str()?;
        if !literal(name) || name.contains([':', '\\']) || name.starts_with('.') {
            return None;
        }
        dir.push(name);
        if !paths::stat_checked(&checked(roots, &dir, ".")?)
            .ok()?
            .is_dir()
        {
            return None;
        }
        for marker in [".git", "HEAD"] {
            if !matches!(std::fs::symlink_metadata(dir.join(marker)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                return None;
            }
        }
        prefix.push_str(name);
        prefix.push('/');
    }
    Some(prefix)
}

fn git_op(roots: &Roots, subjects: &Subjects) -> Option<GitOperation> {
    let [seg] = subjects.segments.as_slice() else {
        return None;
    };
    if seg.has_subst
        || seg.unparsed
        || !seg.redirects.is_empty()
        || subjects.network
        || subjects.irreversible.as_slice() != [irreversible::GIT_RESET]
    {
        return None;
    }
    let mut args = seg.argv.iter().map(String::as_str);
    if args.next()? != "git" {
        return None;
    }
    let cwd = subjects.cwd.as_deref().unwrap_or(".");
    if !literal(cwd) {
        return None;
    }
    let mut base = checked(roots, &roots.project, cwd)?.path;
    let mut verb = args.next()?;
    let mut changes = 0;
    while verb == "-C" {
        changes += 1;
        if changes > 32 {
            return None;
        }
        let sub = args.next()?;
        if !literal(sub) {
            return None;
        }
        base = checked(roots, &base, sub)?.path;
        verb = args.next()?;
    }
    if base != roots.project && !matches!(verb, "restore" | "checkout") {
        return None;
    }
    let prefix = git_prefix(roots, &base)?;
    let args = args.collect::<Vec<_>>();
    match (verb, args.as_slice()) {
        ("restore" | "checkout", ["."] | ["--", "."]) => Some(if prefix.is_empty() {
            GitOperation::Restore
        } else {
            GitOperation::RestoreUnder(prefix)
        }),
        ("restore" | "checkout", ["--", names @ ..]) | ("restore", names) => {
            if names.is_empty() || names.len() > 32 {
                return None;
            }
            let mut selected = Vec::new();
            for &name in names {
                // Только точные имена из индекса. Никаких pathspec, опций или ссылок.
                let full = format!("{prefix}{name}");
                if !literal(name)
                    || name.contains([':', '\\'])
                    || name.split('/').any(|p| p.is_empty() || p == ".")
                    || selected
                        .iter()
                        .any(|s: &String| s.eq_ignore_ascii_case(&full))
                {
                    return None;
                }
                checked(roots, &base, name)?;
                selected.push(full);
            }
            Some(GitOperation::RestoreFiles(selected))
        }
        ("reset", ["--hard"] | ["--hard", "HEAD"]) => Some(GitOperation::ResetHead),
        ("clean", opts) => {
            let (mut force, mut dirs, mut ignored) = (false, false, false);
            for opt in opts {
                if *opt == "--force" && !force {
                    force = true;
                    continue;
                }
                for flag in opt.strip_prefix('-')?.chars() {
                    match flag {
                        'f' if !force => force = true,
                        'd' => dirs = true,
                        'x' => ignored = true,
                        _ => return None,
                    }
                }
            }
            force.then_some(GitOperation::Clean { dirs, ignored })
        }
        _ => None,
    }
}

pub(super) async fn bind(
    roots: &Arc<Roots>,
    subjects: &Subjects,
    cp: Option<&dyn Checkpointer>,
    trusted: bool,
    masker: Option<&za_secrets::SecretMasker>,
    tool: &dyn za_core::Tool,
    args: &Value,
) -> Option<(Value, Option<za_core::Migration>)> {
    if subjects.irreversible.contains(&irreversible::MIGRATION) {
        if !trusted
            || subjects.network
            || subjects.irreversible.as_slice() != [irreversible::MIGRATION]
        {
            return None;
        }
        let migration = tool.prepare_migration(Arc::clone(roots), args).await?;
        return Some((migration.impact.clone(), Some(migration)));
    }
    measure(roots, subjects, cp, trusted, masker)
        .await
        .map(|p| (p, None))
}

async fn measure(
    roots: &Arc<Roots>,
    subjects: &Subjects,
    cp: Option<&dyn Checkpointer>,
    trusted: bool,
    masker: Option<&za_secrets::SecretMasker>,
) -> Option<Value> {
    if !subjects.irreversible.contains(&irreversible::DELETE) {
        let run_roots = Arc::clone(roots);
        let request = subjects.clone();
        let op = tokio::task::spawn_blocking(move || git_op(&run_roots, &request))
            .await
            .ok()??;
        let impact = cp?.preview_git(trusted, op.clone()).await?;
        let roots = Arc::clone(roots);
        let names = impact
            .paths
            .iter()
            .take(12)
            .map(|p| super::mask_text(masker, p))
            .collect::<Vec<_>>();
        return tokio::task::spawn_blocking(move || {
            let mut present = Vec::new();
            let mut missing = 0;
            for p in &impact.paths {
                if !literal(p) || Path::new(p).is_absolute() || p.contains('\\') {
                    return None;
                }
                let path = checked(&roots, &roots.project, p)?;
                match paths::stat_checked(&path) {
                    Ok(_) => present.push((".".into(), p.clone())),
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            && !matches!(op, GitOperation::Clean { .. }) =>
                    {
                        missing += 1
                    }
                    _ => return None,
                }
            }
            let mut value = scan(&roots, present)?;
            value["kind"] = json!(match op {
                GitOperation::Clean { .. } => "clean",
                GitOperation::Restore
                | GitOperation::RestoreUnder(_)
                | GitOperation::RestoreFiles(_) => "restore",
                GitOperation::ResetHead => "reset",
            });
            value["git"] = json!(impact.fingerprint);
            value["missing"] = json!(missing);
            value["staged"] = json!(impact.staged);
            value["paths"] = json!(names);
            value["count"] = json!(impact.paths.len());
            Some(value)
        })
        .await
        .ok()?;
    }
    let targets = targets(subjects)?;
    let roots = Arc::clone(roots);
    tokio::task::spawn_blocking(move || scan(&roots, targets))
        .await
        .ok()?
}

fn literal(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with(['-', '~', '@'])
        && !word.contains([
            '*', '?', '[', ']', '{', '}', '$', '%', '|', '&', ';', ',', '(', ')', '\x60', '!', '<',
            '>', '#',
        ])
        && !word.chars().any(char::is_control)
        && !word.split(['/', '\\']).any(|s| s == "..")
}

fn targets(subjects: &Subjects) -> Option<Vec<(String, String)>> {
    let [seg] = subjects.segments.as_slice() else {
        return None;
    };
    if seg.has_subst
        || seg.unparsed
        || !seg.redirects.is_empty()
        || subjects.network
        || subjects
            .irreversible
            .iter()
            .any(|&v| v != irreversible::DELETE)
    {
        return None;
    }
    let cwd = subjects.cwd.as_deref().unwrap_or(".");
    if !literal(cwd) {
        return None;
    }
    let (cmd, args) = seg.argv.split_first()?;
    let ps = cfg!(windows);
    let name = cmd.to_ascii_lowercase();
    if !(if ps {
        matches!(
            name.as_str(),
            "remove-item" | "rm" | "ri" | "del" | "erase" | "rd" | "rmdir"
        )
    } else {
        cmd == "rm"
    }) {
        return None;
    }
    let mut operands = false;
    let mut paths = Vec::new();
    for word in args {
        if !operands && word.starts_with('-') {
            if ps {
                if !matches!(
                    word.to_ascii_lowercase().as_str(),
                    "-recurse" | "-force" | "-literalpath" | "-path" | "-r" | "-f"
                ) {
                    return None;
                }
            } else if word == "--" {
                operands = true
            } else if !matches!(word.as_str(), "--recursive" | "--force")
                && (word.len() < 2 || !word[1..].chars().all(|c| matches!(c, 'r' | 'R' | 'f')))
            {
                return None;
            }
            continue;
        }
        if !literal(word) || (ps && !paths.is_empty()) || paths.len() >= 64 {
            return None;
        }
        paths.push((cwd.to_owned(), word.clone()));
    }
    (!paths.is_empty()).then_some(paths)
}

fn checked(roots: &Roots, base: &Path, arg: &str) -> Option<paths::ResolvedPath> {
    let lex = paths::classify(base, arg).ok()?;
    let path = paths::resolve(roots, &lex, Access::Write).ok()?;
    (path.inside && !path.protected && path.path == lex.as_path()).then_some(path)
}

fn scan(roots: &Roots, targets: Vec<(String, String)>) -> Option<Value> {
    let until = Instant::now() + Duration::from_secs(5);
    let mut pending = Vec::<PathBuf>::new();
    for (cwd, arg) in targets {
        let base = checked(roots, &roots.project, &cwd)?;
        if !paths::stat_checked(&base).ok()?.is_dir() {
            return None;
        }
        let target = checked(roots, &base.path, &arg)?;
        if target.path == roots.project
            || pending
                .iter()
                .any(|p| p.starts_with(&target.path) || target.path.starts_with(p))
        {
            return None;
        }
        pending.push(target.path);
    }
    let mut hash = blake3::Hasher::new();
    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut bytes = 0u64;
    let mut buffer = [0; 16384];
    while let Some(p) = pending.pop() {
        if Instant::now() >= until || files + dirs >= 4096 {
            return None;
        }
        let file = checked(roots, &roots.project, p.to_str()?)?;
        let meta = paths::stat_checked(&file).ok()?;
        hash.update(p.as_os_str().as_encoded_bytes());
        hash.update(&[0]);
        if meta.is_dir() {
            hash.update(b"d");
            dirs += 1;
            let mut children = Vec::new();
            for entry in std::fs::read_dir(&p).ok()? {
                if files + dirs + pending.len() + children.len() >= 4096 || Instant::now() >= until
                {
                    return None;
                }
                children.push(entry.ok()?.path());
            }
            children.sort();
            pending.extend(children);
        } else if meta.is_file() {
            hash.update(b"f");
            files += 1;
            bytes = bytes.checked_add(meta.len())?;
            if bytes > 64 * 1024 * 1024 {
                return None;
            }
            hash.update(&meta.len().to_le_bytes());
            let mut f = paths::open_checked(&file, false).ok()?.take(meta.len() + 1);
            let mut total = 0;
            loop {
                if Instant::now() >= until {
                    return None;
                }
                let n = f.read(&mut buffer).ok()?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                hash.update(&buffer[..n]);
            }
            if total != meta.len() {
                return None;
            }
        } else {
            return None;
        }
    }
    Some(
        json!({"files":files,"dirs":dirs,"bytes":bytes,"digest":hash.finalize().to_hex().to_string()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_core::shell::{Dialect, segments};

    #[test]
    fn only_a_literal_operand_qualifies() {
        let parse = |cmd: &str| {
            let d = if cfg!(windows) {
                Dialect::PowerShell
            } else {
                Dialect::Bash
            };
            targets(&Subjects {
                segments: segments(cmd, d),
                irreversible: vec![irreversible::DELETE],
                ..Default::default()
            })
        };
        let good = if cfg!(windows) {
            "Remove-Item -Recurse -LiteralPath 'my files'"
        } else {
            "rm -rf -- 'my files'"
        };
        assert_eq!(parse(good).unwrap()[0].1, "my files");
        for bad in [
            "rm *",
            "rm ../outside",
            "cd a; rm b",
            "rm $HOME",
            "rm abc > log",
            "rm (echo foo)",
            "find . -delete",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn git_subdirectory_rechecks_each_ancestor_and_limits_scope() {
        let root = crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/za-agent-unit"),
            "git-subdir",
        );
        std::fs::create_dir_all(root.join("src/lib")).unwrap();
        let roots = Roots::boundary(&root).unwrap();
        for dialect in [Dialect::Bash, Dialect::PowerShell] {
            let parse = |cmd: &str| {
                git_op(
                    &roots,
                    &Subjects {
                        segments: segments(cmd, dialect),
                        irreversible: vec![irreversible::GIT_RESET],
                        ..Default::default()
                    },
                )
            };
            let command = "git -C src -C lib restore -- a.txt";
            assert!(parse(&format!("git {}restore .", "-C . ".repeat(33))).is_none());
            assert!(
                matches!(parse(command), Some(GitOperation::RestoreFiles(paths)) if paths == ["src/lib/a.txt"])
            );
            assert!(
                matches!(parse("git -C src checkout -- ."), Some(GitOperation::RestoreUnder(prefix)) if prefix == "src/")
            );
            for bad in [
                "git -C src reset --hard",
                "git -C src clean -fd",
                "git -C src restore -- ../other",
                "git -C src restore -- ':(top)a.txt'",
                "git -C other restore .",
                "git -C src restore -- a.txt A.txt",
            ] {
                assert!(parse(bad).is_none(), "{bad}");
            }
            for marker in ["src/.git", "src/lib/.git", "src/HEAD"] {
                std::fs::write(root.join(marker), b"nested").unwrap();
                assert!(parse(command).is_none(), "{marker}");
                std::fs::remove_file(root.join(marker)).unwrap();
            }
        }
    }

    #[test]
    fn measure_detects_changes_of_the_same_size() {
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("impact-{}", uuid::Uuid::now_v7()));
        let target = root.join("sample");
        let file = target.join("test.txt");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(&file, b"alpha").unwrap();
        let roots = Roots::boundary(&root).unwrap();
        let measure = |arg: &str| scan(&roots, vec![(".".into(), arg.into())]);
        let before = measure("sample").unwrap();
        assert_eq!(before["bytes"], 5);
        assert_eq!(before["dirs"], 1);
        assert_eq!(before["files"], 1);
        assert!(measure(".").is_none());
        assert!(measure("missing").is_none());
        assert!(measure("../outside").is_none());
        std::fs::write(&file, b"other").unwrap();
        assert_ne!(before, measure("sample").unwrap());
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(target).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
