//! Short-lived observations and single-use console jobs. Only the originating
//! run can retrieve command output. A timeout is never "missing".
use super::{
    Controller, Error, Registry, Result,
    fleet::{Args, Member, Members, checked_members, digest},
    now,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::Instant as Clock;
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
pub(super) fn recent(at: u64, seen: u64) -> bool {
    at.saturating_sub(seen) < FRESH_SECS
}

// Persist the correlation in the existing queue transaction. A lost
// tool.finished can then be matched without repeating the command. Like
// other batch handles this is 52 bits, never an authorization credential.
pub(super) use za_core::operator_batch as command_batch;

pub(super) fn waiting(batch: u64) {
    let id = za_protocol::tool::operator_label(batch);
    let message = crate::interactive::message!(
        "Operator · {id}. Waiting for the original job. Checking the controller every 5 seconds or sooner. No command was resent.",
        "Оператор · {id}. Жду результат исходного задания. Сверяю журнал не реже раза в 5 секунд. Команда повторно не отправлялась."
    );
    crate::ui::dialog::note(format_args!("{message}"));
}

fn command_status(hub: &Controller, name: &str, batch: u64) -> Option<za_core::OperatorJob> {
    use za_core::OperatorJob as State;
    use za_operator::Report;
    let view = hub.overview(name)?;
    let matches = |id, kind| id == Some(batch) && matches!(kind, Kind::Command(_));
    if view.active.is_some_and(|j| matches(j.batch, j.kind))
        || view.schedules.iter().any(|s| matches(s.batch, s.kind))
    {
        return Some(State::Pending);
    }
    let row = view
        .history
        .iter()
        .rev()
        .find(|r| matches(r.job.batch, r.job.kind))?;
    Some(match row.report {
        Report::Exit { code } => State::Exit(code),
        Report::Expired => State::Expired,
        Report::Interrupted => State::Interrupted,
        Report::Denied => State::Denied,
        Report::Unsupported => State::Unsupported,
        Report::Failed => State::Failed,
        _ => return None,
    })
}

/// The short batch label alone is not proof of ownership. Only include
/// records tied to this run under the currently checked registry snapshot.
pub(super) fn receipts(
    hub: &Controller,
    nodes: &Members,
    owner: &str,
    batch: u64,
) -> Vec<(String, za_core::OperatorJob)> {
    let at = now().unwrap_or(u64::MAX);
    nodes
        .keys()
        .filter_map(|name| {
            let state = if let Some(result) = hub.command_result(name, batch, owner) {
                za_core::OperatorJob::Exit(result.code)
            } else if hub.pending_command(name, batch, owner)
                && hub.overview(name).is_some_and(|view| {
                    view.active
                        .is_some_and(|j| j.batch == Some(batch) && j.deadline > at)
                        || view.schedules.iter().any(|s| {
                            s.batch == Some(batch) && s.due.saturating_add(PICKUP.as_secs()) > at
                        })
                })
            {
                za_core::OperatorJob::Pending
            } else {
                return None;
            };
            Some((name.clone(), state))
        })
        .collect()
}

pub(super) fn contacts(
    hub: &Controller,
    nodes: &Members,
    at: u64,
    interrupted: Option<za_protocol::EffectKey>,
) -> za_core::OperatorContacts {
    let batch = interrupted.map(|k| command_batch(&k.0));
    let mut snapshot = za_core::OperatorContacts {
        total: nodes.len(),
        recent: 0,
        window_s: FRESH_SECS,
        stale: Vec::new(),
        matched: 0,
        recovered: Vec::new(),
    };
    for (name, node) in nodes {
        if recent(at, node.seen) {
            snapshot.recent += 1;
        } else if snapshot.stale.len() < 8 {
            snapshot.stale.push(name.clone());
        }
        if let Some(state) = batch.and_then(|id| command_status(hub, name, id)) {
            snapshot.matched += 1;
            if snapshot.recovered.len() < 8 {
                snapshot.recovered.push((name.clone(), state));
            }
        }
    }
    snapshot
}

pub(super) fn show_recovery(status: Option<&za_core::OperatorContacts>) {
    use crate::interactive::message;
    use za_core::OperatorJob::*;
    let Some(s) = status.filter(|s| s.matched > 0) else {
        crate::ui::dialog::note(format_args!(
            "{}",
            message!(
                "Operator · no matching command record available. Execution is unconfirmed. No resubmission.",
                "Оператор · запись прерванной команды не найдена. Выполнение не подтверждено. Повторной отправки не было."
            )
        ));
        return;
    };
    for (name, state) in &s.recovered {
        let label = match state {
            Pending => message!("queued or running", "в очереди или выполняется"),
            Expired => message!(
                "expired, completion unconfirmed",
                "срок истёк, выполнение не подтверждено"
            ),
            Interrupted => message!("interrupted", "прервана"),
            Denied => message!("denied by Operator", "отклонена Оператором"),
            Unsupported => message!("unsupported", "не поддерживается"),
            Failed => message!("failed", "ошибка"),
            Exit(code) => message!("exit code {code}", "код выхода {code}"),
        };
        crate::ui::dialog::note(format_args!(
            "{}",
            message!(
                "Operator · {name} · previous command · {label}. No resubmission.",
                "Оператор · {name} · предыдущая команда · {label}. Повторной отправки не было."
            )
        ));
    }
}

pub(super) fn describe_contact(row: &mut Value, at: u64, seen: u64) {
    row["online"] = recent(at, seen).into();
    row["contact_age_s"] = at.saturating_sub(seen).into();
}

// A console job has a one-hour lease from pickup, including local recovery.
// The startup reconnect and pickup windows precede that lease.
const PICKUP: Duration = Duration::from_secs(FRESH_SECS);
const LEASE: Duration = Duration::from_secs(3600);
pub(super) const TOOL_TIMEOUT: Duration = super::listener::RECONNECT
    .saturating_add(PICKUP)
    .saturating_add(LEASE)
    .saturating_add(Duration::from_secs(10));

#[derive(Default)]
pub(super) struct CommandWait {
    pub deadline: Option<Instant>,
    pub foreground: Option<std::sync::Weak<()>>,
}

impl CommandWait {
    fn interrupted(&self) -> bool {
        self.foreground
            .as_ref()
            .is_some_and(|f| f.strong_count() == 0)
            || self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    fn keep_waiting(
        &self,
        elapsed: Duration,
        unrelated_report: bool,
        active_until: Option<u64>,
    ) -> Result<bool> {
        if self.interrupted() {
            return Ok(false);
        }
        // A status query may be about an unrelated or scheduled job.
        if unrelated_report {
            return Ok(elapsed < Duration::from_secs(12));
        }
        match active_until {
            Some(end) => Ok(elapsed < PICKUP + LEASE && now()? < end),
            None => Ok(elapsed < PICKUP),
        }
    }
}

// Bound one reply, not the fleet. Only wait for the page that will run.
fn page_size(kind: Kind) -> usize {
    match kind {
        Kind::ServicePaths(_) => 3,
        Kind::Listeners => 8,
        _ => 80,
    }
}

// A worker can be asleep for 120 s when the listener starts or after a
// connection failure. Neither retries nor a long list get a new window.
fn grace(age: u64, startup: Duration) -> Duration {
    if age < FRESH_SECS {
        return Duration::ZERO;
    }
    startup.max(super::listener::RECONNECT.saturating_sub(Duration::from_secs(age)))
}

#[test]
fn contact_grace_is_shared_and_expires() {
    let remaining = Duration::from_secs(61);
    assert_eq!(grace(44, remaining), Duration::ZERO);
    assert_eq!(grace(900, remaining), remaining);
    assert_eq!(grace(60, Duration::ZERO), Duration::from_secs(70));
    assert_eq!(grace(130, Duration::ZERO), Duration::ZERO);
}

/// Shared by direct, project and service lookup tools. Only inspect the
/// registry here: dropping this future must never dispatch a delayed job.
pub(super) async fn wait_for_poll(home: &Path, args: &Args, nodes: &Members) -> Result<()> {
    let kind = args.probe();
    if kind.is_none() && args.command.is_none() && args.action != super::fleet::Action::Upload {
        return Ok(());
    }
    let Some(startup) = super::listener::startup_deadline(home) else {
        return Ok(());
    };
    let targets: Vec<_> = args
        .selected(nodes)?
        .into_iter()
        .skip(args.offset)
        .take(kind.map_or(usize::MAX, page_size))
        .filter(|(_, m)| kind.is_none_or(|k| m.details.inventory.allows(k)))
        .map(|(name, m)| (name.clone(), m.binding.clone()))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let limit = Clock::now() + super::listener::RECONNECT;
    let mut announced = false;
    let mut waiting = targets;
    while Clock::now() < limit && super::listener::startup_deadline(home) == Some(startup) {
        let dir = home.to_owned();
        let (targets, contacts) = tokio::task::spawn_blocking(move || {
            let times = Registry::open(&dir, false)?.contacts(&waiting)?;
            Ok::<_, Error>((waiting, times))
        })
        .await
        .map_err(|_| Error::Storage)??;
        let at = now()?;
        let tick = Clock::now();
        let mut until = tick;
        waiting = targets
            .into_iter()
            .zip(contacts)
            .filter_map(|(target, seen)| {
                let delay = grace(
                    at.saturating_sub(seen),
                    startup.saturating_duration_since(tick),
                );
                until = until.max(tick + delay);
                (!delay.is_zero()).then_some(target)
            })
            .collect();
        if waiting.is_empty() {
            break;
        }
        if !announced {
            let left = until
                .min(limit)
                .saturating_duration_since(tick)
                .as_secs_f64()
                .ceil() as u64;
            let mut names = waiting
                .iter()
                .take(3)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if waiting.len() > 3 {
                names.push_str(&format!(" +{}", waiting.len() - 3));
            }
            crate::ui::dialog::note(format_args!(
                "{}",
                crate::interactive::message!(
                    "Waiting up to {left} s for Operator contact on {names}. The request will continue automatically.",
                    "Узлы · {names} · ждём подключения Оператора до {left} с. Запрос продолжится автоматически."
                )
            ));
            announced = true;
        }
        tokio::time::sleep_until(until.min(limit).min(tick + Duration::from_secs(1))).await;
    }
    Ok(())
}

pub(super) fn verify(
    hub: &Controller,
    name: &str,
    expected: &Member,
    scope: Option<(&str, &str)>,
) -> Result<u64> {
    let s = hub.node_status(name).ok_or(Error::Changed)?;
    if s.binding != expected.binding
        || !hub
            .details(name)
            .is_some_and(|live| super::fleet::same_access(live, &expected.details))
        || scope.is_some_and(|(project, trust)| {
            hub.authorization(name, project, trust) != Some(expected.grant.as_str())
        })
    {
        return Err(Error::Changed);
    }
    s.last_seen.ok_or(Error::Changed)
}

// Operators poll between jobs. A long-running action can outlive the
// freshness window, so an outstanding delivery is not a network diagnosis.
fn missed_contact(hub: &Controller, name: &str, at: u64, seen: u64) -> Option<Value> {
    let age = at.saturating_sub(seen);
    if recent(at, seen) {
        return None;
    }
    let issued = hub
        .overview(name)
        .and_then(|s| s.active)
        .is_some_and(|job| at < job.deadline);
    Some(json!({"name":name, "result":if issued {"busy"} else {"offline"}, "contact_age_s":age}))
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
    let limit = page_size(kind);
    for &(name, node) in selection.iter().skip(args.offset).take(limit) {
        let mut row = db.change(name, |hub| {
            let seen = verify(hub, name, node, scope)?;
            let at = now()?;
            if !node.details.inventory.allows(kind) {
                return Ok(json!({"name":name,"result":"unsupported"}));
            }
            if let Some(issue) = missed_contact(hub, name, at, seen) {
                return Ok(issue);
            }
            match hub.observe(name, kind, at, receipt, scope.map(|_| node.grant.as_str())) {
                Ok(()) => Ok(json!({"name":name,"result":"pending"})),
                Err(Error::Job) => Ok(json!({"name":name,"result":"busy"})),
                Err(e) => Err(e),
            }
        })?;
        if row["result"] == "pending" {
            pending.push((rows.len(), name, node));
        }
        if row["result"] == "unsupported" {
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
    checked_page(reply, &selection, args.offset)
}

// The selector is ordered and unique. Check the exact slice rather than just
// the count: a repeated page must not stand in for the missing nodes.
fn checked_page(mut reply: Value, selected: &[(&String, &Member)], start: usize) -> Result<Value> {
    let rows = reply["nodes"].as_array().ok_or(Error::Protocol)?;
    let end = start.checked_add(rows.len()).ok_or(Error::Protocol)?;
    let expected = selected.get(start..end).ok_or(Error::Job)?;
    if rows.is_empty() {
        return Err(Error::Job);
    }
    if rows.iter().zip(expected).any(|(row, (name, _))| {
        row["name"].as_str() != Some(name.as_str()) || row["result"].is_null()
    }) || reply["total"] != selected.len()
        || reply["next_offset"] != json!((end < selected.len()).then_some(end))
    {
        return Err(Error::Protocol);
    }
    if rows.len() < selected.len() {
        reply["offset"] = json!(start);
        reply["coverage"] = json!(
            "Partial page. Count distinct nodes across all offsets. For command output use report with the same batch and selector, never reissue the command. Repeat only read-only checks with next_offset."
        );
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
            "A job was busy at dispatch. Check entries marked not_queued separately. Use report. No user approval is pending. Do not enqueue again."
        );
    } else if rows.iter().any(|r| r["result"] == "offline") {
        reply["note"] = json!(
            "No recent Operator poll. Nothing was queued for offline nodes. contact_age_s is the age in seconds at dispatch. Host status is unknown. Do not retry automatically or infer missing services."
        );
    }
    reply
}

#[cfg(test)]
pub(super) fn command(
    db: &Registry,
    args: &Args,
    nodes: &Members,
    scope: Option<(&str, &str)>,
    owner: &str,
    effect_key: &str,
) -> Result<Value> {
    await_command(
        db,
        args,
        nodes,
        scope,
        owner,
        effect_key,
        CommandWait::default(),
    )
}

use za_operator::CommandSkip as Skip;

/// Dispatch once, then observe the same batch. A report never schedules a job.
pub(super) fn await_command(
    db: &Registry,
    args: &Args,
    nodes: &Members,
    scope: Option<(&str, &str)>,
    owner: &str,
    effect_key: &str,
    wait: CommandWait,
) -> Result<Value> {
    let selected = args.selected(nodes)?;
    let mut skipped = std::collections::BTreeMap::new();
    let access = scope
        .map(|(project, trust)| digest(project, trust, nodes))
        .transpose()?;
    let batch = if let Some(batch) = args.batch {
        if let Some((project, trust)) = scope {
            let hub = db.project(project)?;
            let current = checked_members(
                &hub,
                project,
                trust,
                access.as_deref().ok_or(Error::Changed)?,
                Some(nodes),
            )?;
            // Keep the existing group report (including schedules and counts)
            // for every batch except single-use console jobs.
            let matches = |id, kind| id == Some(batch) && matches!(kind, Kind::Command(_));
            for &(name, m) in &selected {
                if let Some(reason) = hub.command_skip(name, batch, owner, &m.grant) {
                    skipped.insert(name.clone(), reason);
                }
            }
            if skipped.is_empty()
                && !selected.iter().any(|(name, _)| {
                    hub.overview(name).is_some_and(|state| {
                        state.schedules.iter().any(|s| matches(s.batch, s.kind))
                            || state.active.is_some_and(|j| matches(j.batch, j.kind))
                            || state
                                .history
                                .iter()
                                .any(|r| matches(r.job.batch, r.job.kind))
                    })
                })
            {
                return args.report(&hub, &current);
            }
        }
        batch
    } else {
        let cmd = args.console(nodes).ok_or(Error::Job)?;
        let batch = command_batch(effect_key);
        let mut blocker = None;
        let mut enqueue = |hub: &mut Controller| {
            if wait.interrupted() {
                return Err(Error::Job);
            }
            let mut changed = Vec::new();
            let at = now()?;
            for &(name, m) in &selected {
                let seen = verify(hub, name, m, scope)?;
                if let Some(issue) = missed_contact(hub, name, at, seen) {
                    if args.independent {
                        let reason = if issue["result"] == "busy" {
                            Skip::Busy
                        } else {
                            Skip::Offline(at.saturating_sub(seen))
                        };
                        skipped.insert(name.clone(), reason);
                        continue;
                    }
                    blocker = Some(issue);
                    return Err(Error::Offline);
                }
                let mut local = cmd.clone();
                local.platform = m.details.inventory.platform;
                let outcome = hub.console(
                    name,
                    local,
                    at,
                    batch,
                    scope.map(|_| m.grant.as_str()),
                    owner,
                );
                if args.independent && matches!(outcome, Err(Error::Busy)) {
                    skipped.insert(name.clone(), Skip::Busy);
                    continue;
                }
                outcome?;
                changed.push(name.clone());
            }
            for (name, reason) in &skipped {
                hub.skip_command(name, batch, owner, &nodes[name].grant, *reason)?;
                changed.push(name.clone());
            }
            Ok(((), changed))
        };
        if scope.is_none() && (selected.len() != 1 || args.independent) {
            return Err(Error::Job);
        }
        let result = db.dispatch(scope.map(|s| s.0), &args.node, Some(effect_key), |hub| {
            if let Some((project, trust)) = scope {
                checked_members(
                    hub,
                    project,
                    trust,
                    access.as_deref().ok_or(Error::Changed)?,
                    Some(nodes),
                )?;
            }
            enqueue(hub)
        });
        // The entire transaction rolled back. Identify the first blocking
        // node without implying success on the rest or inventing a receipt.
        if let (Err(Error::Offline), Some(issue)) = (&result, blocker) {
            return Ok(json!({"nodes":[issue], "total":selected.len(), "queued":0,
                "note":"First blocker only. No command was queued on ANY selected node. The last Operator contact age is in seconds. A busy node has an outstanding job. Check report. Host status is unknown. Do not retry automatically."}));
        }
        result?;
        batch
    };
    let start = Instant::now();
    let total = selected.len();
    let mut rows = Vec::new();
    let mut size = 0;
    for &(name, node) in selected.iter().skip(args.offset).take(80) {
        let mut row = json!({"name":name});
        loop {
            let hub = db.node(name)?;
            verify(&hub, name, node, scope)?;
            if let Some(reason) = skipped.get(name) {
                row["not_queued"] = json!(true);
                match reason {
                    Skip::Busy => row["result"] = json!("busy"),
                    Skip::Offline(age) => {
                        row["result"] = json!("offline");
                        row["contact_age_s"] = json!(age);
                    }
                }
                break;
            }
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
            let active = overview.active.filter(|j| j.batch == Some(batch));
            if !overview.schedules.iter().any(|s| s.batch == Some(batch)) && active.is_none() {
                row["result"] = json!("unknown");
                break;
            }
            let elapsed = start.elapsed();
            let unrelated_report = args.batch.is_some() && !hub.pending_command(name, batch, owner);
            if !wait.keep_waiting(elapsed, unrelated_report, active.map(|j| j.deadline))? {
                row["result"] = json!("pending");
                break;
            }
            drop(hub);
            std::thread::sleep(if elapsed < Duration::from_secs(5) {
                Duration::from_millis(350)
            } else {
                Duration::from_secs(1)
            });
        }
        size += row.to_string().len() + 1;
        if size > 12288 && !rows.is_empty() {
            break;
        }
        rows.push(row);
    }
    let offset = args.offset.saturating_add(rows.len());
    let mut reply = json!({"batch":batch,"nodes":rows,"total":total,"next_offset":(offset<total).then_some(offset)});
    if !skipped.is_empty() {
        reply["skipped"] = json!(skipped.len());
        if args.batch.is_none() {
            reply["queued"] = json!(total - skipped.len());
        }
        reply["independent"] = json!(
            "Entries marked not_queued received no job. List them separately. Verify all remaining pages with report. Never repeat the entire batch."
        );
    }
    checked_page(reply, &selected, args.offset)
}

#[test]
fn receipt_wait_honors_the_worker_lease_and_foreground_lifetime() {
    let owner = std::sync::Arc::new(());
    let mut wait = CommandWait {
        deadline: None,
        foreground: Some(std::sync::Arc::downgrade(&owner)),
    };
    let late = Duration::from_secs(120);
    let active = Some(now().unwrap() + 900);
    assert!(wait.keep_waiting(late, false, active).unwrap());
    assert!(!wait.keep_waiting(late, true, active).unwrap());
    assert!(!wait.keep_waiting(late, false, None).unwrap());
    assert!(
        !wait
            .keep_waiting(late, false, Some(now().unwrap()))
            .unwrap()
    );
    assert!(!wait.keep_waiting(PICKUP + LEASE, false, active).unwrap());
    wait.deadline = Some(Instant::now());
    assert!(!wait.keep_waiting(late, false, active).unwrap());
    wait.deadline = None;
    drop(owner);
    assert!(!wait.keep_waiting(late, false, active).unwrap());
}

#[test]
fn coverage_requires_the_exact_unique_slice() {
    let members: Members = (0..20)
        .map(|i| (format!("lab{i:02}"), Member::default()))
        .collect();
    let selected: Vec<_> = members.iter().collect();
    let rows: Vec<_> = members
        .keys()
        .map(|name| json!({"name":name,"result":"pending"}))
        .collect();
    let mut page = json!({"total":20, "nodes":rows, "next_offset":null});
    assert!(checked_page(page.clone(), &selected, 0).is_ok());
    page["nodes"][18] = rows[0].clone();
    page["nodes"][19] = rows[1].clone();
    assert_eq!(
        checked_page(page.clone(), &selected, 0),
        Err(Error::Protocol)
    );
    page["nodes"] = json!(&rows[..10]);
    assert_eq!(
        checked_page(page.clone(), &selected, 10),
        Err(Error::Protocol)
    );
    page["next_offset"] = json!(10);
    assert_eq!(checked_page(page, &selected, 0).unwrap()["offset"], 0);
}
