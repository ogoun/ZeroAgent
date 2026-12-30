//! Reconcile an update receipt with the OS when the enrolled worker is idle.
//! Version 1 already transports one-shot commands. No new wire fields, model
//! input, credential, project grant or user-command output is involved.
use super::{Job, Kind, Queue, Report, ResultRow};
use crate::{Console, ConsoleMode, Error, Inventory, Platform, Result};
use serde::{Deserialize, Serialize};

// Use the same sources as security.py and security.ps1. Missing Python, an
// inaccessible directory and COM errors are not evidence of a cleared flag.
const DEBIAN: &str = r#"/usr/bin/python3 -I -S -B -c 'import os
os.stat("/run")
try: os.stat("/run/reboot-required")
except FileNotFoundError: print(0)
else: print(1)'"#;
const WINDOWS: &str = r#"$r=(New-Object -ComObject Microsoft.Update.SystemInfo).RebootRequired
if ($r -isnot [bool]) { throw 'unknown' }
[Console]::WriteLine([int]$r)"#;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Unknown,
    Required,
    Clear,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Check {
    update: u64,
    job: u64,
    sent: u64,
    result: Option<State>,
}

#[derive(Clone, Copy, Serialize)]
pub struct Notice {
    id: u64,
    at: u64,
    status: State,
    dismissed: bool,
}

impl Notice {
    pub(super) fn visible(self) -> bool {
        !self.dismissed && self.status != State::Clear
    }
}

impl Queue {
    pub(super) fn reboot_notice(&self) -> Option<Notice> {
        let row = self
            .history
            .iter()
            .rev()
            .find(|r| matches!(r.report, Report::Updated { .. }))?;
        if !matches!(row.report, Report::Updated { reboot: true, .. }) {
            return None;
        }
        let id = row.job.id;
        let status = self
            .reboot_check
            .as_ref()
            .filter(|c| c.update == id)
            .and_then(|c| c.result)
            .unwrap_or(State::Pending);
        Some(Notice {
            id,
            at: row.at,
            status,
            dismissed: self.dismissed_reboot == Some(id),
        })
    }

    pub(crate) fn dismiss_reboot(&mut self, update: u64) -> Result<()> {
        if !self
            .reboot_notice()
            .is_some_and(|r| r.id == update && r.visible())
        {
            return Err(Error::Changed);
        }
        self.dismissed_reboot = Some(update);
        Ok(())
    }

    pub(crate) fn check_reboot(
        &mut self,
        inv: &Inventory,
        now: u64,
        reconnected: bool,
    ) -> Result<Option<(Job, Console)>> {
        if inv.console != Some(ConsoleMode::Confirm) || self.active.is_some() {
            return Ok(None);
        }
        let Some(notice) = self.reboot_notice().filter(|r| r.visible()) else {
            return Ok(None);
        };
        if let Some(check) = self.reboot_check.as_ref().filter(|c| c.update == notice.id) {
            // A restart can be scheduled a few seconds after the command exits.
            let after_command = |r: &ResultRow| {
                matches!(r.job.kind, Kind::Command(_) | Kind::Recipe(_))
                    && now.saturating_sub(r.at) >= 10
            };
            // A successful restart command or a new connection is only a reason
            // to check again. Neither certifies a reboot. Catch external reboots
            // even if the whole outage was shorter than the polling interval.
            let elapsed = now.saturating_sub(check.sent);
            if now >= check.sent
                && elapsed < 300
                && !reconnected
                && !self
                    .history
                    .iter()
                    .rev()
                    .take_while(|r| r.job.id > check.job)
                    .any(after_command)
            {
                return Ok(None);
            }
        }
        let text = match inv.platform {
            Platform::Debian | Platform::Ubuntu => DEBIAN,
            Platform::Windows => WINDOWS,
            _ => return Ok(None),
        };
        let cmd = Console {
            stage: None,
            maintenance: None,
            platform: inv.platform,
            text: text.into(),
        };
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Job)?;
        let job = Job {
            issued_at: None,
            id: self.sequence,
            kind: Kind::Command(cmd.id()),
            deadline: now.saturating_add(60),
            batch: None,
        };
        self.reboot_check = Some(Check {
            update: notice.id,
            job: job.id,
            sent: now,
            result: None,
        });
        Ok(Some((job, cmd)))
    }

    // A worker durably saves a receipt and retries delivery until acknowledged.
    // Keep this separate from user history, active jobs and their output slot.
    pub(super) fn finish_reboot(&mut self, id: u64, report: &Report, now: u64) -> bool {
        let Some(check) = self.reboot_check.as_mut().filter(|c| c.job == id) else {
            return false;
        };
        if check.result.is_none() {
            let status = match report {
                Report::Command(out)
                    if out.code == 0
                        && !out.truncated
                        && out.stderr.is_empty()
                        && (check.sent..check.sent.saturating_add(60)).contains(&now) =>
                {
                    match out.stdout.trim() {
                        "0" => State::Clear,
                        "1" => State::Required,
                        _ => State::Unknown,
                    }
                }
                _ => State::Unknown,
            };
            check.result = Some(status);
        }
        true
    }
}
