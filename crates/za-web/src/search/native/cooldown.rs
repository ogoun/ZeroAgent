//! Short shared leases in the protected profile. No URLs or queries on disk.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::{Instant, sleep_until};

use super::{PROVIDER_TIMEOUT, Source};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(super) fn pause(
    source: Source,
    status: Option<u16>,
    retry: Option<Duration>,
    captcha: bool,
) -> Duration {
    let base = match source {
        Source::GitHub => Duration::from_millis(6100),
        Source::Crossref | Source::Crates | Source::Npm => Duration::from_millis(1100),
        _ => Duration::from_secs(2),
    };
    let floor = match status {
        Some(402) => Duration::from_secs(3600),
        Some(202 | 403 | 429 | 503) => Duration::from_secs(60),
        _ if captcha => Duration::from_secs(60),
        _ => base,
    };
    floor.max(retry.unwrap_or_default())
}

pub(super) struct Lease(File);

#[derive(Debug)]
enum Denied {
    Wait(Duration),
    Skip(&'static str),
}

// A batch of distinct queries often hits the normal gap between requests.
// Wait only for short gaps, with one budget across both clocks. Never retry
// an HTTP request, wait on a busy file or sleep with a file lock held.
pub(super) async fn reserve(
    dir: Option<&Path>,
    source: Source,
    until: Option<Instant>,
    deadline: Instant,
) -> Result<Option<Lease>, &'static str> {
    let cutoff = (Instant::now() + Duration::from_millis(2100)).min(deadline);
    let wait = async |at: Instant| {
        if at > cutoff || deadline.saturating_duration_since(at) < Duration::from_millis(500) {
            return Err("cooldown");
        }
        sleep_until(at).await;
        Ok(())
    };
    if let Some(at) = until.filter(|at| *at > Instant::now()) {
        wait(at).await?;
    }
    let Some(dir) = dir else { return Ok(None) };
    for attempt in 0..=1 {
        let dir = dir.to_owned();
        match tokio::task::spawn_blocking(move || Lease::take(&dir, source)).await {
            Ok(Ok(lease)) => return Ok(Some(lease)),
            Ok(Err(Denied::Skip(reason))) => return Err(reason),
            Ok(Err(Denied::Wait(delay))) if attempt == 0 => wait(Instant::now() + delay).await?,
            Ok(Err(Denied::Wait(_))) => break,
            Err(_) => return Err("cooldown storage unavailable"),
        }
    }
    Err("cooldown")
}

impl Lease {
    fn take(dir: &Path, source: Source) -> Result<Self, Denied> {
        let unavailable = || Denied::Skip("cooldown storage unavailable");
        std::fs::create_dir_all(dir).map_err(|_| unavailable())?;
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(format!("{}.until", source.host())))
            .map_err(|_| unavailable())?;
        f.try_lock().map_err(|_| Denied::Skip("busy"))?;
        if f.metadata().map_err(|_| unavailable())?.len() != 0 {
            let mut buf = [0; 8];
            f.read_exact(&mut buf).map_err(|_| unavailable())?;
            let until = u64::from_le_bytes(buf);
            let remaining = until.saturating_sub(now());
            if remaining > 0 && remaining <= 86_400_000 {
                return Err(Denied::Wait(Duration::from_millis(remaining)));
            }
        }
        let mut lease = Self(f);
        // A killed process leaves a bounded reservation, never a permanent lock.
        lease.set(PROVIDER_TIMEOUT).map_err(|_| unavailable())?;
        Ok(lease)
    }

    pub(super) fn set(&mut self, pause: Duration) -> io::Result<()> {
        self.0.rewind()?;
        self.0
            .write_all(&now().saturating_add(pause.as_millis() as u64).to_le_bytes())?;
        self.0.flush()
    }
}
