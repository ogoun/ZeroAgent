//! OS-managed, opt-in boot startup. Only this executable, current account and
//! base Operator permissions can be registered. No SSH input is used here.
use super::{Error, Result};
use crate::ui::profile::{BOOT, NODE};
use std::path::Path;

#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(windows, path = "autostart/windows.rs")]
#[cfg_attr(target_os = "linux", path = "autostart/linux.rs")]
mod platform;

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum Action {
    Enable,
    Status,
    Disable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Stop,
    Install,
    Enable,
    Status,
    Disable,
    Start,
}

#[cfg(any(target_os = "linux", windows))]
async fn change(home: &Path, change: Change) -> Result<bool> {
    let exe = std::env::current_exe().map_err(|_| Error::Storage)?;
    if !exe.is_absolute() || !home.is_absolute() {
        return Err(Error::Autostart);
    }
    platform::apply(home, &exe, change).await
}

#[cfg(not(any(target_os = "linux", windows)))]
async fn change(_: &Path, _: Change) -> Result<bool> {
    Err(Error::Autostart)
}

mod replacement;
pub(super) use replacement::replace;

pub(super) async fn ready(home: &Path) -> bool {
    matches!(BOOT.read(home), Ok(Some(marker)) if marker == b"v1")
        && matches!(change(home, Change::Status).await, Ok(true))
}

async fn enable(home: &Path, operation: Change) -> Result<()> {
    let marker = BOOT.read(home).map_err(|_| Error::Storage)?;
    if !change(home, operation).await? {
        return Err(Error::Autostart);
    }
    if marker.is_none() && BOOT.replace(home, None, Some(b"v1")).is_err() {
        let _ = change(home, Change::Disable).await;
        return Err(Error::Storage);
    }
    Ok(())
}

pub(super) async fn disable(home: &Path) -> Result<()> {
    if let Some(marker) = BOOT.read(home).map_err(|_| Error::Storage)? {
        if change(home, Change::Disable).await? {
            return Err(Error::Autostart);
        }
        BOOT.replace(home, Some(&marker), None)
            .map_err(|_| Error::Storage)?;
    }
    Ok(())
}

pub(super) async fn manage(home: &Path, action: Action) -> Result<()> {
    // Status reads the boot marker and the OS. A worker heartbeat can hold
    // the profile lock immediately after join and throughout a long job.
    let _guard = (action != Action::Status)
        .then(|| super::exclusive(home))
        .transpose()?;
    match action {
        Action::Enable => {
            if !NODE.exists(home) {
                return Err(Error::Storage);
            }
            enable(home, Change::Enable).await?;
        }
        Action::Disable => disable(home).await?,
        Action::Status => (),
    }
    if BOOT.exists(home) && change(home, Change::Status).await? {
        println!("ZeroAgent Operator: enabled");
    } else {
        println!("ZeroAgent Operator: disabled");
    }
    Ok(())
}

fn registration_issue(error: &Error) -> za_operator::install::BootIssue {
    use za_operator::install::BootIssue;
    match error {
        Error::Boot(issue) => *issue,
        Error::Relay(issue) => BootIssue::Relay(*issue),
        Error::Name => BootIssue::Ownership,
        Error::Invitation => BootIssue::Invitation,
        Error::Storage => BootIssue::Profile,
        Error::Untrusted => BootIssue::ControllerTls,
        Error::Busy | Error::Job => BootIssue::Busy,
        Error::Autostart => BootIssue::Enable,
        _ => BootIssue::Route,
    }
}

pub(super) async fn join(
    home: &Path,
    agent: std::net::SocketAddr,
    start: bool,
    boot: bool,
) -> Result<()> {
    let result = register(home, agent, start, boot).await;
    if boot && let Err(error) = &result {
        eprintln!("{}", registration_issue(error).marker());
    }
    result
}

// A fast transfer can beat a small difference between clocks. Only retry
// local validation, before touching services, saving state or using a ticket.
async fn validate_invitation<T>(mut validate: impl FnMut() -> Result<T>) -> Result<T> {
    use za_operator::install::BootIssue;
    for _ in 0..15 {
        match validate() {
            Err(Error::Boot(BootIssue::InvitationEarly)) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            other => return other,
        }
    }
    validate()
}

#[tokio::test]
async fn only_a_not_yet_valid_invitation_waits() {
    use za_operator::install::BootIssue;
    let mut calls = 0;
    let result = validate_invitation(|| {
        calls += 1;
        if calls == 1 {
            Err(BootIssue::InvitationEarly.into())
        } else {
            Ok(42)
        }
    })
    .await;
    assert_eq!(result, Ok(42));
    assert_eq!(calls, 2);
    for issue in [
        BootIssue::InvitationExpired,
        BootIssue::Invitation,
        BootIssue::InvitationInput,
    ] {
        calls = 0;
        let result: Result<()> = validate_invitation(|| {
            calls += 1;
            Err(issue.into())
        })
        .await;
        assert_eq!(result, Err(issue.into()));
        assert_eq!(calls, 1);
    }
}

async fn register(home: &Path, agent: std::net::SocketAddr, start: bool, boot: bool) -> Result<()> {
    let code = super::read_code()?;
    let mut profile = validate_invitation(|| {
        super::Profile::open(home, NODE, || {
            super::Operator::from_invite(agent, code.trim_end(), super::now()?)
        })
    })
    .await?;
    if profile.original.is_some() {
        return Err(Error::Name);
    }
    drop(code);
    if boot {
        // Do not consume the invitation or leave a node profile if the OS
        // rejects boot registration. A previous local installation owns its files.
        let _guard = super::exclusive(home)?;
        if NODE.exists(home) || BOOT.exists(home) {
            return Err(Error::Name);
        }
        // A missing profile does not mean that no service exists. Only a
        // service created by this join may be removed on a failed check-in.
        if let Err(error) = enable(home, Change::Install).await {
            use za_operator::install::BootIssue;
            let issue = match error {
                Error::Boot(issue) => issue,
                _ if cfg!(windows) => BootIssue::Scheduler,
                _ => BootIssue::Files,
            };
            return Err(issue.into());
        }
        if let Err(e) = profile.save(home) {
            disable(home).await?;
            return Err(e);
        }
    } else {
        profile.save(home)?;
    }
    if let Err(e) = super::contact(
        home,
        true,
        super::operations::administrator().await,
        true,
        None,
        super::update::Mode::Off,
        None,
    )
    .await
    {
        if boot {
            disable(home).await?;
            // Only delete the initial, never-updated profile created here.
            let _ = NODE.replace(home, profile.original.as_ref().map(|b| b.as_slice()), None);
        }
        return Err(e);
    }
    println!("Узел {} подключён", profile.data.name());
    if boot {
        if !change(home, Change::Start).await? {
            return Err(Error::Autostart);
        }
        println!("BFG_BOOT_ENABLED");
    } else if start {
        let pid = za_jail::DirectRunner::start_operator(home).map_err(|_| Error::Storage)?;
        println!("Operator PID {pid}");
    }
    Ok(())
}
