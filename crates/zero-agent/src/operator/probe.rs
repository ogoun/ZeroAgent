//! Short-lived, exact-name observations. No project data, raw OS output
//! or credentials are part of the response. A timeout is never "missing".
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

fn verify(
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
            if at.saturating_sub(seen) >= 45 {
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
        rows.push(json!({"name":name,"result":status}));
    }
    while !pending.is_empty() && start.elapsed() < Duration::from_secs(22) {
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
                rows[i]["result"] = json!(r.report);
            } else {
                rest.push((i, name, node));
            }
        }
        pending = rest;
    }
    let offset = args.offset.saturating_add(rows.len());
    // Include a receipt for later project reports on pending checks.
    Ok(
        json!({"check":kind,"batch":receipt,"total":total,"nodes":rows,"next_offset":(offset<total).then_some(offset)}),
    )
}
