//! Each UI profile has a separate lock and a compare-before-replace operation.
use std::fs;
use std::path::Path;

pub(crate) struct ProfileFile(&'static str);

struct WriteGuard(fs::File);

impl WriteGuard {
    fn acquire(file: fs::File) -> Result<Self, ()> {
        file.try_lock().map_err(|_| ())?;
        Ok(Self(file))
    }
}

impl Drop for WriteGuard {
    fn drop(&mut self) {
        // A concurrent fork may keep a duplicate descriptor until exec. Closing
        // our handle alone can leave the next profile save locked on Linux.
        let _ = self.0.unlock();
    }
}

pub(crate) const CONTROLLER: ProfileFile = ProfileFile("operator-controller.bin");
pub(crate) const NODE: ProfileFile = ProfileFile("operator-node.bin");
pub(crate) const UPDATES: ProfileFile = ProfileFile("operator-updates.bin");
pub(crate) const RUNNER: ProfileFile = ProfileFile("operator-run.pid");
pub(crate) const BOOT: ProfileFile = ProfileFile("operator-boot");
pub(crate) const RUN_LEASE: ProfileFile = ProfileFile("operator-service");
pub(crate) const SUBSCRIPTION: ProfileFile = ProfileFile("bfg-session");
pub(crate) const CHATGPT_ROUTE: ProfileFile = ProfileFile("chatgpt-route.bin");
pub(crate) const CHATGPT_MODELS: ProfileFile = ProfileFile("chatgpt-models.json");

#[cfg(windows)]
pub(crate) fn protect(input: &[u8], save: bool) -> Result<Vec<u8>, ()> {
    use windows::Security::Cryptography::{
        CryptographicBuffer as Buffer, DataProtection::DataProtectionProvider as Provider,
    };
    let op = || -> windows::core::Result<Vec<u8>> {
        let data = Buffer::CreateFromByteArray(input)?;
        let result = if save {
            Provider::CreateOverloadExplicit(&"LOCAL=user".into())?
                .ProtectAsync(&data)?
                .join()?
        } else {
            Provider::new()?.UnprotectAsync(&data)?.join()?
        };
        let mut bytes = windows::core::Array::new();
        Buffer::CopyToByteArray(&result, &mut bytes)?;
        Ok(bytes.to_vec())
    };
    op().map_err(|_| ())
}

pub(super) const RELAYS: ProfileFile = ProfileFile("relays.bin");
pub(super) const RELAY_ACCOUNT: ProfileFile = ProfileFile("account.json");
pub(super) const RELAY_CERT: ProfileFile = ProfileFile("server.pem");
pub(super) const MEMORY: ProfileFile = ProfileFile("ui-memory.bin");
pub(super) const SETTINGS: ProfileFile = ProfileFile("ui-settings.json");
pub(super) const TEMPLATES: ProfileFile = ProfileFile("ui-templates.json");
pub(super) const METRICS: ProfileFile = ProfileFile("metrics.token");

impl ProfileFile {
    pub(crate) fn exists(&self, home: &Path) -> bool {
        fs::symlink_metadata(home.join(self.0)).is_ok_and(|m| m.is_file())
    }

    fn limit(&self) -> usize {
        if self.0 == CONTROLLER.0 || self.0 == RELAYS.0 {
            1024 * 1024
        } else {
            32768
        }
    }

    pub(crate) fn read(&self, home: &Path) -> Result<Option<Vec<u8>>, ()> {
        let path = home.join(self.0);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && m.len() <= self.limit() as u64 => {
                fs::read(path).map(Some).map_err(|_| ())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(()),
        }
    }

    pub(crate) fn path(&self, home: &Path) -> std::path::PathBuf {
        home.join(self.0)
    }

    pub(crate) fn lock(&self, home: &Path) -> Result<fs::File, ()> {
        fs::create_dir_all(home).map_err(|_| ())?;
        let lock = self.path(home).with_extension("lock");
        if fs::symlink_metadata(&lock).is_ok_and(|m| !m.is_file()) {
            return Err(());
        }
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)
            .map_err(|_| ())
    }

    pub(crate) fn temporary(&self, home: &Path) -> Result<(std::path::PathBuf, fs::File), ()> {
        let tmp = home.join(format!(".{}-{}", self.0, super::token().map_err(|_| ())?));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let f = options.open(&tmp).map_err(|_| ())?;
        Ok((tmp, f))
    }

    pub(crate) fn replace(
        &self,
        home: &Path,
        old: Option<&[u8]>,
        new: Option<&[u8]>,
    ) -> Result<(), ()> {
        use std::io::Write;
        if new.is_some_and(|b| b.len() > self.limit()) {
            return Err(());
        }
        if old.is_none() && new.is_none() {
            return Ok(());
        }
        let path = self.path(home);
        let _guard = WriteGuard::acquire(self.lock(home)?)?;
        if self.read(home)?.as_deref() != old {
            return Err(());
        }
        let Some(bytes) = new else {
            return fs::remove_file(path).map_err(|_| ());
        };
        let (tmp, mut f) = self.temporary(home)?;
        let written = f.write_all(bytes).and_then(|_| f.sync_all());
        drop(f);
        if written.and_then(|_| fs::rename(&tmp, path)).is_err() {
            let _ = fs::remove_file(tmp);
            return Err(());
        }
        #[cfg(unix)]
        if self.0 == NODE.0 {
            fs::File::open(home)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| ())?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn profile_save_releases_lock_even_with_inherited_descriptor() {
    let home = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".tmp")
        .join(format!("profile-lock-{}", uuid::Uuid::now_v7()));
    let lock = NODE.lock(&home).unwrap();
    let inherited = lock.try_clone().unwrap();
    let writer = WriteGuard::acquire(lock).unwrap();
    assert!(NODE.replace(&home, None, Some(b"first")).is_err());
    drop(writer);
    NODE.replace(&home, None, Some(b"first")).unwrap();
    assert!(NODE.replace(&home, None, Some(b"stale")).is_err());
    NODE.replace(&home, Some(b"first"), Some(b"next")).unwrap();
    assert_eq!(NODE.read(&home).unwrap().as_deref(), Some(&b"next"[..]));
    drop(inherited);
    fs::remove_dir_all(home).unwrap();
}
