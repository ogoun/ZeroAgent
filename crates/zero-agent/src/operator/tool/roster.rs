//! A chat may gain nodes between completed turns. Keep the very same snapshot
//! as the tool. A second registry read could race a grant change. Resuming a
//! run still requires the exact digest, including all newly enrolled nodes.
use super::{Arc, Members};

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
