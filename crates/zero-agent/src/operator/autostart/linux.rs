use super::{Change, Error, Result};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};

const NAME: &str = "zeroagent-operator.service";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const LOGINCTL: &str = "/usr/bin/loginctl";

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

fn unit(home: &Path, exe: &Path) -> Result<String> {
    Ok(format!(
        "[Unit]\nDescription=ZeroAgent Operator\n\n[Service]\nType=exec\n\
         Environment=\"ZA_HOME={}\"\nExecStart=:\"{}\" operator run\n\
         NoNewPrivileges=yes\nUMask=0077\n\n[Install]\nWantedBy=default.target\n",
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

async fn control(args: &[&str]) -> Result<String> {
    let mut cmd = vec!["--user", "--no-ask-password"];
    cmd.extend_from_slice(args);
    call(SYSTEMCTL, &cmd).await
}

async fn linger() -> Result<bool> {
    let uid = call("/usr/bin/id", &["-u"]).await?;
    Ok(call(LOGINCTL, &["show-user", &uid, "-p", "Linger", "--value"]).await? == "yes")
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
        _ => Err(Error::Autostart),
    }
}

async fn verify(path: &Path) -> Result<bool> {
    let fragment = control(&["show", NAME, "-p", "FragmentPath", "--value"]).await?;
    if Path::new(&fragment) != path
        || !control(&["show", NAME, "-p", "DropInPaths", "--value"])
            .await?
            .is_empty()
    {
        return Err(Error::Autostart);
    }
    Ok(control(&["is-enabled", NAME]).await.as_deref() == Ok("enabled") && linger().await?)
}

async fn register(path: &Path) -> Result<bool> {
    control(&["daemon-reload"]).await?;
    control(&["enable", NAME]).await?;
    if !linger().await? {
        // Only the calling account. Never use sudo or prompt via a remote terminal.
        call(LOGINCTL, &["--no-ask-password", "enable-linger"]).await?;
    }
    if !verify(path).await? {
        return Err(Error::Autostart);
    }
    Ok(true)
}

pub(super) async fn apply(home: &Path, exe: &Path, change: Change) -> Result<bool> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| Path::new(p).is_absolute())
        .map(std::path::PathBuf::from)
        .or_else(|| crate::home::user_home().map(|p| p.join(".config")))
        .ok_or(Error::Autostart)?;
    let dir = config.join("systemd/user");
    let path = dir.join(NAME);
    let text = unit(home, exe)?;
    let exists = matches(&path, text.as_bytes())?;
    if !exists && change != Change::Enable {
        return Ok(false);
    }
    match change {
        Change::Status => verify(&path).await,
        Change::Start => {
            if !verify(&path).await? {
                return Err(Error::Autostart);
            }
            control(&["start", NAME]).await?;
            Ok(control(&["is-active", NAME]).await? == "active")
        }
        Change::Disable => {
            control(&["disable", NAME]).await?;
            if matches(&path, text.as_bytes())? {
                fs::remove_file(&path).map_err(|_| Error::Autostart)?;
            }
            control(&["daemon-reload"]).await?;
            Ok(false)
        }
        Change::Enable => {
            if !exists {
                // Refuse to shadow a system-provided unit or an existing installation.
                if control(&["show", NAME, "-p", "LoadState", "--value"]).await? != "not-found" {
                    return Err(Error::Autostart);
                }
                fs::create_dir_all(&dir).map_err(|_| Error::Autostart)?;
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
            let result = register(&path).await;
            if result.is_err() && !exists && matches(&path, text.as_bytes())? {
                let _ = control(&["disable", NAME]).await;
                let _ = fs::remove_file(&path);
                let _ = control(&["daemon-reload"]).await;
            }
            result
        }
    }
}
