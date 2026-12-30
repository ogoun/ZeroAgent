//! Controller-only follow-up on an unsupported cached package check. Old
//! workers already accept this fixed observation via the v1 console. It never
//! occupies the user's command/reply slot or exposes raw output in history.
use super::{Job, Kind, Queue, Report, Result};
use crate::{Console, ConsoleMode, Error, Inventory};
use serde::{Deserialize, Serialize};

const SCRIPT: &str = include_str!("apt.py");
const TTL: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AptFacts {
    pub os_id: bool,
    pub codename: bool,
    pub python3_apt: bool,
    pub cached_upgradable: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AptDiagnosis {
    Pending,
    Unavailable,
    Unknown,
    Checked(AptFacts),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Check {
    parent: u64,
    grant: String,
    sent: Option<(u64, u64)>,
}

impl Queue {
    pub(super) fn start_apt(&mut self, job: Job, grant: String) {
        self.stop_apt();
        self.apt_check = Some(Check {
            parent: job.id,
            grant,
            sent: None,
        });
    }

    fn stop_apt(&mut self) {
        if let Some(check) = self.apt_check.take()
            && let Some(row) = self.history.iter_mut().find(|r| r.job.id == check.parent)
            && row.apt == Some(AptDiagnosis::Pending)
        {
            row.apt = Some(AptDiagnosis::Unknown);
        }
    }

    pub(super) fn revoke_apt(&mut self, grant: &str) {
        if self
            .apt_check
            .as_ref()
            .is_some_and(|c| c.sent.is_none() && c.grant == grant)
        {
            self.stop_apt();
        }
    }

    pub(super) fn apt_result(&mut self, job: Job, report: &Report) -> Option<AptDiagnosis> {
        if self.apt_check.as_ref()?.parent != job.id {
            return None;
        }
        if *report == Report::Unsupported {
            Some(AptDiagnosis::Pending)
        } else {
            self.apt_check = None;
            None
        }
    }

    pub(crate) fn check_apt(
        &mut self,
        inv: &Inventory,
        now: u64,
    ) -> Result<Option<(Job, Console)>> {
        let Some(check) = &mut self.apt_check else {
            return Ok(None);
        };
        let Some(row) = self.history.iter_mut().find(|r| {
            r.job.id == check.parent
                && r.job.kind == Kind::PackageCheck
                && r.report == Report::Unsupported
                && r.apt == Some(AptDiagnosis::Pending)
        }) else {
            return Ok(None);
        };
        if let Some((_, sent)) = check.sent {
            if now.saturating_sub(sent) >= TTL {
                row.apt = Some(AptDiagnosis::Unknown);
            }
            return Ok(None);
        }
        if now.saturating_sub(row.at) >= TTL {
            row.apt = Some(AptDiagnosis::Unknown);
            return Ok(None);
        }
        if inv.console != Some(ConsoleMode::Confirm) || !inv.allows(Kind::PackageCheck) {
            row.apt = Some(AptDiagnosis::Unavailable);
            return Ok(None);
        }
        // No worker, model or project text is interpolated into this command.
        if SCRIPT.contains('\'') {
            return Err(Error::Job);
        }
        let cmd = Console {
            stage: None,
            maintenance: None,
            platform: inv.platform,
            text: format!("/usr/bin/python3 -I -B -c '{SCRIPT}'"),
        };
        if !cmd.permitted(inv) {
            return Err(Error::Job);
        }
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Job)?;
        let job = Job {
            issued_at: None,
            id: self.sequence,
            kind: Kind::Command(cmd.id()),
            deadline: now.saturating_add(TTL),
            batch: None,
        };
        check.sent = Some((job.id, now));
        Ok(Some((job, cmd)))
    }

    pub(super) fn finish_apt(&mut self, id: u64, report: &Report, now: u64) -> bool {
        let Some(check) = &self.apt_check else {
            return false;
        };
        let Some((_, sent)) = check.sent.filter(|(job, _)| *job == id) else {
            return false;
        };
        if let Some(row) = self.history.iter_mut().find(|r| r.job.id == check.parent)
            && row.apt == Some(AptDiagnosis::Pending)
        {
            let facts = match report {
                Report::Command(out)
                    if out.code == 0
                        && !out.truncated
                        && out.stderr.is_empty()
                        && out.stdout.len() <= 256
                        && (sent..sent.saturating_add(TTL)).contains(&now) =>
                {
                    serde_json::from_str::<AptFacts>(&out.stdout).ok()
                }
                _ => None,
            };
            row.apt = Some(facts.map_or(AptDiagnosis::Unknown, AptDiagnosis::Checked));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConsoleResult, Frequency, Platform};

    fn info() -> Inventory {
        Inventory {
            platform: Platform::Debian,
            packages: true,
            console: Some(ConsoleMode::Confirm),
            ..Default::default()
        }
    }

    fn check(report: Report) -> Queue {
        let mut q = Queue::default();
        q.batch(Kind::PackageCheck, Frequency::Once, 1, 44, "grant")
            .unwrap();
        let job = q.poll(2).unwrap().unwrap();
        q.finish(job.id, report, 3).unwrap();
        q
    }

    fn output(text: &str) -> Report {
        Report::Command(ConsoleResult {
            code: 0,
            stdout: text.to_owned(),
            stderr: String::new(),
            truncated: false,
        })
    }

    #[test]
    fn only_a_current_authorized_unsupported_check_triggers_a_probe() {
        for report in [
            Report::Packages { available: 0 },
            Report::Denied,
            Report::Expired,
            Report::Failed,
        ] {
            let mut q = check(report);
            assert!(q.check_apt(&info(), 4).unwrap().is_none());
        }
        let mut q = check(Report::Unsupported);
        q.revoke_grant("grant");
        assert!(q.check_apt(&info(), 4).unwrap().is_none());
        assert_eq!(q.history[0].apt, Some(AptDiagnosis::Unknown));
        for console in [None, Some(ConsoleMode::Read)] {
            let mut q = check(Report::Unsupported);
            assert!(
                q.check_apt(&Inventory { console, ..info() }, 4)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(q.history[0].apt, Some(AptDiagnosis::Unavailable));
        }
        let mut q = check(Report::Unsupported);
        assert!(q.check_apt(&info(), 63).unwrap().is_none());
        assert_eq!(q.history[0].apt, Some(AptDiagnosis::Unknown));
    }

    #[test]
    fn fixed_diagnosis_is_durable_and_isolated_from_command_output() {
        let mut q = check(Report::Unsupported);
        let Report::Command(old) = output("local-only") else {
            unreachable!()
        };
        q.reply = Some((23, "owner".into(), old));
        let (job, cmd) = q.check_apt(&info(), 4).unwrap().unwrap();
        assert_eq!(job.kind, Kind::Command(cmd.id()));
        assert!(cmd.text.starts_with("/usr/bin/python3 -I -B -c '"));
        assert!(cmd.text.contains("--upgradable") && !cmd.text.contains("apt-get"));
        assert!(q.check_apt(&info(), 5).unwrap().is_none());
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        let facts = AptFacts {
            os_id: true,
            codename: true,
            python3_apt: false,
            cached_upgradable: Some(0),
        };
        q.finish(job.id, output(&serde_json::to_string(&facts).unwrap()), 6)
            .unwrap();
        q.finish(job.id, output("bad duplicate"), 7).unwrap();
        assert_eq!(q.history.len(), 1);
        assert_eq!(q.history[0].apt, Some(AptDiagnosis::Checked(facts)));
        assert_eq!(q.reply(23, "owner").unwrap().stdout, "local-only");
        assert!(
            !serde_json::to_string(&q.overview())
                .unwrap()
                .contains("local-only")
        );
        assert!(q.check_apt(&info(), 8).unwrap().is_none());
    }

    #[test]
    fn missing_invalid_extra_or_late_data_never_imply_zero() {
        for (result, at) in [
            (Report::Interrupted, 6),
            (output("garbage"), 6),
            (
                output(r#"{"os_id":true,"python3_apt":true,"codename":false,"extra":"private"}"#),
                6,
            ),
            (
                output(
                    r#"{"os_id":true,"python3_apt":true,"codename":false,"cached_upgradable":0}"#,
                ),
                64,
            ),
        ] {
            let mut q = check(Report::Unsupported);
            let (job, _) = q.check_apt(&info(), 4).unwrap().unwrap();
            q.finish(job.id, result, at).unwrap();
            assert_eq!(q.history[0].apt, Some(AptDiagnosis::Unknown));
            assert!(
                !serde_json::to_string(&q.overview())
                    .unwrap()
                    .contains("private")
            );
        }
    }
}
