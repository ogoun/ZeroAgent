//! Run from a verified SSH staging directory. Never execute the old binary
//! to discover its owner. Only a matching managed service can be replaced.
use super::{BOOT, Change, Error, NODE, Path, Result};
use crate::operator::{Operator, Profile, exclusive, now, read_code, update};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use za_operator::install::BootIssue;

#[cfg(any(windows, target_os = "linux"))]
async fn control(home: &Path, exe: &Path, op: Change) -> Result<()> {
    if super::platform::apply(home, exe, op).await? {
        Ok(())
    } else {
        Err(BootIssue::Ownership.into())
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn control(_: &Path, _: &Path, _: Change) -> Result<()> {
    Err(Error::Autostart)
}

fn destination(staged: &Path) -> Result<PathBuf> {
    let dir = staged.parent().ok_or(Error::Storage)?;
    if !dir
        .file_name()
        .is_some_and(|s| s == "ZeroAgent-Operator-Setup")
    {
        return Err(BootIssue::Ownership.into());
    }
    let target = dir
        .parent()
        .ok_or(Error::Storage)?
        .join("ZeroAgent-Operator");
    for p in [dir, target.as_path()] {
        if !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !redirected(&m)) {
            return Err(BootIssue::Ownership.into());
        }
    }
    let exe = target.join(staged.file_name().ok_or(Error::Storage)?);
    for p in [staged, exe.as_path()] {
        update::check_location(p).map_err(|_| BootIssue::Ownership)?;
    }
    Ok(exe)
}
fn redirected(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

// Hard links keep the old image recoverable and make a pre-existing backup
// a conflict. The staged executable is on the same filesystem as its target.
fn swap(staged: &Path, exe: &Path, backup: &Path) -> Result<()> {
    let next = exe.with_file_name("bfg.incoming");
    // A running image cannot be renamed on every supported version of Windows.
    let mut image = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&next)
        .map_err(|_| BootIssue::Files)?;
    let mut copy = || -> std::io::Result<()> {
        std::io::copy(&mut fs::File::open(staged)?, &mut image)?;
        image.set_permissions(fs::metadata(staged)?.permissions())?;
        image.sync_all()
    };
    let copied = copy();
    drop(image);
    if copied.is_err() {
        let _ = fs::remove_file(next);
        return Err(BootIssue::Files.into());
    }
    if fs::hard_link(exe, backup).is_err() {
        let _ = fs::remove_file(next);
        return Err(BootIssue::Files.into());
    }
    if fs::rename(&next, exe).is_err() {
        let _ = fs::remove_file(next);
        let _ = fs::remove_file(backup);
        return Err(BootIssue::Files.into());
    }
    Ok(())
}

pub(in crate::operator) async fn replace(home: &Path, agent: SocketAddr) -> Result<()> {
    match run(home, agent).await {
        Ok(()) => {
            println!("BFG_BOOT_ENABLED");
            Ok(())
        }
        Err(e) => {
            let issue = match e {
                // Before probing, Untrusted denotes a different binding, name
                // or controller. The probe maps its own TLS errors separately.
                Error::Untrusted | Error::Name => BootIssue::Ownership,
                Error::Autostart if cfg!(windows) => BootIssue::Scheduler,
                _ => super::registration_issue(&e),
            };
            eprintln!("{}", issue.marker());
            Err(issue.into())
        }
    }
}

async fn run(home: &Path, agent: SocketAddr) -> Result<()> {
    let staged = std::env::current_exe().map_err(|_| Error::Storage)?;
    let exe = destination(&staged)?;
    let code = read_code()?;
    if BOOT.read(home).map_err(|_| Error::Storage)?.as_deref() != Some(b"v1") {
        return Err(BootIssue::Ownership.into());
    }
    control(home, &exe, Change::Status).await?;
    let read = || Profile::<Operator>::open(home, NODE, || Err(Error::Storage));
    let mut candidate = read()?;
    super::validate_invitation(|| candidate.data.replace_route(agent, code.trim_end(), now()?))
        .await?;
    candidate
        .data
        .probe_connection()
        .await
        .map_err(|e| super::registration_issue(&e))?;
    // Re-read under the same lock as poll, maintenance, recovery and update.
    // In particular a pending report must not disappear during a re-enrollment.
    let guard = exclusive(home)?;
    let mut profile = read()?;
    profile.data.replace_route(agent, code.trim_end(), now()?)?;
    let old = profile.original.clone().ok_or(Error::Storage)?;
    let backup = exe.with_file_name("bfg.previous");
    control(home, &exe, Change::Stop).await?;
    if let Err(e) = swap(&staged, &exe, &backup) {
        drop(guard);
        control(home, &exe, Change::Start)
            .await
            .map_err(|_| BootIssue::Rollback)?;
        return Err(e);
    }
    if let Err(e) = profile.save(home) {
        fs::rename(&backup, &exe).map_err(|_| BootIssue::Rollback)?;
        drop(guard);
        control(home, &exe, Change::Start)
            .await
            .map_err(|_| BootIssue::Rollback)?;
        return Err(e);
    }
    let modified = || NODE.path(home).metadata().and_then(|m| m.modified()).ok();
    let before = modified();
    drop(guard);
    if control(home, &exe, Change::Start).await.is_ok() {
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(300)).await;
            // The service only replaces the private profile after an authenticated
            // check-in. Never roll back across a job accepted by the replacement.
            if modified().is_some_and(|at| Some(at) != before) {
                fs::remove_file(&backup).map_err(|_| BootIssue::Files)?;
                return Ok(());
            }
        }
    }
    let guard = exclusive(home).map_err(|_| BootIssue::Rollback)?;
    if modified().is_some_and(|at| Some(at) != before) {
        fs::remove_file(&backup).map_err(|_| BootIssue::Files)?;
        return Ok(());
    }
    control(home, &exe, Change::Stop)
        .await
        .map_err(|_| BootIssue::Rollback)?;
    NODE.replace(
        home,
        profile.original.as_ref().map(|b| b.as_slice()),
        Some(&old),
    )
    .map_err(|_| BootIssue::Rollback)?;
    fs::rename(&backup, &exe).map_err(|_| BootIssue::Rollback)?;
    drop(guard);
    control(home, &exe, Change::Start)
        .await
        .map_err(|_| BootIssue::Rollback)?;
    Err(BootIssue::Route.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_preserves_old_image_and_never_clobbers_a_backup() {
        let tmp = std::env::temp_dir().join(format!("operator-swap-{}", za_protocol::RunId::new()));
        fs::create_dir(&tmp).unwrap();
        let exe = tmp.join("bfg");
        let staged = tmp.join("setup");
        let old = tmp.join("bfg.previous");
        fs::write(&exe, b"old").unwrap();
        fs::write(&staged, b"new").unwrap();
        fs::write(&old, b"foreign").unwrap();
        assert!(swap(&staged, &exe, &old).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"foreign");
        fs::remove_file(&old).unwrap();
        swap(&staged, &exe, &old).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        fs::rename(&old, &exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        fs::remove_file(exe).unwrap();
        fs::remove_file(staged).unwrap();
        fs::remove_dir(tmp).unwrap();
    }
}
