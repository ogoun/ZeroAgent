//! Удаляется только собственное закрытое хранилище проекта. Журнал заблокирован
//! от момента выбора каталога до записи итога. Содержимое точек не выводится.
use super::{
    ACTOR_USER, CheckpointsCmdError, canonical_project, display_path, home, open_existing,
};
use serde_json::json;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
};
use za_store::{AuditNew, ProjectStore};

#[derive(Debug, PartialEq)]
struct Inventory {
    dir: PathBuf,
    files: u64,
    bytes: u64,
    fingerprint: blake3::Hash,
}

fn unsafe_path() -> io::Error {
    io::Error::other("неожиданный путь, ссылка или специальный файл в хранилище")
}

fn checked(path: &Path) -> io::Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(unsafe_path());
        }
    }
    if m.is_symlink() || !(m.is_dir() || m.is_file()) || fs::canonicalize(path)? != path {
        return Err(unsafe_path());
    }
    Ok(m)
}

fn checked_journal(root: &Path, project: &Path) -> io::Result<PathBuf> {
    let base = fs::canonicalize(root)?;
    let projects = base.join("projects");
    let journal = projects.join(home::project_id(project)?);
    for parent in [&projects, &journal] {
        if !checked(parent)?.is_dir() {
            return Err(unsafe_path());
        }
    }
    if !checked(&journal.join(crate::run::JOURNAL_FILE))?.is_file() {
        return Err(unsafe_path());
    }
    Ok(journal)
}

fn inventory(root: &Path, project: &Path) -> io::Result<Option<Inventory>> {
    let journal = checked_journal(root, project)?;
    let dir = journal.join("checkpoints");
    if !dir.try_exists()? {
        return Ok(None);
    }
    if !checked(&dir)?.is_dir() || fs::canonicalize(project)?.starts_with(&dir) {
        return Err(unsafe_path());
    }
    let mut queue = vec![dir.clone()];
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut hash = blake3::Hasher::new();
    while let Some(path) = queue.pop() {
        let m = checked(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if m.dev() != fs::metadata(&journal)?.dev() {
                return Err(unsafe_path());
            }
        }
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(&[0, u8::from(m.is_dir())]);
        hash.update(&m.len().to_le_bytes());
        hash.update(
            &m.modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_le_bytes(),
        );
        if m.is_dir() {
            let mut children = fs::read_dir(&path)?
                .map(|e| e.map(|c| c.path()))
                .collect::<io::Result<Vec<_>>>()?;
            children.sort();
            queue.extend(children);
        } else {
            files += 1;
            bytes = bytes.saturating_add(m.len());
        }
    }
    Ok(Some(Inventory {
        dir,
        files,
        bytes,
        fingerprint: hash.finalize(),
    }))
}

async fn audit(
    store: &ProjectStore,
    plan: &Inventory,
    state: &str,
) -> Result<(), CheckpointsCmdError> {
    store
        .append_audit(AuditNew {
            actor: ACTOR_USER.to_owned(),
            action: "checkpoint.prune".into(),
            target: "checkpoints".into(),
            payload: json!({
                "state": state,
                "files": plan.files,
                "bytes": plan.bytes,
                "inventory": plan.fingerprint.to_hex().to_string()
            }),
        })
        .await?;
    Ok(())
}

pub async fn cmd_prune(
    home: &Path,
    project: &Path,
    all: bool,
) -> Result<ExitCode, CheckpointsCmdError> {
    let project = canonical_project(project)?;
    checked_journal(home, &project)?;
    let store = open_existing(home, &project).await?;
    let Some(plan) = inventory(home, &project)? else {
        eprintln!("Хранилище контрольных точек отсутствует.");
        return Ok(ExitCode::SUCCESS);
    };
    eprintln!(
        "Проект {}\nХранилище {}\nФайлов {}, байт {}. Все прежние точки восстановления проекта будут потеряны. Файлы проекта и журнал сохранятся.",
        display_path(&project),
        display_path(&plan.dir),
        plan.files,
        plan.bytes
    );
    if !all {
        eprintln!("Предпросмотр. Для очистки повторите команду с --all.");
        return Ok(ExitCode::SUCCESS);
    }
    if crate::interactive::confirm("Безвозвратно удалить все контрольные точки проекта?")?
        != Some(true)
    {
        eprintln!("Очистка отменена.");
        return Ok(ExitCode::SUCCESS);
    }
    audit(&store, &plan, "approved").await?;
    let result = match inventory(home, &project) {
        Ok(Some(now)) if now == plan => fs::remove_dir_all(&plan.dir),
        Ok(_) => Err(io::Error::other("хранилище изменилось после предпросмотра")),
        Err(e) => Err(e),
    };
    audit(
        &store,
        &plan,
        if result.is_ok() { "removed" } else { "failed" },
    )
    .await?;
    result?;
    eprintln!("Хранилище контрольных точек очищено.");
    Ok(ExitCode::SUCCESS)
}
