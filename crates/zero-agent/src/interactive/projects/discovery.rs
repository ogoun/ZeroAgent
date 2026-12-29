//! Record direct launches and recover legacy projects from this profile only.
//! A bookmark grants neither trust nor memory access. No workspace search.
use super::{Result, catalog, home, open_catalog, run};
use rusqlite::{Connection, params};
use std::path::Path;

fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects(
           id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT UNIQUE NOT NULL);
         CREATE TABLE IF NOT EXISTS seen_journals(project TEXT PRIMARY KEY NOT NULL);",
    )?;
    Ok(())
}

pub(in crate::interactive) fn register_launch(home: &Path, current: &Path) -> Result<()> {
    let mut db = open_catalog(home)?;
    init(&db)?;
    let id = home::project_id(current)?;
    let mut seen: std::collections::HashSet<String> = db
        .prepare("SELECT project FROM seen_journals")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut paths = Vec::new();
    if seen.insert(id.clone()) {
        paths.push((
            id,
            current.to_str().ok_or("invalid project path")?.to_owned(),
        ));
    }
    // Never hold a write transaction while reading other journals or checking disks.
    if let Ok(entries) = std::fs::read_dir(home.join("projects")) {
        let mut legacy = Vec::new();
        for entry in entries.flatten() {
            let Ok(key) = entry.file_name().into_string() else {
                continue;
            };
            if key.len() != home::PROJECT_ID_LEN
                || !key.bytes().all(|c| c.is_ascii_hexdigit())
                || seen.contains(&key)
                || !entry.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let dir = entry.path();
            let Ok(meta) = dir.join(run::JOURNAL_FILE).symlink_metadata() else {
                continue;
            };
            if meta.is_file() {
                legacy.push((std::cmp::Reverse(meta.modified().ok()), key, dir));
            }
        }
        legacy.sort();
        for (_, key, dir) in legacy {
            // A missing disk or a locked/damaged journal must not hide other projects.
            let Ok(Some(path)) = za_store::ProjectStore::project_hint(&dir) else {
                continue;
            };
            let p = Path::new(&path);
            if p.is_absolute()
                && !path.chars().any(char::is_control)
                && p.is_dir()
                && run::canonical_project(p).is_ok_and(|real| real == p)
                && home::project_id(p).as_ref().ok() == Some(&key)
            {
                paths.push((key, path));
            }
        }
    }
    if !paths.is_empty() {
        let tx = db.transaction()?;
        for (key, path) in paths {
            if tx.execute(
                "INSERT OR IGNORE INTO seen_journals(project) VALUES(?1)",
                [key],
            )? == 1
            {
                tx.execute("INSERT INTO projects(path) SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM projects WHERE path=?1)",[path])?;
            }
        }
        tx.commit()?;
    }
    Ok(())
}

pub(super) fn forget(home: &Path, id: i64, path: &Path) -> Result<()> {
    let key = home::project_id(path).ok();
    let mut db = catalog(home)?;
    init(&db)?;
    let tx = db.transaction()?;
    if tx.execute(
        "DELETE FROM projects WHERE id=?1 AND path=?2",
        params![id, path.to_str()],
    )? != 1
    {
        return Err("Project changed".into());
    }
    if let Some(key) = key {
        tx.execute(
            "INSERT OR IGNORE INTO seen_journals(project) VALUES(?1)",
            [key],
        )?;
    }
    tx.commit()?;
    Ok(())
}
