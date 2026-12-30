//! Controller clock drives the schedule. The node records a receipt before any
//! side effect. Losing a reply may leave a result unknown, never rerun a change.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
mod apt;
pub use apt::{AptDiagnosis, AptFacts};
mod reboot;
const DAY: u64 = 86400;
const MAX_PORTS: usize = 256;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Listeners,
    Service(crate::ServiceName),
    ServicePaths(crate::ServiceName),
    Command(crate::RecipeId),
    PackageCheck,
    PackageUpdates,
    SecurityUpdates,
    Recipe(crate::RecipeId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Once,
    Daily,
    Weekly,
}

impl Kind {
    fn service_query(self) -> bool {
        matches!(self, Self::Service(_) | Self::ServicePaths(_))
    }
    pub(crate) fn probe(self) -> bool {
        self.service_query() || self == Self::PackageCheck
    }
}

impl Frequency {
    fn interval(self) -> Option<u64> {
        match self {
            Self::Once => None,
            Self::Daily => Some(DAY),
            Self::Weekly => Some(7 * DAY),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub kind: Kind,
    pub frequency: Frequency,
    pub due: u64,
    // Set on the first dispatch of this recurring schedule. Earlier one-off
    // jobs, cancelled schedules and legacy history cannot seed a comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: u64,
    pub kind: Kind,
    pub deadline: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) issued_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Running,
    Stopped,
    Paused,
    Missing,
    Failed,
    Transitioning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Report {
    Service(ServiceState),
    ServicePaths(crate::ServicePaths),
    Command(crate::ConsoleResult),
    Packages {
        available: u32,
    },
    Ports {
        tcp: Vec<u16>,
    },
    Updated {
        installed: u16,
        reboot: bool,
        remaining: u16,
    },
    Exit {
        code: i32,
    },
    Denied,
    Failed,
    Unsupported,
    Interrupted,
    Expired,
}

impl Report {
    fn valid(&self, kind: Kind) -> bool {
        match self {
            Self::Ports { tcp } => {
                kind == Kind::Listeners
                    && tcp.len() <= MAX_PORTS
                    && !tcp.contains(&0)
                    && tcp.windows(2).all(|p| p[0] < p[1])
            }
            Self::Updated { .. } => matches!(kind, Kind::SecurityUpdates | Kind::PackageUpdates),
            Self::Service(_) => matches!(kind, Kind::Service(_)),
            Self::ServicePaths(paths) => matches!(kind, Kind::ServicePaths(id) if paths.valid(id)),
            Self::Command(output) => matches!(kind, Kind::Command(_)) && output.fits(),
            Self::Packages { .. } => kind == Kind::PackageCheck,
            Self::Exit { .. } => matches!(kind, Kind::Recipe(_)),
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRow {
    pub job: Job,
    pub at: u64,
    pub report: Report,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apt: Option<AptDiagnosis>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Queue {
    sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    apt_check: Option<apt::Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reboot_check: Option<reboot::Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dismissed_reboot: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    recovery_unverified: bool,
    // Controller only. A scheduled batch must still belong to its original grant.
    #[serde(default)]
    grants: std::collections::BTreeMap<u64, String>,
    // Keep the command and its output out of the administrative overview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<(u64, String, crate::Console)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<(u64, String, crate::ConsoleResult)>,
    // At most one private payload, bound to the latest owner-only reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download: Option<(u64, crate::Stage)>,
    schedules: Vec<Schedule>,
    active: Option<Job>,
    history: Vec<ResultRow>,
}

#[derive(Serialize)]
pub struct Overview<'a> {
    #[serde(skip)]
    pub reboot: Option<reboot::Notice>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recovery_unverified: bool,
    pub schedules: &'a [Schedule],
    pub active: Option<Job>,
    pub history: &'a [ResultRow],
    added: Vec<u16>,
    removed: Vec<u16>,
}

impl Schedule {
    fn runs(self, history: &[ResultRow]) -> impl Iterator<Item = &ResultRow> {
        history.iter().rev().filter(move |r| {
            r.job.kind == self.kind && self.first_run.is_some_and(|id| r.job.id >= id)
        })
    }

    fn port_change(self, history: &[ResultRow]) -> Option<(Vec<u16>, Vec<u16>)> {
        let mut runs = self.runs(history);
        // A failed check is never an empty set of ports.
        let Report::Ports { tcp } = &runs.next()?.report else {
            return None;
        };
        let prev = runs.find_map(|r| match &r.report {
            Report::Ports { tcp } => Some(tcp),
            _ => None,
        })?;
        Some((
            tcp.iter().filter(|p| !prev.contains(p)).copied().collect(),
            prev.iter().filter(|p| !tcp.contains(p)).copied().collect(),
        ))
    }
}

impl Overview<'_> {
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = vec![];
        if self.recovery_unverified {
            out.push("recovery_unverified");
        }
        if !self.added.is_empty() || !self.removed.is_empty() {
            out.push("ports_changed");
        }
        // A one-shot failure belongs in the task result. Only recurring
        // failures need a persistent notification outside the conversation.
        if self.schedules.iter().any(|plan| {
            plan.runs(self.history)
                .next()
                .is_some_and(|r| match &r.report {
                    Report::Failed
                    | Report::Denied
                    | Report::Unsupported
                    | Report::Interrupted
                    | Report::Expired => true,
                    Report::Exit { code } => *code != 0,
                    _ => false,
                })
        }) {
            out.push("scheduled_failed");
        }
        if self.reboot.is_some_and(reboot::Notice::visible) {
            out.push("reboot");
        }
        if let Some(Report::Updated { remaining, .. }) = self
            .history
            .iter()
            .rev()
            .find(|r| matches!(r.job.kind, Kind::SecurityUpdates | Kind::PackageUpdates))
            .map(|r| &r.report)
            && *remaining > 0
        {
            out.push("remaining");
        }
        out
    }
}

impl Queue {
    pub fn console(
        &mut self,
        cmd: crate::Console,
        now: u64,
        batch: u64,
        grant: &str,
        owner: &str,
    ) -> Result<()> {
        if self
            .active
            .is_some_and(|j| matches!(j.kind, Kind::Command(_)))
            || self
                .schedules
                .iter()
                .any(|s| matches!(s.kind, Kind::Command(_)))
        {
            return Err(Error::Busy);
        }
        if owner.is_empty() || owner.len() > 64 || !cmd.valid() {
            return Err(Error::Job);
        }
        self.batch(Kind::Command(cmd.id()), Frequency::Once, now, batch, grant)?;
        self.command = Some((batch, owner.into(), cmd));
        Ok(())
    }

    pub fn payload(&self, id: crate::RecipeId) -> Option<&crate::Console> {
        let (batch, _, cmd) = self.command.as_ref()?;
        (self.active?.batch == Some(*batch) && cmd.id() == id).then_some(cmd)
    }

    pub(super) fn pending_restart(&self, owner: &str) -> bool {
        self.command
            .as_ref()
            .is_some_and(|(_, o, c)| o == owner && c.awaits_restart())
    }

    pub fn pending_command(&self, batch: u64, owner: &str) -> bool {
        self.command
            .as_ref()
            .is_some_and(|(b, o, _)| *b == batch && o == owner)
    }

    pub fn reply(&self, batch: u64, owner: &str) -> Option<&crate::ConsoleResult> {
        let (b, o, r) = self.reply.as_ref()?;
        (*b == batch && o == owner).then_some(r)
    }

    pub fn overview(&self) -> Overview<'_> {
        let (added, removed) = self
            .schedules
            .iter()
            .find(|s| s.kind == Kind::Listeners)
            .and_then(|s| s.port_change(&self.history))
            .unwrap_or_default();
        Overview {
            reboot: self.reboot_notice(),
            recovery_unverified: self.recovery_unverified,
            schedules: &self.schedules,
            active: self.active,
            history: &self.history,
            added,
            removed,
        }
    }

    pub fn owns_batch(&self, batch: u64, grant: &str) -> bool {
        self.grants.get(&batch).is_some_and(|v| v == grant)
    }

    pub fn cancel_batch(&mut self, batch: u64, grant: &str) -> bool {
        if !self.owns_batch(batch, grant) {
            return false;
        }
        self.grants.remove(&batch);
        self.schedules.retain(|s| s.batch != Some(batch));
        self.discard_cancelled();
        true
    }

    pub fn revoke_grant(&mut self, version: &str) {
        self.revoke_apt(version);
        self.schedules.retain(|s| {
            !s.batch
                .is_some_and(|id| self.grants.get(&id).is_some_and(|x| x == version))
        });
        self.grants.retain(|_, g| g != version);
        self.discard_cancelled();
    }

    fn discard_cancelled(&mut self) {
        if self.command.as_ref().is_some_and(|(batch, _, _)| {
            !self.schedules.iter().any(|s| s.batch == Some(*batch))
                && !self.active.is_some_and(|j| j.batch == Some(*batch))
        }) {
            self.command = None;
        }
    }

    pub fn batch(
        &mut self,
        kind: Kind,
        frequency: Frequency,
        now: u64,
        batch: u64,
        grant: &str,
    ) -> Result<()> {
        // Once issued, a one-shot job no longer owns a schedule grant.
        // Reject collisions with a live job or a retained receipt as well.
        if self.grants.contains_key(&batch)
            || self.active.is_some_and(|job| job.batch == Some(batch))
            || self.history.iter().any(|r| r.job.batch == Some(batch))
        {
            return Err(Error::Duplicate);
        }
        self.schedule(kind, frequency, now)?;
        self.schedules.last_mut().ok_or(Error::Job)?.batch = Some(batch);
        self.grants.insert(batch, grant.to_owned());
        Ok(())
    }

    pub fn schedule(&mut self, kind: Kind, frequency: Frequency, now: u64) -> Result<()> {
        if (kind.probe() || kind == Kind::PackageUpdates || matches!(kind, Kind::Command(_)))
            && frequency != Frequency::Once
        {
            return Err(Error::Job);
        }
        if kind.service_query() && self.schedules.iter().any(|s| s.kind.service_query()) {
            return Err(Error::Job);
        }
        if self.schedules.iter().any(|s| s.kind == kind)
            || self.active.is_some_and(|j| j.kind == kind)
        {
            return Err(Error::Job);
        }
        self.schedules.push(Schedule {
            kind,
            frequency,
            due: now,
            first_run: None,
            batch: None,
        });
        Ok(())
    }

    pub fn cancel(&mut self, kind: Kind) -> Result<()> {
        let before = self.schedules.len();
        self.schedules.retain(|s| {
            if s.kind == kind
                && let Some(id) = s.batch
            {
                self.grants.remove(&id);
            }
            s.kind != kind
        });
        if self.schedules.len() == before {
            return Err(Error::Job);
        }
        self.discard_cancelled();
        Ok(())
    }

    pub fn poll(&mut self, now: u64) -> Result<Option<Job>> {
        // A stopped controller may never consume the receipt. Discard its
        // bytes on the first check-in after the retrieval window.
        if self
            .download
            .as_ref()
            .is_some_and(|(expiry, _)| now >= *expiry)
        {
            self.download = None;
        }
        if let Some(active) = self.active {
            if now < active.deadline {
                return Ok(Some(active));
            }
            self.finish(active.id, Report::Expired, now)?;
        }
        let Some((index, _)) = self
            .schedules
            .iter()
            .enumerate()
            .filter(|(_, s)| s.due <= now)
            .min_by_key(|(_, s)| s.due)
        else {
            return Ok(None);
        };
        let next = self.schedules.remove(index);
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Job)?;
        let job = Job {
            issued_at: None,
            id: self.sequence,
            kind: next.kind,
            batch: next.batch,
            deadline: now.saturating_add(if next.kind.probe() { 60 } else { 3600 }),
        };
        if let Some(step) = next.frequency.interval() {
            let due = now.saturating_add(step - (now - next.due) % step);
            self.schedules.push(Schedule {
                due,
                first_run: next.first_run.or(Some(job.id)),
                ..next
            });
        } else if let Some(id) = next.batch
            && let Some(grant) = self.grants.remove(&id)
            && next.kind == Kind::PackageCheck
        {
            self.start_apt(job, grant);
        }
        if next.frequency == Frequency::Once
            && now - next.due
                >= if next.kind.probe()
                    || matches!(next.kind, Kind::Command(_))
                    || (next.kind == Kind::Listeners && next.batch.is_some())
                {
                    60
                } else {
                    DAY
                }
        {
            self.active = Some(job);
            self.finish(job.id, Report::Expired, now)?;
            return Ok(None);
        }
        self.active = Some(job);
        Ok(Some(job))
    }

    pub(super) fn finish_download(&mut self, id: u64, file: crate::Stage, now: u64) -> Result<()> {
        let job = self.active.filter(|j| j.id == id).ok_or(Error::Job)?;
        let Kind::Command(key) = job.kind else {
            return Err(Error::Job);
        };
        if !matches!(
            self.payload(key).and_then(|c| c.stage.as_ref()),
            Some(crate::Transfer::Download { .. })
        ) {
            return Err(Error::Protocol);
        }
        if now >= job.deadline {
            return self.finish(id, Report::Expired, now);
        }
        let receipt = crate::ConsoleResult {
            code: 0,
            truncated: false,
            stderr: String::new(),
            stdout: serde_json::json!({"received":file.bytes().len(),"sha256":file.sha256()})
                .to_string(),
        };
        self.finish(id, Report::Command(receipt), now)?;
        self.download = Some((now.saturating_add(300), file));
        Ok(())
    }

    pub(super) fn take_download(&mut self, batch: u64, owner: &str) -> Result<crate::Stage> {
        self.reply(batch, owner).ok_or(Error::Job)?;
        self.download.take().map(|(_, file)| file).ok_or(Error::Job)
    }

    pub fn finish(&mut self, id: u64, report: Report, now: u64) -> Result<()> {
        // A crash between receipt commit and ACK must not strand the worker
        // or replace the original outcome with its provisional interrupt.
        if report == Report::Interrupted
            && self.history.iter().any(|r| {
                r.job.id == id
                    && matches!(r.job.kind, Kind::Command(_))
                    && matches!(r.report, Report::Exit { .. })
            })
        {
            return Ok(());
        }
        if self.finish_reboot(id, &report, now) || self.finish_apt(id, &report, now) {
            return Ok(());
        }
        if self
            .history
            .iter()
            .any(|r| r.job.id == id && (r.report == report || r.report == Report::Expired ||
                matches!((&r.report,&report), (Report::Exit{code},Report::Command(out)) if matches!(r.job.kind,Kind::Command(_)) && *code==out.code)))
        {
            return Ok(());
        }
        let job = self.active.filter(|j| j.id == id).ok_or(Error::Job)?;
        if !report.valid(job.kind) {
            return Err(Error::Protocol);
        }
        let mut report = report;
        if let Kind::Command(key) = job.kind {
            // Keep an unknown recovery visible through subsequent reads, restarts
            // and history rotation. Only a verified plan can clear the alarm.
            if self.payload(key).is_some_and(|c| c.maintenance.is_some()) {
                match &report {
                    Report::Command(c) if matches!(c.code, 0 | 71) => {
                        self.recovery_unverified = false
                    }
                    Report::Command(c) if c.code == 70 => {}
                    Report::Denied | Report::Unsupported => {}
                    _ => self.recovery_unverified = true,
                }
            }
            if let Report::Command(output) = report {
                self.payload(key).ok_or(Error::Protocol)?;
                let (batch, owner, _) = self.command.take().ok_or(Error::Protocol)?;
                let code = output.code;
                self.download = None;
                self.reply = Some((batch, owner, output));
                report = Report::Exit { code };
            } else {
                self.command = None;
            }
        }
        self.active = None;
        let apt = self.apt_result(job, &report);
        self.history.push(ResultRow {
            job,
            at: now,
            report,
            apt,
        });
        // A service name is caller-selected. Keep a separate bounded history.
        if job.kind.service_query() {
            let mut rows = self
                .history
                .iter()
                .enumerate()
                .filter(|(_, r)| r.job.kind.service_query());
            if let Some((i, _)) = rows.next()
                && rows.count() >= 32
            {
                self.history.remove(i);
            }
        }
        // Rotating local recipes must not grow the record indefinitely.
        if matches!(job.kind, Kind::Recipe(_) | Kind::Command(_))
            && self
                .history
                .iter()
                .filter(|r| matches!(r.job.kind, Kind::Recipe(_) | Kind::Command(_)))
                .count()
                > 64
            && let Some(i) = self
                .history
                .iter()
                .position(|r| matches!(r.job.kind, Kind::Recipe(_) | Kind::Command(_)))
        {
            self.history.remove(i);
        }
        // A daily update must never displace the weekly listener report.
        if self
            .history
            .iter()
            .filter(|r| r.job.kind == job.kind)
            .count()
            > 5
            && let Some(index) = self.history.iter().position(|r| r.job.kind == job.kind)
        {
            self.history.remove(index);
        }
        Ok(())
    }
}

#[cfg(test)]
mod console_tests {
    use super::*;

    #[test]
    fn cancelling_or_revoking_discards_the_queued_command() {
        let mut q = Queue::default();
        let cmd = crate::Console {
            stage: None,
            maintenance: None,
            platform: crate::Platform::Linux,
            text: "echo sample".into(),
        };
        q.console(cmd.clone(), 50, 1, "scope", "run").unwrap();
        assert!(q.console(cmd.clone(), 51, 2, "scope", "run").is_err());
        assert!(!q.cancel_batch(1, "other"));
        assert!(q.cancel_batch(1, "scope"));
        assert!(q.command.is_none());
        q.console(cmd.clone(), 53, 3, "scope", "run").unwrap();
        q.revoke_grant("scope");
        assert!(q.command.is_none());
        assert!(q.poll(54).unwrap().is_none());
        q.console(cmd.clone(), 55, 4, "scope", "run").unwrap();
        assert!(q.poll(116).unwrap().is_none());
        assert!(q.command.is_none());
        assert_eq!(q.history.last().unwrap().report, Report::Expired);
    }

    #[test]
    fn a_replayed_receipt_never_reissues_the_command_or_shares_output() {
        let mut q = Queue::default();
        let cmd = crate::Console {
            stage: None,
            maintenance: None,
            platform: crate::Platform::Linux,
            text: "echo sample".into(),
        };
        q.console(cmd.clone(), 10, 1, "scope", "run").unwrap();
        assert!(q.pending_command(1, "run"));
        assert!(!q.pending_command(2, "run"));
        assert!(!q.pending_command(1, "other"));
        let job = q.poll(10).unwrap().unwrap();
        assert!(q.pending_command(1, "run"));
        assert_eq!(
            q.batch(Kind::Listeners, Frequency::Once, 11, 1, "scope"),
            Err(Error::Duplicate)
        );
        let output = crate::ConsoleResult {
            code: 7,
            stdout: "sample".into(),
            stderr: String::new(),
            truncated: false,
        };
        let report = Report::Command(output.clone());
        let body = q.command.take();
        assert!(q.finish(job.id, report.clone(), 11).is_err());
        q.command = body;
        q.finish(job.id, report.clone(), 12).unwrap();
        assert!(!q.pending_command(1, "run"));
        q.finish(job.id, report, 13).unwrap();
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert_eq!(q.console(cmd, 14, 1, "scope", "run"), Err(Error::Duplicate));
        assert!(q.poll(15).unwrap().is_none());
        assert_eq!(q.history.len(), 1);
        assert!(q.command.is_none());
        assert_eq!(q.reply(1, "run"), Some(&output));
        assert!(q.reply(1, "other").is_none());
        assert!(q.reply(2, "run").is_none());
        assert!(
            !serde_json::to_string(&q.overview())
                .unwrap()
                .contains("sample")
        );
    }
}
