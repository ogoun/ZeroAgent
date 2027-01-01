//! Project-local immutable output versions. The browser only gets opaque ids,
//! never a route that interprets model-written text as a file or URL.
mod tools;
use crate::secret::StoreSecrets;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{io::Read, path::Path};
pub(super) use tools::register;
use za_core::paths::{self, ResolvedPath};

pub(super) const MAX: u64 = 64 * 1024 * 1024;
pub(super) const PAGE: usize = 20;
type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Serialize, Clone)]
pub(crate) struct Item {
    pub id: String,
    pub path: String,
    pub title: String,
    pub digest: String,
    pub size: u64,
    pub version: i64,
    pub run: String,
    pub thread: String,
    pub created: i64,
}

fn open(home: &Path, project: &Path) -> Result<Connection> {
    let id = crate::home::project_id(project)?;
    let dir = paths::private_home_dir(home, "results")?;
    let file = dir.join(format!("{id}.db"));
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = dir.join(format!("{id}.db{suffix}"));
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(m) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes() & 0x400 != 0 {
                        return Err("unexpected link".into());
                    }
                }
                if !m.is_file() || !paths::single_link(&std::fs::File::open(path)?)? {
                    return Err("invalid result storage".into());
                }
            }
        }
    }
    let db = Connection::open(file)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS contents(digest TEXT PRIMARY KEY,bytes BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS items(
            seq INTEGER PRIMARY KEY, id TEXT UNIQUE NOT NULL, effect TEXT UNIQUE NOT NULL,
            path TEXT NOT NULL, title TEXT NOT NULL, digest TEXT NOT NULL REFERENCES contents,
            size INTEGER NOT NULL, version INTEGER NOT NULL, run TEXT NOT NULL,
            thread TEXT NOT NULL, created INTEGER NOT NULL, UNIQUE(path,version));
        CREATE INDEX IF NOT EXISTS thread_order ON items(thread,seq);
        CREATE TABLE IF NOT EXISTS placements(
            seq INTEGER PRIMARY KEY, effect TEXT UNIQUE NOT NULL, result TEXT NOT NULL REFERENCES items(id),
            run TEXT NOT NULL, thread TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS message_order ON placements(thread,run,seq);
        CREATE INDEX IF NOT EXISTS thread_results ON placements(thread,result);",
    )?;
    Ok(db)
}

const FIELDS: &str = "id,path,title,digest,size,version,run,thread,created";
fn item(row: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        digest: row.get(3)?,
        size: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(u64::MAX),
        version: row.get(5)?,
        run: row.get(6)?,
        thread: row.get(7)?,
        created: row.get(8)?,
    })
}

pub(super) fn list(
    home: &Path,
    project: &Path,
    thread: Option<&str>,
    offset: usize,
) -> Result<Vec<Item>> {
    let db = open(home, project)?;
    // Include re-displays from other threads once, plus any input files collected
    // without an inline preview. A re-display never creates another version.
    let mut q = db.prepare(&format!(
        "SELECT {FIELDS} FROM items
         WHERE ?1 IS NULL OR thread=?1 OR id IN
             (SELECT result FROM placements WHERE thread=?1)
         ORDER BY seq DESC LIMIT ?2 OFFSET ?3"
    ))?;
    Ok(
        q.query_map(params![thread, PAGE as i64, i64::try_from(offset)?], item)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    )
}

pub(super) fn metadata(home: &Path, project: &Path, id: &str) -> Result<Item> {
    Ok(open(home, project)?.query_row(
        &format!("SELECT {FIELDS} FROM items WHERE id=?1"),
        [id],
        item,
    )?)
}

pub(crate) fn read(
    home: &Path,
    project: &Path,
    id: &str,
    secrets: &StoreSecrets,
) -> Result<(Item, Vec<u8>)> {
    let db = open(home, project)?;
    let meta = db.query_row(
        &format!("SELECT {FIELDS} FROM items WHERE id=?1"),
        [id],
        item,
    )?;
    if meta.size > MAX || secrets.masker().mask(&meta.path) != meta.path {
        return Err("invalid result".into());
    }
    let bytes: Vec<u8> = db.query_row(
        "SELECT bytes FROM contents WHERE digest=?1 AND length(bytes)=?2",
        params![meta.digest, meta.size as i64],
        |r| r.get(0),
    )?;
    if blake3::hash(&bytes).to_hex().as_str() != meta.digest
        || secrets.checkpoint_filter().matches(&bytes)
    {
        return Err("unavailable result".into());
    }
    Ok((meta, bytes))
}

fn snapshot(p: &ResolvedPath, secrets: &StoreSecrets) -> Result<Vec<u8>> {
    if !p.inside || p.protected || !paths::stat_checked(p)?.is_file() {
        return Err("not a project file".into());
    }
    let f = paths::open_checked(p, false)?;
    let before = f.metadata()?;
    if !before.is_file() || before.len() > MAX || before.len() == 0 || !paths::single_link(&f)? {
        return Err("invalid size or link".into());
    }
    let mut bytes = Vec::new();
    (&f).take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len()
        || before.modified()? != f.metadata()?.modified()?
        || secrets.checkpoint_filter().matches(&bytes)
    {
        return Err("file changed or protected".into());
    }
    Ok(bytes)
}

struct New<'a> {
    path: &'a str,
    title: &'a str,
    run: &'a str,
    thread: &'a str,
    effect: &'a str,
    display: bool,
}
fn insert(home: &Path, project: &Path, n: New<'_>, bytes: &[u8]) -> Result<Item> {
    let mut db = open(home, project)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let find = format!("SELECT {FIELDS} FROM items WHERE effect=?1");
    if let Some(old) = tx.query_row(&find, [n.effect], item).optional()? {
        return Ok(old);
    }
    let digest = blake3::hash(bytes).to_hex().to_string();
    let id = uuid::Uuid::now_v7().simple().to_string();
    tx.execute(
        "INSERT OR IGNORE INTO contents VALUES(?1,?2)",
        params![digest, bytes],
    )?;
    tx.execute(
        "INSERT INTO items(id,effect,path,title,digest,size,version,run,thread,created)
        SELECT ?1,?2,?3,?4,?5,?6,coalesce(max(version),0)+1,?7,?8,?9 FROM items WHERE path=?3",
        params![
            id,
            n.effect,
            n.path,
            n.title,
            digest,
            bytes.len() as i64,
            n.run,
            n.thread,
            jiff::Timestamp::now().as_millisecond()
        ],
    )?;
    if n.display {
        tx.execute(
            "INSERT INTO placements(effect,result,run,thread) VALUES(?1,?2,?3,?4)",
            params![n.effect, id, n.run, n.thread],
        )?;
    }
    let meta = tx.query_row(&find, [n.effect], item)?;
    tx.commit()?;
    Ok(meta)
}

fn redisplay(
    home: &Path,
    project: &Path,
    effect: &str,
    id: &str,
    run: &str,
    thread: &str,
) -> Result<()> {
    open(home, project)?.execute(
        "INSERT OR IGNORE INTO placements(effect,result,run,thread) VALUES(?1,?2,?3,?4)",
        params![effect, id, run, thread],
    )?;
    Ok(())
}

// The caller has already checked project trust, the model endpoint and the
// conversation lineage. Only replay placements for those accepted turns.
pub(crate) fn placements(
    home: &Path,
    project: &Path,
    thread: &str,
    turns: &[(za_protocol::RunId, String, Option<String>)],
) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut result = std::collections::BTreeMap::new();
    if turns.is_empty() || !home.join("results").is_dir() {
        return Ok(result);
    }
    let db = open(home, project)?;
    let mut q =
        db.prepare("SELECT result FROM placements WHERE thread=?1 AND run=?2 ORDER BY seq")?;
    for (run, _, answer) in turns {
        if answer.is_none() {
            continue;
        }
        let run = run.to_string();
        let ids = q
            .query_map(params![thread, run], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if !ids.is_empty() {
            result.insert(run, ids);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_versions_are_atomic_and_project_scoped() {
        struct Folder(std::path::PathBuf);
        impl Folder {
            fn new() -> Self {
                let path = std::env::temp_dir().join(uuid::Uuid::now_v7().to_string());
                std::fs::create_dir(&path).unwrap();
                Self(path)
            }
            fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let (h, p, q) = (Folder::new(), Folder::new(), Folder::new());
        let put = |effect, thread, bytes: &[u8]| {
            insert(
                h.path(),
                p.path(),
                New {
                    path: "plot.png",
                    title: "graph",
                    thread,
                    run: "run",
                    effect,
                    display: thread != "inputs",
                },
                bytes,
            )
            .unwrap()
        };
        let first = put("a", "one", b"old");
        let replay = put("a", "one", b"other");
        assert_eq!(first.id, replay.id);
        let next = put("b", "two", b"new");
        assert_eq!(next.version, 2);
        let load = |dir: &Path| read(h.path(), dir, &first.id, &StoreSecrets::patterns_only());
        assert_eq!(load(p.path()).unwrap().1, b"old");
        assert!(load(q.path()).is_err());
        assert_eq!(list(h.path(), p.path(), Some("one"), 0).unwrap().len(), 1);
        assert_eq!(list(h.path(), p.path(), None, 0).unwrap()[0].id, next.id);
        let inputs = put("c", "inputs", b"intermediate");
        let run = za_protocol::RunId::new();
        let turns = [(run, String::new(), Some(String::new()))];
        assert_eq!(
            list(h.path(), p.path(), Some("inputs"), 0).unwrap()[0].id,
            inputs.id
        );
        let db = open(h.path(), p.path()).unwrap();
        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM placements WHERE result=?1",
                [&inputs.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(db);
        for effect in ["d", "e"] {
            redisplay(
                h.path(),
                p.path(),
                effect,
                &first.id,
                &run.to_string(),
                "three",
            )
            .unwrap();
        }
        let other = list(h.path(), p.path(), Some("three"), 0).unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].id, first.id);
        assert_eq!(
            placements(h.path(), p.path(), "three", &turns).unwrap()[&run.to_string()].len(),
            2
        );
        let hidden = [(run, String::new(), None)];
        assert!(
            placements(h.path(), p.path(), "three", &hidden)
                .unwrap()
                .is_empty()
        );
        assert!(
            placements(h.path(), p.path(), "one", &turns)
                .unwrap()
                .is_empty()
        );
        open(h.path(), p.path())
            .unwrap()
            .execute("UPDATE contents SET bytes=x'000000'", [])
            .unwrap();
        assert!(load(p.path()).is_err());
    }
}
