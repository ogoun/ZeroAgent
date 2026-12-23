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
    pub platform: Platform,
    pub text: String,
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
    pub fn valid(&self) -> bool {
        matches!(self.platform, Platform::Windows|Platform::Debian|Platform::Ubuntu|Platform::Linux)
            && !self.text.trim().is_empty() && self.text.len() <= 4096
            && !self.text.chars().any(|c| (c.is_control() && c!='\n') || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
    }
    pub fn id(&self) -> RecipeId {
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
        if !self.valid() || self.text.contains('\n') {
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
    fn only_fixed_observations_can_skip_confirmation() {
        let mut c = Console {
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
