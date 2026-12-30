//! Хранилище проекта zero-agent: журнал событий в SQLite (`journal.db`).
//!
//! Один поток-писатель с group commit и пул из четырёх читателей (ARC-030),
//! WAL с настраиваемой надёжностью фиксации [`Durability`] (CORE-005), блокировка `journal.lock` от второго
//! процесса, миграции по `PRAGMA user_version`. Большие payload и данные хранятся
//! в blobs по BLAKE3 (ARC-032), runs меняют статус по таблице переходов с проверкой
//! `generation` (SWM-064), снимки состояния служат для resume (CORE-006).
//! Эффекты записываются протоколом намерение → квитанция (CORE-002), прерывания
//! открываются идемпотентно по детерминированному id и решаются один раз (CORE-007),
//! расход модели по вызовам хранится в `usage` (CORE-113), решения человека — в журнале
//! аудита `audit` с hash-цепочкой (SEC-090, R1-C1 D91).

mod audit;
pub mod backup;
mod blobs;
mod effects;
mod events;
mod fork;
mod migrate;
mod reader;
mod runs;
mod usage;
mod writer;

pub use audit::{AUDIT_GENESIS, AuditBreak, AuditEntry, AuditNew};
pub use blobs::BLOB_THRESHOLD;
pub mod bus;
mod control;
pub use control::{StopAction, StopReceipt, StopRequest, StopStatus};
pub mod outbox;
pub mod progress;
pub use effects::{EffectRow, INTERRUPT_OPEN, INTERRUPT_RESOLVED, InterruptRow};
pub use runs::{NewRun, Run, StatusChange, run_status_payload};
pub use usage::{UsagePricing, UsageRow, UsageTotals};

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};
use tokio::sync::oneshot;
use za_protocol::{EffectKey, RunId, RunStatus};

use crate::reader::ReadJob;
use crate::writer::JobSender;

/// Имя файла журнала в каталоге проекта.
const DB_FILE: &str = "journal.db";
/// Имя файла межпроцессной блокировки.
const LOCK_FILE: &str = "journal.lock";
/// Минимальная версия SQLite (ARC-031: исправление WAL-reset bug).
const MIN_SQLITE_VERSION: i32 = 3_051_003;
/// Минимальная версия SQLite текстом, как её показывает [`sqlite_library_version`].
pub const MIN_SQLITE: &str = "3.51.3";

/// Версия встроенной в бинарник SQLite, например `3.54.1`; журнал не открывается.
pub fn sqlite_library_version() -> &'static str {
    rusqlite::version()
}
/// Ожидание занятой БД, например при чекпоинте WAL.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Ошибки хранилища.
///
/// Варианты различают, что делать вызывающему: [`StoreError::Busy`],
/// [`StoreError::Io`], [`StoreError::Full`] и [`StoreError::Locked`] — сбой среды,
/// который может пройти при повторе; [`StoreError::Sqlite`] — прочие коды SQLite и
/// ошибки rusqlite (ограничение, схема, несовпадение типа, нет строки): нарушение
/// инварианта, повтор не поможет;
/// [`StoreError::Corrupt`] и [`StoreError::SchemaTooNew`] — журнал нельзя
/// читать этой версией, нужен человек. Новые варианты не ломают вызывающих.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// Журнал уже открыт другим процессом или экземпляром.
    #[error("журнал проекта уже открыт другим процессом")]
    Locked,
    /// Нет места: диск заполнен или достигнут лимит размера БД.
    #[error("нет места для записи в журнал")]
    Full,
    /// Встроенная SQLite старше требуемой.
    #[error("SQLite {0} старше требуемой 3.51.3")]
    SqliteTooOld(String),
    /// Журнал занят другим соединением дольше `busy_timeout` (`SQLITE_BUSY`,
    /// `SQLITE_LOCKED`): временный сбой.
    #[error("журнал занят: {0}")]
    Busy(String),
    /// Прочая ошибка SQLite или rusqlite: постоянная (нарушение инварианта).
    #[error("ошибка SQLite: {0}")]
    Sqlite(String),
    /// Данные журнала повреждены: не разбираются, не сходятся с хешем, нет
    /// обязательных полей или файлов.
    #[error("повреждённые данные журнала: {0}")]
    Corrupt(String),
    /// Схема журнала новее той, что знает эта версия.
    #[error("схема журнала версии {found} новее поддерживаемой {supported}")]
    SchemaTooNew { found: u32, supported: u32 },
    /// Значение не сериализуется для записи в журнал.
    #[error("ошибка сериализации: {0}")]
    Serde(String),
    /// Ошибка файловой системы.
    #[error("ошибка ввода-вывода: {0}")]
    Io(String),
    /// Потоки хранилища остановлены.
    #[error("хранилище закрыто")]
    Closed,
    /// Run с таким идентификатором нет.
    #[error("run {0} не найден")]
    UnknownRun(RunId),
    #[error("шина агентов: {0}")]
    Bus(&'static str),
    /// Переход статуса запрещён таблицей переходов.
    #[error("переход статуса {from:?} -> {to:?} запрещён")]
    InvalidTransition { from: RunStatus, to: RunStatus },
    /// Команда основана на устаревшей `generation` run (SWM-064).
    #[error("устаревшая generation, текущая {current}")]
    StaleGeneration { current: u64 },
    /// Квитанция для эффекта без записанного намерения.
    #[error("эффект {} не найден", .0.0)]
    UnknownEffect(EffectKey),
    /// Повторное намерение или повторная квитанция того же эффекта.
    #[error("эффект {} уже записан", .0.0)]
    EffectConflict(EffectKey),
    /// Прерывания с таким идентификатором нет.
    #[error("прерывание {0} не найдено")]
    UnknownInterrupt(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Self::Full,
            // Временные: занято другим соединением, сбой ввода-вывода ОС (`SQLITE_IOERR*`).
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy(e.to_string()),
            Some(ErrorCode::SystemIoFailure) => Self::Io(e.to_string()),
            // Файл журнала повреждён или вовсе не база SQLite: повтор не поможет.
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                Self::Corrupt(e.to_string())
            }
            _ => Self::Sqlite(e.to_string()),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Надёжность фиксации транзакций писателя (`PRAGMA synchronous` в режиме WAL).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Durability {
    /// `NORMAL`: зафиксированное переживает падение и `kill -9` процесса (NFR-08),
    /// но последние транзакции могут пропасть при отключении питания или сбое ОС.
    /// Одиночная запись ~0,2 мс против ~32 мс у `Full` (замер 2026-11-08, NFR-02).
    #[default]
    Normal,
    /// `FULL`: каждая транзакция переживает и отключение питания.
    Full,
}

impl Durability {
    /// Значение для `PRAGMA synchronous`.
    pub(crate) fn pragma(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Full => "FULL",
        }
    }
}

/// Параметры открытия хранилища. Создаются через `Default` и правку полей:
/// новые поля не ломают вызывающих.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct StoreOptions {
    /// Лимит `PRAGMA max_page_count` для писателя; в тестах имитирует заполненный диск.
    pub max_page_count: Option<u64>,
    /// Надёжность фиксации по умолчанию; [`ProjectStore::append_durable`] всегда `Full`.
    pub durability: Durability,
    /// Только тесты сбоя (`crash_writer --abort-in-migration`): аварийно завершить
    /// процесс посреди миграции этой версии — после её SQL, до COMMIT.
    #[doc(hidden)]
    pub abort_in_migration: Option<u32>,
}

/// Хранилище проекта. Клонирование дешёвое: все клоны делят потоки и соединения.
#[derive(Clone)]
pub struct ProjectStore {
    inner: Arc<Inner>,
}

struct Inner {
    wake: tokio::sync::watch::Sender<()>,
    /// Каталог проекта: `journal.db` и файлы `blobs/`.
    dir: Arc<Path>,
    writer: Option<JobSender>,
    readers: Option<mpsc::Sender<ReadJob>>,
    threads: Vec<JoinHandle<()>>,
    sqlite_version: String,
    /// Держит блокировку, пока живы потоки; снимается последним.
    _lock: File,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let started = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
        // Закрытие очередей завершает потоки; ждём их, чтобы соединения
        // закрылись раньше, чем снимется блокировка.
        self.writer.take();
        self.readers.take();
        for h in self.threads.drain(..) {
            if h.join().is_err() {
                tracing::error!("поток хранилища завершился паникой");
            }
        }
        if let Some(started) = started {
            tracing::debug!(
                za_store_phase = "close",
                elapsed_us = started.elapsed().as_micros() as u64
            );
        }
    }
}

impl std::fmt::Debug for ProjectStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectStore")
            .field("sqlite_version", &self.inner.sqlite_version)
            .finish_non_exhaustive()
    }
}

fn journal_lock(dir: &Path) -> Result<File, StoreError> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(StoreError::Locked),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    Ok(lock)
}

enum Opening {
    Writer,
    Resume(Option<RunId>),
}

impl ProjectStore {
    /// UI conversations in one process share the same writer and transaction
    /// queue. No second OS lock or connection, and no lock held between uses.
    /// CLI, backup and maintenance opens remain exclusive.
    pub fn open_interactive(dir: &Path) -> Result<Self, StoreError> {
        use std::{
            collections::BTreeMap,
            path::PathBuf,
            sync::{Mutex, Weak},
        };
        static OPEN: Mutex<BTreeMap<PathBuf, Weak<Inner>>> = Mutex::new(BTreeMap::new());
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|_, entry| entry.strong_count() > 0);
        if let Some(inner) = open.get(dir).and_then(Weak::upgrade) {
            return Ok(Self { inner });
        }
        let store = Self::open(dir)?;
        open.insert(dir.to_owned(), Arc::downgrade(&store.inner));
        Ok(store)
    }

    /// Открывает журнал в каталоге `dir` (создаёт каталог при необходимости).
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        Self::open_with(dir, StoreOptions::default())
    }

    /// Открывает журнал с параметрами.
    pub fn open_with(dir: &Path, opts: StoreOptions) -> Result<Self, StoreError> {
        Self::open_store(dir, opts, Opening::Writer)
    }

    /// Inspect an existing journal before resume. Supply the selected run when
    /// the caller can recover a pending command. Only recovery or migration
    /// needs a writer here. Execution opens a fresh writer after consent.
    pub fn open_for_resume(dir: &Path, recover: Option<RunId>) -> Result<Self, StoreError> {
        Self::open_store(dir, StoreOptions::default(), Opening::Resume(recover))
    }

    fn open_store(dir: &Path, opts: StoreOptions, opening: Opening) -> Result<Self, StoreError> {
        let mut since = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
        let mut measure = |phase: &'static str| {
            if let Some(started) = &mut since {
                let elapsed_us = started.elapsed().as_micros() as u64;
                tracing::debug!(za_store_phase = phase, elapsed_us);
                *started = Instant::now();
            }
        };
        if rusqlite::version_number() < MIN_SQLITE_VERSION {
            return Err(StoreError::SqliteTooOld(rusqlite::version().to_owned()));
        }
        if matches!(opening, Opening::Writer) {
            std::fs::create_dir_all(dir)?;
        }
        let lock = journal_lock(dir)?;

        let path = dir.join(DB_FILE);
        let mut conn = match opening {
            Opening::Writer => Connection::open(&path)?,
            Opening::Resume(run) => {
                // Keep the journal lock and this connection across the decision.
                // Never create a database for a missing profile.
                let c = Connection::open_with_flags(
                    &path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                )?;
                c.busy_timeout(BUSY_TIMEOUT)?;
                let version: u32 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
                if version > migrate::latest() {
                    return Err(StoreError::SchemaTooNew {
                        found: version,
                        supported: migrate::latest(),
                    });
                }
                if version == migrate::latest()
                    && run
                        .map(|id| control::pending_for_run(&c, id))
                        .transpose()?
                        .flatten()
                        .is_none()
                {
                    c.pragma_update(None, "query_only", true)?;
                    measure("resume_lookup");
                    return Self::from_reader(dir, lock, c);
                }
                c
            }
        };
        measure("open");
        backup::before_migration(&conn, dir)?;
        measure("backup");
        writer::configure(&conn, opts.durability)?;
        measure("configure");
        migrate::migrate_with(&mut conn, opts.abort_in_migration)?;
        measure("migrate");
        events::ensure_indexes(&mut conn)?;
        measure("indexes");
        if let Some(n) = opts.max_page_count {
            let n = i64::try_from(n).unwrap_or(i64::MAX);
            conn.pragma_update(None, "max_page_count", n)?;
        }

        let mut threads = Vec::new();
        let (readers, reader_threads) = reader::spawn(&path)?;
        threads.extend(reader_threads);
        let wal = dir.join(format!("{DB_FILE}-wal"));
        let (writer, writer_thread) = writer::spawn(conn, opts.durability, wal)?;
        threads.push(writer_thread);
        measure("threads");

        tracing::info!(path = %path.display(), sqlite = rusqlite::version(), "журнал открыт");
        Ok(Self {
            inner: Arc::new(Inner {
                wake: tokio::sync::watch::channel(()).0,
                dir: Arc::from(dir),
                writer: Some(writer),
                readers: Some(readers),
                threads,
                sqlite_version: rusqlite::version().to_owned(),
                _lock: lock,
            }),
        })
    }

    /// Открывает существующий журнал только для чтения (R1-M, M14 ревью задачи 5): команда,
    /// которой нужно лишь прочитать журнал (доверие проекта у `ask`, `models probe`,
    /// `secret list`), не меняет его схему и не создаёт его.
    ///
    /// - Нет `journal.db` в `dir` — [`StoreError::Io`]; каталог и файл не создаются.
    /// - Блокировка `journal.lock` — как у [`ProjectStore::open`]: журнал, открытый другим
    ///   процессом, — [`StoreError::Locked`].
    /// - Миграций нет: схема новее известной — [`StoreError::SchemaTooNew`], старее —
    ///   читается как есть (запрос к таблице, которой в ней ещё нет, — ошибка запроса).
    /// - Писателя нет: запись отвечает [`StoreError::Closed`]; один читатель с
    ///   `query_only=ON`.
    pub fn open_read_only(dir: &Path) -> Result<Self, StoreError> {
        if rusqlite::version_number() < MIN_SQLITE_VERSION {
            return Err(StoreError::SqliteTooOld(rusqlite::version().to_owned()));
        }
        let path = dir.join(DB_FILE);
        if !path.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("журнал {} не найден", path.display()),
            )
            .into());
        }
        let lock = journal_lock(dir)?;
        let conn = reader::connect(&path)?;
        let found: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if found > migrate::latest() {
            return Err(StoreError::SchemaTooNew {
                found,
                supported: migrate::latest(),
            });
        }
        tracing::debug!(path = %path.display(), version = found, "журнал открыт только для чтения");
        Self::from_reader(dir, lock, conn)
    }

    fn from_reader(dir: &Path, lock: File, conn: Connection) -> Result<Self, StoreError> {
        let (readers, threads) = reader::spawn_on(vec![conn])?;
        Ok(Self {
            inner: Arc::new(Inner {
                wake: tokio::sync::watch::channel(()).0,
                dir: Arc::from(dir),
                writer: None,
                readers: Some(readers),
                threads,
                sqlite_version: rusqlite::version().to_owned(),
                _lock: lock,
            }),
        })
    }

    /// Версия встроенной SQLite, например `3.54.1`.
    pub fn sqlite_version(&self) -> String {
        self.inner.sqlite_version.clone()
    }

    /// Каталог проекта (рядом с `journal.db` лежат файлы blobs).
    pub(crate) fn dir(&self) -> Arc<Path> {
        Arc::clone(&self.inner.dir)
    }

    /// Каталог конкретного владельца journal.lock для локальных запросов relay.
    pub fn journal_directory(&self) -> &Path {
        self.inner.dir.as_ref()
    }

    /// Выполняет `f` в транзакции писателя; ответ приходит после COMMIT
    /// с надёжностью, заданной [`StoreOptions::durability`].
    pub(crate) async fn write<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    {
        self.submit(f, writer::Commit::Default).await
    }

    /// Как [`Self::write`], но транзакция фиксируется с `synchronous=FULL`
    /// независимо от настройки: результат переживает отключение питания.
    pub(crate) async fn write_durable<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    {
        self.submit(f, writer::Commit::Durable).await
    }

    async fn submit<T, F>(&self, f: F, commit: writer::Commit) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job = writer::job(f, tx, commit);
        self.inner
            .writer
            .as_ref()
            .ok_or(StoreError::Closed)?
            .send(job)
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }

    /// Выполняет `f` на одном из соединений-читателей.
    pub(crate) async fn read<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: ReadJob = Box::new(move |conn| {
            let _ = tx.send(f(conn));
        });
        self.inner
            .readers
            .as_ref()
            .ok_or(StoreError::Closed)?
            .send(job)
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    #[test]
    fn interactive_sessions_share_only_the_same_live_writer() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/za-store-unit/shared")
            .join(RunId::new().0.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let first = ProjectStore::open_interactive(&dir).unwrap();
        let second = ProjectStore::open_interactive(&dir).unwrap();
        assert!(Arc::ptr_eq(&first.inner, &second.inner));
        drop(first);
        assert!(matches!(ProjectStore::open(&dir), Err(StoreError::Locked)));
        drop(second);
        let other = ProjectStore::open(&dir).unwrap();
        assert!(matches!(
            ProjectStore::open_interactive(&dir),
            Err(StoreError::Locked)
        ));
        drop(other);
    }

    #[tokio::test]
    async fn local_stop_does_not_wait_for_busy_history_readers() {
        let run = RunId::new();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/za-store-unit/control")
            .join(run.0.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let db = ProjectStore::open(&dir).unwrap();
        db.create_run(NewRun {
            id: run,
            parent_id: None,
            role: za_protocol::RunRole::Top,
            project_id: "control".into(),
            model_profile: None,
        })
        .await
        .unwrap();
        db.set_status(run, RunStatus::Running, 0).await.unwrap();
        // Hold the entire pool. Releasing the gates on drop also unblocks
        // teardown if an assertion fails.
        let mut gates = Vec::new();
        for _ in 0..reader::READERS {
            let (started, ready) = tokio::sync::oneshot::channel();
            let (gate, wait) = mpsc::channel::<()>();
            gates.push(gate);
            db.inner
                .readers
                .as_ref()
                .unwrap()
                .send(Box::new(move |_| {
                    let _ = started.send(());
                    let _ = wait.recv();
                }))
                .unwrap();
            ready.await.unwrap();
        }
        let local = |action| {
            tokio::time::timeout(Duration::from_secs(5), db.request_active_stop(run, action))
        };
        let pause = local(StopAction::Pause).await.unwrap().unwrap();
        assert_eq!(pause.generation, 1);
        assert_eq!(local(StopAction::Pause).await.unwrap().unwrap(), pause);
        assert!(local(StopAction::Correct).await.unwrap().is_err());
        assert!(local(StopAction::Resume).await.unwrap().is_err());
        assert!(matches!(
            db.request_stop(run, 0, StopAction::Cancel).await,
            Err(StoreError::StaleGeneration { current: 1 })
        ));
        drop(gates);
        assert_eq!(db.pending_stop(run).await.unwrap(), Some(pause));
        db.set_status(run, RunStatus::Pausing, 1).await.unwrap();
        db.set_status(run, RunStatus::Paused, 2).await.unwrap();
        assert!(local(StopAction::Pause).await.unwrap().is_err());
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn code(c: i32) -> StoreError {
        rusqlite::Error::SqliteFailure(ffi::Error::new(c), None).into()
    }

    /// Ruling I3 (R1-C1): временные коды SQLite отделены от постоянных.
    #[test]
    fn sqlite_codes_are_classified() {
        assert!(matches!(code(ffi::SQLITE_BUSY), StoreError::Busy(_)));
        assert!(matches!(code(ffi::SQLITE_LOCKED), StoreError::Busy(_)));
        assert!(matches!(code(ffi::SQLITE_IOERR), StoreError::Io(_)));
        assert!(matches!(code(ffi::SQLITE_IOERR_WRITE), StoreError::Io(_)));
        assert!(matches!(code(ffi::SQLITE_IOERR_FSYNC), StoreError::Io(_)));
        assert_eq!(code(ffi::SQLITE_FULL), StoreError::Full);
        assert!(matches!(code(ffi::SQLITE_CORRUPT), StoreError::Corrupt(_)));
        assert!(matches!(code(ffi::SQLITE_NOTADB), StoreError::Corrupt(_)));
        for c in [
            ffi::SQLITE_CONSTRAINT,
            ffi::SQLITE_CONSTRAINT_UNIQUE,
            ffi::SQLITE_SCHEMA,
            ffi::SQLITE_MISMATCH,
            ffi::SQLITE_ERROR,
            ffi::SQLITE_READONLY,
        ] {
            assert!(matches!(code(c), StoreError::Sqlite(_)), "код {c}");
        }
        let none: StoreError = rusqlite::Error::QueryReturnedNoRows.into();
        assert!(matches!(none, StoreError::Sqlite(_)));
    }
}
