//! Profile-local discovery. Only display metadata, never a login link or session ticket.
//! A held file lock identifies a live process even across PID reuse or an unclean exit.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
pub(super) struct Instance {
    pid: u32,
    port: u16,
    version: [u32; 3],
    root: PathBuf,
    #[serde(default)]
    relay: bool,
}
impl Instance {
    fn line(&self) -> String {
        let [a, b, c] = self.version;
        let path: String = self
            .root
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        format!(
            "http://127.0.0.1:{}/  bfg {a}.{b}.{c}  PID {}  {}{}",
            self.port,
            self.pid,
            path.strip_prefix(r"\\?\").unwrap_or(&path),
            if self.relay { "  · Relay" } else { "" }
        )
    }
}
pub(super) struct Lease {
    path: PathBuf,
    guard: Option<File>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        self.guard.take();
        let _ = fs::remove_file(self.path.with_extension("lock"));
    }
}
fn directory(home: &Path) -> io::Result<PathBuf> {
    let dir = home.join("ui-instances");
    if !dir.try_exists()? {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    if !dir.symlink_metadata()?.is_dir()
        || dir.canonicalize()? != home.canonicalize()?.join("ui-instances")
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
pub(super) fn publish(home: &Path, port: u16, relay: bool) -> io::Result<Lease> {
    let entry = Instance {
        pid: std::process::id(),
        port,
        version: za_operator::release::current(),
        root: std::env::current_dir()?.canonicalize()?,
        relay,
    };
    let path = directory(home)?.join(format!("{}.json", uuid::Uuid::now_v7()));
    let file = File::create_new(path.with_extension("lock"))?;
    file.lock()?;
    let lease = Lease {
        path,
        guard: Some(file),
    };
    File::create_new(&lease.path)?.write_all(&serde_json::to_vec(&entry)?)?;
    Ok(lease)
}
fn active(path: &Path) -> Option<Instance> {
    if path.extension()? != "json"
        || !path.symlink_metadata().ok()?.is_file()
        || path.metadata().ok()?.len() > 256 * 1024
    {
        return None;
    }
    let lock = path.with_extension("lock");
    if !lock.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let file = File::options().read(true).write(true).open(lock).ok()?;
    if !matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
fn all(home: &Path) -> io::Result<Vec<Instance>> {
    let mut list = Vec::new();
    if !home.join("ui-instances").try_exists()? {
        return Ok(list);
    }
    for entry in fs::read_dir(directory(home)?)?.flatten() {
        if let Some(i) = active(&entry.path()) {
            list.push(i)
        }
    }
    list.sort_by_key(|i| std::cmp::Reverse((i.version, i.pid)));
    Ok(list)
}
pub(super) fn lines(home: &Path) -> Vec<String> {
    all(home)
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.line())
        .collect()
}
pub(super) fn newer(home: &Path) -> bool {
    let Ok(root) = std::env::current_dir().and_then(|p| p.canonicalize()) else {
        return false;
    };
    all(home)
        .unwrap_or_default()
        .iter()
        .any(|i| i.relay && i.root == root && i.version > za_operator::release::current())
}
pub fn list(home: &Path) -> io::Result<()> {
    let instances = all(home)?;
    if instances.is_empty() {
        println!(
            "{}",
            crate::interactive::copy(
                "No running UI found in this profile. Discovery requires bfg 0.0.20+.",
                "В этом профиле не найден работающий UI. Поиск поддерживается с bfg 0.0.20."
            )
        )
    }
    for instance in instances {
        println!("{}", instance.line())
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn only_live_servers_and_no_credentials() {
        let dir = std::env::temp_dir().join(uuid::Uuid::now_v7().to_string());
        let lease = super::publish(&dir, 31415, true).unwrap();
        let rows = super::lines(&dir);
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].starts_with("http://127.0.0.1:31415/  bfg ") && rows[0].ends_with(" · Relay")
        );
        drop(lease);
        assert!(super::lines(&dir).is_empty());
        std::fs::remove_dir(dir.join("ui-instances")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
