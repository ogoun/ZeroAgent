//! Owner-only directory. Names, groups and overrides come from protected
//! controller records. Filtering and ordering precede pagination.
use super::{CONTROLLER, Controller, Error, Registry, Result, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use za_operator::Platform;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct View {
    status: Option<Connection>,
    os: Option<Platform>,
    group: Option<String>,
    mode: Option<Mode>,
    sort: Sort,
    desc: bool,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Connection {
    Online,
    Offline,
    Pending,
}
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Confirm,
    Auto,
    Inherit,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[default]
    Name,
    Address,
    Seen,
    Attention,
    Os,
    Group,
    Mode,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    Protect {
        names: Vec<String>,
        enabled: bool,
    },
    Override {
        names: Vec<String>,
        mode: Mode,
    },
    Move {
        names: Vec<String>,
        group: Option<String>,
    },
    Create {
        names: Vec<String>,
        group: String,
        mode: Mode,
    },
    Update {
        group: String,
        name: String,
        mode: Mode,
    },
    Disband {
        group: String,
    },
}

#[derive(Default, Serialize)]
struct Group {
    count: usize,
    overrides: usize,
    auto: bool,
}

type Groups = BTreeMap<String, Group>;
fn snapshot(hub: &Controller) -> Result<(String, Groups)> {
    let mut groups = Groups::new();
    let mut hash = blake3::Hasher::new();
    for node in hub.status().into_iter().filter(|n| n.last_seen.is_some()) {
        let policy = &hub.details(&node.name).ok_or(Error::Changed)?.management;
        // A heartbeat or a job completing must not invalidate an open editor.
        let row =
            serde_json::to_vec(&(node.name, node.binding, policy)).map_err(|_| Error::Storage)?;
        hash.update(&row);
        if let Some(name) = &policy.group {
            let group = groups.entry(name.clone()).or_default();
            if group.count != 0 && group.auto != policy.group_auto {
                return Err(Error::Changed);
            }
            group.count += 1;
            group.overrides += usize::from(policy.node_auto.is_some());
            group.auto = policy.group_auto;
        }
    }
    Ok((hash.finalize().to_hex().to_string(), groups))
}

fn group_name(name: &str) -> Result<String> {
    if name.is_empty()
        || name.trim() != name
        || name.chars().count() > 48
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
    {
        return Err(Error::Name);
    }
    Ok(name.to_owned())
}

fn group_mode(mode: Mode) -> Result<bool> {
    match mode {
        Mode::Auto => Ok(true),
        Mode::Confirm => Ok(false),
        Mode::Inherit => Err(Error::Job),
    }
}

pub(crate) fn apply(home: &Path, revision: String, edit: Edit) -> Result<()> {
    Registry::open(home, false)?.manage(|hub| {
        let (current, groups) = snapshot(hub)?;
        if revision != current {
            return Err(Error::Changed);
        }
        let members = |group: &str| -> Result<Vec<String>> {
            if !groups.contains_key(group) {
                return Err(Error::Changed);
            }
            Ok(hub
                .status()
                .into_iter()
                .filter(|n| {
                    hub.details(&n.name)
                        .is_some_and(|d| d.management.group.as_deref() == Some(group))
                })
                .map(|n| n.name)
                .collect())
        };
        let new_group = |name: &str, old: Option<&str>, mode| {
            if groups
                .keys()
                .any(|g| Some(g.as_str()) != old && g.to_lowercase() == name.to_lowercase())
            {
                return Err(Error::Name);
            }
            Ok((Some(group_name(name)?), group_mode(mode)?))
        };
        let mut protected = None;
        let (names, location, override_mode) = match edit {
            Edit::Protect { names, enabled } => {
                protected = Some(enabled);
                (names, None, None)
            }
            Edit::Override { names, mode } => (
                names,
                None,
                Some(match mode {
                    Mode::Auto => Some(true),
                    Mode::Confirm => Some(false),
                    Mode::Inherit => None,
                }),
            ),
            Edit::Move { names, group } => {
                let auto = match &group {
                    Some(g) => groups.get(g).ok_or(Error::Changed)?.auto,
                    None => false,
                };
                (names, Some((group, auto)), None)
            }
            Edit::Create { names, group, mode } => {
                (names, Some(new_group(&group, None, mode)?), None)
            }
            Edit::Update { group, name, mode } => (
                members(&group)?,
                Some(new_group(&name, Some(&group), mode)?),
                None,
            ),
            Edit::Disband { group } => (members(&group)?, Some((None, false)), None),
        };
        if names.is_empty() || names.iter().collect::<BTreeSet<_>>().len() != names.len() {
            return Err(Error::Job);
        }
        for name in &names {
            let mut policy = hub.details(name).ok_or(Error::Changed)?.management.clone();
            if let Some(value) = protected {
                policy.protected = value;
            }
            if let Some((group, auto)) = &location {
                policy.group.clone_from(group);
                policy.group_auto = *auto;
            }
            if let Some(mode) = override_mode {
                policy.node_auto = mode
            }
            hub.manage(name, policy)?;
        }
        Ok(names)
    })
}

pub(crate) fn rename(home: &Path, name: &str, binding: &str, new_name: &str) -> Result<()> {
    Registry::open(home, false)?.rename(name, binding, new_name)
}

pub(crate) fn page(
    home: &Path,
    project: &str,
    trust: Option<&str>,
    query: &str,
    offset: usize,
    view: &View,
) -> Result<Value> {
    const PAGE: usize = 50;
    if !CONTROLLER.exists(home) {
        return Ok(
            json!({"nodes":[],"total":0,"offset":0,"limit":PAGE,"groups":{},"all":0,"online":0,"matches":[]}),
        );
    }
    let hub = Registry::open(home, false)?.directory()?;
    let (revision, groups) = snapshot(&hub)?;
    let at = now()?;
    let query = query.trim().to_lowercase();
    let mut online = 0;
    let mut all = 0;
    let mut rows = Vec::new();
    for node in hub.status() {
        let details = hub.details(&node.name).ok_or(Error::Changed)?;
        let policy = &details.management;
        let group = policy.group.as_deref().unwrap_or_default();
        let os = details.inventory.platform;
        let name = node.name.to_ascii_lowercase();
        let address = hub.last_ip(&node.name);
        let state = match node.last_seen {
            None => Connection::Pending,
            Some(seen) if super::probe::recent(at, seen) => Connection::Online,
            Some(_) => Connection::Offline,
        };
        all += 1;
        online += usize::from(state == Connection::Online);
        if view.status.is_some_and(|s| s != state)
            || view
                .group
                .as_ref()
                .is_some_and(|g| g != group || node.last_seen.is_none())
            || view.os.is_some_and(|p| {
                p != os
                    && !(p == Platform::Linux && matches!(os, Platform::Debian | Platform::Ubuntu))
            })
            || view.mode.is_some_and(|m| {
                node.last_seen.is_none()
                    || match m {
                        Mode::Inherit => policy.node_auto.is_some(),
                        Mode::Auto => !policy.automatic(),
                        Mode::Confirm => policy.automatic(),
                    }
            })
            || !(name.contains(&query)
                || address.is_some_and(|ip| ip.to_string().contains(&query))
                || group.to_lowercase().contains(&query)
                || details.tags.iter().any(|t| t.contains(&query)))
        {
            continue;
        }
        let key = match view.sort {
            Sort::Attention => {
                let rank = if let Some(v) = hub.overview(&node.name) {
                    let job = job_state(&v, at);
                    if v.recovery_unverified {
                        0
                    } else if matches!(job, "failed" | "denied" | "unsupported" | "unknown")
                        || !v.warnings().is_empty()
                    {
                        1
                    } else if matches!(job, "issued" | "queued") {
                        2
                    } else if state != Connection::Online {
                        3
                    } else {
                        4
                    }
                } else {
                    5
                };
                format!("{rank}:{:020}", node.last_seen.unwrap_or_default())
            }
            Sort::Name => name.clone(),
            Sort::Address => match address {
                Some(std::net::IpAddr::V4(v)) => format!("4{:08x}", v.to_bits()),
                Some(std::net::IpAddr::V6(v)) => format!("6{:032x}", v.to_bits()),
                None => "unknown".into(),
            },
            Sort::Seen => format!("{:020}", node.last_seen.unwrap_or_default()),
            Sort::Group => group.to_lowercase(),
            Sort::Mode => policy.automatic().to_string(),
            Sort::Os => format!("{os:?}"),
        };
        rows.push((name != query, key, node, details));
    }
    rows.sort_by(|a, b| {
        let order = a.1.cmp(&b.1);
        a.0.cmp(&b.0)
            .then(if view.desc { order.reverse() } else { order })
            .then(a.2.name.cmp(&b.2.name))
    });
    let total = rows.len();
    let start = offset.min(total.saturating_sub(1)) / PAGE * PAGE;
    let matches = rows
        .iter()
        .filter(|r| r.2.last_seen.is_some())
        .map(|r| &r.2.name)
        .collect::<Vec<_>>();
    let mut nodes = Vec::new();
    for (_, _, node, details) in rows.iter().skip(start).take(PAGE) {
        let mut v = serde_json::to_value(node).map_err(|_| Error::Storage)?;
        v["details"] = json!(details);
        v["address"] = json!(hub.last_ip(&node.name));
        v["automatic"] = details.management.automatic().into();
        if let Some(state) = hub.overview(&node.name) {
            let status = job_state(&state, at);
            if status != "idle" {
                let last = state.history.last();
                let id = match status {
                    "queued" => None,
                    "issued" => state
                        .active
                        .map(|j| j.id)
                        .or_else(|| last.map(|r| r.job.id)),
                    _ => last.map(|r| r.job.id),
                };
                let result_at = last
                    .filter(|r| status != "issued" && Some(r.job.id) == id)
                    .map(|r| r.at);
                v["job"] = json!({"state":status,"id":id,"result_at":result_at});
            }
            if let Some(notice) = state.reboot {
                v["reboot"] = json!(notice);
            }
            if state.recovery_unverified {
                v["recovery_unverified"] = json!(true);
            }
        }
        v["assigned"] = hub.assigned(&node.name, project).into();
        v["trusted"] = trust.is_some().into();
        v["enabled"] = trust
            .and_then(|t| hub.authorization(&node.name, project, t))
            .is_some()
            .into();
        nodes.push(v);
    }
    Ok(
        json!({"controller_version":za_operator::release::current(),"nodes":nodes,"total":total,"offset":start,"limit":PAGE,"all":all,"online":online,"groups":groups,"revision":revision,"matches":matches,"now":at}),
    )
}

fn job_state(state: &za_operator::Overview<'_>, at: u64) -> &'static str {
    super::fleet::task_status(
        state.active,
        state.schedules.iter().min_by_key(|s| s.due),
        state.history.last(),
        at,
    )
}
