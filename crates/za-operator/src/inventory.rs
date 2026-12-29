//! Inventory advertises capabilities without file paths or command text.
use crate::{Error, Kind, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    #[default]
    Unknown,
    Debian,
    Ubuntu,
    Linux,
    Windows,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RecipeId([u8; 32]);

impl RecipeId {
    pub fn from_local(name: &str, text: &str) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(b"bfg-operator:recipe:1\0");
        h.update(name.as_bytes());
        h.update(&[0]);
        h.update(text.as_bytes());
        Self(*h.finalize().as_bytes())
    }
}
impl TryFrom<String> for RecipeId {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        Ok(Self(
            *blake3::Hash::from_hex(s)
                .map_err(|_| Error::Protocol)?
                .as_bytes(),
        ))
    }
}
impl From<RecipeId> for String {
    fn from(id: RecipeId) -> String {
        blake3::Hash::from_bytes(id.0).to_hex().to_string()
    }
}

/// Exact OS service ID, never a path, wildcard, option, or command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ServiceName([u8; 96]);

impl TryFrom<String> for ServiceName {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        let mut bytes = [0; 96];
        if s.len() > bytes.len()
            || !s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || !s
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'@' | b'$'))
        {
            return Err(Error::Job);
        }
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Ok(Self(bytes))
    }
}
impl From<ServiceName> for String {
    fn from(id: ServiceName) -> Self {
        String::from_utf8_lossy(&id.0)
            .trim_end_matches('\0')
            .to_owned()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub platform: Platform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<crate::release::Version>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_update: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update_failed: bool,
    pub listeners: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub services: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub service_paths: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<crate::ConsoleMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maintenance: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub packages: bool,
    pub security_updates: bool,
    pub recipes: BTreeMap<String, RecipeId>,
}

pub fn label(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl Inventory {
    // A version gate keeps check-ins readable by controllers predating this job.
    pub fn supports_resume(&self) -> bool {
        self.maintenance
            && self.console == Some(crate::ConsoleMode::Confirm)
            && self.version.is_some_and(|v| v >= [0, 0, 22])
    }

    pub fn validate(&self) -> Result<()> {
        if (!self.self_update || self.version.is_some())
            && (!self.update_failed || self.self_update)
            && self.recipes.keys().all(|s| label(s))
            && serde_json::to_vec(self).is_ok_and(|v| v.len() <= 12 * 1024)
            && self
                .recipes
                .values()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.recipes.len()
        {
            Ok(())
        } else {
            Err(Error::Protocol)
        }
    }
    pub fn allows(&self, kind: Kind) -> bool {
        match kind {
            Kind::Listeners => self.listeners,
            Kind::Service(_) => self.services,
            Kind::ServicePaths(_) => self.service_paths,
            Kind::Command(_) => self.console.is_some(),
            Kind::PackageCheck => {
                self.packages && matches!(self.platform, Platform::Debian | Platform::Ubuntu)
            }
            Kind::PackageUpdates => self.security_updates && self.allows(Kind::PackageCheck),
            Kind::SecurityUpdates => {
                self.security_updates
                    && matches!(
                        self.platform,
                        Platform::Windows | Platform::Debian | Platform::Ubuntu
                    )
            }
            Kind::Recipe(id) => self.recipes.values().any(|v| *v == id),
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Details {
    pub tags: Vec<String>,
    pub inventory: Inventory,
    // Controller-owned. A worker advertises only Inventory, never this policy.
    #[serde(default, skip_serializing_if = "Management::is_default")]
    pub management: Management,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Management {
    /// Owner-controlled. A worker cannot relax this by changing its inventory.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    pub group: Option<String>,
    pub group_auto: bool,
    pub node_auto: Option<bool>,
}

impl Management {
    pub fn allows(&self, kind: Kind) -> bool {
        !self.protected || kind.probe() || kind == Kind::Listeners
    }

    pub fn allows_console(&self, cmd: &crate::Console) -> bool {
        !self.protected || cmd.maintenance.is_some() || cmd.observation().is_some()
    }

    fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn automatic(&self) -> bool {
        self.node_auto
            .unwrap_or(self.group.is_some() && self.group_auto)
    }
}
