//! The catalogue contains user labels and opaque bookmarks only. Never accept
//! a path or a run ID from the browser to start or resume a conversation.
use super::*;
use rusqlite::{Connection, params};
use std::path::PathBuf;

fn database(home: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(home.join("projects.db"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS ui_threads(
        key TEXT PRIMARY KEY NOT NULL, project TEXT NOT NULL, name TEXT NOT NULL
    ); CREATE INDEX IF NOT EXISTS ui_threads_by_project ON ui_threads(project);",
    )?;
    Ok(db)
}

pub(super) fn exists(home: &Path, path: &Path, key: &str) -> io::Result<bool> {
    let project = project_id(path)?;
    database(home)
        .and_then(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM ui_threads WHERE project=? AND key=?)",
                params![project, key],
                |r| r.get(0),
            )
        })
        .map_err(io::Error::other)
}

type Directory = BTreeMap<String, Room>;

fn folder(rooms: &Directory, root: &Path, room: &str) -> Result<PathBuf, Code> {
    if room.is_empty() {
        return Ok(root.to_owned());
    }
    rooms
        .get(room)
        .filter(|r| !r.worker.is_finished())
        .map(|r| r.root.clone())
        .ok_or(Code::CONFLICT)
}

fn primary(rooms: &Directory, root: &Path, path: &Path) -> Result<String, Code> {
    if root == path {
        return Ok(String::new());
    }
    rooms
        .iter()
        .find(|(_, r)| r.root == path && r.app.session.thread.is_none() && !r.worker.is_finished())
        .map(|(key, _)| key.clone())
        .ok_or(Code::CONFLICT)
}

pub(super) fn list(app: &Shared, root: &Path, room: &str) -> Result<Value, Code> {
    let rooms = app
        .rooms
        .0
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let path = folder(&rooms, root, room)?;
    let main = primary(&rooms, root, &path)?;
    let session = if main.is_empty() {
        &app.session
    } else {
        &rooms[&main].app.session
    };
    let mut rows = vec![status(session, &main, &path)];
    let project = project_id(&path).map_err(|_| Code::CONFLICT)?;
    let db = database(&app.home).map_err(|_| Code::CONFLICT)?;
    let mut stmt = db
        .prepare("SELECT key,name FROM ui_threads WHERE project=? ORDER BY rowid")
        .map_err(|_| Code::CONFLICT)?;
    let names = stmt
        .query_map([project], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| Code::CONFLICT)?;
    for item in names {
        let (key, name) = item.map_err(|_| Code::CONFLICT)?;
        let mut row = match rooms
            .get(&key)
            .filter(|r| r.root == path && !r.worker.is_finished())
        {
            Some(r) => status(&r.app.session, &key, &path),
            None => json!({"room":key,"state":"saved","cursor":0,"thread":true}),
        };
        row["name"] = json!(name);
        rows.push(row);
    }
    Ok(json!({"rows":rows}))
}

pub(super) fn create(app: &Shared, root: &Path, room: &str, name: String) -> Result<Value, Code> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(Code::BAD_REQUEST);
    }
    let key = token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let path = folder(
        &*app
            .rooms
            .0
            .lock()
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
        root,
        room,
    )?;
    let project = project_id(&path).map_err(|_| Code::CONFLICT)?;
    let db = database(&app.home).map_err(|_| Code::CONFLICT)?;
    db.execute(
        "INSERT INTO ui_threads(key,project,name) VALUES(?,?,?)",
        params![key, project, name],
    )
    .map_err(|_| Code::CONFLICT)?;
    let result = start(app, &path, key.clone());
    if result.is_err() {
        let _ = db.execute("DELETE FROM ui_threads WHERE key=?", [key]);
    }
    result
}

fn start(app: &Shared, path: &Path, key: String) -> Result<Value, Code> {
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Code::BAD_REQUEST);
    }
    let selection = interactive::select_known(&app.home, path, 0).map_err(|_| Code::CONFLICT)?;
    let room = app
        .rooms
        .start_room(app, key, Some(selection), None, true)
        .map_err(|_| Code::CONFLICT)?;
    Ok(json!({"room":room}))
}

pub(super) fn open(app: &Shared, root: &Path, room: &str, key: String) -> Result<Value, Code> {
    let path = folder(
        &*app
            .rooms
            .0
            .lock()
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
        root,
        room,
    )?;
    start(app, &path, key)
}

pub(super) fn delete(
    app: &Shared,
    root: &Path,
    room: &str,
    key: String,
    cursor: u64,
) -> Result<Value, Code> {
    let mut rooms = app
        .rooms
        .0
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let path = folder(&rooms, root, room)?;
    let main = primary(&rooms, root, &path)?;
    // The primary worker owns the project scheduler and the launch endpoint.
    // Replace its conversation in place, keeping every other worker alive.
    if key == main {
        let session = if main.is_empty() {
            &app.session
        } else {
            &rooms[&main].app.session
        };
        session.reset_idle(cursor)?;
    } else {
        let project = project_id(&path).map_err(|_| Code::CONFLICT)?;
        let remove = || {
            let db = database(&app.home).map_err(|_| Code::CONFLICT)?;
            let n = db
                .execute(
                    "DELETE FROM ui_threads WHERE project=? AND key=?",
                    params![project, key],
                )
                .map_err(|_| Code::CONFLICT)?;
            if n == 1 { Ok(()) } else { Err(Code::CONFLICT) }
        };
        match rooms.get(&key).filter(|r| !r.worker.is_finished()) {
            Some(r) if r.root == path && r.app.session.thread.is_some() => {
                r.app.session.remove_idle(cursor, remove)?
            }
            None if cursor == 0 => remove()?,
            _ => return Err(Code::CONFLICT),
        }
        let removed = rooms.remove(&key);
        drop(rooms);
        if let Some(r) = removed {
            let _ = r.worker.join();
        }
    }
    Ok(json!({"room":main,"removed":key}))
}
