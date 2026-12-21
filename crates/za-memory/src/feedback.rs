//! Explicit feedback on a version actually read in a completed project session.
//! The caller reserves a durable local receipt before sending a non-idempotent POST.
use serde_json::{Value, json};
use za_protocol::RunId;

use crate::ZamMemory;
use crate::session::{SESSION_LIMIT, session_id};
use crate::tools::reference;
use crate::transport::{Ctx, Method};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rating {
    Useful,
    Useless,
}

impl Rating {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "useful" => Some(Self::Useful),
            "useless" => Some(Self::Useless),
            _ => None,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::Useful => "useful",
            Self::Useless => "useless",
        }
    }
}

/// A canonical key also covers the same entry read as e: and as a typed reference.
pub fn entry_id(raw: &str) -> Option<&str> {
    let (prefix, id) = reference(raw).ok()?;
    (prefix != "n"
        && id
            .bytes()
            .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b)))
    .then_some(id)
}

pub(crate) fn entry_version(raw: &str, space: &str, entry: &Value) -> Option<u64> {
    if space.is_empty()
        || entry["space_id"] != space
        || entry["id"] != entry_id(raw)?
        || !matches!(
            entry["kind"].as_str(),
            Some("task" | "insight" | "changelog" | "question" | "term" | "idea")
        )
    {
        return None;
    }
    entry["rev"].as_u64().filter(|rev| *rev > 0)
}

pub struct Pending {
    client: std::sync::Arc<crate::transport::ZamClient>,
    binding: crate::RunBinding,
    session: String,
    path: String,
}

impl ZamMemory {
    /// Check existing session and ACL without re-registering or posting a read event.
    pub async fn prepare_feedback(&self, run: RunId, raw: &str, rev: u64) -> Option<Pending> {
        let path = format!("/api/v1/entries/{}", entry_id(raw)?);
        if !self.bind_recall(run, true).await {
            return None;
        }
        let (space, true) = self.access()? else {
            return None;
        };
        let parts = self.parts();
        let data = parts
            .client
            .get_json(&path, &Ctx::default(), SESSION_LIMIT)
            .await
            .ok()?;
        let entry = data.get("entry").unwrap_or(&data);
        (entry_version(raw, &space, entry) == Some(rev)).then(|| Pending {
            client: parts.client.clone(),
            binding: parts.binding.clone(),
            session: session_id(&parts.binding.project_id, run),
            path: format!("{path}/feedback"),
        })
    }
}

impl Pending {
    /// Consume the permission. An unconfirmed response must not be retried automatically.
    pub async fn send(self, rating: Rating) -> bool {
        let cx = Ctx {
            session: Some(&self.session),
            solution: self.binding.solution.as_deref(),
            area: self.binding.area.as_deref(),
        };
        matches!(
            self.client
                .send_json(
                    Method::POST,
                    &self.path,
                    &json!({"value": rating.value()}),
                    &cx,
                    None,
                    None,
                    SESSION_LIMIT
                )
                .await,
            Ok((204, _))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_versioned_project_entry() {
        let raw = "i:00000000000000000000000001";
        let mut entry = json!({"id":&raw[2..],"kind":"insight","space_id":"project","rev":3});
        assert_eq!(entry_version(raw, "project", &entry), Some(3));
        assert_eq!(entry_version(raw, "other", &entry), None);
        for bad in [
            "n:00000000000000000000000001",
            "i:../foreign",
            "i:IIIIIIIIIIIIIIIIIIIIIIIIII",
        ] {
            assert_eq!(entry_id(bad), None);
        }
        for kind in ["report", "node", "other"] {
            entry["kind"] = json!(kind);
            assert_eq!(entry_version(raw, "project", &entry), None);
        }
        entry["kind"] = json!("question");
        entry["rev"] = json!(0);
        assert_eq!(entry_version(raw, "project", &entry), None);
        assert_eq!(Rating::parse("ok"), None);
    }
}
