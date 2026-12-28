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
        let group = if let Some(selected) = group.strip_prefix("counted:") {
            let Some((_, rest)) = selected.split_once(':') else {
                return Ok(None);
            };
            let Some((_, group)) = rest.split_once(':') else {
                return Ok(None);
            };
            group
        } else {
            group
        };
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

#[derive(Clone, serde::Serialize, serde::Deserialize)]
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
    // Diagnostic hints must stay inside the run's selection, even after a
    // rename, re-enrollment, group edit or revocation in another UI.
    pub(crate) fn matches_node(&self, name: &str, binding: &str, grant: &str) -> bool {
        self.nodes
            .get(name)
            .is_some_and(|m| m.binding == binding && m.grant == grant)
    }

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
            Some(super::super::direct::Route::Counted { count, label }) => {
                return Ok(format!(
                    "group:counted:{count}:{label}:{version}:{}",
                    hash.0
                ));
            }
            Some(super::super::direct::Route::Project) => "group:",
            _ => "",
        };
        Ok(format!("{prefix}{version}:{}", hash.0))
    }

    // A new run from a paused memory task must retain the exact route and
    // alias list. Allow the pre-0.0.6 encoding only if it still matches live.
    pub(crate) fn matches_legacy_scope(&self, trust: &str, current: &str, saved: &str) -> bool {
        let (prefix, domain, policy) = if current.starts_with("lookup:") {
            ("lookup:", "service-lookup-v1", "")
        } else if current.starts_with("group:") {
            ("group:", self.project.as_str(), trust)
        } else {
            return false;
        };
        let Some((_, aliases)) = current[prefix.len()..].split_once(':') else {
            return false;
        };
        super::super::fleet::legacy_digest(domain, policy, &self.nodes)
            .is_ok_and(|hash| saved == format!("{prefix}{hash}:{aliases}"))
    }

    // Ignore heartbeat and updater status, just like the full tool digest. Newly
    // granted access under the same name is not the previous grant.
    pub(crate) fn extends(&self, old: &Self) -> bool {
        self.project == old.project
            && self.nodes.len() >= old.nodes.len()
            && old.nodes.iter().all(|(name, prev)| {
                self.nodes.get(name).is_some_and(|node| {
                    node.binding == prev.binding
                        && node.grant == prev.grant
                        && super::super::fleet::same_access(&node.details, &prev.details)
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

    #[tokio::test]
    async fn quantified_request_restricts_every_wildcard_and_survives_resume() {
        use crate::operator::direct::{Route, route};
        let expected = Route::Counted {
            count: 2,
            label: "proxmox".into(),
        };
        for prompt in [
            "Оба узла proxmox полностью обновлены и настроены?",
            "Проверь на обоих узлах с меткой Proxmox",
            "Check both Proxmox nodes",
            "Check 2 nodes tagged proxmox",
        ] {
            assert_eq!(route(prompt), Some(expected.clone()), "{prompt}");
        }
        assert_eq!(
            route("Проверь статус узла proxmox"),
            Some(Route::One("proxmox".into()))
        );
        for n in [1, 2, 3] {
            let mut rows = nodes(n + 1);
            for item in rows.values_mut().take(n) {
                item.details.tags.push("Proxmox".into());
            }
            let allowed = super::super::restrict_label(&mut rows, "proxmox", 2);
            assert_eq!(allowed.is_some(), n == 2);
            if n != 2 {
                continue;
            }
            let dir = std::env::temp_dir().join(format!("roster-{}", za_protocol::RunId::new()));
            std::fs::create_dir(&dir).unwrap();
            {
                let store = ProjectStore::open(&dir).unwrap();
                let hash = digest("same-project", "trust", &rows).unwrap();
                let scope = roster(rows)
                    .scope(&store, hash.clone(), Some(&expected))
                    .await
                    .unwrap();
                let snap = serde_json::json!({"operator_scope":scope,"frozen":{"tools":[{"name":"operator_task"}]}});
                assert_eq!(
                    crate::run::snapshot_route(&snap).unwrap(),
                    Some(expected.clone())
                );
                let saved = SavedRoster::load(&store, &snap).await.unwrap().unwrap();
                assert_eq!(saved.digest, hash);
                let mut live = nodes(4);
                saved.restrict(&mut live);
                assert_eq!(live.len(), 2);
                assert!(!live.contains_key("node-03"));
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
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
    fn rolling_updates_keep_chat_and_scope_without_relaxing_legacy_checks() {
        use crate::operator::fleet::legacy_digest;
        let mut initial = nodes(20);
        for node in initial.values_mut() {
            node.details.inventory.version = Some([0, 0, 3]);
            node.details.inventory.self_update = true;
        }
        let group = roster(initial.clone());
        let key = |n: &Members| digest("same-project", "trust", n).unwrap();
        let stable = key(&initial);
        let legacy = legacy_digest("same-project", "trust", &initial).unwrap();
        let scope = format!("group:{stable}:aliases");
        let old_scope = format!("group:{legacy}:aliases");
        assert_ne!(stable, legacy);
        assert!(group.matches_legacy_scope("trust", &scope, &old_scope));
        assert!(!group.matches_legacy_scope("other", &scope, &old_scope));
        assert!(!group.matches_legacy_scope("trust", &scope, &format!("{old_scope}x")));
        assert!(!group.matches_legacy_scope(
            "trust",
            &scope,
            &old_scope.replace("group:", "lookup:")
        ));
        let mut live = initial;
        for i in 1..=20 {
            let inv = &mut live
                .get_mut(&format!("node-{i:02}"))
                .unwrap()
                .details
                .inventory;
            inv.version = Some([0, 0, 5]);
            inv.self_update = i != 2;
            inv.update_failed = i == 3;
            assert_eq!(key(&live), stable);
            assert!(roster(live.clone()).extends(&group));
        }
        assert!(!roster(live.clone()).matches_legacy_scope("trust", &scope, &old_scope));
        let changes: [fn(&mut Member); 7] = [
            |m| m.details.inventory.maintenance = true,
            |m| m.details.inventory.console = Some(za_operator::ConsoleMode::Read),
            |m| m.details.inventory.services = true,
            |m| m.details.inventory.platform = za_operator::Platform::Windows,
            |m| m.details.management.protected = true,
            |m| m.details.inventory.security_updates = true,
            |m| {
                m.details.inventory.recipes.insert(
                    "verify".into(),
                    za_operator::RecipeId::from_local("verify", "true"),
                );
            },
        ];
        for change in changes {
            let mut changed = live.clone();
            change(changed.get_mut("node-01").unwrap());
            assert_ne!(key(&changed), stable);
            assert!(!roster(changed).extends(&group));
        }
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
