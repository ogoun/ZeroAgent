//! Controller clock drives the schedule. The node records a receipt before any
//! side effect. Losing a reply may leave a result unknown, never rerun a change.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
const DAY: u64 = 86400;
const MAX_PORTS: usize = 256;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Listeners,
    SecurityUpdates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Once,
    Daily,
    Weekly,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: u64,
    pub kind: Kind,
    pub deadline: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Report {
    Ports {
        tcp: Vec<u16>,
    },
    Updated {
        installed: u16,
        reboot: bool,
        remaining: u16,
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
            Self::Updated { .. } => kind == Kind::SecurityUpdates,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRow {
    pub job: Job,
    pub at: u64,
    pub report: Report,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Queue {
    sequence: u64,
    schedules: Vec<Schedule>,
    active: Option<Job>,
    history: Vec<ResultRow>,
    baseline: Option<Vec<u16>>,
}

#[derive(Serialize)]
pub struct Overview<'a> {
    schedules: &'a [Schedule],
    active: Option<Job>,
    history: &'a [ResultRow],
    baseline: Option<&'a [u16]>,
    added: Vec<u16>,
    removed: Vec<u16>,
}

impl Overview<'_> {
    /// Only the last result of each task matters. A failed check is not
    /// evidence of an empty TCP list or of a successful update.
    pub fn warnings(&self) -> Vec<&'static str> {
        let last = |kind| {
            self.history
                .iter()
                .rev()
                .find(|r| r.job.kind == kind)
                .map(|r| &r.report)
        };
        let mut out = vec![];
        if let Some(report) = last(Kind::Listeners) {
            if !matches!(report, Report::Ports { .. }) {
                out.push("listeners_failed");
            } else if self.baseline.is_none() {
                out.push("baseline");
            }
            if !self.added.is_empty() || !self.removed.is_empty() {
                out.push("ports_changed");
            }
        }
        if let Some(report) = last(Kind::SecurityUpdates) {
            if let Report::Updated {
                reboot, remaining, ..
            } = report
            {
                if *reboot {
                    out.push("reboot");
                }
                if *remaining > 0 {
                    out.push("remaining");
                }
            } else {
                out.push("updates_failed");
            }
        }
        out
    }
}

impl Queue {
    pub fn overview(&self) -> Overview<'_> {
        let mut added = vec![];
        let mut removed = vec![];
        if let (Some(base), Some(ports)) = (&self.baseline, self.latest_ports()) {
            added.extend(ports.iter().filter(|p| !base.contains(p)).copied());
            removed.extend(base.iter().filter(|p| !ports.contains(p)).copied());
        }
        Overview {
            schedules: &self.schedules,
            active: self.active,
            history: &self.history,
            baseline: self.baseline.as_deref(),
            added,
            removed,
        }
    }

    fn latest_ports(&self) -> Option<&Vec<u16>> {
        self.history.iter().rev().find_map(|r| {
            if let Report::Ports { tcp } = &r.report {
                Some(tcp)
            } else {
                None
            }
        })
    }

    pub fn baseline(&mut self, id: u64) -> Result<()> {
        let row = self
            .history
            .iter()
            .rev()
            .find(|r| r.job.kind == Kind::Listeners)
            .ok_or(Error::Job)?;
        let Report::Ports { tcp } = &row.report else {
            return Err(Error::Job);
        };
        if row.job.id != id {
            return Err(Error::Job);
        }
        self.baseline = Some(tcp.clone());
        Ok(())
    }

    pub fn schedule(&mut self, kind: Kind, frequency: Frequency, now: u64) -> Result<()> {
        if self.schedules.iter().any(|s| s.kind == kind)
            || self.active.is_some_and(|j| j.kind == kind)
        {
            return Err(Error::Job);
        }
        self.schedules.push(Schedule {
            kind,
            frequency,
            due: now,
        });
        Ok(())
    }

    pub fn cancel(&mut self, kind: Kind) -> Result<()> {
        let before = self.schedules.len();
        self.schedules.retain(|s| s.kind != kind);
        if self.schedules.len() == before {
            return Err(Error::Job);
        }
        Ok(())
    }

    pub fn poll(&mut self, now: u64) -> Result<Option<Job>> {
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
            id: self.sequence,
            kind: next.kind,
            deadline: now.saturating_add(3600),
        };
        if let Some(step) = next.frequency.interval() {
            let due = now.saturating_add(step - (now - next.due) % step);
            self.schedules.push(Schedule { due, ..next });
        } else if now - next.due >= DAY {
            self.active = Some(job);
            self.finish(job.id, Report::Expired, now)?;
            return Ok(None);
        }
        self.active = Some(job);
        Ok(Some(job))
    }

    pub fn finish(&mut self, id: u64, report: Report, now: u64) -> Result<()> {
        if self
            .history
            .iter()
            .any(|r| r.job.id == id && (r.report == report || r.report == Report::Expired))
        {
            return Ok(());
        }
        let job = self.active.filter(|j| j.id == id).ok_or(Error::Job)?;
        if !report.valid(job.kind) {
            return Err(Error::Protocol);
        }
        self.active = None;
        self.history.push(ResultRow {
            job,
            at: now,
            report,
        });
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
