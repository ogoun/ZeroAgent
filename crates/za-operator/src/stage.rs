//! A byte payload lives only in the pending queue and on the authenticated
//! stream. The job identifier commits to its digest, never to a shell script.
use crate::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub struct Stage(Arc<[u8]>);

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
