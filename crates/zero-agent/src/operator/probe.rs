//! Short-lived observations and single-use console jobs. Only the originating
//! run can retrieve command output. A timeout is never "missing".
use super::{
    Controller, Error, Registry, Result,
    fleet::{Args, Member, Members},
    now,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use za_operator::Kind;

pub(super) fn registered(hub: &Controller) -> Members {
    hub.status()
        .into_iter()
        .filter_map(|s| {
            let m = Member {
                binding: s.binding,
                grant: String::new(),
                details: hub.details(&s.name)?.clone(),
                seen: s.last_seen?,
            };
            Some((s.name, m))
        })
        .collect()
}

pub(super) const FRESH_SECS: u64 = 45;

pub(super) fn verify(
    hub: &Controller,
    name: &str,
    expected: &Member,
    scope: Option<(&str, &str)>,
) -> Result<u64> {
    let s = hub
        .status()
        .into_iter()
        .find(|s| s.name == name)
        .ok_or(Error::Changed)?;
    if s.binding != expected.binding
        || hub.details(name) != Some(&expected.details)
        || scope.is_some_and(|(project, trust)| {
            hub.authorization(name, project, trust) != Some(expected.grant.as_str())
        })
    {
        return Err(Error::Changed);
    }
    s.last_seen.ok_or(Error::Changed)
}

pub(super) fn query(
    db: &Registry,
    args: &Args,
    nodes: &Members,
    scope: Option<(&str, &str)>,
    kind: Kind,
) -> Result<Value> {
    if args.probe() != Some(kind) {
        return Err(Error::Job);
    }
    let start = Instant::now();
    let hash = blake3::hash(za_protocol::RunId::new().to_string().as_bytes());
    let receipt = u64::from_str_radix(&hash.to_hex().as_str()[..13], 16).map_err(|_| Error::Job)?;
    let selection = args.selected(nodes)?;
    let total = selection.len();
    let mut rows = Vec::new();
    let mut pending = Vec::new();
    // Bound a single reply, not the user's fleet.
    let limit = if matches!(kind, Kind::ServicePaths(_)) {
        3
    } else if kind == Kind::Listeners {
        8
    } else {
        80
    };
    for (name, node) in selection.into_iter().skip(args.offset).take(limit) {
        let status = db.change(name, |hub| {
            let seen = verify(hub, name, node, scope)?;
            let at = now()?;
            if !node.details.inventory.allows(kind) {
                return Ok("unsupported");
            }
            if at.saturating_sub(seen) >= FRESH_SECS {
                return Ok("offline");
            }
            match hub.observe(name, kind, at, receipt, scope.map(|_| node.grant.as_str())) {
                Ok(()) => Ok("pending"),
                Err(Error::Job) => Ok("busy"),
                Err(e) => Err(e),
            }
        })?;
        if status == "pending" {
            pending.push((rows.len(), name, node));
        }
        let mut row = json!({"name":name,"result":status});
        if status == "unsupported" {
            row["reason"] = if kind == Kind::PackageCheck {
                json!("apt_unavailable")
            } else {
                json!("not_advertised")
            };
        }
        rows.push(row);
    }
    let submitted = !pending.is_empty();
    while !pending.is_empty() && start.elapsed() < Duration::from_secs(32) {
        std::thread::sleep(Duration::from_millis(450));
        let mut rest = Vec::new();
        for (i, name, node) in pending {
            let hub = db.node(name)?;
            verify(&hub, name, node, scope)?;
            let overview = hub.overview(name).ok_or(Error::Changed)?;
            if let Some(r) = overview
                .history
                .iter()
                .rev()
                .find(|r| r.job.batch == Some(receipt) && r.job.kind == kind)
            {
                if r.apt == Some(za_operator::AptDiagnosis::Pending) {
                    rest.push((i, name, node));
                    continue;
                }
                record(&mut rows[i], r);
            } else {
                rest.push((i, name, node));
            }
        }
        pending = rest;
    }
    let offset = args.offset.saturating_add(rows.len());
    // A report for a check that never entered the queue would say "unknown".
    let mut reply = json!({"check":kind,"total":total,"nodes":rows,"next_offset":(offset<total).then_some(offset)});
    if submitted {
        reply["batch"] = json!(receipt);
    }
    Ok(explain(reply))
}

fn record(row: &mut Value, receipt: &za_operator::ResultRow) {
    use za_operator::{AptDiagnosis, Report};
    row["result"] = json!(receipt.report);
    if receipt.job.kind != Kind::PackageCheck || receipt.report != Report::Unsupported {
        return;
    }
    match receipt.apt {
        Some(AptDiagnosis::Pending) => row["result"] = json!("pending"),
        Some(AptDiagnosis::Checked(facts)) => {
            row["apt"] = json!(facts);
            row["reason"] = json!("apt_prerequisites");
            if let Some(n) = facts.cached_upgradable {
                row["result"] = json!({"packages":{"available":n,"source":"apt_list"}});
            }
        }
        Some(AptDiagnosis::Unavailable) => row["reason"] = json!("apt_restricted"),
        Some(AptDiagnosis::Unknown) => row["reason"] = json!("apt_unknown"),
        None => row["reason"] = json!("apt_prerequisites"),
    }
}

fn explain(mut reply: Value) -> Value {
    if reply["nodes"].as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            matches!(
                r["reason"].as_str(),
                Some("apt_prerequisites" | "apt_unknown" | "apt_restricted")
            )
        })
    }) {
        reply["apt_prerequisites"] = json!(
            "The built-in APT action is unavailable on the indicated nodes. Use the automatic diagnosis: os_id = Debian/Ubuntu, codename = VERSION_CODENAME present, python3_apt = apt and apt_pkg importable. apt_list counts cached candidates only, possibly stale, not security-only or proof of installability. Missing counts are unknown. Continue unaffected nodes. Do not ask the user to run checks. Use only permitted read-only observations to fill gaps. Never treat a check as permission to install or broaden a security-only request."
        );
    }
    let rows = reply["nodes"].as_array().unwrap();
    if rows.iter().any(|r| r["result"] == "pending") {
        reply["note"] = json!(
            "The worker has not returned the result yet. No user approval is pending. Use report with this batch to check progress. Do not enqueue again."
        );
    } else if rows.iter().any(|r| r["result"] == "busy") {
        reply["note"] = json!(
            "The queue already contains a conflicting check or schedule. Use report. No user approval is pending. Do not enqueue again."
        );
    } else if rows.iter().any(|r| r["result"] == "offline") {
        reply["note"] = json!(
            "No recent Operator contact. Nothing was queued for offline nodes. Report those nodes as unavailable. Do not retry them or infer missing services."
        );
    }
    reply
}

/// A report with the same receipt is safe to repeat. It never schedules a job.
pub(super) fn command(
    db: &Registry,
    args: &Args,
    nodes: &Members,
    scope: Option<(&str, &str)>,
    owner: &str,
) -> Result<Value> {
    let start = Instant::now();
    let selected = args.selected(nodes)?;
    let batch = if let Some(batch) = args.batch {
        if let Some((project, trust)) = scope {
            let hub = db.project(project)?;
            let current = super::fleet::members(&hub, project, trust);
            if super::fleet::digest(project, trust, &current)?
                != super::fleet::digest(project, trust, nodes)?
            {
                return Err(Error::Changed);
            }
            // Keep the existing group report (including schedules and counts)
            // for every batch except single-use console jobs.
            let matches = |id, kind| id == Some(batch) && matches!(kind, Kind::Command(_));
            if !selected.iter().any(|(name, _)| {
                hub.overview(name).is_some_and(|state| {
                    state.schedules.iter().any(|s| matches(s.batch, s.kind))
                        || state.active.is_some_and(|j| matches(j.batch, j.kind))
                        || state
                            .history
                            .iter()
                            .any(|r| matches(r.job.batch, r.job.kind))
                })
            }) {
                return args.report(&hub, &current);
            }
        }
        batch
    } else {
        let cmd = args.console(nodes).ok_or(Error::Job)?;
        let hash = blake3::hash(za_protocol::RunId::new().to_string().as_bytes());
        let batch =
            u64::from_str_radix(&hash.to_hex().as_str()[..13], 16).map_err(|_| Error::Job)?;
        let enqueue = |hub: &mut Controller| {
            let mut changed = Vec::new();
            let at = now()?;
            for &(name, m) in &selected {
                if at.saturating_sub(verify(hub, name, m, scope)?) >= FRESH_SECS {
                    return Err(Error::Offline);
                }
                let mut local = cmd.clone();
                local.platform = m.details.inventory.platform;
                hub.console(
                    name,
                    local,
                    at,
                    batch,
                    scope.map(|_| m.grant.as_str()),
                    owner,
                )?;
                changed.push(name.clone());
            }
            Ok(((), changed))
        };
        if let Some((project, trust)) = scope {
            db.group(project, |hub| {
                let current = super::fleet::members(hub, project, trust);
                if super::fleet::digest(project, trust, &current)?
                    != super::fleet::digest(project, trust, nodes)?
                {
                    return Err(Error::Changed);
                }
                enqueue(hub)
            })?;
        } else {
            if selected.len() != 1 {
                return Err(Error::Job);
            }
            db.change(&args.node, |hub| enqueue(hub).map(|_| ()))?;
        }
        batch
    };
    let total = selected.len();
    let mut rows = Vec::new();
    let mut size = 0;
    for (name, node) in selected.into_iter().skip(args.offset).take(80) {
        let mut row = json!({"name":name});
        loop {
            let hub = db.node(name)?;
            verify(&hub, name, node, scope)?;
            let overview = hub.overview(name).ok_or(Error::Changed)?;
            if let Some(r) = overview
                .history
                .iter()
                .rev()
                .find(|r| r.job.batch == Some(batch))
            {
                if let Some(out) = hub.command_result(name, batch, owner) {
                    row["result"] = json!({"command":out});
                } else {
                    record(&mut row, r);
                }
                break;
            }
            if !overview.schedules.iter().any(|s| s.batch == Some(batch))
                && !overview.active.is_some_and(|j| j.batch == Some(batch))
            {
                row["result"] = json!("unknown");
                break;
            }
            if start.elapsed() >= Duration::from_secs(if args.batch.is_some() { 12 } else { 32 }) {
                row["result"] = json!("pending");
                break;
            }
            std::thread::sleep(Duration::from_millis(350));
        }
        size += row.to_string().len() + 1;
        if size > 12288 && !rows.is_empty() {
            break;
        }
        rows.push(row);
    }
    let offset = args.offset.saturating_add(rows.len());
    Ok(explain(
        json!({"batch":batch,"nodes":rows,"total":total,"next_offset":(offset<total).then_some(offset)}),
    ))
}
