//! Поток-писатель: единственное соединение на запись, очередь команд, group commit.
//!
//! Писатель берёт первую команду с ожиданием, затем без ожидания всё накопленное
//! (не больше [`MAX_BATCH`]) и выполняет пачку в одной транзакции `BEGIN IMMEDIATE`.
//! Каждая команда работает в своей точке сохранения: ошибка одной откатывает только
//! её. Ответы уходят после COMMIT. Гарантия `Ok` зависит от [`Durability`]: при
//! `Normal` запись переживает падение процесса, но последние транзакции могут
//! пропасть при отключении питания; при `Full` переживает и отключение питания.
//! Пачка, где есть хотя бы одна команда «durable», целиком фиксируется с `FULL`.
//!
//! Команды аудита (`append_audit`, `resolve_with_audit`, R1-C1 D91) — тоже замыкания
//! этой очереди: последний `hash` цепочки читается в транзакции пачки, поэтому команды
//! одной пачки продолжают цепочку друг за другом, а откат команды (точка сохранения)
//! убирает и её звено.
//!
//! Рост WAL (ARC-035): авточекпоинт SQLite переносит страницы в БД, но файл WAL
//! не обрезает, а пока читатель держит снимок, WAL не может начаться заново и
//! растёт. Поэтому писатель каждые [`WAL_CHECK_EVERY`] пачек смотрит размер WAL
//! и, если он больше [`WAL_TRUNCATE_THRESHOLD`], делает
//! `wal_checkpoint(TRUNCATE)` без ожидания читателей. Занятый читателями
//! чекпоинт пропускается до следующей проверки. `journal_size_limit`
//! ([`JOURNAL_SIZE_LIMIT`]) ограничивает файл и при обычном перезапуске WAL.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tokio::sync::oneshot;
use tracing::Level;

use crate::{BUSY_TIMEOUT, Durability, StoreError};

/// Очередь команд писателю.
pub(crate) type JobSender = mpsc::Sender<Box<dyn Job>>;

/// Наибольшее число команд в одной транзакции.
pub(crate) const MAX_BATCH: usize = 256;

/// `PRAGMA journal_size_limit`: до скольких байт SQLite обрезает WAL при его
/// перезапуске (64 МиБ).
pub(crate) const JOURNAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;

/// Размер WAL в байтах, после которого писатель делает
/// `wal_checkpoint(TRUNCATE)` (8 МиБ, вдвое больше авточекпоинта SQLite по
/// умолчанию — 1000 страниц по 4 КиБ).
pub(crate) const WAL_TRUNCATE_THRESHOLD: u64 = 8 * 1024 * 1024;

/// Через сколько зафиксированных пачек писатель проверяет размер WAL; проверка —
/// один `stat` файла.
pub(crate) const WAL_CHECK_EVERY: u32 = 16;

/// Interactive pauses have the same latency constraints as durable commands.
/// Only Durable forces an additional disk sync (CORE-005).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Commit {
    Default,
    InteractivePause,
    Durable,
}

/// Команда писателю.
pub(crate) trait Job: Send {
    /// Выполняет команду в открытой транзакции; возвращает её ошибку, если была.
    fn run(&mut self, conn: &Connection) -> Option<StoreError>;
    /// Режим фиксации и обслуживания WAL для этой команды.
    fn commit(&self) -> Commit;
    fn durable(&self) -> bool {
        self.commit() == Commit::Durable
    }
    /// Отправляет ответ по итогам транзакции.
    fn finish(self: Box<Self>, commit: Result<(), StoreError>);
}

struct TypedJob<T, F> {
    f: Option<F>,
    result: Option<Result<T, StoreError>>,
    reply: oneshot::Sender<Result<T, StoreError>>,
    commit: Commit,
}

impl<T, F> Job for TypedJob<T, F>
where
    T: Send,
    F: FnOnce(&Connection) -> Result<T, StoreError> + Send,
{
    fn run(&mut self, conn: &Connection) -> Option<StoreError> {
        let f = self.f.take()?;
        let r = in_savepoint(conn, f);
        let err = r.as_ref().err().cloned();
        self.result = Some(r);
        err
    }

    fn commit(&self) -> Commit {
        self.commit
    }

    fn finish(self: Box<Self>, commit: Result<(), StoreError>) {
        let reply = match commit {
            Err(e) => Err(e),
            Ok(()) => self.result.unwrap_or(Err(StoreError::Closed)),
        };
        // Получатель мог перестать ждать; это не ошибка писателя.
        let _ = self.reply.send(reply);
    }
}

/// Упаковывает замыкание в команду писателю с выбранным режимом фиксации.
pub(crate) fn job<T, F>(
    f: F,
    reply: oneshot::Sender<Result<T, StoreError>>,
    commit: Commit,
) -> Box<dyn Job>
where
    T: Send + 'static,
    F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
{
    Box::new(TypedJob {
        f: Some(f),
        result: None,
        reply,
        commit,
    })
}

/// Настройки соединения писателя (CORE-005).
pub(crate) fn configure(conn: &Connection, durability: Durability) -> Result<(), StoreError> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // On a new file SQLite writes the initial database header when entering
    // WAL. Use the requested policy for that write too. Keep the original
    // transition for databases with pages (including old rollback journals).
    if durability == Durability::Normal
        && conn.pragma_query_value(None, "page_count", |r| r.get::<_, i64>(0))? == 0
    {
        conn.pragma_update(None, "synchronous", durability.pragma())?;
    }
    let mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::Sqlite(format!(
            "не удалось включить WAL, режим {mode}"
        )));
    }
    conn.pragma_update(None, "synchronous", durability.pragma())?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;
    Ok(())
}

/// Запускает поток-писатель на готовом соединении; `wal` — путь файла WAL.
pub(crate) fn spawn(
    conn: Connection,
    durability: Durability,
    wal: PathBuf,
) -> Result<(JobSender, JoinHandle<()>), StoreError> {
    let (tx, rx) = mpsc::channel::<Box<dyn Job>>();
    let handle = std::thread::Builder::new()
        .name("za-store-writer".into())
        .spawn(move || run(&conn, &rx, durability, &wal))?;
    Ok((tx, handle))
}

/// Keep SQLite's own automatic checkpoint and the existing upper bound.
/// A single helper may copy committed pages early. No SQL jobs, user data
/// or paths from the model are sent to it. Failure leaves the defaults in force.
const PASSIVE_AT: i64 = 384;
struct Passive {
    send: mpsc::SyncSender<()>,
    thread: JoinHandle<()>,
}

impl Passive {
    fn start(path: &Path, durability: Durability) -> std::io::Result<Self> {
        let path = path.to_owned();
        let (send, receive) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("za-store-checkpoint".into())
            .spawn(move || {
                if let Err(e) = Self::pump(&path, durability, &receive) {
                    tracing::debug!(error = %e, "продолжаем со штатным чекпоинтом SQLite");
                }
            })?;
        Ok(Self { send, thread })
    }

    fn pump(
        path: &Path,
        durability: Durability,
        receive: &mpsc::Receiver<()>,
    ) -> rusqlite::Result<()> {
        let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        c.busy_timeout(BUSY_TIMEOUT)?;
        // Read the schema before NOOP so this connection sees the WAL mode.
        c.query_row("PRAGMA main.schema_version", [], |r| r.get::<_, i64>(0))?;
        c.busy_timeout(Duration::ZERO)?;
        c.pragma_update(None, "synchronous", durability.pragma())?;
        while receive.recv().is_ok() {
            // Skip a queued signal if the writer has already restarted the WAL.
            if !pending(&c) {
                continue;
            }
            let start = Instant::now();
            let result = c.query_row("PRAGMA main.wal_checkpoint(PASSIVE)", [], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            });
            tracing::debug!(
                za_passive_us = start.elapsed().as_micros() as u64,
                ?result,
                "фоновый чекпоинт WAL"
            );
        }
        Ok(())
    }

    fn stop(self) {
        drop(self.send);
        if self.thread.join().is_err() {
            tracing::warn!("сбой потока фонового чекпоинта");
        }
    }
}

fn pending(c: &Connection) -> bool {
    wal_frames(c).is_some_and(|(log, copied)| log - copied >= PASSIVE_AT)
}

fn run(conn: &Connection, rx: &mpsc::Receiver<Box<dyn Job>>, durability: Durability, wal: &Path) {
    let mut since_check: u32 = 0;
    let mut helper = std::sync::OnceLock::new();
    let mut busy = BusyCheckpoint::default();
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while batch.len() < MAX_BATCH {
            match rx.try_recv() {
                Ok(j) => batch.push(j),
                Err(_) => break,
            }
        }
        // На Windows обрезка большого WAL при его перезапуске может задержать
        // фиксацию команды управления. Сначала освобождаем уже перенесённый WAL.
        #[cfg(windows)]
        if batch.iter().any(|j| j.commit() != Commit::Default) {
            let started = tracing::enabled!(Level::DEBUG).then(Instant::now);
            trim_copied(conn, wal, &mut busy, JOURNAL_SIZE_LIMIT.unsigned_abs());
            if let Some(started) = started {
                tracing::debug!(za_wal_probe_us = started.elapsed().as_micros() as u64);
            }
        }
        let commit = commit_with(conn, &mut batch, durability);
        if let Err(e) = &commit {
            tracing::warn!(error = %e, jobs = batch.len(), "транзакция писателя не зафиксирована");
        }
        for j in batch {
            j.finish(commit.clone());
        }
        since_check += 1;
        if since_check >= WAL_CHECK_EVERY {
            since_check = 0;
            limit_wal(conn, wal, &mut busy);
            if pending(conn)
                && let Some(worker) = helper.get_or_init(|| {
                    Passive::start(&wal.with_file_name(crate::DB_FILE), durability).ok()
                })
            {
                let _ = worker.send.try_send(());
            }
        }
    }
    if let Some(Some(worker)) = helper.take() {
        worker.stop();
    }
    tracing::debug!("поток-писатель завершён");
}

/// Серия подряд занятых чекпоинтов WAL; успешный чекпоинт её обнуляет.
#[derive(Debug, Default)]
struct BusyCheckpoint {
    /// Сколько проверок подряд чекпоинт был занят читателем.
    streak: u32,
    /// Было ли в этой серии предупреждение о WAL больше [`JOURNAL_SIZE_LIMIT`].
    warned_over_limit: bool,
}

/// Уровень лога для занятого чекпоинта: `warn` в начале серии и ещё раз, когда
/// WAL впервые в серии перерос [`JOURNAL_SIZE_LIMIT`]; остальное — `debug`.
/// Так постоянный читатель (SSE-клиент) не засоряет stderr каждые
/// [`WAL_CHECK_EVERY`] пачек.
pub(crate) fn busy_log_level(streak: u32, wal_size: u64, warned_over_limit: bool) -> Level {
    let over_limit = wal_size > JOURNAL_SIZE_LIMIT.unsigned_abs();
    if streak <= 1 || (over_limit && !warned_over_limit) {
        Level::WARN
    } else {
        Level::DEBUG
    }
}

/// До срочной записи допускается обрезать только полностью перенесённый
/// журнал выше лимита перезапуска. При занятом читателе продолжаем запись.
#[cfg(any(windows, test))]
fn trim_copied(conn: &Connection, wal: &Path, busy: &mut BusyCheckpoint, limit: u64) {
    // A normal append does not restart the WAL. Avoid opening a filesystem
    // handle for metadata on that path, especially when the volume is busy.
    if !wal_frames(conn).is_some_and(|(log, copied)| log > 0 && log == copied) {
        return;
    }
    let size = std::fs::metadata(wal).map_or(0, |m| m.len());
    if size > limit {
        truncate_wal(conn, size, busy);
    }
}

/// Обрезает WAL чекпоинтом `TRUNCATE`, если файл больше
/// [`WAL_TRUNCATE_THRESHOLD`]. Читателей не ждёт: на время чекпоинта
/// `busy_timeout` снят, занятый чекпоинт откладывается до следующей проверки,
/// а уровень его лога выбирает [`busy_log_level`].
fn limit_wal(conn: &Connection, wal: &Path, busy: &mut BusyCheckpoint) {
    let size = std::fs::metadata(wal).map_or(0, |m| m.len());
    if size > WAL_TRUNCATE_THRESHOLD {
        truncate_wal(conn, size, busy);
    }
}

fn truncate_wal(conn: &Connection, size: u64, busy: &mut BusyCheckpoint) {
    if let Err(e) = conn.busy_timeout(Duration::ZERO) {
        tracing::warn!(error = %e, "чекпоинт WAL пропущен: не снят busy_timeout");
        return;
    }
    let started = Instant::now();
    let r = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    });
    tracing::debug!(
        za_wal_checkpoint_us = started.elapsed().as_micros() as u64,
        size,
        "длительность чекпоинта WAL"
    );
    match r {
        Ok(0) => {
            tracing::debug!(size, "WAL обрезан чекпоинтом");
            *busy = BusyCheckpoint::default();
        }
        Ok(_) => {
            busy.streak = busy.streak.saturating_add(1);
            let streak = busy.streak;
            if busy_log_level(streak, size, busy.warned_over_limit) == Level::WARN {
                tracing::warn!(
                    size,
                    streak,
                    "чекпоинт WAL занят долгим читателем, WAL продолжает расти"
                );
            } else {
                tracing::debug!(
                    size,
                    streak,
                    "чекпоинт WAL занят долгим читателем, WAL продолжает расти"
                );
            }
            if size > JOURNAL_SIZE_LIMIT.unsigned_abs() {
                busy.warned_over_limit = true;
            }
        }
        Err(e) => tracing::warn!(size, error = %e, "чекпоинт WAL не выполнен"),
    }
    if let Err(e) = conn.busy_timeout(BUSY_TIMEOUT) {
        tracing::error!(error = %e, "не удалось вернуть busy_timeout писателя");
    }
}

/// Фиксирует пачку; если в ней есть команда «durable», а по умолчанию `Normal`,
/// на эту транзакцию включается `synchronous=FULL`, затем значение восстанавливается.
fn commit_with(
    conn: &Connection,
    batch: &mut [Box<dyn Job>],
    durability: Durability,
) -> Result<(), StoreError> {
    let raise = durability == Durability::Normal && batch.iter().any(|j| j.durable());
    if !raise {
        return commit_batch(conn, batch);
    }
    conn.pragma_update(None, "synchronous", Durability::Full.pragma())?;
    let r = commit_batch(conn, batch);
    if let Err(e) = conn.pragma_update(None, "synchronous", durability.pragma()) {
        // Остаться на FULL безопасно: это только медленнее.
        tracing::error!(error = %e, "не удалось вернуть synchronous после durable-пачки");
    }
    r
}

/// Снимок до или после транзакции без переноса страниц. Старые версии
/// SQLite могут принять неизвестный режим за PASSIVE и сами перенести страницы.
fn wal_frames(conn: &Connection) -> Option<(i64, i64)> {
    if rusqlite::version_number() < 3_054_001 {
        return None;
    }
    let (busy, log, copied): (i64, i64, i64) = conn
        .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .ok()?;
    (busy == 0 && log >= 0 && copied >= 0).then_some((log, copied))
}

/// Выполняет пачку команд в одной транзакции.
fn commit_batch(conn: &Connection, batch: &mut [Box<dyn Job>]) -> Result<(), StoreError> {
    let debug = tracing::enabled!(Level::DEBUG);
    let durable = debug && batch.iter().any(|j| j.durable());
    let before = if debug { wal_frames(conn) } else { None };
    let started = debug.then(Instant::now);
    conn.execute_batch("BEGIN IMMEDIATE")?;
    for j in batch.iter_mut() {
        let err = j.run(conn);
        // Ошибки вроде SQLITE_FULL могут откатить всю транзакцию. Тогда остальные
        // команды выполнились бы в автокоммите мимо общей пачки: прерываем пачку.
        if conn.is_autocommit() {
            return Err(
                err.unwrap_or_else(|| StoreError::Sqlite("транзакция откачена SQLite".to_owned()))
            );
        }
    }
    let committing = started.map(|_| Instant::now());
    let r = conn.execute_batch("COMMIT").map_err(StoreError::from);
    if let (Some(start), Some(commit)) = (started, committing) {
        let flushed = commit.elapsed();
        let after = if before.is_some() && r.is_ok() {
            wal_frames(conn)
        } else {
            None
        };
        let (log_before, copied_before) = before.unwrap_or((-1, -1));
        let (log_after, copied_after) = after.unwrap_or((-1, -1));
        tracing::debug!(
            za_wal_commit_us = flushed.as_micros() as u64,
            transaction_before_commit_us = commit.duration_since(start).as_micros() as u64,
            jobs = batch.len(),
            durable_requested = durable,
            committed = r.is_ok(),
            log_before,
            copied_before,
            log_after,
            copied_after,
            "SQLite writer"
        );
    }
    if r.is_err()
        && !conn.is_autocommit()
        && let Err(e) = conn.execute_batch("ROLLBACK")
    {
        tracing::error!(error = %e, "ROLLBACK после неудачного COMMIT");
    }
    r
}

/// Выполняет `f` в точке сохранения: при ошибке откатываются только её изменения.
fn in_savepoint<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    conn.execute_batch("SAVEPOINT za_job")?;
    let r = f(conn).and_then(|v| {
        conn.execute_batch("RELEASE za_job")?;
        Ok(v)
    });
    if r.is_err() && !conn.is_autocommit() {
        // Точка сохранения могла исчезнуть вместе с транзакцией; тогда откат не нужен.
        let _ = conn.execute_batch("ROLLBACK TO za_job; RELEASE za_job");
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_job(
        v: i64,
        fail: bool,
    ) -> (Box<dyn Job>, oneshot::Receiver<Result<i64, StoreError>>) {
        let (tx, rx) = oneshot::channel();
        let j = job(
            move |c: &Connection| {
                c.execute("INSERT INTO t (v) VALUES (?1)", [v])?;
                if fail {
                    return Err(StoreError::Sqlite("отказ команды".into()));
                }
                Ok(v)
            },
            tx,
            Commit::Default,
        );
        (j, rx)
    }

    #[test]
    fn failed_job_rolls_back_only_itself() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t (v INTEGER)").unwrap();
        let (a, ra) = insert_job(1, false);
        let (b, rb) = insert_job(2, true);
        let (d, rd) = insert_job(3, false);
        let mut batch = vec![a, b, d];
        let commit = commit_batch(&c, &mut batch);
        assert!(commit.is_ok());
        for j in batch {
            j.finish(commit.clone());
        }
        assert_eq!(ra.blocking_recv().unwrap(), Ok(1));
        assert!(rb.blocking_recv().unwrap().is_err());
        assert_eq!(rd.blocking_recv().unwrap(), Ok(3));
        let mut s = c.prepare("SELECT v FROM t ORDER BY v").unwrap();
        let got: Vec<i64> = s
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(got, vec![1, 3]);
        assert!(c.is_autocommit());
    }

    #[test]
    fn failed_begin_fails_every_job() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("BEGIN").unwrap();
        let (a, ra) = insert_job(1, false);
        let mut batch = vec![a];
        let commit = commit_batch(&c, &mut batch);
        assert!(commit.is_err());
        for j in batch {
            j.finish(commit.clone());
        }
        assert!(ra.blocking_recv().unwrap().is_err());
    }

    /// Команда, возвращающая `PRAGMA synchronous` внутри транзакции.
    fn sync_job(commit: Commit) -> (Box<dyn Job>, oneshot::Receiver<Result<i64, StoreError>>) {
        let (tx, rx) = oneshot::channel();
        let j = job(
            |c: &Connection| Ok(c.pragma_query_value(None, "synchronous", |r| r.get(0))?),
            tx,
            commit,
        );
        (j, rx)
    }

    fn run_batch(c: &Connection, mut batch: Vec<Box<dyn Job>>, d: Durability) {
        let commit = commit_with(c, &mut batch, d);
        assert!(commit.is_ok());
        for j in batch {
            j.finish(commit.clone());
        }
    }

    fn sync_of(c: &Connection) -> i64 {
        c.pragma_query_value(None, "synchronous", |r| r.get(0))
            .unwrap()
    }

    // Значения PRAGMA synchronous: 1 = NORMAL, 2 = FULL.
    #[test]
    fn configure_applies_durability() {
        // WAL требует файла; каталог внутри target проекта.
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/za-store-unit/configure");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let c = Connection::open(d.join("db")).unwrap();
        configure(&c, Durability::Normal).unwrap();
        assert_eq!(sync_of(&c), 1);
        configure(&c, Durability::Full).unwrap();
        assert_eq!(sync_of(&c), 2);
        let limit: i64 = c
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(limit, JOURNAL_SIZE_LIMIT);
    }

    #[test]
    fn configure_keeps_existing_pages_and_honors_full_on_a_new_file() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/za-store-unit/configure-reopen")
            .join(uuid::Uuid::now_v7().to_string());
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("db");
        {
            let db = Connection::open(&path).unwrap();
            configure(&db, Durability::Full).unwrap();
            assert_eq!(sync_of(&db), 2);
            db.execute_batch(
                "PRAGMA journal_mode=DELETE;
                 CREATE TABLE legacy(v INTEGER);
                 INSERT INTO legacy VALUES(42);",
            )
            .unwrap();
        }
        let db = Connection::open(path).unwrap();
        configure(&db, Durability::Normal).unwrap();
        assert_eq!(sync_of(&db), 1);
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let value: i64 = db
            .query_row("SELECT v FROM legacy", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, 42);
    }

    #[test]
    fn durable_job_raises_the_whole_batch_to_full_and_restores() {
        let c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "synchronous", "NORMAL").unwrap();
        let (n, rn) = sync_job(Commit::Default);
        run_batch(&c, vec![n], Durability::Normal);
        assert_eq!(rn.blocking_recv().unwrap(), Ok(1));

        let (n, rn) = sync_job(Commit::Default);
        let (d, rd) = sync_job(Commit::Durable);
        let (pause, result) = sync_job(Commit::InteractivePause);
        run_batch(&c, vec![n, pause, d], Durability::Normal);
        // Обычная команда в одной пачке с durable тоже фиксируется с FULL.
        assert_eq!(rn.blocking_recv().unwrap(), Ok(2));
        assert_eq!(result.blocking_recv().unwrap(), Ok(2));
        assert_eq!(rd.blocking_recv().unwrap(), Ok(2));
        assert_eq!(sync_of(&c), 1, "synchronous не восстановлен");
    }

    #[test]
    fn interactive_pause_uses_the_configured_synchronous_level() {
        let c = Connection::open_in_memory().unwrap();
        for (durability, expected) in [(Durability::Normal, 1), (Durability::Full, 2)] {
            c.pragma_update(None, "synchronous", durability.pragma())
                .unwrap();
            let (pause, result) = sync_job(Commit::InteractivePause);
            run_batch(&c, vec![pause], durability);
            assert_eq!(result.blocking_recv().unwrap(), Ok(expected));
            assert_eq!(sync_of(&c), expected);
        }
    }

    #[test]
    fn full_default_stays_full() {
        let c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "synchronous", "FULL").unwrap();
        let (d, rd) = sync_job(Commit::Durable);
        run_batch(&c, vec![d], Durability::Full);
        assert_eq!(rd.blocking_recv().unwrap(), Ok(2));
        assert_eq!(sync_of(&c), 2);
    }

    #[test]
    fn passive_worker_respects_a_pinned_snapshot_and_drains_on_shutdown() {
        if rusqlite::version_number() < 3_054_001 {
            return;
        }
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/za-store-unit/passive");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join(format!("{}.db", std::process::id()));
        let c = Connection::open(&path).unwrap();
        configure(&c, Durability::Normal).unwrap();
        c.execute_batch(
            "DROP TABLE IF EXISTS t; CREATE TABLE t (v BLOB); PRAGMA wal_checkpoint(TRUNCATE)",
        )
        .unwrap();
        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM t")
            .unwrap();
        let count = || {
            reader
                .query_row("SELECT COUNT(*) FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        c.execute_batch("INSERT INTO t VALUES (zeroblob(2097152))")
            .unwrap();
        assert!(pending(&c));
        let flush = || {
            let worker = Passive::start(&path, Durability::Normal).unwrap();
            worker.send.try_send(()).unwrap();
            worker.stop();
        };
        flush();
        assert_eq!(count(), 0);
        assert!(pending(&c));
        reader.execute_batch("ROLLBACK").unwrap();
        flush();
        let (log, copied) = wal_frames(&c).unwrap();
        assert!(log >= PASSIVE_AT && log == copied);
        assert_eq!(count(), 1);
        assert_eq!(sync_of(&c), 1);
        assert_eq!(
            c.pragma_query_value(None, "wal_autocheckpoint", |r| r.get::<_, i64>(0))
                .unwrap(),
            1000
        );
        drop(reader);
        drop(c);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn observation_leaves_wal_pending_and_detects_restart() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/za-store-unit/observe");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join(format!("{}.db", std::process::id()));
        let c = Connection::open(&path).unwrap();
        configure(&c, Durability::Normal).unwrap();
        c.execute_batch("DROP TABLE IF EXISTS t; CREATE TABLE t (v INTEGER)")
            .unwrap();
        if rusqlite::version_number() < 3_054_001 {
            assert!(wal_frames(&c).is_none());
            drop(c);
            std::fs::remove_file(path).unwrap();
            return;
        }
        let first = wal_frames(&c).unwrap();
        assert!(first.0 > 1);
        assert_eq!(first.1, 0);
        assert_eq!(wal_frames(&c).unwrap(), first);
        c.execute_batch("PRAGMA wal_checkpoint(PASSIVE)").unwrap();
        assert_eq!(wal_frames(&c).unwrap(), (first.0, first.0));
        let (j, result) = insert_job(1, false);
        run_batch(&c, vec![j], Durability::Normal);
        assert_eq!(result.blocking_recv().unwrap(), Ok(1));
        assert_eq!(wal_frames(&c).unwrap(), (1, 0));
        assert!(c.is_autocommit());
        assert_eq!(sync_of(&c), 1);
        drop(c);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn trim_before_full_preserves_pending_frames_and_active_snapshots() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/za-store-unit/trim");
        std::fs::create_dir_all(&d).unwrap();
        let name = format!("{}.db", std::process::id());
        let path = d.join(&name);
        let wal = d.join(format!("{name}-wal"));
        let c = Connection::open(&path).unwrap();
        configure(&c, Durability::Normal).unwrap();
        c.execute_batch(
            "DROP TABLE IF EXISTS t; CREATE TABLE t (v INTEGER); INSERT INTO t VALUES (7)",
        )
        .unwrap();
        let size = std::fs::metadata(&wal).unwrap().len();
        let mut busy = BusyCheckpoint::default();
        let pending = wal_frames(&c);
        trim_copied(&c, &wal, &mut busy, 1);
        assert_eq!(wal_frames(&c), pending);
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), size);
        if rusqlite::version_number() >= 3_054_001 {
            let reader = Connection::open(&path).unwrap();
            reader.execute_batch("BEGIN; SELECT v FROM t").unwrap();
            c.execute_batch("PRAGMA wal_checkpoint(PASSIVE)").unwrap();
            let (log, copied) = wal_frames(&c).unwrap();
            assert!(log > 0 && log == copied);
            trim_copied(&c, &wal, &mut busy, size);
            assert_eq!(busy.streak, 0);
            trim_copied(&c, &wal, &mut busy, 1);
            assert_eq!(busy.streak, 1);
            assert_eq!(wal_frames(&c), Some((log, copied)));
            let timeout: i64 = c
                .pragma_query_value(None, "busy_timeout", |r| r.get(0))
                .unwrap();
            assert_eq!(timeout, BUSY_TIMEOUT.as_millis() as i64);
            assert_eq!(
                reader
                    .query_row("SELECT v FROM t", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                7
            );
            reader.execute_batch("ROLLBACK").unwrap();
            trim_copied(&c, &wal, &mut busy, size);
            assert_eq!(std::fs::metadata(&wal).unwrap().len(), size);
            trim_copied(&c, &wal, &mut busy, 1);
            assert_eq!(busy.streak, 0);
            assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0);
        }
        let (j, result) = sync_job(Commit::Durable);
        let (insert, inserted) = insert_job(8, false);
        run_batch(&c, vec![j, insert], Durability::Normal);
        assert_eq!(result.blocking_recv().unwrap(), Ok(2));
        assert_eq!(inserted.blocking_recv().unwrap(), Ok(8));
        assert_eq!(sync_of(&c), 1);
        drop(c);
        let reopened = Connection::open(&path).unwrap();
        assert_eq!(
            reopened
                .query_row("SELECT sum(v) FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            15
        );
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn busy_checkpoint_warns_once_per_streak() {
        assert_eq!(busy_log_level(1, 9 << 20, false), Level::WARN);
        assert_eq!(busy_log_level(2, 9 << 20, false), Level::DEBUG);
        // Впервые больше JOURNAL_SIZE_LIMIT.
        assert_eq!(busy_log_level(5, 65 << 20, false), Level::WARN);
        assert_eq!(busy_log_level(6, 65 << 20, true), Level::DEBUG);
    }
}
