//! Реестр интерактивных проектов. Папка процесса не меняется.
//! Доверие не переносится. Список хранит пути и названия проектов.
mod discovery;
mod draft;
pub(super) use discovery::register_launch;
#[cfg(test)]
mod tests;
use super::copy;
use super::{Dialog, confirm, form_line, plain};
use crate::{home, run};
use draft::Draft;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use za_core::{
    Access,
    paths::{self, Roots},
};
use za_protocol::RunMode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Selection {
    pub path: PathBuf,
    pub(super) draft: Option<Draft>,
}

pub(crate) fn select_known(home: &Path, current: &Path, id: i64) -> Result<Selection> {
    if id == 0 {
        return Ok(Selection {
            path: current.to_owned(),
            draft: None,
        });
    }
    if id < 0 {
        return Err("Invalid project id".into());
    }
    let path = pick(home, current, &id.to_string())?;
    let path = resolve(home, current, path.to_str().ok_or("Invalid path")?, false)?;
    Ok(Selection { path, draft: None })
}

// The launch directory has display id 0, and a live room may be on a
// different page of the catalogue. Resolve the real bookmark in one snapshot.
pub(crate) fn saved_ids(home: &Path, paths: &[PathBuf]) -> Result<Vec<Option<String>>> {
    use rusqlite::OptionalExtension;
    let mut db = Connection::open_with_flags(
        home.join("projects.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(250))?;
    let tx = db.transaction()?;
    let mut select = tx.prepare("SELECT id FROM projects WHERE path=?1 AND id>0")?;
    let mut ids = Vec::with_capacity(paths.len());
    for path in paths {
        ids.push(
            select
                .query_row([path.to_str()], |row| row.get::<_, i64>(0))
                .optional()?
                .map(|id| id.to_string()),
        );
    }
    Ok(ids)
}

pub(crate) fn saved_path(home: &Path, id: &str, display: &str) -> Result<(i64, PathBuf)> {
    let id: i64 = id.parse()?;
    if id <= 0 {
        return Err("Invalid project id".into());
    }
    // An unavailable folder can still be removed. Never resolve a supplied
    // path on disk, nor treat the catalogue number as a path.
    let db = catalog(home)?;
    let path: String = db.query_row("SELECT path FROM projects WHERE id=?1", [id], |r| r.get(0))?;
    if plain(&path).chars().take(512).ne(display.chars()) {
        return Err("Project changed".into());
    }
    Ok((id, path.into()))
}

pub(crate) fn forget_saved(home: &Path, id: i64, path: &Path) -> Result<()> {
    discovery::forget(home, id, path)
}

fn open_catalog(home: &Path) -> Result<Connection> {
    std::fs::create_dir_all(home)?;
    let db = Connection::open(home.join("projects.db"))?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

// Keep first use and upgrades atomic with the operation that requested them.
// On Windows each autocommit can require a separate disk flush.
fn catalog_tx(db: &mut Connection) -> Result<rusqlite::Transaction<'_>> {
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects(
        id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT UNIQUE NOT NULL);
        CREATE TABLE IF NOT EXISTS project_names(
        project INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
        label TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS memory_disabled(path TEXT PRIMARY KEY NOT NULL);",
    )?;
    Ok(tx)
}

fn catalog(home: &Path) -> Result<Connection> {
    let mut db = open_catalog(home)?;
    catalog_tx(&mut db)?.commit()?;
    Ok(db)
}

// A veto, never an access grant. Keep it outside the repository so the
// switch does not affect other agents that share solution.toml.
pub(super) fn disconnected(home: &Path, path: &Path) -> Result<bool> {
    let file = home.join("projects.db");
    if !file.try_exists()? {
        return Ok(false);
    }
    let db = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !db.table_exists(None, "memory_disabled")? {
        return Ok(false);
    }
    let path = path.to_str().ok_or("invalid project path")?;
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM memory_disabled WHERE path=?1)",
        [path],
        |r| r.get(0),
    )?)
}

pub(super) fn disconnect(home: &Path, path: &Path, disabled: bool) -> Result<()> {
    let path = path.to_str().ok_or("invalid project path")?;
    let mut db = open_catalog(home)?;
    let tx = catalog_tx(&mut db)?;
    tx.execute(
        if disabled {
            "INSERT OR IGNORE INTO memory_disabled(path) VALUES(?1)"
        } else {
            "DELETE FROM memory_disabled WHERE path=?1"
        },
        [path],
    )?;
    tx.commit()?;
    Ok(())
}

fn entries(home: &Path) -> Result<Vec<(i64, PathBuf, Option<String>)>> {
    if !home.join("projects.db").is_file() {
        return Ok(vec![]);
    }
    let db = catalog(home)?;
    let mut stmt = db.prepare(
        "SELECT id,path,label FROM projects LEFT JOIN project_names ON project=id ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn name(p: &Path) -> &str {
    p.file_name().and_then(|n| n.to_str()).unwrap_or_default()
}

fn pick(home: &Path, current: &Path, key: &str) -> Result<PathBuf> {
    if key == "0" {
        return Ok(current.to_owned());
    }
    let mut matches = entries(home)?.into_iter().filter(|(i, p, label)| {
        if let Ok(id) = key.parse::<i64>() {
            *i == id
        } else {
            name(p) == key || label.as_deref() == Some(key)
        }
    });
    let (_, path, _) = matches.next().ok_or(copy(
        "Project not found. Open /projects.",
        "Проект не найден. Откройте /projects.",
    ))?;
    if matches.next().is_some() {
        return Err(copy(
            "Several projects have this name. Enter the number shown in /projects.",
            "У нескольких проектов такое имя. Укажите номер из /projects.",
        )
        .into());
    }
    Ok(path)
}

fn resolve(home: &Path, current: &Path, arg: &str, create: bool) -> Result<PathBuf> {
    if arg.trim().is_empty() || arg.chars().any(char::is_control) {
        return Err(copy(
            "Enter the path on a single line.",
            "Введите путь одной строкой.",
        )
        .into());
    }
    let roots = home::with_user_home(Roots::canonical(current, home)?).map_err(|_| {
        copy(
            "Could not resolve the home directory.",
            "Не удалось установить границы домашней папки.",
        )
    })?;
    let lex = paths::classify(&roots.project, arg)?;
    let resolved = paths::resolve(&roots, &lex, Access::Write)?;
    let path = resolved.path;
    if resolved.protected
        || lex.as_path() != path
        || path.components().any(|c| {
            let v = c.as_os_str().to_string_lossy();
            [".git", ".zeroaimemory", ".zero-agent"]
                .iter()
                .any(|a| v.eq_ignore_ascii_case(a))
        })
    {
        return Err(copy(
            "Protected or linked path. Enter the direct path to a folder.",
            "Защищённый путь или ссылка. Укажите прямой путь к папке.",
        )
        .into());
    }
    if create {
        if path.try_exists()? || !path.parent().is_some_and(Path::is_dir) {
            return Err(copy(
                "Choose a new folder under an existing directory.",
                "Нужна новая папка в существующем каталоге.",
            )
            .into());
        }
    } else if !path.is_dir() {
        return Err(copy("Folder not found.", "Папка не найдена.").into());
    }
    Ok(path)
}

fn status(home: &Path, path: &Path) -> String {
    let Ok(dir) = run::journal_dir(home, path) else {
        return copy("unavailable", "недоступен").into();
    };
    if !dir.join(run::JOURNAL_FILE).is_file() {
        return copy("no tasks", "нет задач").into();
    }
    match za_store::progress::read(&dir, None, None, 1) {
        Ok(Some(info)) => info
            .agents
            .iter()
            .find(|a| a.id == info.root)
            .map(|a| format!("{:?} · {}", a.status, a.id))
            .unwrap_or_default(),
        Ok(None) => copy("no tasks", "нет задач").into(),
        Err(_) => copy("status unavailable", "состояние недоступно").into(),
    }
}

/// The UI lists only registered local folders. Opening and asking still go
/// through pick/resolve and the original trust prompt, including after reload.
pub(crate) fn overview(
    home: &Path,
    current: &Path,
    page: u16,
    general: bool,
) -> Result<serde_json::Value> {
    const SIZE: u16 = 10;
    let file = home.join("projects.db");
    let mut list = Vec::new();
    if page == 0 {
        list.push((0, current.to_path_buf(), None::<String>));
    }
    if file.try_exists()? {
        let db = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_millis(250))?;
        let names: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_names')",
            [], |r| r.get(0),
        )?;
        let mut stmt = db.prepare(if names {
            "SELECT id,path,label FROM projects LEFT JOIN project_names ON project=id
             WHERE id>0 AND path<>?1 ORDER BY id LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id,path,NULL FROM projects WHERE id>0 AND path<>?1 ORDER BY id LIMIT ?2 OFFSET ?3"
        })?;
        let entries = stmt.query_map(
            rusqlite::params![
                current.to_string_lossy(),
                SIZE + 1,
                i64::from(page) * i64::from(SIZE)
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )?;
        list.extend(entries.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    let limit = usize::from(SIZE) + usize::from(page == 0);
    let more = list.len() > limit;
    let rows = list
        .into_iter()
        .take(limit)
        .map(|(id, path, label)| {
            let available =
                resolve(home, current, path.to_str().unwrap_or_default(), false).is_ok();
            let status = if available {
                match run::existing_journal(home, &path) {
                    Ok(dir) => za_store::progress::project_status(&dir).map_err(|_| ()),
                    Err(run::RunError::NoJournal(_)) => Ok(None),
                    Err(_) => Err(()),
                }
            } else {
                Err(())
            };
            let attention = status.as_ref().ok().and_then(|r| r.as_ref()).and_then(|r| r.attention);
            let state = match status {
                Ok(Some(s)) => serde_json::json!(s.latest),
                Ok(None) => serde_json::json!("empty"),
                Err(()) => serde_json::json!("unavailable"),
            };
            let next = if available {
                crate::schedule::nearest(home, &path)
            } else {
                Ok(None)
            };
            let label = plain(label.as_deref().unwrap_or_else(|| name(&path)));
            serde_json::json!({
                "id": id.to_string(), "state": state, "available": available, "attention": attention,
                "project":if available {home::project_id(&path).ok()}else{None},
                "scheduleError": next.is_err(), "next": next.ok().flatten(),
                "label": label.chars().take(128).collect::<String>(),
                "path": plain(&path.to_string_lossy()).chars().take(512).collect::<String>()
            })
        })
        .collect::<Vec<_>>();
    Ok(serde_json::json!({"rows":rows,"more":more,"general":general}))
}

fn list(home: &Path, current: &Path) -> Result<()> {
    notice!(
        "Current project @0  {}  ·  {}",
        "Текущий проект @0  {}  ·  {}",
        plain(&current.to_string_lossy()),
        status(home, current)
    );
    for (id, p, label) in entries(home)? {
        let state = if resolve(home, current, p.to_str().unwrap_or_default(), false).is_ok() {
            status(home, &p)
        } else {
            copy("unavailable", "недоступен").into()
        };
        let label = label.map_or_else(String::new, |s| format!("{}  ·  ", plain(&s)));
        eprintln!("@{id}  {label}{}  ·  {state}", plain(&p.to_string_lossy()));
    }
    notice!(
        "/project here to set up this folder, /project open to select another, /project new to create one, /project draft to set up a new project, /project NUMBER to switch, @NUMBER question for read-only access.",
        "/project here — настроить текущую папку, /project open — выбрать другую, /project new — создать, /project draft — настроить новый проект, /project НОМЕР — перейти, @НОМЕР вопрос — только чтение."
    );
    Ok(())
}

pub(super) fn select(home: &Path, current: &Path, command: &str) -> Result<Option<Selection>> {
    let arg = command.strip_prefix("/project").unwrap_or_default().trim();
    if command == "/projects" || arg == "list" {
        list(home, current)?;
        return Ok(None);
    }
    if let Some(key) = arg.strip_prefix("forget ") {
        let id: i64 = key.trim().parse().map_err(|_| {
            copy(
                "Enter a number from /projects.",
                "Введите номер из /projects.",
            )
        })?;
        let path = pick(home, current, &id.to_string())?;
        eprintln!("{}", plain(&path.to_string_lossy()));
        if id > 0
            && confirm(copy(
                "Remove from the list? Files and history will be kept.",
                "Убрать из списка? Файлы и журнал сохранятся.",
            ))? == Some(true)
        {
            discovery::forget(home, id, &path)?;
        }
        return Ok(None);
    }
    let (action, supplied) = match arg.split_once(' ') {
        Some((action @ ("new" | "draft"), path)) => (action, Some(path.trim())),
        _ => (arg, None),
    };
    let template = matches!(action, "draft" | "here");
    let register = template || matches!(action, "new" | "open");
    let target = match action {
        "here" => current.to_owned(),
        "new" | "draft" if supplied.is_some() => PathBuf::from(supplied.unwrap_or_default()),
        "new" | "open" | "draft" => {
            let Some(s) = form_line(if template {
                copy(
                    "Enter . for this folder or a new folder path [Enter to cancel] > ",
                    "Введите . для текущей папки или путь новой папки [Enter — отмена] > ",
                )
            } else if action == "new" {
                copy(
                    "New folder path [Enter to cancel] > ",
                    "Путь новой папки [Enter — отмена] > ",
                )
            } else {
                copy(
                    "Existing folder path [Enter to cancel] > ",
                    "Путь существующей папки [Enter — отмена] > ",
                )
            })?
            .filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            PathBuf::from(s)
        }
        "" => {
            list(home, current)?;
            let Some(key) = form_line(copy(
                "Project number [Enter to cancel] > ",
                "Номер проекта [Enter — отмена] > ",
            ))?
            .filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            pick(home, current, &key)?
        }
        key => pick(home, current, key)?,
    };
    let here = template && (target == Path::new(".") || target == current);
    let create = !here && matches!(action, "new" | "draft");
    let target = if here { current } else { target.as_path() };
    let arg = target.to_str().ok_or(copy(
        "The path must be valid UTF-8.",
        "Путь должен быть в UTF-8.",
    ))?;
    let path = resolve(home, current, arg, create)?;
    let destination = path.to_str().ok_or(copy(
        "The path must be valid UTF-8.",
        "Путь должен быть в UTF-8.",
    ))?;
    let draft = if template {
        let Some(draft) = Draft::prepare(&path, here)? else {
            return Ok(None);
        };
        Some(draft)
    } else {
        notice!(
            "Project  {}\nDirectory  {}",
            "Проект  {}\nКаталог  {}",
            plain(name(&path)),
            plain(destination)
        );
        None
    };
    if create && draft.is_none() {
        notice!(
            "Empty local folder. Use /memory init to connect a solution and /schedule add to schedule a task.",
            "Пустая папка на этом компьютере. Подключить решение можно через /memory init, задания — /schedule add."
        )
    }
    if !register {
        return Ok(Some(Selection { path, draft }));
    }
    {
        let question = if here {
            copy(
                "Save this project in the current folder and add it to the project list?",
                "Сохранить проект в текущей папке и добавить его в список проектов?",
            )
        } else if create {
            copy(
                "Create the folder, save both paths and switch projects?",
                "Создать папку, сохранить оба пути в списке и перейти?",
            )
        } else {
            copy(
                "Save both paths and switch projects?",
                "Сохранить оба пути в списке и перейти?",
            )
        };
        if confirm(question)? != Some(true) {
            return Ok(None);
        }
    }
    if resolve(home, current, arg, create)? != path {
        return Err(copy("The path changed.", "Путь изменился.").into());
    }
    register_project(home, current, &path, create, draft.as_ref(), None)?;
    Ok(Some(Selection { path, draft }))
}

pub(super) async fn question(
    home: &Path,
    current: &Path,
    key: &str,
    text: &str,
    model: Option<String>,
) -> Result<()> {
    let path = pick(home, current, key)?;
    let path = resolve(
        home,
        current,
        path.to_str().ok_or(copy(
            "The path must be valid UTF-8.",
            "Путь должен быть в UTF-8.",
        ))?,
        false,
    )?;
    if text.is_empty() {
        return Err(copy(
            "Enter a question after the project name or number.",
            "Введите вопрос после имени или номера проекта.",
        )
        .into());
    }
    notice!(
        "Read only  {}",
        "Только чтение  {}",
        plain(&path.to_string_lossy())
    );
    let mut dialog = Dialog {
        targeted: true,
        mode: RunMode::ReadOnly,
        ..Default::default()
    };
    if super::trust(home, &path, true, &mut dialog.history).await? != Some(true) {
        return Ok(());
    }
    let args = run::RunArgs {
        project: path,
        action: run::RunAction::New(run::NewRunArgs {
            attachment: None,
            task: text.to_owned(),
            model,
            run_mode: RunMode::ReadOnly,
            max_wait: None,
            work: None,
            review: None,
            work_mode: None,
            tier: None,
        }),
        memory_mode: crate::memory::MemoryMode::Off,
        budget: Default::default(),
        grants: Vec::new(),
        final_only: false,
        crash: None,
        checkpoint_timeout: None,
        hooks: Default::default(),
    };
    Box::pin(run::run_once(home, args, Some(&mut dialog))).await?;
    if dialog.paused.is_some() {
        notice!(
            "The task is on hold in the selected project. Open it and enter /resume.",
            "Задача отложена в выбранном проекте. Откройте его и введите /resume."
        );
    }
    Ok(())
}

fn register_project(
    home: &Path,
    current: &Path,
    path: &Path,
    create: bool,
    draft: Option<&Draft>,
    default_parent: Option<&str>,
) -> Result<()> {
    let current_name = current.to_str().ok_or("invalid path")?;
    let destination = path.to_str().ok_or("invalid path")?;
    let mut db = open_catalog(home)?;
    let tx = catalog_tx(&mut db)?;
    for p in [current_name, destination] {
        tx.execute("INSERT INTO projects(path) SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM projects WHERE path=?1)",[p])?;
    }
    if create {
        std::fs::create_dir(path)?;
    }
    if resolve(home, current, destination, false)? != path {
        return Err(copy("The path changed.", "Путь изменился.").into());
    }
    if let Some(draft) = draft {
        tx.execute("INSERT OR REPLACE INTO project_names(project,label) SELECT id,?2 FROM projects WHERE path=?1",rusqlite::params![destination, draft.name])?;
        draft.write_basis(home, path).map_err(|e| {
            message!(
                "Could not save the project template. {e}",
                "Не удалось сохранить основу проекта. {e}"
            )
        })?;
    }
    if let Some(parent) = default_parent {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS project_defaults(id INTEGER PRIMARY KEY,parent TEXT NOT NULL)")?;
        tx.execute(
            "INSERT OR REPLACE INTO project_defaults(id,parent) VALUES(1,?1)",
            [parent],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn default_parent(home: &Path, root: &Path) -> String {
    let saved = Connection::open_with_flags(
        home.join("projects.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .and_then(|db| {
        db.query_row(
            "SELECT parent FROM project_defaults WHERE id=1",
            [],
            |row| row.get::<_, String>(0),
        )
    })
    .ok();
    saved.unwrap_or_else(|| run::display_path(root.parent().unwrap_or(root)))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewProject {
    parent: String,
    name: String,
    remember: bool,
    memory: bool,
    readme: bool,
    mode: RunMode,
    model: Option<String>,
}
pub(crate) fn create_project(
    home: &Path,
    current: &Path,
    input: NewProject,
    models: &serde_json::Value,
) -> Result<Selection> {
    let NewProject {
        parent,
        name,
        remember,
        memory,
        readme,
        mode,
        model,
    } = input;
    let mask = za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
    if name.trim() != name
        || name.is_empty()
        || name.chars().count() > 120
        || name.chars().any(char::is_control)
        || name.contains(['/', '\\', ':'])
        || name.ends_with('.')
        || mask.mask(&name).as_ref() != name
        || !Path::new(&parent).is_absolute()
        || mode == RunMode::Unattended
        || !super::MODES.contains(&mode)
        || model.as_ref().is_some_and(|id| {
            !models["rows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["id"].as_str() == Some(id)))
        })
    {
        return Err("invalid project settings".into());
    }
    let dest = Path::new(&parent).join(&name);
    let path = resolve(home, current, dest.to_str().ok_or("invalid path")?, true)?;
    if path.file_name() != Some(std::ffi::OsStr::new(&name)) {
        return Err("invalid name".into());
    }
    let draft = Draft::configured(name, readme, memory, mode, model);
    register_project(
        home,
        current,
        &path,
        true,
        Some(&draft),
        remember.then_some(parent.as_str()),
    )?;
    Ok(Selection {
        path,
        draft: Some(draft),
    })
}
