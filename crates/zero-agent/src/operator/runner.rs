//! One user-owned Operator per profile, launched manually or by the OS.
use super::{
    Error, Result, contact,
    update::{self, Mode},
};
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
    packages: bool,
    recipes: Option<&Path>,
    can_update: bool,
    console: Option<za_operator::ConsoleMode>,
) -> Result<()> {
    let mut runner = Runner::enter(home)?;
    let mut failure = None::<std::time::Instant>;
    let mut first = true;
    let mut rejected = false;
    let mut retry = 5;
    while runner.active()? {
        let mode = if !can_update || !update::enabled(home) {
            Mode::Off
        } else if failure.is_some() {
            Mode::Failed
        } else {
            Mode::On
        };
        // A graceful stop may interrupt idle polling, never an accepted job.
        // Preserve the receipt locally even if the controller went away.
        let poll = contact(home, listeners, updates, packages, recipes, mode, console);
        tokio::pin!(poll);
        let available = tokio::select! {
            result=&mut poll=>match result {
                // A second poll lets the installer verify that we outlived SSH.
                Ok(_) if first => { first=false; retry=2; false },
                Ok((available,completed)) => { rejected=false; retry=if completed {1}else{15}; if !available {failure=None;} available },
                Err(Error::Offline | Error::Timeout | Error::Relay(_))=> {retry=(retry*2).clamp(10,120); false},
                // A listener can disappear during TLS negotiation when bfg exits.
                // Keep both pins and refuse work until a fresh handshake succeeds.
                Err(Error::Untrusted) => {
                    if !rejected {
                        eprintln!("Operator TLS verification failed. Retrying with the original certificate.");
                    }
                    rejected=true;
                    retry=(retry*2).clamp(10,120);
                    false
                }
                Err(other)=>return Err(other),
            },
            _=tokio::signal::ctrl_c()=>{
                match poll.await {
                    Ok(_) | Err(Error::Offline | Error::Timeout | Error::Relay(_))=>break,
                    Err(other)=>return Err(other),
                }
            },
        };
        if available
            && mode != Mode::Off
            && runner.active()?
            && failure.is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            let result = tokio::select! {
                result=update::prepare(home)=>result,
                _=tokio::signal::ctrl_c()=>break,
            };
            match result {
                Ok(Some(candidate)) if runner.active()? => {
                    drop(runner);
                    let result = candidate.activate(home);
                    if result.is_ok() {
                        return Ok(());
                    }
                    runner = Runner::enter(home)?;
                    failure = Some(std::time::Instant::now());
                }
                Ok(_) => failure = None,
                Err(_) => failure = Some(std::time::Instant::now()),
            }
            if failure.is_some() {
                eprintln!(
                    "Operator update failed. Check the signed release bundle and local file permissions."
                );
            }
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
