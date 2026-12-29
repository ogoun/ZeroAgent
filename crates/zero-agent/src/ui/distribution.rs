//! One published channel. Never accept a repository, path or URL from a browser.
use crate::operator::update;
use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use za_operator::release::{self, Distribution, Version};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) fn label([x, y, z]: Version) -> String {
    format!("{x}.{y}.{z}")
}
fn version(tag: &str) -> Option<Version> {
    let parts: Vec<_> = tag.strip_prefix('v')?.split('.').collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    let v = [a.parse().ok()?, b.parse().ok()?, c.parse().ok()?];
    (tag == format!("v{}", label(v)) && v > release::current()).then_some(v)
}
fn asset(v: Version) -> String {
    format!("ZeroAgent-{}-update.gz", label(v))
}
#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    size: usize,
}
impl Latest {
    fn available(&self) -> Option<Version> {
        let v = version(&self.tag_name)?;
        (!self.draft
            && !self.prerelease
            && self
                .assets
                .iter()
                .any(|a| a.name == asset(v) && (1..=za_web::MAX_RELEASE_BYTES).contains(&a.size)))
        .then_some(v)
    }
}
pub(super) async fn check() -> Result<Option<Version>> {
    let bytes = za_web::release_bytes(None).await?;
    serde_json::from_slice::<Latest>(&bytes)
        .map(|row| row.available())
        .map_err(|_| "invalid")
}

fn fingerprint(path: &Path) -> Result<blake3::Hash> {
    let mut hash = blake3::Hasher::new();
    let mut file = fs::File::open(path).map_err(|_| "storage")?;
    io::copy(&mut file, &mut hash).map_err(|_| "storage")?;
    Ok(hash.finalize())
}
pub(super) struct Install {
    exe: PathBuf,
    hash: blake3::Hash,
}
impl Install {
    pub fn current() -> Result<Self> {
        let exe = std::env::current_exe().map_err(|_| "storage")?;
        update::check_location(&exe).map_err(|_| "storage")?;
        Ok(Self {
            hash: fingerprint(&exe)?,
            exe,
        })
    }
    // A rename needs DELETE access. Opening the existing file with this
    // right does not delete it. While the handle is held, Windows also
    // refuses new opens that would deny us delete sharing during the switch.
    #[cfg(windows)]
    pub fn replacement_access(&self) -> Result<fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        fs::OpenOptions::new()
            .access_mode(DELETE)
            .open(&self.exe)
            .map_err(|e| match e.raw_os_error() {
                Some(32 | 33) => "locked", // sharing or lock violation
                _ => "storage",
            })
    }

    pub async fn prepare(&self, v: Version) -> Result<Candidate> {
        let bytes = za_web::release_bytes(Some(v)).await?;
        self.stage(v, bytes).await
    }
    async fn stage(&self, v: Version, bytes: Vec<u8>) -> Result<Candidate> {
        let exe = self.exe.clone();
        let initial = self.hash;
        let candidate = tokio::task::spawn_blocking(move || {
            let mut reader = flate2::bufread::GzDecoder::new(bytes.as_slice());
            let pair = Distribution::from_reader(&mut reader, v).map_err(|_| "invalid")?;
            if !reader.into_inner().is_empty() {
                return Err("invalid");
            }
            let dir = exe.parent().ok_or("storage")?;
            let versions = dir.join("versions");
            if !versions.exists() {
                fs::create_dir(&versions).map_err(|_| "storage")?
            }
            if !fs::symlink_metadata(&versions).is_ok_and(|m| m.is_dir())
                || versions.canonicalize().ok()
                    != dir.canonicalize().ok().map(|d| d.join("versions"))
            {
                return Err("storage");
            }
            let stage = versions.join(format!(".bfg-{}", super::token().map_err(|_| "storage")?));
            fs::create_dir(&stage).map_err(|_| "storage")?;
            let candidate = Candidate {
                exe,
                initial,
                stage,
                pair,
            };
            candidate.write().map_err(|_| "storage")?;
            Ok(candidate)
        })
        .await
        .map_err(|_| "storage")??;
        update::probe(&candidate.binary(), v)
            .await
            .map_err(|_| "invalid")?;
        Ok(candidate)
    }
}
pub(super) struct Candidate {
    exe: PathBuf,
    initial: blake3::Hash,
    stage: PathBuf,
    pair: Distribution,
}
impl Drop for Candidate {
    fn drop(&mut self) {
        if self
            .stage
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(".bfg-"))
        {
            let _ = fs::remove_dir_all(&self.stage);
        }
    }
}
// On Windows a reader can briefly pin a newly probed executable's parent
// directory. Retry only the staging rename, before touching the installed file.
#[cfg(windows)]
fn publish_stage(stage: &Path, target: &Path) -> Result<()> {
    for delay in [0, 50, 100, 200, 400, 800, 800, 800, 800] {
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if target.try_exists().map_err(|_| "storage")? {
            return Err("changed");
        }
        match fs::rename(stage, target) {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => continue,
            Err(_) => return Err("storage"),
        }
    }
    Err("locked")
}
#[cfg(not(windows))]
fn publish_stage(stage: &Path, target: &Path) -> Result<()> {
    fs::rename(stage, target).map_err(|_| "storage")
}

impl Candidate {
    fn binary(&self) -> PathBuf {
        self.stage.join(self.exe.file_name().expect("checked"))
    }
    fn write(&self) -> io::Result<()> {
        self.pair.write_to(&self.stage)?;
        let permissions = fs::metadata(&self.exe)?.permissions();
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt;
            fs::Permissions::from_mode(permissions.mode() & 0o755)
        };
        fs::set_permissions(self.binary(), permissions)
    }
    pub fn activate(mut self) -> Result<Switch> {
        let dir = self.exe.parent().ok_or("storage")?;
        let lock = dir.join(".bfg-switch.lock");
        let handle = fs::File::create_new(&lock).map_err(|_| "storage")?;
        drop(handle);
        self.activate_locked(InstallLock(lock))
    }
    fn activate_locked(&mut self, lock: InstallLock) -> Result<Switch> {
        let program = self.pair.program();
        let version = label(program.version());
        let target = self.stage.with_file_name(&version);
        // A sibling UI can already have installed this exact signed release.
        // Reuse it for handoff, leaving its backup and Operator packages intact.
        update::check_location(&self.exe).map_err(|_| "storage")?;
        if program.matches(&self.exe) && program.matches(&self.binary()) {
            return Ok(Switch {
                _lock: lock,
                exe: self.exe.clone(),
                backup: None,
                initial: self.initial,
                installed: blake3::hash(program.bytes()),
                version,
            });
        }
        let next = self.stage.join("next");
        let mut file = fs::File::create_new(&next).map_err(|_| "storage")?;
        file.write_all(program.bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "storage")?;
        drop(file);
        fs::set_permissions(
            &next,
            fs::metadata(self.binary())
                .map_err(|_| "storage")?
                .permissions(),
        )
        .map_err(|_| "storage")?;
        let prior = self.stage.join("previous");
        fs::create_dir(&prior).map_err(|_| "storage")?;
        let backup = target
            .join("previous")
            .join(self.exe.file_name().ok_or("storage")?);
        update::check_location(&self.exe).map_err(|_| "storage")?;
        if target.try_exists().map_err(|_| "storage")?
            || fingerprint(&self.exe)? != self.initial
            || !program.matches(&next)
            || !program.matches(&self.binary())
        {
            return Err("changed");
        }
        publish_stage(&self.stage, &target)?;
        #[cfg(windows)]
        if !program.matches(&target.join("next"))
            || !program.matches(&target.join(self.exe.file_name().ok_or("storage")?))
            || fingerprint(&self.exe)? != self.initial
        {
            let _ = fs::rename(&target, &self.stage);
            return Err("changed");
        }
        if update::switch(&self.exe, &target.join("next"), &backup).is_err() {
            if self.exe.exists() && !backup.exists() {
                let _ = fs::rename(&target, &self.stage);
            }
            return Err("storage");
        }
        self.stage = target;
        Ok(Switch {
            _lock: lock,
            exe: self.exe.clone(),
            backup: Some(backup),
            initial: self.initial,
            installed: blake3::hash(program.bytes()),
            version,
        })
    }
}
struct InstallLock(PathBuf);
impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub(super) struct Switch {
    _lock: InstallLock,
    pub exe: PathBuf,
    backup: Option<PathBuf>,
    initial: blake3::Hash,
    installed: blake3::Hash,
    pub version: String,
}
impl Switch {
    pub fn check(&self, original: bool) -> io::Result<()> {
        if fingerprint(&self.exe)
            != Ok(if original {
                self.initial
            } else {
                self.installed
            })
        {
            return Err(io::Error::other("bfg changed before startup"));
        }
        Ok(())
    }
    pub fn rollback(&self) -> io::Result<()> {
        let backup = self
            .backup
            .as_ref()
            .ok_or_else(|| io::Error::other("Existing installation retained"))?;
        if fingerprint(&self.exe) != Ok(self.installed) || fingerprint(backup) != Ok(self.initial) {
            return Err(io::Error::other("bfg changed during restart"));
        }
        fs::rename(backup, &self.exe)?;
        let dir = backup.parent().and_then(Path::parent).expect("version");
        fs::rename(
            dir,
            dir.with_file_name(format!("failed-{}", super::token()?)),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn stage_waits_for_a_short_lived_windows_reader() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("stage-{}", za_protocol::RunId::new()));
        fs::create_dir(&dir).unwrap();
        let stage = dir.join("pending");
        let target = dir.join("installed");
        fs::create_dir(&stage).unwrap();
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000)
            .open(&stage)
            .unwrap();
        assert!(fs::rename(&stage, &target).is_err());
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(140));
            drop(reader);
        });
        publish_stage(&stage, &target).unwrap();
        release.join().unwrap();
        assert!(target.is_dir());
        assert_eq!(publish_stage(&stage, &target), Err("changed"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_sharing_violation_can_be_retried_without_changing_the_exe() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("busy-{}", za_protocol::RunId::new()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("bfg.exe");
        fs::write(&exe, b"prior").unwrap();
        let install = Install {
            hash: fingerprint(&exe).unwrap(),
            exe: exe.clone(),
        };
        let open_reader = || fs::OpenOptions::new().read(true).share_mode(3).open(&exe);
        let other = open_reader().unwrap();
        assert_eq!(install.replacement_access().unwrap_err(), "locked");
        assert_eq!(fs::read(&exe).unwrap(), b"prior");
        drop(other);
        let access = install.replacement_access().unwrap();
        assert_eq!(open_reader().unwrap_err().raw_os_error(), Some(32));
        let next = dir.join("next");
        let backup = dir.join("backup");
        fs::write(&next, b"next").unwrap();
        update::switch(&exe, &next, &backup).unwrap();
        drop(access);
        assert_eq!(fs::read(&exe).unwrap(), b"next");
        assert_eq!(fs::read(&backup).unwrap(), b"prior");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_new_stable_paired_build() {
        for t in [
            "v0.0.0",
            "1.2.3",
            "v02.0.1",
            "v+2.0.1",
            "v2.0.1-beta",
            "v1.2.3/extra",
            "v2.3",
            "v2.3.4.0",
        ] {
            assert_eq!(version(t), None);
        }
        assert_eq!(version(&format!("v{}", label(release::current()))), None);
        let mut row = Latest {
            tag_name: "v999.0.0".into(),
            draft: false,
            prerelease: false,
            assets: vec![],
        };
        assert_eq!(row.available(), None);
        row.assets.push(Asset {
            name: asset([999, 0, 0]),
            size: 123,
        });
        assert_eq!(row.available(), Some([999, 0, 0]));
        row.prerelease = true;
        assert_eq!(row.available(), None);
    }
}
