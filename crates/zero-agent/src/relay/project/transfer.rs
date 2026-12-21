//! Чтение ограниченными блоками. Адрес сохранения задаёт только местный оператор.
use super::{
    Channel, DEADLINE, Failure, Path, PeerTransport, Reply, Request, Tunnel, Verb, read, run,
    settings, timeout, write,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};
use tokio::io::AsyncReadExt;
use za_core::{
    Access,
    paths::{self, ResolvedPath, Roots},
};

pub(super) const MAX: u64 = 64 * 1024 * 1024;
pub(super) const BLOCK: u64 = 1024 * 1024;

pub(super) fn binding(path: &Path) -> String {
    blake3::hash(path.as_os_str().as_encoded_bytes())
        .to_hex()
        .to_string()
}

pub(super) fn relative(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 1024
        && !file.contains(['\\', ':'])
        && !file
            .chars()
            .any(|c| c.is_control() || za_core::text::hidden_char(c))
        && file.split('/').all(|c| {
            !c.is_empty()
                && !c.starts_with('.')
                && c.trim() == c
                && !c.ends_with('.')
                && !paths::secret_name(c)
                && !c.eq_ignore_ascii_case("AGENTS.md")
        })
}

pub(super) fn resolve(home: &Path, project: &Path, file: &str) -> Result<ResolvedPath, Failure> {
    if !relative(file) {
        return Err(Failure::Refused);
    }
    let mut roots = Roots::canonical(project, home).map_err(|_| Failure::Refused)?;
    if let Some(user) = crate::home::user_home() {
        roots = roots.with_home(&user).map_err(|_| Failure::Refused)?;
    }
    let lex = paths::classify(&roots.project, file).map_err(|_| Failure::Refused)?;
    let checked = paths::resolve(&roots, &lex, Access::Write).map_err(|_| Failure::Refused)?;
    if !checked.inside || checked.protected || checked.path != lex.as_path() {
        return Err(Failure::Refused);
    }
    Ok(checked)
}

pub(super) fn checksum(source: &mut File) -> Result<String, Failure> {
    source.rewind().map_err(|_| Failure::Refused)?;
    let mut hash = blake3::Hasher::new();
    if std::io::copy(&mut source.take(MAX + 1), &mut hash).map_err(|_| Failure::Refused)? > MAX {
        return Err(Failure::Refused);
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub(super) async fn load(
    home: &Path,
    project: &str,
    file: &str,
    offset: u64,
    permitted: &str,
) -> Result<(Reply, Vec<u8>), Failure> {
    let cfg = settings(home)?;
    let share = cfg
        .projects
        .get(project)
        .filter(|s| s.allows(Verb::Read))
        .ok_or(Failure::Refused)?;
    let root = run::canonical_project(&share.path).map_err(|_| Failure::Refused)?;
    if binding(&root) != permitted || offset > MAX {
        return Err(Failure::Refused);
    }
    let r = resolve(home, &root, file)?;
    tokio::task::spawn_blocking(move || {
        let mut f = paths::open_checked(&r, false).map_err(|_| Failure::Refused)?;
        let metadata = f.metadata().map_err(|_| Failure::Refused)?;
        let total = metadata.len();
        if !metadata.is_file()
            || !paths::single_link(&f).unwrap_or(false)
            || total > MAX
            || offset > total
        {
            return Err(Failure::Refused);
        }
        let size = (total - offset).min(BLOCK);
        f.seek(SeekFrom::Start(offset))
            .map_err(|_| Failure::Refused)?;
        let mut bytes = vec![0; size as usize];
        f.read_exact(&mut bytes).map_err(|_| Failure::Refused)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let whole = if offset + size == total {
            Some(checksum(&mut f)?)
        } else {
            None
        };
        Ok((
            Reply::Chunk {
                offset,
                total,
                size: size as u32,
                digest,
                whole,
            },
            bytes,
        ))
    })
    .await
    .map_err(|_| Failure::Refused)?
}

pub(super) async fn block(
    tunnel: &Tunnel,
    peer: &str,
    project: &str,
    file: &str,
    offset: u64,
) -> Result<(Vec<u8>, Option<String>), Failure> {
    let mut stream = tunnel.sender().open(peer, Channel::Files).await?;
    write(
        &mut stream,
        &Request::Fetch {
            project: project.into(),
            file: file.into(),
            offset,
        },
    )
    .await?;
    let header = read::<Reply>(&mut stream).await?;
    let Reply::Chunk {
        offset: at,
        total,
        size,
        digest,
        whole,
    } = header
    else {
        return Err(Failure::Refused);
    };
    if offset != at
        || total > MAX
        || total < at
        || u64::from(size) != (total - at).min(BLOCK)
        || whole.is_some() != (at + u64::from(size) == total)
    {
        return Err(Failure::Protocol);
    }
    let mut bytes = vec![0; size as usize];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(|_| Failure::Connection)?;
    if blake3::hash(&bytes).to_hex().as_str() != digest {
        return Err(Failure::Protocol);
    }
    Ok((bytes, whole))
}

pub(super) async fn fetch(
    tunnel: &Tunnel,
    home: &Path,
    peer: &str,
    project: &str,
    file: &str,
    output: &str,
) -> Result<(), Failure> {
    if !relative(file) {
        return Err(Failure::Refused);
    }
    let root = run::canonical_project(Path::new(".")).map_err(|_| Failure::Refused)?;
    let destination = resolve(home, &root, output)?;
    if destination.path.try_exists().unwrap_or(true) {
        return Err(Failure::Refused);
    }
    let id = blake3::hash(
        &serde_json::to_vec(&(peer, project, file, binding(&destination.path)))
            .map_err(|_| Failure::Protocol)?,
    );
    let mut path = paths::private_home_dir(home, "transfers").map_err(|_| Failure::Refused)?;
    path.push(format!("{}.part", id.to_hex()));
    #[cfg(unix)]
    paths::create_private_file(&path).map_err(|_| Failure::Refused)?;
    let part = ResolvedPath {
        path,
        inside: false,
        protected: false,
    };
    let mut f = paths::open_checked(&part, true).map_err(|_| Failure::Refused)?;
    if !paths::single_link(&f).unwrap_or(false) || f.try_lock().is_err() {
        return Err(Failure::Refused);
    }
    let mut offset = f.seek(SeekFrom::End(0)).map_err(|_| Failure::Refused)?;
    if offset > MAX {
        return Err(Failure::Refused);
    }
    let start = offset;
    let hash = loop {
        let result = timeout(DEADLINE, block(tunnel, peer, project, file, offset))
            .await
            .map_err(|_| Failure::Connection)?;
        let (bytes, whole) = result?;
        f.write_all(&bytes).map_err(|_| Failure::Refused)?;
        offset += bytes.len() as u64;
        if let Some(expected) = whole {
            if checksum(&mut f)? != expected {
                f.set_len(0).map_err(|_| Failure::Refused)?;
                return Err(Failure::Protocol);
            }
            break expected;
        }
    };
    f.rewind().map_err(|_| Failure::Refused)?;
    let mut target = paths::create_new_checked(&destination).map_err(|_| Failure::Refused)?;
    let copied = std::io::copy(&mut f, &mut target).map_err(|_| Failure::Refused)?;
    target.sync_all().map_err(|_| Failure::Refused)?;
    if copied != offset || checksum(&mut target)? != hash {
        return Err(Failure::Protocol);
    }
    drop(f);
    let _ = paths::remove_checked(&part);
    println!("{} bytes, BLAKE3 {hash}, resumed at {start}", offset);
    Ok(())
}

#[test]
fn rejects_hidden_paths_secrets_and_ambiguous_names() {
    for p in [
        "../data",
        "config/.env",
        "AGENTS.md",
        "abc.pem",
        "x/.git/config",
        "a/b.",
        "a//b",
        "C:/test",
        "a\\b",
        "x:stream",
        "./key",
        "x\n",
    ] {
        assert!(!relative(p), "{p:?}");
    }
    assert!(relative("files/данные 2.txt"));
}
