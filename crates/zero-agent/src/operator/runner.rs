//! Run one visible, user-owned Operator per profile. No system service,
//! boot configuration or permissions are installed by SSH enrollment.
use super::{Error, Result, contact};
use crate::ui::profile::{RUN_LEASE, RUNNER};
use std::fs::TryLockError;
use std::path::Path;
use std::time::Duration;

struct Runner<'a> {
    home: &'a Path,
    pid: String,
    _lease: std::fs::File,
}

impl<'a> Runner<'a> {
    fn enter(home: &'a Path) -> Result<Self> {
        let lease = RUN_LEASE.lock(home).map_err(|_| Error::Storage)?;
        lease.try_lock().map_err(|_| Error::Job)?;
        let pid = std::process::id().to_string();
        let stale = RUNNER.read(home).map_err(|_| Error::Storage)?;
        RUNNER
            .replace(home, stale.as_deref(), Some(pid.as_bytes()))
            .map_err(|_| Error::Storage)?;
        Ok(Self {
            home,
            pid,
            _lease: lease,
        })
    }
    fn active(&self) -> Result<bool> {
        Ok(RUNNER
            .read(self.home)
            .map_err(|_| Error::Storage)?
            .as_deref()
            == Some(self.pid.as_bytes()))
    }
}

impl Drop for Runner<'_> {
    fn drop(&mut self) {
        let _ = RUNNER.replace(self.home, Some(self.pid.as_bytes()), None);
    }
}

// Request an orderly exit. Never signal a PID from a file, even if stale.
pub(super) async fn stop(home: &Path) -> Result<()> {
    let Some(pid) = RUNNER.read(home).map_err(|_| Error::Storage)? else {
        return Ok(());
    };
    RUNNER
        .replace(home, Some(&pid), None)
        .map_err(|_| Error::Storage)?;
    let lease = RUN_LEASE.lock(home).map_err(|_| Error::Storage)?;
    for _ in 0..50 {
        match lease.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(TryLockError::Error(_)) => return Err(Error::Storage),
        }
    }
    Err(Error::Timeout)
}

pub(super) async fn run(
    home: &Path,
    listeners: bool,
    updates: bool,
    recipes: Option<&Path>,
) -> Result<()> {
    let runner = Runner::enter(home)?;
    let mut first = true;
    let mut retry = 5;
    while runner.active()? {
        tokio::select! {
            result=contact(home,listeners,updates,recipes)=>match result {
                // A second poll lets the installer verify that we outlived SSH.
                Ok(()) if first => { first=false; retry=2; },
                Ok(()) => retry=15,
                Err(Error::Offline | Error::Timeout)=>retry=(retry*2).clamp(10,120),
                Err(other)=>return Err(other),
            },
            _=tokio::signal::ctrl_c()=>break,
        }
        let wait = async {
            for _ in 0..retry * 2 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if !runner.active()? {
                    break;
                }
            }
            Ok::<_, Error>(())
        };
        tokio::select! {
            result=wait=>result?,
            _=tokio::signal::ctrl_c()=>break,
        }
    }
    Ok(())
}
