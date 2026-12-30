//! A byte payload lives only in the pending queue and on the authenticated
//! stream. The job identifier commits to its digest, never to a shell script.
use crate::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub struct Stage(Arc<[u8]>);

/// Uploads retain their original serialized representation. A download
/// carries only the node path, never a controller-selected shell program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Transfer {
    Upload(Stage),
    Download { source: String },
}

impl Transfer {
    pub fn valid_source(source: &str, platform: crate::Platform) -> bool {
        let windows = platform == crate::Platform::Windows;
        let bytes = source.as_bytes();
        let absolute = if windows {
            bytes.len() > 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/')
                && !source[2..].contains(':')
        } else {
            source.starts_with('/') && !source.starts_with("//")
        };
        absolute && source.len() <= 2048
            && !source.ends_with(['/', '\\'])
            && !source.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
            && !source.chars().any(|c| c.is_control() || matches!(c, '\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
    }
}

impl Stage {
    // At most one waiting payload per destination, stored in the protected
    // registry row. Keep the memory consumed by a registry transaction bounded.
    pub const MAX: usize = 8 * 1024 * 1024;

    pub fn new(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() > Self::MAX {
            return Err(Error::Job);
        }
        Ok(Self(bytes.into()))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn sha256(&self) -> String {
        format!("{:x}", Sha256::digest(self.bytes()))
    }
    pub(crate) fn valid(&self) -> bool {
        self.bytes().len() <= Self::MAX
    }
}

impl std::fmt::Debug for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stage")
            .field("bytes", &self.bytes().len())
            .finish_non_exhaustive()
    }
}
impl Serialize for Stage {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(self.bytes()))
    }
}
impl<'de> Deserialize<'de> for Stage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        let text = String::deserialize(d)?;
        if text.len() > Self::MAX.div_ceil(3) * 4 {
            return Err(D::Error::custom("file too large"));
        }
        Self::new(STANDARD.decode(&text).map_err(D::Error::custom)?)
            .map_err(|_| D::Error::custom("file too large"))
    }
}
