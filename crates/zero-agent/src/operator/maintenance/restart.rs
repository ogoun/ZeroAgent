//! One-shot apply with a durable continuation. Only start() may execute
//! the approved command. After interruption verify or recover offline.
use super::{
    Console, Duration, Job, Operator, Path, Profile, Report, Result, outcome, recover, step,
};
use crate::operator::{autostart, now};
use za_operator::{Error, ResumeAfter};

const SHUTDOWN_GRACE: u64 = 120;

trait Machine {
    async fn ready(&self, home: &Path) -> bool;
    async fn boot(&self, cmd: &Console) -> Option<String>;
    fn instance(&self) -> String {
        static INSTANCE: std::sync::LazyLock<uuid::Uuid> =
            std::sync::LazyLock::new(uuid::Uuid::now_v7);
        INSTANCE.to_string()
    }
    async fn identity(&self, cmd: &Console) -> Option<String> {
        match cmd.maintenance.as_ref()?.resume_after? {
            ResumeAfter::NewBoot => self.boot(cmd).await,
            ResumeAfter::OperatorRestart => Some(self.instance()),
        }
    }
    async fn apply(&self, cmd: &Console) -> bool;
    async fn wait(&self, seconds: u64);
}

struct Host;

impl Machine for Host {
    async fn ready(&self, home: &Path) -> bool {
        autostart::ready(home).await
    }

    #[cfg(target_os = "linux")]
    async fn boot(&self, _: &Console) -> Option<String> {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let id = uuid::Uuid::parse_str(id.trim()).ok()?;
        (!id.is_nil()).then(|| id.to_string())
    }

    #[cfg(windows)]
    async fn boot(&self, cmd: &Console) -> Option<String> {
        let query = Console {
            stage: None, maintenance: None, platform: cmd.platform,
            text: "(Get-CimInstance Win32_OperatingSystem -ErrorAction Stop).LastBootUpTime.ToUniversalTime().ToString('yyyy-MM-dd_HH-mm-ss',[Globalization.CultureInfo]::InvariantCulture)".into()
        };
        let Report::Command(out) = crate::operator::console::execute_with_timeout(query, 20).await
        else {
            return None;
        };
        let id = out.stdout.trim();
        (out.code == 0
            && !out.truncated
            && id.len() == 19
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'_')))
        .then(|| id.to_owned())
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    async fn boot(&self, _: &Console) -> Option<String> {
        None
    }

    async fn apply(&self, cmd: &Console) -> bool {
        step(cmd, &cmd.text, 900).await
    }

    async fn wait(&self, seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

pub(super) async fn start(
    profile: &mut Profile<Operator>,
    home: &Path,
    job: Job,
    cmd: &Console,
) -> Result<Report> {
    start_with(profile, home, job, cmd, &Host).await
}

async fn start_with(
    profile: &mut Profile<Operator>,
    home: &Path,
    job: Job,
    cmd: &Console,
    machine: &impl Machine,
) -> Result<Report> {
    if !machine.ready(home).await {
        return Ok(outcome(70, "autostart_unverified apply_not_started"));
    }
    let Some(identity) = machine.identity(cmd).await else {
        return Ok(outcome(
            70,
            "restart_identity_unavailable apply_not_started",
        ));
    };
    let at = now()?;
    if at.saturating_add(SHUTDOWN_GRACE) >= job.deadline {
        return Ok(outcome(70, "lease_expiring apply_not_started"));
    }
    profile.data.arm_restart(job, cmd.clone(), identity, at)?;
    // Atomic private profile contains the accepted job, scripts and prior identity.
    // If persistence fails, the OS request must never be attempted.
    profile.save(home)?;
    let accepted = machine.apply(cmd).await;
    // Shutdown can terminate this process at any point, including inside
    // apply(). A lost return code is not proof of failure or success.
    resume_with(profile, home, job, cmd, machine, Some(accepted)).await
}

pub(in crate::operator) async fn resume(
    profile: &mut Profile<Operator>,
    home: &Path,
    job: Job,
    cmd: &Console,
) -> Result<Report> {
    resume_with(profile, home, job, cmd, &Host, None).await
}

async fn resume_with(
    profile: &mut Profile<Operator>,
    home: &Path,
    job: Job,
    cmd: &Console,
    machine: &impl Machine,
    accepted: Option<bool>,
) -> Result<Report> {
    let (previous, at, restoring) = profile.data.restart_marker().ok_or(Error::Storage)?;
    let plan = cmd.maintenance.as_ref().ok_or(Error::Job)?;
    if restoring {
        return Ok(recover(cmd, "interrupted").await);
    }
    // A daemon restart on the old boot is not a new boot. Allow time for
    // system shutdown, then verify the baseline before attempting recovery.
    let mut remaining = if accepted.is_some() {
        SHUTDOWN_GRACE
    } else {
        SHUTDOWN_GRACE.saturating_sub(now()?.saturating_sub(at))
    };
    loop {
        let current = machine.identity(cmd).await;
        if current.as_deref().is_some_and(|id| id != previous) {
            break;
        }
        if remaining == 0 {
            let reason = match current {
                None => "restart_identity_unknown",
                Some(_) if accepted == Some(false) => "apply_failed",
                _ => "restart_not_observed",
            };
            return restore(profile, home, cmd, reason).await;
        }
        let delay = remaining.min(10);
        machine.wait(delay).await;
        remaining -= delay;
    }
    // Guests and services may finish starting after the Operator itself.
    for delay in [0, 10, 20, 30, 60, 60, 60, 60] {
        if delay > 0 {
            machine.wait(delay).await;
        }
        if step(cmd, &plan.verify, 120).await {
            return Ok(outcome(0, "resume_verified"));
        }
        if now()? >= job.deadline {
            return Ok(outcome(
                72,
                "resume_verification_expired check_host_before_continuing",
            ));
        }
    }
    restore(profile, home, cmd, "post_restart_verification_failed").await
}

async fn restore(
    profile: &mut Profile<Operator>,
    home: &Path,
    cmd: &Console,
    reason: &str,
) -> Result<Report> {
    // Recovery may itself be interrupted. Never classify its partial work
    // as a successful target verification after another worker restart.
    profile.data.begin_restore()?;
    profile.save(home)?;
    if reason != "post_restart_verification_failed"
        && let Some(plan) = &cmd.maintenance
        && step(cmd, &plan.restored, 120).await
    {
        return Ok(outcome(71, &format!("{reason} baseline_verified")));
    }
    Ok(recover(cmd, reason).await)
}

#[cfg(test)]
mod tests;
