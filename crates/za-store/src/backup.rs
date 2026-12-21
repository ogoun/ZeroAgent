//! Снимки отдельного журнала. Полная БД и адресуемые по содержимому файлы.
//! Снимок публикуется только после проверки. Действующий журнал не заменяется.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use uuid::Uuid;
use za_protocol::BlobHash;

use crate::{DB_FILE, ProjectStore, StoreError, blobs, migrate};

const SUM: &str = "journal.blake3";

fn invalid() -> StoreError {
    StoreError::Corrupt("недопустимый снимок журнала или несовпадение контрольной суммы".into())
}

fn directory(path: &Path) -> Result<(), StoreError> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

fn checked(path: &Path, dir: bool) -> Result<(), StoreError> {
    checked_type(&fs::symlink_metadata(path)?, dir)
}

fn checked_type(m: &fs::Metadata, dir: bool) -> Result<(), StoreError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    if (dir && !m.is_dir()) || (!dir && !m.is_file()) {
        return Err(invalid());
    }
    Ok(())
}

fn digest(path: &Path) -> Result<blake3::Hash, StoreError> {
    let mut h = blake3::Hasher::new();
    io::copy(&mut File::open(path)?, &mut h)?;
    Ok(h.finalize())
}

fn copy_blobs(db: &Connection, from: &Path, to: &Path) -> Result<(), StoreError> {
    let mut stmt = db.prepare("SELECT hash, typeof(path_or_data) FROM blobs")?;
    let mut rows = stmt.query([])?;
    let dest = to.join("blobs");
    let mut external = false;
    while let Some(row) = rows.next()? {
        let hash: String = row.get(0)?;
        if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let h = BlobHash(hash);
        if row.get_ref(1)?.as_str().ok() != Some("text") {
            blobs::get(db, from, &h)?.ok_or_else(invalid)?;
            continue;
        }
        let src = from.join("blobs");
        if !external {
            checked(&src, true)?;
            directory(&dest)?;
            external = true;
        }
        let source = src.join(&h.0);
        checked(&source, false)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dest.join(&h.0))?;
        io::copy(&mut File::open(source)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        // Проверяем скопированные байты, размер и путь по строке снимка.
        blobs::get(db, to, &h)?.ok_or_else(invalid)?;
    }
    if external {
        blobs::sync_dir(&dest)?
    }
    Ok(())
}

fn snapshot(conn: &Connection, from: &Path, stage: &Path) -> Result<(), StoreError> {
    directory(stage)?;
    let target = stage.join(DB_FILE);
    let mut dest = Connection::open(&target)?;
    let status = Backup::new(conn, &mut dest)?.step(-1)?;
    if !matches!(status, StepResult::Done) {
        return Err(StoreError::Busy("снимок не завершён".into()));
    }
    dest.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA trusted_schema=OFF;")?;
    validate_and_copy(&dest, from, stage)?;
    dest.close().map_err(|(_, e)| StoreError::from(e))?;
    OpenOptions::new().write(true).open(&target)?.sync_all()?;
    let mut sum = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(stage.join(SUM))?;
    sum.write_all(digest(&target)?.to_hex().as_bytes())?;
    sum.sync_all()?;
    blobs::sync_dir(stage)?;
    Ok(())
}

fn validate_and_copy(db: &Connection, from: &Path, stage: &Path) -> Result<(), StoreError> {
    let result: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if result != "ok" || db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(invalid());
    }
    copy_blobs(db, from, stage)
}

fn version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

fn save(conn: &Connection, dir: &Path) -> Result<PathBuf, StoreError> {
    let v = version(conn)?;
    let id = Uuid::now_v7();
    let stage = dir.join(format!(".partial-{id}"));
    let dest = dir.join(format!("backup-v{v}-{id}"));
    snapshot(conn, dir, &stage)?;
    fs::rename(stage, &dest)?;
    blobs::sync_dir(dir)?;
    Ok(dest)
}

fn backup_required(current: u32) -> bool {
    (1..migrate::latest()).contains(&current)
}

/// Снимок версий для doctor. План не разрешает открывать журнал на запись.
#[derive(Debug, serde::Serialize)]
pub struct SchemaPlan {
    pub current: Option<u32>,
    pub supported: u32,
    pub pending: Vec<u32>,
    pub backup_required: bool,
    /// Совместимость именно со следующей схемой для progress и cost.
    pub next_schema_reports: bool,
}

// Windows может вернуть ACCESS_DENIED или SHARING_VIOLATION, пока
// SQLite удаляет WAL/SHM при закрытии последнего подключения. Перечитываем
// только метаданные исчезающего файла. Постоянный отказ остаётся ошибкой.
fn sidecar(mut metadata: impl FnMut() -> io::Result<fs::Metadata>) -> Result<(), StoreError> {
    #[cfg(windows)]
    for delay in [1, 2, 4] {
        match metadata() {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            other => return check_sidecar(other),
        }
    }
    check_sidecar(metadata())
}

fn check_sidecar(result: io::Result<fs::Metadata>) -> Result<(), StoreError> {
    match result {
        Ok(meta) => checked_type(&meta, false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn open_report(
    dir: &Path,
    timeout: std::time::Duration,
) -> Result<Connection, StoreError> {
    checked(dir, true)?;
    let path = dir.join(DB_FILE);
    checked(&path, false)?;
    for name in ["journal.db-wal", "journal.db-shm", "journal.db-journal"] {
        let file = dir.join(name);
        sidecar(|| fs::symlink_metadata(&file))?;
    }
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(timeout)?;
    db.pragma_update(None, "query_only", true)?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

/// Читаем через SQLite, чтобы учитывать уже зафиксированную версию в WAL.
/// Не создаём каталог, блокировку писателя, журнал или резервную копию.
pub fn schema_plan(dir: &Path) -> Result<SchemaPlan, StoreError> {
    let path = dir.join(DB_FILE);
    let (current, next_schema_reports) = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, false),
        Err(e) => return Err(e.into()),
        Ok(_) => {
            let mut db = open_report(dir, std::time::Duration::from_millis(250))?;
            let tx = db.transaction()?;
            let current = version(&tx)?;
            (Some(current), migrate::next_reports(&tx, current)?)
        }
    };
    Ok(SchemaPlan {
        current,
        next_schema_reports,
        supported: migrate::latest(),
        pending: current.map(migrate::pending).unwrap_or_default(),
        backup_required: current.is_some_and(backup_required),
    })
}

pub(crate) fn before_migration(conn: &Connection, dir: &Path) -> Result<(), StoreError> {
    if backup_required(version(conn)?) {
        let path = save(conn, dir)?;
        tracing::info!(path=%path.display(),"снимок журнала перед миграцией");
    }
    Ok(())
}

/// Результат явного обновления без абсолютного пути к профилю.
#[derive(Debug, serde::Serialize)]
pub struct Repair {
    pub from: u32,
    pub applied: Vec<u32>,
    pub backup: String,
}

/// Обновляет только существующий журнал известной версии. Другие процессы
/// bfg исключает блокировка журнала, внешних писателей — BEGIN IMMEDIATE.
pub fn upgrade(dir: &Path, expected: u32) -> Result<Repair, StoreError> {
    if rusqlite::version_number() < crate::MIN_SQLITE_VERSION {
        return Err(StoreError::SqliteTooOld(rusqlite::version().to_owned()));
    }
    if !backup_required(expected) {
        return Err(invalid());
    }
    checked(dir, true)?;
    sidecar(|| fs::symlink_metadata(dir.join(crate::LOCK_FILE)))?;
    let _lock = crate::journal_lock(dir)?;
    let reader = open_report(dir, std::time::Duration::from_millis(250))?;
    let mut db = Connection::open_with_flags(
        dir.join(DB_FILE),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(250))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
    )?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if version(&tx)? != expected || version(&reader)? != expected {
        return Err(StoreError::Busy("версия журнала изменилась".into()));
    }
    migrate::check_layout(&tx, expected)?;
    // SQLite Online Backup требует отдельное соединение с источником,
    // пока транзакция записи удерживает версию стабильной.
    let dest = save(&reader, dir)?;
    drop(reader);
    let backup = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid)?
        .to_owned();
    if name_version(&backup) != Some(expected)
        || fs::read(dest.join(SUM))? != digest(&dest.join(DB_FILE))?.to_hex().as_bytes()
    {
        return Err(invalid());
    }
    migrate::apply_pending(&tx, expected)?;
    if version(&tx)? != migrate::latest() || tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(invalid());
    }
    tx.commit()?;
    Ok(Repair {
        from: expected,
        applied: migrate::pending(expected),
        backup,
    })
}

impl ProjectStore {
    /// SQLite Online Backup и все связанные blobs. Возвращает каталог опубликованной копии.
    pub async fn backup(&self) -> Result<PathBuf, StoreError> {
        let dir = self.dir();
        self.read(move |c| save(c, &dir)).await
    }
}

fn name_version(name: &str) -> Option<u32> {
    let (version, id) = name.strip_prefix("backup-v")?.split_once('-')?;
    let version = version.parse::<u32>().ok()?;
    let id = Uuid::parse_str(id).ok()?;
    (name == format!("backup-v{version}-{id}")).then_some(version)
}

/// Имена опубликованных копий данного журнала. Без открытия SQLite.
pub fn list(dir: &Path) -> Result<Vec<String>, StoreError> {
    let mut names = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str()
            && name_version(name).is_some()
            && checked(&entry.path(), true).is_ok()
        {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// Восстановление только в новый каталог. Не открывает рабочий журнал.
pub fn restore(dir: &Path, name: &str, dest: &Path) -> Result<(), StoreError> {
    let expected = name_version(name).ok_or_else(invalid)?;
    let parent = dest.parent().ok_or_else(invalid)?;
    let source = dir.join(name);
    let file = source.join(DB_FILE);
    let checksum = source.join(SUM);
    checked(&source, true)?;
    checked(&file, false)?;
    checked(&checksum, false)?;
    for side in ["journal.db-wal", "journal.db-shm", "journal.db-journal"] {
        match fs::symlink_metadata(source.join(side)) {
            Ok(_) => return Err(invalid()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if fs::metadata(&checksum)?.len() != 64 || expected > migrate::latest() {
        return Err(invalid());
    }
    let stage = parent.join(format!(".partial-{}", Uuid::now_v7()));
    if dest.try_exists()? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    // Опубликованный снимок автономен. Копируем байты, чтобы сохранить
    // счётчики заголовка SQLite, и сверяем именно то, что будет открыто.
    directory(&stage)?;
    let target = stage.join(DB_FILE);
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&target)?;
    io::copy(&mut File::open(file)?, &mut out)?;
    out.sync_all()?;
    drop(out);
    if fs::read(checksum)? != digest(&target)?.to_hex().as_bytes() {
        return Err(invalid());
    }
    let db = Connection::open_with_flags(target, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    if version(&db)? != expected {
        return Err(invalid());
    }
    validate_and_copy(&db, &source, &stage)?;
    db.close().map_err(|(_, e)| StoreError::from(e))?;
    blobs::sync_dir(&stage)?;
    fs::rename(stage, dest)?;
    blobs::sync_dir(parent)?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reporting_rechecks_a_disappearing_sidecar_and_rejects_an_invalid_replacement() {
        for code in [5, 32] {
            let mut attempts = 0;
            sidecar(|| {
                attempts += 1;
                Err(if attempts == 1 {
                    io::Error::from_raw_os_error(code)
                } else {
                    io::ErrorKind::NotFound.into()
                })
            })
            .unwrap();
            assert_eq!(attempts, 2);
        }
        let mut attempts = 0;
        let invalid = sidecar(|| {
            attempts += 1;
            if attempts == 1 {
                return Err(io::Error::from_raw_os_error(5));
            }
            fs::symlink_metadata(".")
        });
        assert!(matches!(invalid, Err(StoreError::Corrupt(_))));
        assert_eq!(attempts, 2);
    }

    #[test]
    fn reporting_does_not_ignore_a_persistent_access_error() {
        for (code, expected) in [(5, 4), (32, 4), (87, 1)] {
            let mut attempts = 0;
            let result = sidecar(|| {
                attempts += 1;
                Err(io::Error::from_raw_os_error(code))
            });
            assert!(matches!(result, Err(StoreError::Io(_))));
            assert_eq!(attempts, expected);
        }
    }
}
