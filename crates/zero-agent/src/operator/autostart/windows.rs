use super::{Change, Error, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};

// Use Task Scheduler's own passwordless principal for the signed-in account.
// Windows policy can reject boot tasks. Never fall back to SYSTEM, an elevated
// task, stored SSH credentials, or a trigger that only fires at sign-in.
pub(super) async fn apply(home: &Path, exe: &Path, change: Change) -> Result<bool> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(Error::Autostart)?);
    if local.join("zero-agent") != home {
        return Err(Error::Autostart);
    }
    let system =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(Error::Autostart)?).join("System32");
    if !system.is_absolute() {
        return Err(Error::Autostart);
    }
    let ps = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut spec = CommandSpec::new(ps, &system, Duration::from_secs(30));
    spec.env_mode = EnvMode::Clear;
    let action = match change {
        Change::Install => "install",
        Change::Enable => "enable",
        Change::Status => "status",
        Change::Start => "start",
        Change::Stop => "stop",
        Change::Disable => "disable",
    };
    spec.env_set = [
        "USERPROFILE",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "ProgramFiles",
        "ProgramData",
    ]
    .into_iter()
    .filter_map(|k| std::env::var_os(k).map(|v| (k.into(), v)))
    .collect();
    spec.env_set.extend([
        ("BFG_OPERATOR_EXE".into(), exe.as_os_str().into()),
        ("BFG_OPERATOR_ACTION".into(), action.into()),
        (
            "PSModulePath".into(),
            system
                .join(r"WindowsPowerShell\v1.0\Modules")
                .into_os_string(),
        ),
    ]);
    spec.args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        include_str!("task.ps1"),
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    spec.capture_limit = 4096;
    let out = DirectRunner.run(spec).await.map_err(|_| Error::Autostart)?;
    if out.exit != Exit::Code(0) || out.stdout_truncated || !out.stderr.trim().is_empty() {
        return Err(Error::Autostart);
    }
    match out.stdout.trim() {
        "exists" => Err(za_operator::install::BootIssue::ExistingService.into()),
        "enabled" => Ok(true),
        "disabled" => Ok(false),
        _ => Err(Error::Autostart),
    }
}
