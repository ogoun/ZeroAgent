//! Реальные операции от имени текущего пользователя. Ни один путь не попадает в отчёт.
use super::Check;
use crate::interactive::{copy, message};
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use tokio::net::TcpListener;

pub(super) async fn port(port: u16) -> Check {
    match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
        Ok(listener) => {
            drop(listener);
            let name = if port == 0 {
                copy("automatic", "автовыбор").to_owned()
            } else {
                port.to_string()
            };
            Check::Ok(message!(
                "loopback port for ui and daemon ({name}) was available and has been released",
                "порт ui и daemon ({name}) доступен на loopback и освобождён"
            ))
        }
        Err(e) if port != 0 && e.kind() == io::ErrorKind::AddrInUse => Check::Fail(message!(
            "port {port} is in use. Choose another or run ui without --port",
            "порт {port} занят. Выберите другой или запустите ui без --port"
        )),
        Err(_) => Check::Fail(if port == 0 {
            copy(
                "could not open a local ui port. Check loopback permissions",
                "не удалось открыть локальный порт ui. Проверьте разрешения loopback",
            )
            .into()
        } else {
            message!(
                "port {port} unavailable. Check permissions or run ui without --port",
                "порт {port} недоступен. Проверьте разрешения или запустите ui без --port"
            )
        }),
    }
}

pub(super) async fn permissions(home: Option<&Path>) -> Check {
    let Some(home) = home.map(Path::to_owned) else {
        return Check::Warn(
            copy(
                "cannot locate the bfg home directory",
                "не определён каталог bfg",
            )
            .into(),
        );
    };
    crate::interactive::localized_blocking(move || probe_profile(&home))
        .await
        .unwrap_or_else(|_| {
            Check::Fail(
                copy(
                    "cannot check profile permissions",
                    "не удалось проверить права профиля",
                )
                .into(),
            )
        })
}

fn probe_profile(home: &Path) -> Check {
    let Ok(journal) = crate::home::journal_dir(home, Path::new(".")) else {
        return Check::Fail(
            copy(
                "cannot locate the journal directory",
                "не удалось определить каталог журнала",
            )
            .into(),
        );
    };
    let projects = home.join("projects");
    let mut target = home;
    for dir in [home, &projects, &journal] {
        match fs::symlink_metadata(dir) {
            Ok(m) if plain_directory(&m) => target = dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir != home => break,
            _ => {
                return Check::Fail(if dir == home {
                    copy(
                        "ZA_HOME is inaccessible or is not a regular directory",
                        "ZA_HOME недоступен или не является обычным каталогом",
                    )
                    .into()
                } else {
                    copy(
                        "journal path is inaccessible or contains a link or a file",
                        "путь журналов недоступен или содержит ссылку либо файл",
                    )
                    .into()
                });
            }
        }
    }
    if probe_file(home).is_err() {
        return Check::Fail(
            copy(
                "check create, read, write and delete permissions in ZA_HOME",
                "проверьте создание, чтение, запись и удаление файлов в ZA_HOME",
            )
            .into(),
        );
    }
    if target != home && probe_file(target).is_err() {
        return Check::Fail(
            copy(
                "check create, read, write and delete permissions in the journal directory",
                "проверьте создание, чтение, запись и удаление файлов в каталоге журналов",
            )
            .into(),
        );
    }
    let place = if target == journal {
        copy("ZA_HOME and journal directory", "ZA_HOME и каталог журнала")
    } else if target == projects {
        copy(
            "ZA_HOME and parent of journal directory",
            "ZA_HOME и родительский каталог журналов",
        )
    } else {
        copy(
            "ZA_HOME, journal directory not created yet",
            "ZA_HOME, каталог журналов ещё не создан",
        )
    };
    Check::Ok(message!(
        "{place}. Successfully created, wrote, read and deleted a file",
        "{place}. Создание, запись, чтение и удаление файла прошли"
    ))
}

fn plain_directory(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_dir() && !meta.is_symlink()
}

// Проба не открывает существующие файлы даже при совпадении имени.
// На Windows файл удаляется при закрытии дескриптора, на Unix убираем имя сразу.
fn probe_file(dir: &Path) -> io::Result<()> {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).map_err(|_| io::Error::other("random"))?;
    let path = dir.join(format!(".bfg-probe-{:032x}", u128::from_le_bytes(id)));
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        options
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    #[cfg(not(windows))]
    fs::remove_file(&path)?;
    file.write_all(&id)?;
    file.rewind()?;
    let mut back = [0u8; 16];
    file.read_exact(&mut back)?;
    drop(file);
    if back != id
        || !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return Err(io::Error::other("profile probe"));
    }
    Ok(())
}
