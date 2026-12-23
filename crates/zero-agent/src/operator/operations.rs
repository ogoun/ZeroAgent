//! Fixed local operations. Never accept a command, address or path
//! from the controller. No stdout, stderr or host identity leaves the worker.
use za_operator::{Kind, Report};

pub(super) async fn administrator() -> bool {
    #[cfg(target_os = "linux")]
    return std::fs::read_to_string("/proc/self/status").is_ok_and(|status| {
        status
            .lines()
            .find_map(|s| s.strip_prefix("Uid:"))
            .and_then(|ids| ids.split_whitespace().nth(1))
            == Some("0")
    });
    #[cfg(windows)]
    return powershell(
        "[Console]::WriteLine(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))", 8
    ).await.is_some_and(|s| s.trim()=="True");
    #[cfg(not(any(windows, target_os = "linux")))]
    false
}

pub(super) async fn execute(kind: Kind, listeners: bool, updates: bool) -> Report {
    match kind {
        Kind::Recipe(_) => Report::Denied,
        Kind::Listeners if !listeners => Report::Denied,
        Kind::SecurityUpdates | Kind::PackageUpdates if !updates => Report::Denied,
        Kind::Service(name) => super::service::status(name).await.unwrap_or(Report::Failed),
        Kind::ServicePaths(name) => super::service::paths(name).await.unwrap_or(Report::Failed),
        Kind::PackageCheck | Kind::PackageUpdates => {
            #[cfg(target_os = "linux")]
            return apt(kind).await.unwrap_or(Report::Failed);
            #[cfg(not(target_os = "linux"))]
            Report::Unsupported
        }
        Kind::Listeners => listeners_report().await.unwrap_or(Report::Failed),
        Kind::SecurityUpdates => updates_report().await.unwrap_or(Report::Failed),
    }
}

#[cfg(windows)]
async fn powershell(program: &'static str, seconds: u64) -> Option<String> {
    use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("System32");
    if !system.is_absolute() {
        return None;
    }
    let exe = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut spec = CommandSpec::new(exe, &system, std::time::Duration::from_secs(seconds));
    spec.env_mode = EnvMode::Clear;
    spec.env_set = vec![("PATH".into(), system.as_os_str().into())];
    spec.capture_limit = 8192;
    spec.args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        program,
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    let out = DirectRunner.run(spec).await.ok()?;
    (out.exit == Exit::Code(0)
        && !out.stdout_truncated
        && !out.stderr_truncated
        && out.stderr.trim().is_empty())
    .then_some(out.stdout)
}

#[cfg(any(windows, target_os = "linux", test))]
fn ports(mut tcp: Vec<u16>) -> Option<Report> {
    tcp.sort_unstable();
    tcp.dedup();
    (tcp.len() <= 256 && !tcp.contains(&0)).then_some(Report::Ports { tcp })
}

#[cfg(windows)]
async fn listeners_report() -> Option<Report> {
    let out = powershell(
        r#"$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$props = [System.Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties()
foreach ($s in $props.GetActiveTcpListeners()) { [Console]::WriteLine($s.Port) }"#,
        30,
    )
    .await?;
    ports(
        out.split_whitespace()
            .map(str::parse)
            .collect::<Result<Vec<u16>, _>>()
            .ok()?,
    )
}

#[cfg(any(target_os = "linux", test))]
fn parse_tcp(input: &str) -> Option<Vec<u16>> {
    let mut lines = input.lines();
    if !lines.next()?.contains("local_address") {
        return None;
    }
    let mut out = vec![];
    for line in lines {
        let mut fields = line.split_whitespace();
        let addr = fields.nth(1)?;
        if fields.nth(1)? == "0A" {
            out.push(u16::from_str_radix(addr.rsplit_once(':')?.1, 16).ok()?);
        }
    }
    Some(out)
}

#[cfg(target_os = "linux")]
async fn listeners_report() -> Option<Report> {
    let mut tcp = parse_tcp(&std::fs::read_to_string("/proc/net/tcp").ok()?)?;
    match std::fs::read_to_string("/proc/net/tcp6") {
        Ok(v6) => tcp.extend(parse_tcp(&v6)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        _ => return None,
    }
    ports(tcp)
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn listeners_report() -> Option<Report> {
    Some(Report::Unsupported)
}

#[cfg(any(windows, target_os = "linux", test))]
fn summary(out: &str) -> Option<Report> {
    let mut parts = out.split_whitespace();
    let installed = parts.next()?.parse().ok()?;
    let reboot = match parts.next()? {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    let remaining = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some(Report::Updated {
        installed,
        reboot,
        remaining,
    })
}

#[cfg(windows)]
async fn updates_report() -> Option<Report> {
    summary(&powershell(concat!(include_str!("security.ps1"),"\nInvoke-OperatorSecurityUpdate (New-Object -ComObject Microsoft.Update.Session) (New-Object -ComObject Microsoft.Update.UpdateColl) (New-Object -ComObject Microsoft.Update.SystemInfo)"),2700).await?)
}

#[cfg(target_os = "linux")]
async fn updates_report() -> Option<Report> {
    apt(Kind::SecurityUpdates).await
}

#[cfg(target_os = "linux")]
async fn apt(kind: Kind) -> Option<Report> {
    use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
    let mut spec = CommandSpec::new(
        "/usr/bin/python3",
        "/",
        std::time::Duration::from_secs(2700),
    );
    spec.env_mode = EnvMode::Clear;
    spec.env_set = [
        ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
        ("LC_ALL", "C.UTF-8"),
        ("DEBIAN_FRONTEND", "noninteractive"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    spec.args = ["-I", "-c", include_str!("security.py")]
        .into_iter()
        .map(Into::into)
        .collect();
    if kind != Kind::SecurityUpdates {
        spec.args.push("--packages".into());
    }
    if kind == Kind::PackageCheck {
        spec.args.push("--check".into());
    }
    spec.capture_limit = 4096;
    let out = DirectRunner.run(spec).await.ok()?;
    match out.exit {
        Exit::Code(0) if !out.stdout_truncated && kind == Kind::PackageCheck => {
            Some(Report::Packages {
                available: out.stdout.trim().parse().ok()?,
            })
        }
        Exit::Code(0) if !out.stdout_truncated => summary(&out.stdout),
        Exit::Code(77) => Some(Report::Denied),
        Exit::Code(78) => Some(Report::Unsupported),
        _ => None,
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn updates_report() -> Option<Report> {
    Some(Report::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn policy_defaults_to_no_access() {
        assert_eq!(
            execute(Kind::SecurityUpdates, true, false).await,
            Report::Denied
        );
        assert_eq!(execute(Kind::Listeners, false, true).await, Report::Denied);
        assert_eq!(
            execute(Kind::PackageUpdates, true, false).await,
            Report::Denied
        );
    }
    #[test]
    fn only_listening_ports_and_fixed_result_fields() {
        let tcp=parse_tcp("sl local_address rem_address st\n0: 00000000:01BB 00000000:0000 0A\n1: 00000000:CAFE 00000000:0000 01").unwrap();
        assert_eq!(tcp, [443]);
        assert_eq!(
            ports(vec![443, 80, 443]),
            Some(Report::Ports { tcp: vec![80, 443] })
        );
        assert!(ports(vec![0]).is_none());
        assert_eq!(
            summary("2 1 4"),
            Some(Report::Updated {
                installed: 2,
                reboot: true,
                remaining: 4
            })
        );
        for invalid in ["2 0 0 extra", "-1 1 0", "3 2 0", "missing"] {
            assert!(summary(invalid).is_none());
        }
    }
}
