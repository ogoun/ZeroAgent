use super::{Change, Error, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_operator::install::BootIssue;

const NAME: &str = "zeroagent-operator.service";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const LOGINCTL: &str = "/usr/bin/loginctl";
const SYSTEM_DIR: &str = "/etc/systemd/system";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    User,
    System,
}

impl Scope {
    fn select(root: bool, user_unit: bool, system_unit: bool) -> Result<Self> {
        // A pre-existing root user service must retain its scope on upgrade.
        match (root, user_unit, system_unit) {
            (true, true, true) => Err(BootIssue::Conflict.into()),
            (true, false, _) => Ok(Self::System),
            _ => Ok(Self::User),
        }
    }

    async fn control(self, args: &[&str]) -> Result<String> {
        let flag = if self == Self::System {
            "--system"
        } else {
            "--user"
        };
        let mut cmd = vec![flag, "--no-ask-password"];
        cmd.extend_from_slice(args);
        call(SYSTEMCTL, &cmd).await.map_err(|_| {
            if args.first() != Some(&"show") {
                BootIssue::Enable
            } else if self == Self::System {
                BootIssue::SystemManager
            } else {
                BootIssue::UserManager
            }
            .into()
        })
    }
}

// systemd expands specifiers even in quoted strings. Never feed an ExecStart
// path to a shell. The ':' prefix disables environment substitution.
fn quoted(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .filter(|s| s.starts_with('/') && !s.chars().any(char::is_control))
        .ok_or(Error::Autostart)?;
    Ok(path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%"))
}

fn unit(scope: Scope, home: &Path, exe: &Path) -> Result<String> {
    let (account, target) = match scope {
        Scope::User => ("", "default.target"),
        Scope::System => ("User=root\n", "multi-user.target"),
    };
    Ok(format!(
        "[Unit]\nDescription=ZeroAgent Operator\n\n[Service]\nType=exec\n\
         {account}Environment=\"ZA_HOME={}\"\nExecStart=:\"{}\" operator run\n\
         NoNewPrivileges=yes\nUMask=0077\nRestart=on-failure\nRestartSec=5s\n\n[Install]\nWantedBy={target}\n",
        quoted(home)?,
        quoted(exe)?
    ))
}

async fn call(bin: &str, args: &[&str]) -> Result<String> {
    let mut spec = CommandSpec::new(bin, "/", Duration::from_secs(12));
    spec.env_mode = EnvMode::Clear;
    spec.env_set = [
        "HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_CONFIG_HOME",
    ]
    .into_iter()
    .filter_map(|k| std::env::var_os(k).map(|v| (k.into(), v)))
    .collect();
    spec.args = args.iter().map(Into::into).collect();
    spec.capture_limit = 4096;
    let out = DirectRunner.run(spec).await.map_err(|_| Error::Autostart)?;
    if out.exit != Exit::Code(0) || out.stdout_truncated {
        return Err(Error::Autostart);
    }
    Ok(out.stdout.trim().to_owned())
}

async fn linger() -> Result<bool> {
    let uid = call("/usr/bin/id", &["-u"])
        .await
        .map_err(|_| BootIssue::Linger)?;
    Ok(
        call(LOGINCTL, &["show-user", &uid, "-p", "Linger", "--value"])
            .await
            .map_err(|_| BootIssue::Linger)?
            == "yes",
    )
}

fn matches(path: &Path, expected: &[u8]) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_file()
                && m.len() == expected.len() as u64
                && fs::read(path).is_ok_and(|v| v == expected) =>
        {
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(BootIssue::Conflict.into()),
    }
}

async fn verify_unit(scope: Scope, path: &Path) -> Result<()> {
    let fragment = scope
        .control(&["show", NAME, "-p", "FragmentPath", "--value"])
        .await?;
    if Path::new(&fragment) != path
        || !scope
            .control(&["show", NAME, "-p", "DropInPaths", "--value"])
            .await?
            .is_empty()
    {
        return Err(BootIssue::Conflict.into());
    }
    Ok(())
}

async fn verify(scope: Scope, path: &Path) -> Result<bool> {
    verify_unit(scope, path).await?;
    Ok(
        scope.control(&["is-enabled", NAME]).await.as_deref() == Ok("enabled")
            && (scope == Scope::System || linger().await?),
    )
}

async fn register(scope: Scope, path: &Path) -> Result<bool> {
    scope.control(&["daemon-reload"]).await?;
    verify_unit(scope, path).await?;
    scope.control(&["enable", NAME]).await?;
    if scope == Scope::User && !linger().await? {
        // Only the calling account. Never use sudo or prompt via a remote terminal.
        call(LOGINCTL, &["--no-ask-password", "enable-linger"])
            .await
            .map_err(|_| BootIssue::Linger)?;
    }
    if !verify(scope, path).await? {
        return Err(BootIssue::Enable.into());
    }
    Ok(true)
}

pub(super) async fn apply(home: &Path, exe: &Path, change: Change) -> Result<bool> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| Path::new(p).is_absolute())
        .map(std::path::PathBuf::from)
        .or_else(|| crate::home::user_home().map(|p| p.join(".config")))
        .ok_or(Error::Autostart)?;
    let user_dir = config.join("systemd/user");
    let system_dir = Path::new(SYSTEM_DIR);
    let root = super::super::operations::administrator().await;
    let present = |dir: &Path| match fs::symlink_metadata(dir.join(NAME)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(BootIssue::Files),
    };
    let scope = Scope::select(root, present(&user_dir)?, root && present(system_dir)?)?;
    let dir = match scope {
        Scope::User => user_dir.as_path(),
        Scope::System => system_dir,
    };
    let path = dir.join(NAME);
    let (text, exists) = existing_unit(&path, unit(scope, home, exe)?, change)?;
    if !exists && !matches!(change, Change::Enable | Change::Install) {
        return Ok(false);
    }
    match change {
        Change::Status => verify(scope, &path).await,
        Change::Stop => {
            verify_unit(scope, &path).await?;
            scope.control(&["stop", NAME]).await?;
            Ok(true)
        }
        Change::Start => {
            if !verify(scope, &path).await? {
                return Err(BootIssue::Enable.into());
            }
            scope.control(&["start", NAME]).await?;
            Ok(scope.control(&["is-active", NAME]).await? == "active")
        }
        Change::Disable => {
            verify_unit(scope, &path).await?;
            scope.control(&["disable", NAME]).await?;
            if matches(&path, text.as_bytes())? {
                fs::remove_file(&path).map_err(|_| Error::Autostart)?;
            }
            scope.control(&["daemon-reload"]).await?;
            Ok(false)
        }
        Change::Enable | Change::Install => {
            if scope == Scope::System {
                // A boot-time root process must never come from a user-writable tree.
                super::super::update::check_location(exe).map_err(|_| BootIssue::Files)?;
                for dir in home.ancestors().chain(dir.ancestors()) {
                    let m = fs::symlink_metadata(dir).map_err(|_| BootIssue::Files)?;
                    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
                        return Err(BootIssue::Files.into());
                    }
                }
            }
            if !exists {
                // Refuse to shadow a system-provided unit or an existing installation.
                if scope
                    .control(&["show", NAME, "-p", "LoadState", "--value"])
                    .await?
                    != "not-found"
                {
                    return Err(BootIssue::Conflict.into());
                }
                fs::create_dir_all(dir).map_err(|_| Error::Autostart)?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|_| Error::Autostart)?;
                if file
                    .write_all(text.as_bytes())
                    .and_then(|_| file.sync_all())
                    .is_err()
                {
                    let _ = fs::remove_file(&path);
                    return Err(Error::Autostart);
                }
            }
            let result = register(scope, &path).await;
            if result.is_err() && !exists && matches(&path, text.as_bytes())? {
                if verify_unit(scope, &path).await.is_ok() {
                    let _ = scope.control(&["disable", NAME]).await;
                }
                let _ = fs::remove_file(&path);
                let _ = scope.control(&["daemon-reload"]).await;
            }
            result
        }
    }
}

fn existing_unit(path: &Path, mut text: String, change: Change) -> Result<(String, bool)> {
    // Older, exact generated units must remain manageable after an upgrade.
    let legacy = text.replace("Restart=on-failure\nRestartSec=5s\n", "");
    if matches(path, legacy.as_bytes()).unwrap_or(false) {
        text = legacy;
    }
    let exists = matches(path, text.as_bytes())?;
    if exists && change == Change::Install {
        return Err(BootIssue::ExistingService.into());
    }
    Ok((text, exists))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_join_never_adopts_an_existing_boot_service() {
        let dir = std::env::temp_dir().join(format!("operator-unit-{}", za_protocol::RunId::new()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(NAME);
        let current = unit(Scope::System, &dir, &dir.join("bfg")).unwrap();
        let check = |action| existing_unit(&path, current.clone(), action);
        assert!(!check(Change::Install).unwrap().1);
        for contents in [
            &current,
            &current.replace("Restart=on-failure\nRestartSec=5s\n", ""),
        ] {
            fs::write(&path, contents).unwrap();
            assert!(matches!(
                check(Change::Install),
                Err(Error::Boot(BootIssue::ExistingService))
            ));
            assert_eq!(check(Change::Status).unwrap(), (contents.clone(), true));
            assert_eq!(check(Change::Enable).unwrap(), (contents.clone(), true));
            assert_eq!(fs::read_to_string(&path).unwrap(), *contents);
        }
        fs::write(&path, "other").unwrap();
        assert!(matches!(
            check(Change::Install),
            Err(Error::Boot(BootIssue::Conflict))
        ));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn system_manager_is_only_for_root_without_a_legacy_service() {
        assert_eq!(Scope::select(true, false, false), Ok(Scope::System));
        assert_eq!(Scope::select(true, false, true), Ok(Scope::System));
        assert_eq!(Scope::select(true, true, false), Ok(Scope::User));
        assert!(Scope::select(true, true, true).is_err());
        for system in [false, true] {
            assert_eq!(Scope::select(false, false, system), Ok(Scope::User));
        }
    }

    #[test]
    fn distinct_boot_targets_and_escaped_paths() {
        let text = |scope| unit(scope, Path::new("/x %i"), Path::new("/x/bfg")).unwrap();
        let system = text(Scope::System);
        assert!(system.contains("\nUser=root\nEnvironment=\"ZA_HOME=/x %%i\""));
        assert!(system.ends_with("WantedBy=multi-user.target\n"));
        let user = text(Scope::User);
        assert!(!user.contains("User="));
        assert!(user.ends_with("WantedBy=default.target\n"));
    }
}
