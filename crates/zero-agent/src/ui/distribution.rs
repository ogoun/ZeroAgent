//! One published channel. Never accept a repository, path or URL from a browser.
use crate::operator::update;
use reqwest::{Client, Url};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use za_operator::release::{self, Distribution, Version};

const LATEST: &str = "https://api.github.com/repos/ogoun/ZeroAgent/releases/latest";
const MAX_FEED: usize = 540 * 1024 * 1024;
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
                .any(|a| a.name == asset(v) && (1..=MAX_FEED).contains(&a.size)))
        .then_some(v)
    }
}
fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}
fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .user_agent("ZeroAgent-Updater")
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 4 && allowed(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "network")
}
async fn fetch(url: &str, limit: usize, secs: u64) -> Result<Vec<u8>> {
    let mut res = client()?
        .get(url)
        .timeout(Duration::from_secs(secs))
        .send()
        .await
        .map_err(|_| "network")?;
    if res.status() != reqwest::StatusCode::OK
        || res.content_length().is_some_and(|n| n > limit as u64)
    {
        return Err("network");
    }
    let mut bytes = Vec::new();
    while let Some(b) = res.chunk().await.map_err(|_| "network")? {
        if b.len() > limit - bytes.len() {
            return Err("invalid");
        }
        bytes.extend_from_slice(&b);
    }
    Ok(bytes)
}
pub(super) async fn check() -> Result<Option<Version>> {
    let bytes = fetch(LATEST, 512 * 1024, 15).await?;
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
    pub async fn prepare(&self, v: Version) -> Result<Candidate> {
        let url = format!(
            "https://github.com/ogoun/ZeroAgent/releases/download/v{}/{}",
            label(v),
            asset(v)
        );
        let bytes = fetch(&url, MAX_FEED, 600).await?;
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
        fs::rename(&self.stage, &target).map_err(|_| "storage")?;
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
            backup,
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
    backup: PathBuf,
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
        if fingerprint(&self.exe) != Ok(self.installed)
            || fingerprint(&self.backup) != Ok(self.initial)
        {
            return Err(io::Error::other("bfg changed during restart"));
        }
        fs::rename(&self.backup, &self.exe)?;
        let dir = self
            .backup
            .parent()
            .and_then(Path::parent)
            .expect("version");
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
    #[test]
    fn only_release_redirects() {
        for u in [
            "http://github.com",
            "https://github.com.evil.test",
            "https://x@github.com",
            "https://localhost/",
            "https://github.com:123/",
        ] {
            assert!(!allowed(&Url::parse(u).unwrap()))
        }
        assert!(allowed(
            &Url::parse("https://release-assets.githubusercontent.com/a?b").unwrap()
        ));
    }
}
