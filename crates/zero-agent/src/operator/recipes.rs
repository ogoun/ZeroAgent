//! The node owner supplies the catalog locally. The controller cannot send a
//! command line, arguments, input, paths, environment or a different version.
use super::{Error, Result};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path, time::Duration};
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_operator::{Inventory, Platform, RecipeId};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipes {
    commands: BTreeMap<String, String>,
}

fn platform() -> Platform {
    if cfg!(windows) {
        return Platform::Windows;
    }
    if cfg!(target_os = "linux") {
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        return match release
            .lines()
            .find_map(|s| s.strip_prefix("ID="))
            .map(|s| s.trim_matches('"'))
        {
            Some("debian") => Platform::Debian,
            Some("ubuntu") => Platform::Ubuntu,
            _ => Platform::Linux,
        };
    }
    Platform::Other
}

impl Recipes {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let m = std::fs::symlink_metadata(path).map_err(|_| Error::Recipes)?;
        if !path.is_absolute() || !m.is_file() || m.len() > 256 * 1024 {
            return Err(Error::Recipes);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if m.mode() & 0o022 != 0
                || (m.uid() != 0
                    && m.uid()
                        != std::fs::metadata("/proc/self")
                            .map_err(|_| Error::Recipes)?
                            .uid())
            {
                return Err(Error::Recipes);
            }
        }
        let text = std::fs::read_to_string(path).map_err(|_| Error::Recipes)?;
        Self::parse(&text)
    }
    fn parse(text: &str) -> Result<Self> {
        let recipes: Self = toml::from_str(text).map_err(|_| Error::Recipes)?;
        if recipes.commands.is_empty()
            || recipes.commands.iter().any(|(name, cmd)| {
                !za_operator::label(name)
                    || cmd.trim().is_empty()
                    || cmd.contains('\0')
                    || cmd.len() > 8192
            })
        {
            return Err(Error::Recipes);
        }
        recipes
            .inventory(false, false)
            .validate()
            .map_err(|_| Error::Recipes)?;
        Ok(recipes)
    }
    pub fn inventory(&self, listeners: bool, updates: bool) -> Inventory {
        let platform = platform();
        Inventory {
            platform,
            version: Some(za_operator::release::current()),
            self_update: false,
            update_failed: false,
            listeners,
            console: None,
            maintenance: false,
            services: cfg!(any(windows, target_os = "linux")),
            service_paths: cfg!(target_os = "linux")
                && Path::new("/run/systemd/system").is_dir()
                && Path::new("/usr/bin/systemctl").is_file(),
            packages: matches!(platform, Platform::Debian | Platform::Ubuntu),
            security_updates: updates
                && matches!(
                    platform,
                    Platform::Windows | Platform::Debian | Platform::Ubuntu
                ),
            recipes: self
                .commands
                .iter()
                .map(|(k, v)| (k.clone(), RecipeId::from_local(k, v)))
                .collect(),
        }
    }

    pub async fn check(&self) -> Result<()> {
        for cmd in self.commands.values() {
            if !matches!(run(cmd, true).await, Some(Exit::Code(0))) {
                return Err(Error::Recipes);
            }
        }
        Ok(())
    }

    pub async fn execute(&self, id: RecipeId) -> za_operator::Report {
        use za_operator::Report;
        let Some((_, cmd)) = self
            .commands
            .iter()
            .find(|(k, v)| RecipeId::from_local(k, v) == id)
        else {
            return Report::Denied;
        };
        if !matches!(run(cmd, true).await, Some(Exit::Code(0))) {
            return Report::Failed;
        }
        match run(cmd, false).await {
            Some(Exit::Code(code)) => Report::Exit { code },
            _ => Report::Failed,
        }
    }
}

async fn run(text: &str, check: bool) -> Option<Exit> {
    let timeout = Duration::from_secs(if check { 15 } else { 900 });
    // The Windows unit suite starts multiple PowerShell hosts concurrently.
    // Only the syntax check in a test binary uses the runner's timing margin.
    #[cfg(all(windows, test))]
    let timeout = if check {
        timeout
            * std::env::var("ZA_TEST_TIME_SCALE")
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1)
                .clamp(1, 6)
    } else {
        timeout
    };
    #[cfg(windows)]
    let mut spec = {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("System32");
        if !system.is_absolute() {
            return None;
        }
        let mut spec = CommandSpec::new(
            system.join(r"WindowsPowerShell\v1.0\powershell.exe"),
            &system,
            timeout,
        );
        spec.args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
            .into_iter()
            .map(Into::into)
            .collect();
        if check {
            spec.args.push("[Console]::InputEncoding = [Text.Encoding]::UTF8; $errors=$null; $null=[System.Management.Automation.Language.Parser]::ParseInput([Console]::In.ReadToEnd(),[ref]$null,[ref]$errors); if ($errors.Count) { exit 1 }".into());
            spec.stdin = Some(text.as_bytes().to_vec());
        } else {
            spec.args.push(format!("$ErrorActionPreference='Stop'\n{text}\n$ok=$?; if ($null -ne $LASTEXITCODE) {{exit $LASTEXITCODE}}; if (!$ok) {{exit 1}}").into());
        }
        spec
    };
    #[cfg(not(windows))]
    let mut spec = {
        let mut spec = CommandSpec::new("/bin/bash", "/", timeout);
        spec.args = ["--noprofile", "--norc", "-e", "-o", "pipefail"]
            .into_iter()
            .map(Into::into)
            .collect();
        if check {
            spec.args.push("-n".into());
        }
        spec.args.push("-c".into());
        spec.args.push(text.into());
        spec.env_set = vec![("PATH".into(), "/usr/sbin:/usr/bin:/sbin:/bin".into())];
        spec
    };
    spec.env_mode = EnvMode::Clear;
    spec.capture_limit = 1024;
    let result = DirectRunner.run(spec).await;
    #[cfg(test)]
    if check && !matches!(&result, Ok(output) if output.exit == Exit::Code(0)) {
        // No command, output, arguments or environment in runner diagnostics.
        eprintln!(
            "Operator syntax check failed (limit {timeout:?}, exit {:?})",
            result.as_ref().ok().map(|output| &output.exit)
        );
    }
    Some(result.ok()?.exit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_operator::Report;
    #[tokio::test]
    async fn only_exact_local_content_can_run() {
        for text in [
            "[commands]\n'x;y'='test'",
            "[commands]\nx=''",
            "[commands]\nx='ok'\n[args]",
        ] {
            assert!(Recipes::parse(text).is_err());
        }
        let r = Recipes::parse("[commands]\nverify='exit 7'").unwrap();
        r.check().await.unwrap();
        assert_eq!(
            r.execute(RecipeId::from_local("verify", "exit 0")).await,
            Report::Denied
        );
        assert_eq!(
            r.execute(RecipeId::from_local("verify", "exit 7")).await,
            Report::Exit { code: 7 }
        );
        assert!(
            Recipes::parse("[commands]\ninvalid='if ('")
                .unwrap()
                .check()
                .await
                .is_err()
        );
    }
}
