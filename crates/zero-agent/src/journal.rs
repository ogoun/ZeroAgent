//! Открытие журнала проекта с ограниченным повтором на `Locked`.
//!
//! На Windows ОС снимает блокировку `journal.lock` убитого процесса не
//! мгновенно, поэтому сразу после аварийного завершения открытие может
//! получить [`StoreError::Locked`]. Повтор ограничен: живой владелец
//! блокировки (второй процесс) всё равно даёт `Locked` примерно через секунду.
//!
//! Команды бинарника работают в однопоточном рантайме tokio (`main.rs`): сон потока там
//! остановил бы всё остальное (Ctrl+C, зонды). Поэтому команды открывают журнал
//! [`open_retrying_async`] и [`open_read_only_async`]: попытка — в `spawn_blocking`, пауза —
//! `tokio::time::sleep` (M1 ревью задачи 5 R1-M). [`open_retrying`] с паузой потока — для
//! кода вне рантайма (тесты).

use std::path::Path;
use std::time::Duration;

use za_store::{ProjectStore, StoreError};

/// Restore the journal and its blobs in a new profile, never into a live one.
pub fn restore_profile(
    dir: &Path,
    project: &Path,
    name: &str,
    target: &Path,
) -> Result<std::path::PathBuf, StoreError> {
    if !target.is_absolute() {
        return Err(StoreError::Io("для --into нужен абсолютный путь".into()));
    }
    let dest = crate::home::journal_dir(target, project)?;
    let builder = &mut std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(target)?;
    builder.create(target.join("projects"))?;
    za_store::backup::restore(dir, name, &dest)?;
    Ok(dest)
}

/// Сколько раз повторить открытие после `Locked`.
/// Окно около 3 с: на Windows закрытие журнала (потоки, контрольная точка WAL)
/// и снятие блокировки убитого процесса под нагрузкой занимают больше секунды.
pub const OPEN_RETRIES: u32 = 30;
/// Пауза между попытками открытия.
pub const OPEN_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Открывает журнал в `dir`; при `Locked` повторяет до [`OPEN_RETRIES`] раз
/// с паузой [`OPEN_RETRY_DELAY`]. Прочие ошибки возвращаются сразу. Пауза — сон потока:
/// только вне рантайма tokio (тесты); команды — [`open_retrying_async`].
pub fn open_retrying(dir: &Path) -> Result<ProjectStore, StoreError> {
    let mut left = OPEN_RETRIES;
    loop {
        match ProjectStore::open(dir) {
            Err(StoreError::Locked) if left > 0 => {
                left -= 1;
                tracing::debug!(dir = %dir.display(), left, "журнал занят, повтор открытия");
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
            r => return r,
        }
    }
}

/// [`open_retrying`] для команд: открытие — вне потоков рантайма, пауза — асинхронная.
pub async fn open_retrying_async(dir: &Path) -> Result<ProjectStore, StoreError> {
    if crate::ui::dialog::connected() {
        return retry_async(dir, ProjectStore::open_interactive).await;
    }
    retry_async(dir, ProjectStore::open).await
}

/// Журнал только для чтения ([`ProjectStore::open_read_only`]: без миграции схемы, без
/// записи, без создания) с тем же повтором на `Locked` (M14 ревью задачи 5 R1-M).
pub async fn open_read_only_async(dir: &Path) -> Result<ProjectStore, StoreError> {
    retry_async(dir, ProjectStore::open_read_only).await
}

/// Resume inspects the saved state under the same lock as normal execution.
pub(crate) async fn open_for_resume_async(
    dir: &Path,
    recover: Option<za_protocol::RunId>,
) -> Result<ProjectStore, StoreError> {
    let interactive = crate::ui::dialog::connected();
    retry_async(dir, move |path| {
        match ProjectStore::open_for_resume(path, recover) {
            Err(StoreError::Locked) if interactive && path.join("journal.db").is_file() => {
                ProjectStore::open_interactive(path)
            }
            result => result,
        }
    })
    .await
}

async fn retry_async(
    dir: &Path,
    open: impl Fn(&Path) -> Result<ProjectStore, StoreError> + Copy + Send + 'static,
) -> Result<ProjectStore, StoreError> {
    let mut left = OPEN_RETRIES;
    loop {
        let d = dir.to_path_buf();
        let r = tokio::task::spawn_blocking(move || open(&d))
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        match r {
            Err(StoreError::Locked) if left > 0 => {
                left -= 1;
                tracing::debug!(dir = %dir.display(), left, "журнал занят, повтор открытия");
                tokio::time::sleep(OPEN_RETRY_DELAY).await;
            }
            r => return r,
        }
    }
}
