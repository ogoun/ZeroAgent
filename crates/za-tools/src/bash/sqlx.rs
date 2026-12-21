//! SEC-039. Только явный локальный SQLx из настроек оператора. При замере
//! программа не запускается. После согласия запускаем с фиксированными argv.
use super::{AgentHome, Args, BASH_DEFAULT_TIMEOUT_S, BASH_MAX_TIMEOUT_S, prepare};
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use za_core::{
    Access, BoxFuture, Migration, ToolOutput,
    paths::{self, Roots},
};
use za_jail::{CommandSpec, EnvMode, Exit, Runner};

pub(super) fn database<'a>(cmd: &'a str, cwd: Option<&str>) -> Option<&'a str> {
    let name = cmd.strip_prefix("sqlx migrate run --database-url sqlite://")?;
    if cwd.is_some_and(|s| s != ".")
        || name.len() > 240
        || name
            .split('/')
            .any(|p| p.is_empty() || p.starts_with(['.', '-']) || p.ends_with('.'))
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-'))
        || ![".db", ".sqlite", ".sqlite3"]
            .iter()
            .any(|e| name.ends_with(e))
    {
        return None;
    }
    Some(name)
}

fn inspect(roots: &Roots, name: &str) -> Option<(PathBuf, Value)> {
    let path = PathBuf::from(std::env::var_os("BFG_SQLX")?);
    let exe = if cfg!(windows) { "sqlx.exe" } else { "sqlx" };
    if !path.is_absolute() || path.file_name()? != exe {
        return None;
    }
    let lex = paths::classify(&roots.project, path.to_str()?).ok()?;
    let program = paths::resolve(roots, &lex, Access::Read).ok()?;
    if program.inside
        || program.protected
        || program.path != lex.as_path()
        || paths::sealed_place(roots, &program.path)
    {
        return None;
    }
    let mut file = paths::open_checked(&program, false).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > 128 * 1024 * 1024 || !paths::single_link(&file).ok()? {
        return None;
    }
    // SQLx CLI может искать .env в родительских папках. Не загружаем его
    // при запуске программы. Наличие проверяется без чтения содержимого.
    for dir in roots.project.ancestors() {
        if !matches!(std::fs::symlink_metadata(dir.join(".env")), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return None;
        }
    }
    let mut hasher = blake3::Hasher::new_derive_key("ZeroAgent SQLx executable v1");
    hasher.update(blake3::hash(program.path.to_str()?.as_bytes()).as_bytes());
    if std::io::copy(&mut file.by_ref().take(len + 1), &mut hasher).ok()? != len {
        return None;
    }
    let mut impact = crate::sqlx::for_approval(roots, name)?;
    impact["program"] = json!(hasher.finalize().to_hex().to_string());
    Some((program.path, impact))
}

pub(super) fn plan(
    roots: Arc<Roots>,
    args: &Value,
    home: AgentHome,
    runner: Arc<dyn Runner>,
) -> BoxFuture<'static, Option<Migration>> {
    let req = serde_json::from_value::<Args>(args.clone()).ok();
    Box::pin(async move {
        let req = req?;
        let name = database(&req.cmd, req.cwd.as_deref())?.to_owned();
        let timeout = req.timeout.unwrap_or(BASH_DEFAULT_TIMEOUT_S);
        if !(1..=BASH_MAX_TIMEOUT_S).contains(&timeout) {
            return None;
        }
        let url = format!("sqlite://{name}");
        let (program, impact, roots, name) = tokio::task::spawn_blocking(move || {
            let (program, impact) = inspect(&roots, &name)?;
            Some((program, impact, roots, name))
        })
        .await
        .ok()??;
        let expected = impact.clone();
        Some(Migration {
            impact,
            execute: Box::new(move |cx| {
                Box::pin(async move {
                    let setup = tokio::task::spawn_blocking(move || {
                        prepare(
                            &cx.project_dir,
                            None,
                            &cx.run.to_string(),
                            &cx.effect_key.file_stem(),
                            &home,
                        )
                    })
                    .await;
                    let Ok(Ok(prep)) = setup else {
                        return ToolOutput::error("SQLx working directory unavailable.");
                    };
                    let mut spec =
                        CommandSpec::new(program, prep.cwd, Duration::from_secs(timeout));
                    spec.args = ["migrate", "run", "--database-url", &url]
                        .into_iter()
                        .map(Into::into)
                        .collect();
                    spec.tmp_dir = Some(prep.tmp);
                    spec.leftover = prep.leftover;
                    spec.env_mode = EnvMode::Clear;
                    spec.capture_limit = 4096;
                    // В выводе SQLx возможны имена и SQL из проекта. Модели — только статус.
                    let ok = matches!(runner.run(spec).await, Ok(out) if out.exit == Exit::Code(0))
                        && tokio::task::spawn_blocking(move || {
                            crate::sqlx::confirmed(&roots, &name, &expected)
                        })
                        .await
                        .unwrap_or(false);
                    let mut result = if ok {
                        ToolOutput::ok(
                            "SQLx applied the approved versions. Migration history verified.",
                        )
                    } else {
                        ToolOutput::error(
                            "SQLx execution or history check failed. Check the database before retrying.",
                        )
                    };
                    result.command_ok = Some(ok);
                    result
                })
            }),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_literal_database_at_project_root() {
        let cmd = |s: &str| format!("sqlx migrate run --database-url sqlite://{s}");
        assert_eq!(database(&cmd("data/a.db"), None), Some("data/a.db"));
        assert!(database(&cmd("file.db"), Some("sub")).is_none());
        for path in [
            "../a.db",
            "/a.db",
            "data/.hidden.db",
            "x.db?mode=ro",
            "x%2Fa.db",
            "a.db && whoami",
            "$HOME/a.db",
            "a.db\n",
            "a.db --source a.db",
            "a.doc",
        ] {
            assert_eq!(database(&cmd(path), None), None);
        }
    }
}
