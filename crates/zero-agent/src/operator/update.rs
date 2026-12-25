//! Only signed, newer binaries received over the paired channel are eligible.
//! Keep credentials, settings, service registration and node identity in place.
use super::{Error, Operator, Profile, Result, autostart::Action, exclusive};
use crate::ui::profile::{NODE, UPDATES};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_operator::release::Verified;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    On,
    Failed,
}

fn supported(exe: &Path) -> bool {
    cfg!(all(
        target_arch = "x86_64",
        any(windows, target_os = "linux")
    )) && exe
        .file_name()
        .is_some_and(|s| s == if cfg!(windows) { "bfg.exe" } else { "bfg" })
}

fn configured(home: &Path, exe: &Path) -> Result<bool> {
    if !supported(exe) {
        return Ok(false);
    }
    Ok(match UPDATES.read(home).map_err(|_| Error::Storage)? {
        // A manual installation has the same default as an SSH installation.
        // An explicit choice still disables updates or pins one executable.
        None => true,
        Some(marker) => marker == exe.as_os_str().as_encoded_bytes(),
    })
}

pub(super) fn enabled(home: &Path) -> bool {
    env::current_exe()
        .ok()
        .is_some_and(|exe| configured(home, &exe).unwrap_or(false))
}

pub(super) fn manage(home: &Path, action: Action) -> Result<()> {
    let _guard = exclusive(home)?;
    let exe = env::current_exe().map_err(|_| Error::Storage)?;
    let original = UPDATES.read(home).map_err(|_| Error::Storage)?;
    let marker: Option<&[u8]> = match action {
        Action::Enable if NODE.exists(home) && supported(&exe) => {
            Some(exe.as_os_str().as_encoded_bytes())
        }
        Action::Enable => return Err(Error::Storage),
        Action::Disable => Some(b"disabled"),
        Action::Status => None,
    };
    if let Some(marker) = marker {
        UPDATES
            .replace(home, original.as_deref(), Some(marker))
            .map_err(|_| Error::Storage)?;
    }
    let status = if configured(home, &exe)? {
        "enabled"
    } else {
        "disabled"
    };
    println!("ZeroAgent Operator updates: {status}");
    Ok(())
}

pub(super) struct Candidate {
    staged: PathBuf,
    exe: PathBuf,
    package: Verified,
    _guard: fs::File,
}

impl Drop for Candidate {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.staged);
    }
}

pub(crate) fn check_location(exe: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(exe).map_err(|_| Error::Storage)?;
    if !supported(exe) || !metadata.is_file() || !exe.is_absolute() {
        return Err(Error::Storage);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let user = fs::metadata("/proc/self")
            .map_err(|_| Error::Storage)?
            .uid();
        if metadata.uid() != user || metadata.mode() & 0o6022 != 0 {
            return Err(Error::Untrusted);
        }
        for path in exe.ancestors().skip(1) {
            let m = fs::symlink_metadata(path).map_err(|_| Error::Storage)?;
            if !m.is_dir() || (m.uid() != 0 && m.uid() != user) || m.mode() & 0o022 != 0 {
                return Err(Error::Untrusted);
            }
        }
    }
    Ok(())
}

pub(crate) async fn probe(path: &Path, version: [u32; 3]) -> Result<()> {
    let mut spec = CommandSpec::new(
        path,
        path.parent().ok_or(Error::Storage)?,
        Duration::from_secs(10),
    );
    spec.env_mode = EnvMode::Clear;
    spec.args.push("--version".into());
    spec.capture_limit = 512;
    let out = DirectRunner.run(spec).await.map_err(|_| Error::Storage)?;
    let [a, b, c] = version;
    if out.exit != Exit::Code(0)
        || out.stdout_truncated
        || out.stdout.trim() != format!("bfg {a}.{b}.{c}")
    {
        return Err(Error::Untrusted);
    }
    Ok(())
}

pub(super) async fn prepare(home: &Path) -> Result<Option<Candidate>> {
    let guard = exclusive(home)?;
    let exe = env::current_exe().map_err(|_| Error::Storage)?;
    if !configured(home, &exe)? {
        return Ok(None);
    }
    check_location(&exe)?;
    let profile = Profile::<Operator>::open(home, NODE, || Err(Error::Storage))?;
    let Some(package) = profile.data.update().await? else {
        return Ok(None);
    };
    let staged = exe.with_file_name(format!(
        ".bfg-update-{}{}",
        za_protocol::RunId::new(),
        env::consts::EXE_SUFFIX
    ));
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);
    let mut file = options
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(|_| Error::Storage)?;
    let candidate = Candidate {
        staged,
        exe,
        package,
        _guard: guard,
    };
    let write = file
        .write_all(candidate.package.bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    write.map_err(|_| Error::Storage)?;
    if !candidate.package.matches(&candidate.staged) {
        return Err(Error::Changed);
    }
    probe(&candidate.staged, candidate.package.version()).await?;
    Ok(Some(candidate))
}

pub(crate) fn switch(exe: &Path, staged: &Path, backup: &Path) -> Result<()> {
    if backup.try_exists().map_err(|_| Error::Storage)? {
        return Err(Error::Changed);
    }
    #[cfg(windows)]
    fs::rename(exe, backup).map_err(|_| Error::Storage)?;
    #[cfg(not(windows))]
    fs::hard_link(exe, backup).map_err(|_| Error::Storage)?;
    if fs::rename(staged, exe).is_err() {
        #[cfg(windows)]
        fs::rename(backup, exe).map_err(|_| Error::Changed)?;
        #[cfg(not(windows))]
        let _ = fs::remove_file(backup);
        return Err(Error::Storage);
    }
    Ok(())
}

impl Candidate {
    pub(super) fn activate(self, home: &Path) -> Result<()> {
        check_location(&self.exe)?;
        if !self.package.matches(&self.staged) || !configured(home, &self.exe)? {
            return Err(Error::Changed);
        }
        let backup = self
            .exe
            .with_file_name(format!("bfg.previous-{}", za_protocol::RunId::new()));
        switch(&self.exe, &self.staged, &backup)?;
        #[cfg(target_os = "linux")]
        let _ = DirectRunner::exec_operator(&self.exe, home);
        #[cfg(windows)]
        if self._guard.unlock().is_ok()
            && env::current_exe().ok().as_ref() == Some(&self.exe)
            // The parent already has the correct profile environment. No secondary
            // launcher or version-specific --background flag is necessary.
            && DirectRunner::operator_without_handles().is_ok()
        {
            return Ok(());
        }
        fs::rename(backup, &self.exe).map_err(|_| Error::Changed)?;
        Err(Error::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_preserves_original_and_failed_move_recovers() {
        let dir = std::env::temp_dir().join(format!("switch-{}", za_protocol::RunId::new()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("old");
        let staged = dir.join("new");
        let backup = dir.join("backup");
        fs::write(&exe, b"prior").unwrap();
        assert!(switch(&exe, &staged, &backup).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"prior");
        fs::write(&staged, b"next").unwrap();
        switch(&exe, &staged, &backup).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"next");
        assert_eq!(fs::read(&backup).unwrap(), b"prior");
        assert!(switch(&exe, &staged, &backup).is_err());
        fs::remove_file(exe).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    #[cfg(all(target_arch = "x86_64", any(windows, target_os = "linux")))]
    fn updates_default_on_for_manual_and_ssh_installs_and_respect_explicit_choices() {
        let dir = std::env::temp_dir().join(format!("mode-{}", za_protocol::RunId::new()));
        let name = if cfg!(windows) { "bfg.exe" } else { "bfg" };
        let dedicated = dir.join("ZeroAgent-Operator").join(name);
        let manual = dir.join(name);
        assert!(configured(&dir, &dedicated).unwrap());
        assert!(configured(&dir, &manual).unwrap());
        assert!(!configured(&dir, &dedicated.with_file_name("other")).unwrap());
        fs::create_dir(&dir).unwrap();
        UPDATES.replace(&dir, None, Some(b"disabled")).unwrap();
        assert!(!configured(&dir, &dedicated).unwrap());
        assert!(!configured(&dir, &manual).unwrap());
        UPDATES
            .replace(
                &dir,
                Some(b"disabled"),
                Some(manual.as_os_str().as_encoded_bytes()),
            )
            .unwrap();
        assert!(configured(&dir, &manual).unwrap());
        assert!(!configured(&dir, &dedicated).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }
}
