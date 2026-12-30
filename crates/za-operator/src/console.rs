//! A console request is sent only to its paired node. Both endpoints decide
//! whether the exact text is an observation. No caller-supplied "safe" flag.
use crate::{Platform, RecipeId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleMode {
    Read,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Console {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<crate::Transfer>,
    pub platform: Platform,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<Maintenance>,
}

/// Evidence required before running the approved postconditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeAfter {
    NewBoot,
    OperatorRestart,
}

/// One decision covers both paths. The two checks must distinguish the
/// requested end state and a usable restored service with maintenance off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Maintenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_after: Option<ResumeAfter>,
    pub precheck: String,
    pub verify: String,
    pub rollback: String,
    pub restored: String,
}

impl Maintenance {
    pub fn steps(&self) -> [&str; 4] {
        [&self.precheck, &self.verify, &self.rollback, &self.restored]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Services,
    UnitFiles,
    Running,
    Kernel,
    Disk,
    Uptime,
}

impl Console {
    pub fn awaits_restart(&self) -> bool {
        self.maintenance
            .as_ref()
            .is_some_and(|p| p.resume_after.is_some())
    }

    pub fn valid(&self) -> bool {
        if let Some(data) = &self.stage {
            return self.text.is_empty()
                && self.maintenance.is_none()
                && match data {
                    crate::Transfer::Upload(file) => file.valid(),
                    crate::Transfer::Download { source } => {
                        crate::Transfer::valid_source(source, self.platform)
                    }
                };
        }
        let script = |text: &str| {
            !text.trim().is_empty() && text.len() <= 4096
            && !text.chars().any(|c| (c.is_control() && c!='\n') || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
        };
        matches!(
            self.platform,
            Platform::Windows | Platform::Debian | Platform::Ubuntu | Platform::Linux
        ) && script(&self.text)
            && self.maintenance.as_ref().is_none_or(|m| {
                m.steps().into_iter().all(script)
                    && serde_json::to_vec(self).is_ok_and(|v| v.len() <= 12 * 1024)
            })
    }
    pub fn id(&self) -> RecipeId {
        if let Some(data) = &self.stage {
            return match data {
                crate::Transfer::Upload(file) => RecipeId::from_local("stage-v1", &file.sha256()),
                crate::Transfer::Download { source } => RecipeId::from_local("download-v1", source),
            };
        }
        if self.maintenance.is_some() {
            return RecipeId::from_local(
                "maintenance-v1",
                &serde_json::to_string(self).expect("console values serialize"),
            );
        }
        RecipeId::from_local(
            if self.platform == Platform::Windows {
                "powershell"
            } else {
                "sh"
            },
            &self.text,
        )
    }
    pub fn observation(&self) -> Option<Observation> {
        use Observation::*;
        if self.maintenance.is_some() || !self.valid() || self.text.contains('\n') {
            return None;
        }
        let input = self.text.trim_matches(' ');
        if self.platform == Platform::Windows {
            return input
                .eq_ignore_ascii_case("Get-Service")
                .then_some(Services);
        }
        match input {
            "uname" | "uname -r" | "uname -s" | "uname -m" => return Some(Kernel),
            "df -h" | "df -hP" => return Some(Disk),
            "uptime" => return Some(Uptime),
            _ => (),
        }
        let mut words = input.split_ascii_whitespace();
        if words.next()? != "systemctl" {
            return None;
        }
        let action = words.next()?;
        let mut running = false;
        for flag in words {
            match flag {
                "--all" | "--type=service" | "--plain" | "--no-legend" | "--no-pager"
                | "--full" => (),
                "--state=running" if action == "list-units" => running = true,
                _ => return None,
            }
        }
        match action {
            "list-units" if running => Some(Running),
            "list-units" => Some(Services),
            "list-unit-files" => Some(UnitFiles),
            _ => None,
        }
    }
    pub fn permitted(&self, inventory: &crate::Inventory) -> bool {
        self.valid()
            && self.platform == inventory.platform
            && match &self.stage {
                Some(crate::Transfer::Upload(_)) => {
                    inventory.version.is_some_and(|v| v >= [0, 0, 20])
                }
                Some(crate::Transfer::Download { .. }) => {
                    inventory.version.is_some_and(|v| v >= [0, 0, 26])
                }
                None => true,
            }
            && (self.maintenance.is_none() || inventory.maintenance)
            && (!self.awaits_restart() || inventory.supports_resume())
            && match inventory.console {
                Some(ConsoleMode::Read) => self.observation().is_some(),
                Some(ConsoleMode::Confirm) => true,
                None => false,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}
impl ConsoleResult {
    pub fn fits(&self) -> bool {
        serde_json::to_vec(self).is_ok_and(|v| v.len() <= 11000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_is_opt_in_bound_to_approval_and_never_downgraded() {
        let wire = r#"{"platform":"debian","text":"custom installer","maintenance":{"precheck":"ready","verify":"after","rollback":"undo","restored":"before"}}"#;
        let mut cmd: Console = serde_json::from_str(wire).unwrap();
        assert_eq!(serde_json::to_string(&cmd).unwrap(), wire);
        let mut inv = crate::Inventory {
            platform: cmd.platform,
            console: Some(ConsoleMode::Confirm),
            maintenance: true,
            version: Some([0, 0, 21]),
            ..Default::default()
        };
        assert!(cmd.permitted(&inv));
        let ordinary = cmd.id();
        cmd.maintenance.as_mut().unwrap().resume_after = Some(ResumeAfter::NewBoot);
        let changed = cmd.id();
        assert_ne!(ordinary, changed);
        assert!(!cmd.permitted(&inv));
        inv.version = Some([0, 0, 22]);
        assert!(cmd.permitted(&inv));
        cmd.maintenance.as_mut().unwrap().resume_after = Some(ResumeAfter::OperatorRestart);
        assert_ne!(changed, cmd.id());
        assert!(cmd.permitted(&inv));
        inv.console = Some(ConsoleMode::Read);
        assert!(!cmd.permitted(&inv));
    }

    #[test]
    fn only_fixed_observations_can_skip_confirmation() {
        let mut c = Console {
            stage: None,
            maintenance: None,
            platform: Platform::Debian,
            text: "systemctl list-units --all --type=service".into(),
        };
        let mut inv = crate::Inventory {
            platform: c.platform,
            console: Some(ConsoleMode::Read),
            ..Default::default()
        };
        assert!(c.permitted(&inv));
        for s in [
            "uptime; echo hi",
            "uptime\ntrue",
            "systemctl list-units --state=running | cat",
            "df -h > x",
            "systemctl list-units $(date)",
            "systemctl list-units --host=elsewhere",
            "systemctl list-units --no-pager && true",
            "get-service",
        ] {
            c.text = s.into();
            assert!(!c.permitted(&inv));
        }
        c.text = "printf demo".into();
        inv.console = Some(ConsoleMode::Confirm);
        assert!(c.permitted(&inv));
        c.text.push('\u{202e}');
        assert!(!c.permitted(&inv));
        c.platform = Platform::Windows;
        c.text = "Get-Service".into();
        assert_eq!(c.observation(), Some(Observation::Services));
        assert!(!c.permitted(&inv));
    }
}
