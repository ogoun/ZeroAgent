//! One non-interactive job per decision. Commands admitted as observations
//! use fixed programs and arguments, never user-controlled shell text.
use std::path::PathBuf;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_operator::{Console, ConsoleResult, Observation, Report};

#[cfg(target_os = "linux")]
fn program(cmd: &Console) -> Option<(PathBuf, Vec<String>)> {
    let app = cmd.observation();
    let (path, args) = match app {
        Some(Observation::Services | Observation::Running | Observation::UnitFiles) => {
            let mut a = vec![
                if app == Some(Observation::UnitFiles) {
                    "list-unit-files"
                } else {
                    "list-units"
                },
                "--type=service",
                "--plain",
                "--full",
                "--no-legend",
                "--no-pager",
            ];
            if app != Some(Observation::UnitFiles) {
                a.push(if app == Some(Observation::Running) {
                    "--state=running"
                } else {
                    "--all"
                })
            }
            ("/usr/bin/systemctl", a)
        }
        Some(Observation::Uptime) => ("/usr/bin/uptime", vec![]),
        Some(Observation::Disk) => (
            "/usr/bin/df",
            cmd.text.split_ascii_whitespace().skip(1).collect(),
        ),
        Some(Observation::Kernel) => (
            "/usr/bin/uname",
            cmd.text.split_ascii_whitespace().skip(1).collect(),
        ),
        None => ("/bin/sh", vec!["-c", cmd.text.as_str()]),
    };
    Some((path.into(), args.into_iter().map(str::to_owned).collect()))
}

#[cfg(windows)]
fn program(cmd: &Console) -> Option<(PathBuf, Vec<String>)> {
    let path = PathBuf::from(std::env::var_os("SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = if cmd.observation() == Some(Observation::Services) {
        "Get-Service -ErrorAction Stop | ForEach-Object { [Console]::WriteLine(('{0} {1}' -f $_.Name,$_.Status)) }"
    } else {
        &cmd.text
    };
    Some((
        path,
        vec![
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            format!(
                "$ErrorActionPreference='Stop'\n[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\n{script}\nif ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}"
            ),
        ],
    ))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn program(_: &Console) -> Option<(PathBuf, Vec<String>)> {
    None
}

fn concise(s: &str, kind: Option<Observation>) -> String {
    // Do not return unit descriptions or environment data in a service list.
    let fields = match kind {
        Some(Observation::UnitFiles) => 2,
        Some(Observation::Services | Observation::Running) if !cfg!(windows) => 4,
        _ => return s.to_owned(),
    };
    s.lines()
        .map(|line| {
            line.split_ascii_whitespace()
                .take(fields)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn safe_text(s: &str) -> String {
    let masked = za_secrets::SecretMasker::default().mask(s).into_owned();
    masked
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}
fn shrink(s: &mut String, n: usize) {
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

pub(super) async fn execute(cmd: Console) -> Report {
    let seconds = if cmd.observation().is_some() { 12 } else { 900 };
    execute_with_timeout(cmd, seconds).await
}

pub(super) async fn execute_with_timeout(cmd: Console, seconds: u64) -> Report {
    // A protected command must never reach the ordinary shell by itself.
    if cmd.maintenance.is_some() || !cmd.valid() {
        return Report::Denied;
    }
    if let Some(transfer) = cmd.stage {
        let za_operator::Transfer::Upload(data) = transfer else {
            return Report::Denied;
        };
        return tokio::task::spawn_blocking(move || {
            super::workspace::receive(&data, &std::env::temp_dir())
        })
        .await
        .unwrap_or(Report::Failed);
    }
    let Some((path, args)) = program(&cmd) else {
        return Report::Unsupported;
    };
    if !path.is_absolute() || !path.is_file() {
        return Report::Unsupported;
    }
    let Some(parent) = path.parent() else {
        return Report::Failed;
    };
    let mut spec = CommandSpec::new(&path, parent, std::time::Duration::from_secs(seconds));
    spec.args = args.into_iter().map(Into::into).collect();
    spec.env_mode = EnvMode::Clear;
    #[cfg(target_os = "linux")]
    {
        spec.cwd = PathBuf::from("/");
        spec.env_set = vec![
            (
                "PATH".into(),
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
            ),
            ("LC_ALL".into(), "C.UTF-8".into()),
        ];
    }
    #[cfg(windows)]
    {
        for name in [
            "SystemRoot",
            "WINDIR",
            "PATH",
            "TEMP",
            "TMP",
            "ProgramFiles",
            "ProgramData",
        ] {
            if let Some(value) = std::env::var_os(name) {
                spec.env_set.push((name.into(), value))
            }
        }
    }
    spec.capture_limit = 256 * 1024;
    let Ok(out) = DirectRunner.run(spec).await else {
        return Report::Failed;
    };
    let code = match out.exit {
        Exit::Code(code) => code,
        Exit::Timeout => return Report::Expired,
        Exit::Signal(_) => return Report::Interrupted,
    };
    let mut data = ConsoleResult {
        code,
        stdout: safe_text(&concise(&out.stdout, cmd.observation())),
        stderr: safe_text(&out.stderr),
        truncated: out.stdout_truncated || out.stderr_truncated,
    };
    while !data.fits() {
        data.truncated = true;
        let larger = if data.stdout.len() > data.stderr.len() {
            &mut data.stdout
        } else {
            &mut data.stderr
        };
        shrink(larger, larger.len() * 9 / 10);
    }
    Report::Command(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn result_includes_exit_code_but_not_controller_environment() {
        let cmd = Console {
            stage: None,
            maintenance: None,
            platform: if cfg!(windows) {
                za_operator::Platform::Windows
            } else {
                za_operator::Platform::Linux
            },
            text: if cfg!(windows) {
                "Write-Output \"sample$env:ZA_HOME\"; exit 7"
            } else {
                "echo \"sample$ZA_HOME\"; exit 7"
            }
            .into(),
        };
        let Report::Command(r) = execute(cmd).await else {
            panic!("missing console result")
        };
        assert_eq!(r.code, 7);
        assert_eq!(r.stdout.trim(), "sample");
        assert!(!r.truncated);
    }
}
