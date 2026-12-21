//! В SQLite передаётся только ограниченная копия базы в памяти.
//! Запросы фиксированы, ссылки на представления и вычисляемые столбцы запрещены.
use super::{Error, LIMIT};
use rusqlite::{Connection, OptionalExtension, config::DbConfig, limits::Limit};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

pub(super) fn history(
    bytes: &[u8],
    files: Option<&BTreeMap<i64, super::Script>>,
) -> Result<BTreeMap<i64, Vec<u8>>, Error> {
    let conn = snapshot(bytes)?;
    let installed = versions(&conn, files.is_some())?;
    if let Some(files) = files {
        super::schema::verify(&conn, files, &installed)?;
    }
    Ok(installed)
}

pub(super) fn snapshot(bytes: &[u8]) -> Result<Connection, Error> {
    if bytes.len() < 100 || &bytes[..16] != b"SQLite format 3\0" || bytes[18..20] != [1, 1] {
        return Err(Error::Database);
    }
    let mut conn = Connection::open_in_memory()?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1024 * 1024)?;
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    let start = Instant::now();
    conn.progress_handler(1000, Some(move || start.elapsed() > Duration::from_secs(2)))?;
    conn.deserialize_read_exact("main", bytes, bytes.len(), true)?;
    conn.execute_batch(
        "PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; PRAGMA cell_size_check=ON;",
    )?;
    Ok(conn)
}

fn versions(conn: &Connection, apply: bool) -> Result<BTreeMap<i64, Vec<u8>>, Error> {
    let mut seen = BTreeMap::new();
    // Во время применения CLI пишет в таблицу истории. Триггеры способны
    // выполнить дополнительные действия, не представленные в списке версий.
    if apply
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='trigger')",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(Error::Database);
    }
    let schema = conn
        .query_row(
            "SELECT type='table' AND rootpage>0 FROM main.sqlite_schema
         WHERE name='_sqlx_migrations' COLLATE NOCASE",
            [],
            |row| row.get::<_, bool>(0),
        )
        .optional()?;
    match schema {
        None => return Ok(seen),
        Some(false) => return Err(Error::Database),
        Some(true) => {}
    }
    let mut columns = conn.prepare("PRAGMA main.table_xinfo('_sqlx_migrations')")?;
    let mut rows = columns.query([])?;
    for (i, key) in [
        "version",
        "description",
        "installed_on",
        "success",
        "checksum",
        "execution_time",
    ]
    .iter()
    .enumerate()
    {
        let row = rows.next()?.ok_or(Error::Database)?;
        if row.get::<_, String>(1)? != *key
            || row.get::<_, i64>(5)? != i64::from(i == 0)
            || row.get::<_, i64>(6)? != 0
        {
            return Err(Error::Database);
        }
    }
    if rows.next()?.is_some() {
        return Err(Error::Database);
    }
    let mut stmt = conn.prepare(
        "SELECT version,success,checksum FROM main._sqlx_migrations NOT INDEXED LIMIT ?1",
    )?;
    let mut rows = stmt.query([i64::try_from(LIMIT + 1).map_err(|_| Error::Database)?])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, i64>(1)? != 1 {
            return Err(Error::Dirty);
        }
        let sum: Vec<u8> = row.get(2)?;
        if sum.len() != 48 || seen.len() >= LIMIT || seen.insert(row.get(0)?, sum).is_some() {
            return Err(Error::Database);
        }
    }
    Ok(seen)
}
