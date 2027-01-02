//! The controller identity and each node are protected separately. Only the
//! directory (alias, pin digest, timestamps and index keys) is searchable.
//! No request can authorize from an index: the protected row is read again
//! under BEGIN IMMEDIATE and the exact credential and grant are checked there.
use super::{CONTROLLER, Controller, Error, Result, now, protect};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Params, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, io::Read, path::Path, sync::Mutex, time::Duration};
use za_operator::{Listener, Record, Request, Response, Status};
use zeroize::Zeroizing;

const SCHEMA: &str = "
    CREATE TABLE identity(id INTEGER PRIMARY KEY CHECK(id=1), body BLOB NOT NULL);
    CREATE TABLE nodes(
        name TEXT PRIMARY KEY, binding TEXT NOT NULL UNIQUE,
        expires INTEGER, seen INTEGER, alert INTEGER NOT NULL, body BLOB NOT NULL
    );
    CREATE UNIQUE INDEX aliases ON nodes(name COLLATE NOCASE);
    CREATE INDEX tickets ON nodes(expires) WHERE expires IS NOT NULL;
    CREATE INDEX alerts ON nodes(name) WHERE alert=1;
    CREATE TABLE access(
        project BLOB NOT NULL, name TEXT NOT NULL REFERENCES nodes(name) ON DELETE CASCADE,
        PRIMARY KEY(project,name)
    ) WITHOUT ROWID;
    CREATE INDEX by_node ON access(name);
    PRAGMA user_version=1;
";

fn storage<T>(_: T) -> Error {
    Error::Storage
}

fn seal<T: Serialize>(v: &T) -> Result<Zeroizing<Vec<u8>>> {
    let raw = Zeroizing::new(serde_json::to_vec(v).map_err(storage)?);
    protect(&raw, true)
}
fn unseal<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(&protect(bytes, false)?).map_err(storage)
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(storage)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(storage)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")
        .map_err(storage)?;
    Ok(db)
}

fn database(path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        _ => return Err(Error::Storage),
    };
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o077 != 0 {
        return Err(Error::Storage);
    }
    let mut header = [0; 16];
    if metadata.len() < header.len() as u64 {
        return Err(Error::Storage);
    }
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(storage)?;
    Ok(&header == b"SQLite format 3\0")
}

// The same lock as the old compare-and-replace writer. Build a complete,
// closed database next to the original, then publish it with one rename.
fn initialize(home: &Path, path: &Path, create: bool) -> Result<()> {
    let lock = CONTROLLER.lock(home).map_err(storage)?;
    lock.lock().map_err(storage)?;
    if database(path)? {
        return Ok(());
    }
    let mut hub: Controller = match CONTROLLER.read(home).map_err(storage)? {
        Some(bytes) => unseal(&Zeroizing::new(bytes))?,
        None if create => Controller::new()?,
        None => return Err(Error::Storage),
    };
    let (tmp, file) = CONTROLLER.temporary(home).map_err(storage)?;
    drop(file);
    let result = (|| {
        let mut db = connect(&tmp)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(SCHEMA).map_err(storage)?;
        for (name, record) in hub.take_records() {
            write_row(&tx, &name, &record)?;
            sync_projects(&tx, &name, &record)?;
        }
        tx.execute("INSERT INTO identity VALUES(1,?)", [seal(&hub)?.as_slice()])
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
        db.close().map_err(storage)?;
        fs::rename(&tmp, path).map_err(storage)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn write_row(db: &Connection, name: &str, record: &Record) -> Result<()> {
    let status = record.status(name);
    let alert = status.last_seen.is_some() && !record.warnings().is_empty();
    let data = seal(&(name, record))?;
    db.execute(
        "INSERT INTO nodes VALUES(?,?,?,?,?,?)
        ON CONFLICT(name) DO UPDATE SET binding=excluded.binding, expires=excluded.expires,
        seen=excluded.seen, alert=excluded.alert, body=excluded.body",
        params![
            name,
            status.binding,
            status
                .expires
                .map(i64::try_from)
                .transpose()
                .map_err(storage)?,
            status
                .last_seen
                .map(i64::try_from)
                .transpose()
                .map_err(storage)?,
            alert,
            data.as_slice()
        ],
    )
    .map_err(|e| {
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
            Error::Invitation
        } else {
            Error::Storage
        }
    })?;
    Ok(())
}

fn sync_projects(db: &Connection, name: &str, record: &Record) -> Result<()> {
    db.execute("DELETE FROM access WHERE name=?", [name])
        .map_err(storage)?;
    for project in record.projects() {
        db.execute(
            "INSERT INTO access VALUES(?,?)",
            params![blake3::hash(project.as_bytes()).as_bytes(), name],
        )
        .map_err(storage)?;
    }
    Ok(())
}

pub(super) struct Registry {
    db: Connection,
    identity: Controller,
}

impl Registry {
    pub fn open(home: &Path, create: bool) -> Result<Self> {
        let path = CONTROLLER.path(home);
        if !database(&path)? {
            if !create && !CONTROLLER.exists(home) {
                return Err(Error::Storage);
            }
            initialize(home, &path, create)?;
        }
        let db = connect(&path)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(storage)?;
        if version != 1 {
            return Err(Error::Storage);
        }
        let raw: Vec<u8> = db
            .query_row("SELECT body FROM identity WHERE id=1", [], |r| r.get(0))
            .map_err(storage)?;
        let identity = unseal(&Zeroizing::new(raw))?;
        db.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(storage)?;
        Ok(Self { db, identity })
    }

    fn select(&self, filter: &str, args: impl Params) -> Result<Controller> {
        let mut hub = self.identity.empty_view();
        let mut stmt = self
            .db
            .prepare(&format!(
                "SELECT name,binding,body FROM nodes WHERE {filter}"
            ))
            .map_err(storage)?;
        let mut rows = stmt.query(args).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let name: String = row.get(0).map_err(storage)?;
            let binding: String = row.get(1).map_err(storage)?;
            let raw: Vec<u8> = row.get(2).map_err(storage)?;
            let (alias, record): (String, Record) = unseal(&Zeroizing::new(raw))?;
            if alias != name || record.status(&name).binding != binding {
                return Err(Error::Storage);
            }
            hub.attach(name, record);
        }
        Ok(hub)
    }

    // Fingerprints never enter the node directory or model. Retain the SSH
    // trust decision across node revocations, without storing addresses.
    pub fn ssh_key(
        &self,
        address: std::net::SocketAddr,
        fingerprint: &str,
        confirm: bool,
    ) -> Result<bool> {
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS ssh_keys(endpoint BLOB PRIMARY KEY, digest BLOB NOT NULL) WITHOUT ROWID;").map_err(storage)?;
        let endpoint = blake3::hash(address.to_string().as_bytes());
        let digest = blake3::hash(fingerprint.as_bytes());
        if confirm {
            self.db
                .execute(
                    "INSERT OR IGNORE INTO ssh_keys VALUES (?,?)",
                    params![endpoint.as_bytes(), digest.as_bytes()],
                )
                .map_err(storage)?;
        }
        let stored: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT digest FROM ssh_keys WHERE endpoint=?",
                [endpoint.as_bytes()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        match stored {
            Some(data) if data.as_slice() == digest.as_bytes() => Ok(true),
            None if !confirm => Ok(false),
            _ => Err(Error::Untrusted),
        }
    }

    pub fn node(&self, name: &str) -> Result<Controller> {
        self.select("name=?", [name])
    }

    // A timing hint only. The queue checks the sealed identity, permissions
    // and contact time under its write lock. Don't open every protected row
    // in the fleet once per second while waiting for a few workers.
    pub(super) fn contacts(&self, targets: &[(String, String)]) -> Result<Vec<u64>> {
        let mut stmt = self
            .db
            .prepare("SELECT seen FROM nodes WHERE name=? AND binding=? AND seen IS NOT NULL")
            .map_err(storage)?;
        targets
            .iter()
            .map(|(name, binding)| {
                let seen: i64 = stmt
                    .query_row([name, binding], |row| row.get(0))
                    .optional()
                    .map_err(storage)?
                    .ok_or(Error::Changed)?;
                u64::try_from(seen).map_err(storage)
            })
            .collect()
    }

    // Tags are protected with the record. Only open the enrolled rows on an
    // explicit operator request. Never send the directory to the model.
    pub(super) fn enrolled(&self) -> Result<Controller> {
        self.select("seen IS NOT NULL", [])
    }
    pub(super) fn has_enrolled(&self) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE seen IS NOT NULL)",
                [],
                |r| r.get(0),
            )
            .map_err(storage)
    }
    pub fn project(&self, project: &str) -> Result<Controller> {
        self.select(
            "name IN (SELECT name FROM access WHERE project=?)",
            [blake3::hash(project.as_bytes()).as_bytes()],
        )
    }
    pub fn alerts(&self) -> Result<Controller> {
        self.select("alert=1", [])
    }

    pub fn list(&self) -> Result<Vec<Status>> {
        fn time(v: Option<i64>) -> rusqlite::Result<Option<u64>> {
            v.map(|t| u64::try_from(t).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, t)))
                .transpose()
        }
        let mut stmt = self
            .db
            .prepare("SELECT name,binding,expires,seen FROM nodes ORDER BY name")
            .map_err(storage)?;
        stmt.query_map([], |r| {
            Ok(Status {
                name: r.get(0)?,
                binding: r.get(1)?,
                expires: time(r.get(2)?)?,
                last_seen: time(r.get(3)?)?,
            })
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
    }

    pub(super) fn directory(&self) -> Result<Controller> {
        self.select("1", [])
    }

    pub(super) fn rename(&self, name: &str, binding: &str, new_name: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        let mut hub = self.directory()?;
        hub.rename(name, binding, new_name)?;
        let record = hub.take_records().remove(new_name).ok_or(Error::Changed)?;
        // The sealed body authenticates the alias as well. Recreate both the
        // row and its cascading project index in the same transaction.
        tx.execute("DELETE FROM nodes WHERE name=?", [name])
            .map_err(storage)?;
        write_row(&tx, new_name, &record)?;
        sync_projects(&tx, new_name, &record)?;
        tx.commit().map_err(storage)
    }

    /// The UI snapshot must still describe the protected records under the
    /// write lock. Group membership and its inherited mode change together.
    pub(super) fn manage(
        &self,
        edit: impl FnOnce(&mut Controller) -> Result<Vec<String>>,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        let mut hub = self.enrolled()?;
        let names = edit(&mut hub)?;
        let mut records = hub.take_records();
        for name in names {
            let record = records.remove(&name).ok_or(Error::Changed)?;
            write_row(&tx, &name, &record)?;
        }
        tx.commit().map_err(storage)
    }

    pub fn issue(&mut self, name: &str, at: u64) -> Result<(Zeroizing<String>, String)> {
        self.issue_via(name, at, None)
    }
    pub fn issue_via(
        &mut self,
        name: &str,
        at: u64,
        route: Option<za_operator::RelayRoute>,
    ) -> Result<(Zeroizing<String>, String)> {
        let mut hub = self.identity.empty_view();
        let ticket = hub.invite_via(name, at, route)?;
        let record = hub.take_records().remove(name).ok_or(Error::Invitation)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        tx.execute(
            "DELETE FROM nodes WHERE expires<=?",
            [i64::try_from(at).map_err(storage)?],
        )
        .map_err(storage)?;
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE name=? COLLATE NOCASE)",
                [name],
                |r| r.get::<_, bool>(0),
            )
            .map_err(storage)?
        {
            return Err(Error::Name);
        }
        write_row(&tx, name, &record)?;
        tx.commit().map_err(storage)?;
        Ok((ticket, record.status(name).binding))
    }

    /// Re-read all grants and selected bindings under the same lock as the writes.
    /// No worker sees a partially committed group.
    pub(super) fn dispatch<T>(
        &self,
        project: Option<&str>,
        node: &str,
        effect: Option<&str>,
        apply: impl FnOnce(&mut Controller) -> Result<(T, Vec<String>)>,
    ) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        // Same transaction as the queue writes. A crash before commit frees
        // the key. After commit even expiry, cancellation and history rotation
        // cannot allow a second dispatch. Never persist output or credentials.
        if let Some(key) = effect {
            if key.is_empty() {
                return Err(Error::Job);
            }
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS dispatched(effect BLOB PRIMARY KEY) WITHOUT ROWID",
            )
            .map_err(storage)?;
            let digest = blake3::hash(key.as_bytes());
            if tx
                .execute(
                    "INSERT INTO dispatched VALUES(?) ON CONFLICT(effect) DO NOTHING",
                    [digest.as_bytes()],
                )
                .map_err(storage)?
                != 1
            {
                return Err(Error::Duplicate);
            }
        }
        let mut hub = match project {
            Some(project) => self.project(project)?,
            None => self.node(node)?,
        };
        let (value, changed) = apply(&mut hub)?;
        let mut records = hub.take_records();
        for name in changed {
            let record = records.remove(&name).ok_or(Error::Job)?;
            write_row(&tx, &name, &record)?;
        }
        tx.commit().map_err(storage)?;
        Ok(value)
    }

    pub fn change<T>(
        &self,
        name: &str,
        update: impl FnOnce(&mut Controller) -> Result<T>,
    ) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        let mut hub = self.node(name)?;
        let value = update(&mut hub)?;
        if let Some(record) = hub.take_records().remove(name) {
            write_row(&tx, name, &record)?;
            sync_projects(&tx, name, &record)?;
        } else {
            tx.execute("DELETE FROM nodes WHERE name=?", [name])
                .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        Ok(value)
    }

    /// One durable commit for all requests that arrived during the previous
    /// write. Rejected requests do not modify any other node. On a storage
    /// error roll back the batch and send no acknowledgement.
    pub fn commit_contacts(&self, requests: Vec<Request>) -> Result<Vec<Result<Response>>> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(storage)?;
        let mut responses = Vec::with_capacity(requests.len());
        for request in requests {
            let response = self.authorize(request);
            if matches!(response, Err(Error::Storage)) {
                return Err(Error::Storage);
            }
            responses.push(response);
        }
        tx.commit().map_err(storage)?;
        Ok(responses)
    }

    fn authorize(&self, request: Request) -> Result<Response> {
        let name: String = self
            .db
            .query_row(
                "SELECT name FROM nodes WHERE binding=?",
                [request.binding()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::Invitation)?;
        let mut hub = self.node(&name)?;
        let response = hub.authorize(request, now()?)?;
        // A network request cannot change project grants. A duplicate leaf
        // fails the single upsert's unique constraint without replacing a row.
        let record = hub.take_records().remove(&name).ok_or(Error::Storage)?;
        write_row(&self.db, &name, &record)?;
        Ok(response)
    }

    pub fn listener(&self, home: &Path) -> Result<Listener> {
        let db = Mutex::new(connect(&CONTROLLER.path(home))?);
        self.identity.listener(move |peer| {
            let Ok(db) = db.lock() else { return false };
            let Ok(at) = now().and_then(|v| i64::try_from(v).map_err(storage)) else {
                return false;
            };
            let binding = blake3::hash(peer).to_hex().to_string();
            db.query_row(
                "SELECT expires IS NULL OR expires>? FROM nodes WHERE binding=?",
                params![at, binding],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        })
    }
}

#[cfg(test)]
mod tests;
