//! A maintenance plan is one approved job, including its failure path.
//! No network or model calls between arming and the final local check.
use super::{Operator, Profile, Result, console};
use std::path::Path;
use std::time::Duration;
use za_operator::{Console, ConsoleResult, Job, Report};

mod restart;
pub(super) use restart::resume;

fn outcome(code: i32, status: &str) -> Report {
    // Don't expose the output of backup checks or recovery scripts.
    Report::Command(ConsoleResult {
        code,
        stdout: format!("maintenance {status}"),
        stderr: String::new(),
        truncated: false,
    })
}

async fn step(cmd: &Console, text: &str, seconds: u64) -> bool {
    let phase = Console {
        stage: None,
        platform: cmd.platform,
        text: text.to_owned(),
        maintenance: None,
    };
    matches!(console::execute_with_timeout(phase, seconds).await, Report::Command(result) if result.code==0)
}

pub(super) async fn run(
    profile: &mut Profile<Operator>,
    home: &Path,
    job: Job,
    cmd: Console,
) -> Result<Report> {
    let Some(plan) = &cmd.maintenance else {
        return Ok(Report::Denied);
    };
    if !step(&cmd, &plan.precheck, 120).await {
        return Ok(outcome(70, "precheck_failed apply_not_started"));
    }
    if cmd.awaits_restart() {
        return restart::start(profile, home, job, &cmd).await;
    }
    // From here on a restart may need to restore the baseline, even if the
    // process died just before spawning the change. Never replay the apply.
    profile.data.arm(job, cmd.clone())?;
    profile.save(home)?;
    if !step(&cmd, &cmd.text, 900).await {
        return Ok(recover(&cmd, "apply_failed").await);
    }
    if !step(&cmd, &plan.verify, 120).await {
        return Ok(recover(&cmd, "verification_failed").await);
    }
    Ok(outcome(0, "verified"))
}

pub(super) async fn recover(cmd: &Console, cause: &str) -> Report {
    let Some(plan) = &cmd.maintenance else {
        return Report::Denied;
    };
    // An interrupted controller receipt does not imply a failed service.
    // Probe the restored state before repeating an idempotent recovery.
    if cause == "interrupted" && step(cmd, &plan.restored, 120).await {
        return outcome(71, "interrupted baseline_verified");
    }
    for attempt in 1..=3 {
        if attempt > 1 {
            tokio::time::sleep(Duration::from_secs(if attempt == 2 { 2 } else { 5 })).await;
        }
        let exited = step(cmd, &plan.rollback, 300).await;
        let restored = step(cmd, &plan.restored, 120).await;
        if restored {
            let status = if exited {
                "rollback_verified"
            } else {
                "rollback_error baseline_verified"
            };
            return outcome(71, &format!("{cause} {status} attempt={attempt}"));
        }
    }
    eprintln!(
        "CRITICAL: Operator could not verify recovery after three attempts. Inspect the service locally."
    );
    outcome(
        72,
        &format!("{cause} recovery_unverified urgent_intervention_required"),
    )
}
