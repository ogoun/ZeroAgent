//! Query services locally. Never pass names through a shell.
#[cfg(any(target_os = "linux", test))]
mod locations;
#[cfg(target_os = "linux")]
pub(super) use locations::paths;
#[cfg(not(target_os = "linux"))]
pub(super) async fn paths(_: ServiceName) -> Option<Report> {
    Some(Report::Unsupported)
}
#[cfg(any(windows, target_os = "linux", test))]
use za_operator::ServiceState;
use za_operator::{Report, ServiceName};

#[cfg(any(windows, target_os = "linux"))]
pub(super) async fn status(id: ServiceName) -> Option<Report> {
    use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
    let name = String::from(id);
    #[cfg(windows)]
    let (path, args) = {
        let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("System32");
        if !dir.is_absolute() {
            return None;
        }
        (dir.join("sc.exe"), vec!["query".to_owned(), name])
    };
    #[cfg(target_os = "linux")]
    let (path, args) = {
        let name = name.strip_suffix(".service").unwrap_or(&name);
        (
            std::path::PathBuf::from("/usr/bin/systemctl"),
            vec![
                "show".to_owned(),
                "--no-pager".into(),
                "--property=LoadState,ActiveState".into(),
                "--".into(),
                format!("{name}.service"),
            ],
        )
    };
    if !path.is_file() {
        return Some(Report::Unsupported);
    }
    let mut spec = CommandSpec::new(&path, path.parent()?, std::time::Duration::from_secs(8));
    spec.env_mode = EnvMode::Clear;
    spec.capture_limit = 8192;
    spec.args = args.into_iter().map(Into::into).collect();
    let out = DirectRunner.run(spec).await.ok()?;
    if out.stdout_truncated || out.stderr_truncated {
        return None;
    }
    let Exit::Code(code) = out.exit else {
        return None;
    };
    #[cfg(windows)]
    let state = windows_state(code, &out.stdout)?;
    #[cfg(target_os = "linux")]
    let state = linux_state(code, &out.stdout)?;
    Some(Report::Service(state))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) async fn status(_: ServiceName) -> Option<Report> {
    Some(Report::Unsupported)
}

#[cfg(any(target_os = "linux", test))]
fn linux_state(code: i32, out: &str) -> Option<ServiceState> {
    let field = |key: &str| out.lines().find_map(|s| s.strip_prefix(key));
    match field("LoadState=")? {
        "not-found" => return Some(ServiceState::Missing),
        "loaded" | "masked" if code == 0 => (),
        _ => return None,
    }
    Some(match field("ActiveState=")? {
        "active" => ServiceState::Running,
        "inactive" => ServiceState::Stopped,
        "failed" => ServiceState::Failed,
        "activating" | "deactivating" | "reloading" | "refreshing" => ServiceState::Transitioning,
        _ => return None,
    })
}

#[cfg(any(windows, test))]
fn windows_state(code: i32, out: &str) -> Option<ServiceState> {
    // The third field is numeric on localized installations too. ERROR_SERVICE_DOES_NOT_EXIST
    // is distinct from access denied, transport errors or an unexpected response.
    if code == 1060 {
        return Some(ServiceState::Missing);
    }
    if code != 0 {
        return None;
    }
    let state = out
        .lines()
        .filter_map(|line| line.split_once(':'))
        .nth(2)?
        .1
        .split_whitespace()
        .next()?;
    Some(match state {
        "4" => ServiceState::Running,
        "1" => ServiceState::Stopped,
        "7" => ServiceState::Paused,
        "2" | "3" | "5" | "6" => ServiceState::Transitioning,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_names_and_unambiguous_results() {
        for s in [
            "",
            "-all",
            "*.service",
            "ssh;whoami",
            "a\\b",
            "x/y",
            "svc\n",
            "a b",
            "a|b",
            "$(id)",
            "x:",
        ] {
            assert!(ServiceName::try_from(s.to_owned()).is_err());
        }
        let name = ServiceName::try_from("app@1.2.service".to_owned()).unwrap();
        assert_eq!(String::from(name), "app@1.2.service");
        assert_eq!(
            linux_state(0, "ActiveState=active\nLoadState=loaded"),
            Some(ServiceState::Running)
        );
        assert_eq!(
            linux_state(4, "LoadState=not-found\nActiveState=inactive"),
            Some(ServiceState::Missing)
        );
        assert_eq!(linux_state(1, ""), None);
        assert_eq!(
            windows_state(0, "NAME: ab\nTYPE: 20\nSTATE : 4 RUNNING"),
            Some(ServiceState::Running)
        );
        assert_eq!(
            windows_state(0, "NAME: ab\nTYPE: 20\nSTATE : 7 PAUSED"),
            Some(ServiceState::Paused)
        );
        assert_eq!(windows_state(1060, ""), Some(ServiceState::Missing));
        assert_eq!(windows_state(5, ""), None);
    }
}
