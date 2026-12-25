//! Reconstruct the recipients of an in-flight call from current authorizations.
//! Each new model decision uses the complete, verified live registry.
use super::{Arc, Members};
use std::collections::BTreeSet;
use za_store::{ProjectStore, StoreError};

pub(crate) struct SavedRoster {
    pub(super) digest: String,
    names: BTreeSet<String>,
}

impl SavedRoster {
    pub(crate) async fn load(
        store: &ProjectStore,
        snapshot: &serde_json::Value,
    ) -> Result<Option<Self>, StoreError> {
        let Some(scope) = snapshot["operator_scope"].as_str() else {
            return Ok(None);
        };
        let group = scope
            .strip_prefix("group:")
            .or_else(|| scope.strip_prefix("lookup:"))
            .unwrap_or(scope);
        let (digest, aliases) = if let Some((digest, hash)) = group.split_once(':') {
            if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Ok(None);
            }
            let bytes = store
                .get_blob(&za_protocol::BlobHash(hash.to_owned()))
                .await?;
            (
                digest,
                bytes
                    .and_then(|b| String::from_utf8(b).ok())
                    .unwrap_or_default(),
            )
        } else {
            // Legacy runs only persisted the aliases in the frozen schema.
            let names = snapshot
                .pointer("/frozen/tools")
                .and_then(serde_json::Value::as_array)
                .and_then(|tools| tools.iter().find(|t| t["name"] == super::NAME))
                .and_then(|tool| tool.pointer("/parameters/properties/node/description"))
                .and_then(serde_json::Value::as_str)
                .and_then(|s| s.split_once("Known names: "))
                .map_or("", |(_, names)| names);
            (group, names.to_owned())
        };
        Ok(Some(Self {
            digest: digest.into(),
            names: aliases
                .split(", ")
                .filter(|s| za_operator::label(s))
                .map(str::to_owned)
                .collect(),
        }))
    }

    pub(super) fn restrict(&self, nodes: &mut Members) {
        if !self.names.is_empty() {
            nodes.retain(|name, _| self.names.contains(name));
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Roster {
    project: String,
    nodes: Arc<Members>,
}

pub(crate) struct Growth {
    pub before: usize,
    pub now: usize,
    pub names: String,
}

impl Roster {
    pub(super) fn new(project: String, nodes: Arc<Members>) -> Self {
        Self { project, nodes }
    }

    pub(crate) async fn scope(
        &self,
        store: &ProjectStore,
        version: String,
        route: Option<&super::super::direct::Route>,
    ) -> Result<String, StoreError> {
        // Store a single content-addressed alias list even for large fleets.
        // No credentials, permissions or additional tokens in the model input.
        let aliases = self.nodes.keys().cloned().collect::<Vec<_>>().join(", ");
        let hash = store.put_blob(aliases.as_bytes()).await?;
        let prefix = match route {
            Some(super::super::direct::Route::Lookup) => "lookup:",
            Some(super::super::direct::Route::Project) => "group:",
            _ => "",
        };
        Ok(format!("{prefix}{version}:{}", hash.0))
    }

    // Ignore heartbeat timestamps, just like the full tool digest. Newly
    // granted access under the same name is not the previous grant.
    pub(crate) fn extends(&self, old: &Self) -> bool {
        self.project == old.project
            && self.nodes.len() >= old.nodes.len()
            && old.nodes.iter().all(|(name, prev)| {
                self.nodes.get(name).is_some_and(|node| {
                    node.binding == prev.binding
                        && node.grant == prev.grant
                        && node.details == prev.details
                })
            })
    }

    pub(crate) fn growth(&self, old: &Self) -> Option<Growth> {
        let before = old.nodes.len();
        let now = self.nodes.len();
        if before >= now {
            return None;
        }
        let mut names = self
            .nodes
            .keys()
            .filter(|name| !old.nodes.contains_key(*name))
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if now - before > 8 {
            names.push_str(", …");
        }
        Some(Growth { before, now, names })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::fleet::{Member, digest};

    fn nodes(n: usize) -> Members {
        (1..=n)
            .map(|i| {
                (
                    format!("node-{i:02}"),
                    Member {
                        binding: format!("id-{i}"),
                        grant: format!("grant-{i}"),
                        seen: i as u64,
                        ..Default::default()
                    },
                )
            })
            .collect()
    }

    fn roster(nodes: Members) -> Roster {
        Roster::new("same-project".into(), Arc::new(nodes))
    }

    #[tokio::test]
    async fn restore_small_legacy_and_large_current_groups_without_broadening_authority() {
        let dir = std::env::temp_dir().join(format!("roster-{}", za_protocol::RunId::new()));
        std::fs::create_dir(&dir).unwrap();
        {
            let store = ProjectStore::open(&dir).unwrap();
            for count in [18, 5000] {
                let old = roster(nodes(count));
                let hash = |group: &Members| digest("same-project", "trust", group).unwrap();
                let expected = hash(&old.nodes);
                let scope = if count == 18 {
                    format!("group:{expected}")
                } else {
                    old.scope(
                        &store,
                        expected.clone(),
                        Some(&crate::operator::direct::Route::Project),
                    )
                    .await
                    .unwrap()
                };
                let schema = super::super::alias_schema(&old.nodes);
                let snap = serde_json::json!({"operator_scope":scope,
                    "frozen":{"tools":[{"name":"operator_task","parameters":{"properties":{"node":schema}}}]}});
                let saved = SavedRoster::load(&store, &snap).await.unwrap().unwrap();
                let mut live = nodes(count + 2);
                live.get_mut("node-01").unwrap().seen += 200;
                saved.restrict(&mut live);
                assert_eq!(live.len(), count);
                assert_eq!(hash(&live), saved.digest);
                assert_ne!(
                    digest("same-project", "other", &live).unwrap(),
                    saved.digest
                );
                for change in ["binding", "grant", "policy", "missing"] {
                    let mut modified = live.clone();
                    let node = modified.get_mut("node-01").unwrap();
                    match change {
                        "binding" => node.binding.push('x'),
                        "grant" => node.grant.push('x'),
                        "policy" => node.details.management.node_auto = Some(true),
                        _ => {
                            modified.remove("node-01");
                        }
                    }
                    saved.restrict(&mut modified);
                    assert_ne!(hash(&modified), saved.digest);
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_additions_keep_history_but_change_the_frozen_approval_scope() {
        let old = roster(nodes(18));
        let mut latest = nodes(20);
        latest.get_mut("node-01").unwrap().seen += 200;
        let new = roster(latest);
        assert!(new.extends(&old));
        let growth = new.growth(&old).unwrap();
        assert_eq!((growth.before, growth.now), (18, 20));
        assert_eq!(growth.names, "node-19, node-20");
        assert_ne!(
            digest(&new.project, "trust", &new.nodes).unwrap(),
            digest(&old.project, "trust", &old.nodes).unwrap()
        );
        assert!(!old.extends(&new));
        assert!(new.growth(&new).is_none());
        let many = roster(nodes(5000)).growth(&old).unwrap();
        assert_eq!(many.now, 5000);
        assert!(many.names.len() < 100 && many.names.ends_with('…'));
    }

    #[test]
    fn extra_nodes_never_hide_a_replacement_or_changed_access() {
        let old = roster(nodes(2));
        let mut changed_project = roster(nodes(3));
        changed_project.project = "another".into();
        assert!(!changed_project.extends(&old));
        let mut missing = nodes(4);
        missing.remove("node-01");
        assert!(!roster(missing).extends(&old));
        let changes: [fn(&mut Member); 6] = [
            |m| m.binding.push('2'),
            |m| m.grant.push('2'),
            |m| m.details.tags.push("lab".into()),
            |m| m.details.management.group = Some("lab".into()),
            |m| m.details.management.node_auto = Some(true),
            |m| m.details.inventory.packages = true,
        ];
        for change in changes {
            let mut latest = nodes(3);
            change(latest.get_mut("node-02").unwrap());
            assert!(!roster(latest).extends(&old));
        }
    }
}
