//! Service locations are an observation, never a request for a caller-supplied path.
use crate::ServiceName;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitPaths {
    /// Service name without the .service suffix.
    pub unit: ServiceName,
    /// Only known location settings. No arbitrary environment fields.
    pub directories: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicePaths {
    pub units: Vec<UnitPaths>,
    pub partial: bool,
}

impl ServiceName {
    pub fn matches_unit(self, unit: ServiceName) -> bool {
        let requested = String::from(self);
        let unit = String::from(unit);
        if let Some(exact) = requested.strip_suffix(".service") {
            return unit == exact;
        }
        unit == requested
            || unit
                .strip_prefix(&requested)
                .is_some_and(|s| s.starts_with(['-', '_', '@']))
    }
}

/// Keep this list shared by the OS adapter and the receiving controller.
pub fn location_key(key: &str) -> bool {
    matches!(
        key,
        "WorkingDirectory"
            | "StateDirectory"
            | "CacheDirectory"
            | "LogsDirectory"
            | "ConfigurationDirectory"
            | "IMMICH_MEDIA_LOCATION"
            | "MACHINE_LEARNING_CACHE_FOLDER"
            | "UPLOAD_LOCATION"
            | "MEDIA_ROOT"
            | "MEDIA_DIR"
            | "DATA_DIR"
            | "DATA_DIRECTORY"
            | "DATA_PATH"
            | "STORAGE_DIR"
            | "STORAGE_PATH"
            | "PGDATA"
            | "DB_DATA_LOCATION"
            | "BACKUP_DIR"
            | "STATE_DIRECTORY"
            | "CACHE_DIRECTORY"
            | "LOGS_DIRECTORY"
            | "CONFIGURATION_DIRECTORY"
    )
}

pub fn location_path(path: &str) -> bool {
    (2..=512).contains(&path.len())
        && path.starts_with('/')
        && !path.contains("//")
        && !path
            .split('/')
            .any(|p| matches!(p, "." | ".." | ".ssh" | ".gnupg" | ".aws"))
        && !matches!(path.split('/').nth(1), Some("proc" | "sys" | "dev"))
        && path
            .chars()
            .all(|c| c.is_alphanumeric() || "/._- +@()".contains(c))
}

impl ServicePaths {
    pub const MAX_UNITS: usize = 8;
    pub fn fits(&self) -> bool {
        self.units.len() <= Self::MAX_UNITS
            && serde_json::to_vec(self).is_ok_and(|v| v.len() <= 3584)
    }
    pub(crate) fn valid(&self, name: ServiceName) -> bool {
        self.fits()
            && self.units.iter().enumerate().all(|(i, u)| {
                name.matches_unit(u.unit)
                    && !self.units[..i].iter().any(|other| other.unit == u.unit)
                    && u.directories
                        .iter()
                        .all(|(k, p)| location_key(k) && location_path(p))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_units_and_location_evidence_cross_the_wire() {
        let id = |s: &str| ServiceName::try_from(s.to_owned()).unwrap();
        let mut report = ServicePaths::default();
        report.units.push(UnitPaths {
            unit: id("photos-web"),
            directories: BTreeMap::from([("MEDIA_ROOT".into(), "/mnt/Фото 1".into())]),
        });
        assert!(report.valid(id("photos")));
        assert!(report.valid(id("photos-web.service")));
        assert!(!report.valid(id("photos.service")));
        assert!(!report.valid(id("photo")));
        assert!(!report.valid(id("photos-ml")));
        for bad in [
            "../dir",
            "/mnt/../etc",
            "/proc/42/environ",
            "https://user:pass@server",
            "//share/data",
            "/dir\nignore me",
            "/foo?token=bad",
            "/root/.ssh",
            "/db:x",
        ] {
            assert!(!location_path(bad));
        }
        report.units[0]
            .directories
            .insert("DB_PASSWORD".into(), "/mnt/data".into());
        assert!(!report.valid(id("photos")));
    }
}
