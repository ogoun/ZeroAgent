use super::*;
use Frequency::*;
use Kind::*;

#[test]
fn service_paths_are_short_lived_read_only_and_tied_to_the_request() {
    let mut q = Queue::default();
    let name = crate::ServiceName::try_from("photos".to_string()).unwrap();
    let kind = ServicePaths(name);
    assert!(!crate::Inventory::default().allows(kind));
    assert!(q.schedule(kind, Daily, 0).is_err());
    q.schedule(kind, Once, 0).unwrap();
    let job = q.poll(0).unwrap().unwrap();
    assert_eq!(job.deadline, 60);
    assert!(
        q.finish(job.id, Report::Service(ServiceState::Missing), 1)
            .is_err()
    );
    let mut dirs = crate::ServicePaths::default();
    dirs.units.push(crate::UnitPaths {
        unit: name,
        directories: Default::default(),
    });
    let result = Report::ServicePaths(dirs);
    q.finish(job.id, result.clone(), 1).unwrap();
    assert_eq!(q.history[0].report, result);
}

#[test]
fn retry_and_clock_jump_do_not_duplicate_runs() {
    let mut q = Queue::default();
    q.schedule(Listeners, Weekly, 200).unwrap();
    assert_eq!(q.schedule(Listeners, Once, 200), Err(Error::Job));
    assert!(q.poll(199).unwrap().is_none());
    let t = 200 + 21 * DAY + 5;
    let first = q.poll(t).unwrap().unwrap();
    assert_eq!(q.poll(t + 1).unwrap(), Some(first));
    assert_eq!(q.schedules[0].due, 200 + 28 * DAY);
    assert_eq!(q.finish(first.id + 1, Report::Failed, t), Err(Error::Job));
    assert_eq!(
        q.finish(
            first.id,
            Report::Updated {
                installed: 1,
                reboot: true,
                remaining: 0
            },
            t
        ),
        Err(Error::Protocol)
    );
    q.finish(first.id, Report::Interrupted, t).unwrap();
    q.finish(first.id, Report::Interrupted, t + 1).unwrap();
    assert_eq!(q.history.len(), 1);
    assert!(q.poll(t + 100).unwrap().is_none());
    q.cancel(Listeners).unwrap();
    assert!(q.poll(t + 100 * DAY).unwrap().is_none());
}

fn finish_next(q: &mut Queue, at: u64, report: Report) {
    let job = q.poll(at).unwrap().unwrap();
    q.finish(job.id, report, at).unwrap();
}

fn ports(tcp: &[u16]) -> Report {
    Report::Ports { tcp: tcp.to_vec() }
}

#[test]
fn one_offs_are_history_only_even_with_legacy_state() {
    let mut q = Queue::default();
    q.schedule(Listeners, Once, 0).unwrap();
    let first = q.poll(0).unwrap().unwrap();
    for invalid in [vec![0], vec![443, 80], vec![80, 80], (1..=257).collect()] {
        assert_eq!(
            q.finish(first.id, Report::Ports { tcp: invalid }, 10),
            Err(Error::Protocol)
        );
    }
    q.finish(first.id, ports(&[80, 443]), 10).unwrap();
    let mut old = serde_json::to_value(q).unwrap();
    old["baseline"] = serde_json::json!([22]);
    let mut q: Queue = serde_json::from_value(old).unwrap();
    assert!(q.overview().warnings().is_empty());
    assert!(
        serde_json::to_value(q.overview())
            .unwrap()
            .get("baseline")
            .is_none()
    );
    for report in [ports(&[80]), Report::Failed, ports(&[])] {
        q.schedule(Listeners, Once, DAY).unwrap();
        finish_next(&mut q, DAY, report);
        assert!(q.overview().warnings().is_empty());
        assert!(q.schedules.is_empty());
    }
    assert_eq!(q.history.len(), 4);
}

#[test]
fn only_runs_from_the_same_live_schedule_are_compared() {
    let mut q = Queue::default();
    q.schedule(Listeners, Once, 0).unwrap();
    finish_next(&mut q, 0, ports(&[22]));
    q.schedule(Listeners, Weekly, DAY).unwrap();
    assert!(q.overview().warnings().is_empty());
    finish_next(&mut q, DAY, ports(&[80, 443]));
    assert!(q.overview().warnings().is_empty());
    finish_next(&mut q, 8 * DAY, Report::Failed);
    assert_eq!(q.overview().warnings(), ["scheduled_failed"]);
    assert!(q.overview().removed.is_empty());
    finish_next(&mut q, 15 * DAY, ports(&[80, 8080]));
    let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
    assert_eq!(q.overview().added, [8080]);
    assert_eq!(q.overview().removed, [443]);
    assert_eq!(q.overview().warnings(), ["ports_changed"]);
    finish_next(&mut q, 22 * DAY, ports(&[80, 8080]));
    assert!(q.overview().warnings().is_empty());
    finish_next(&mut q, 29 * DAY, ports(&[]));
    assert_eq!(q.overview().removed, [80, 8080]);
    q.cancel(Listeners).unwrap();
    assert!(q.overview().warnings().is_empty());
    q.schedule(Listeners, Daily, 30 * DAY).unwrap();
    finish_next(&mut q, 30 * DAY, ports(&[443]));
    assert!(q.overview().warnings().is_empty());
    assert_eq!(q.history.len(), 5);
}

#[test]
fn legacy_schedules_keep_their_next_run_without_importing_old_comparisons() {
    let mut q = Queue::default();
    q.schedule(Listeners, Weekly, 0).unwrap();
    finish_next(&mut q, 0, ports(&[22]));
    let mut old = serde_json::to_value(q).unwrap();
    old["schedules"][0]
        .as_object_mut()
        .unwrap()
        .remove("first_run");
    old["baseline"] = serde_json::json!([80]);
    let mut q: Queue = serde_json::from_value(old).unwrap();
    assert!(q.overview().warnings().is_empty());
    assert_eq!(q.schedules[0].due, 7 * DAY);
    finish_next(&mut q, 7 * DAY, ports(&[443]));
    assert!(q.overview().warnings().is_empty());
    finish_next(&mut q, 14 * DAY, ports(&[80]));
    assert_eq!(q.overview().warnings(), ["ports_changed"]);
}

#[test]
fn daily_updates_cannot_clear_weekly_alerts() {
    let mut q = Queue::default();
    q.schedule(Listeners, Weekly, 0).unwrap();
    finish_next(&mut q, 0, ports(&[80]));
    finish_next(&mut q, 7 * DAY, ports(&[443]));
    q.schedule(SecurityUpdates, Daily, 7 * DAY).unwrap();
    for day in 7..14 {
        finish_next(
            &mut q,
            day * DAY,
            Report::Updated {
                installed: 1,
                reboot: true,
                remaining: 2,
            },
        );
    }
    let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
    assert_eq!(
        q.overview().warnings(),
        ["ports_changed", "reboot", "remaining"]
    );
    assert_eq!(q.history.len(), 7);
    finish_next(&mut q, 14 * DAY, Report::Denied);
    finish_next(&mut q, 14 * DAY, Report::Failed);
    // A failed update says nothing about a pending restart.
    assert_eq!(q.overview().warnings(), ["scheduled_failed", "reboot"]);
    q.cancel(Listeners).unwrap();
    finish_next(
        &mut q,
        15 * DAY,
        Report::Updated {
            installed: 2,
            reboot: false,
            remaining: 0,
        },
    );
    assert!(q.overview().warnings().is_empty());
}

#[test]
fn expired_once_and_cancel_future_keep_the_current_result() {
    let mut q = Queue::default();
    q.schedule(SecurityUpdates, Once, 0).unwrap();
    assert!(q.poll(DAY).unwrap().is_none());
    assert_eq!(q.history[0].report, Report::Expired);
    q.schedule(SecurityUpdates, Daily, DAY).unwrap();
    let job = q.poll(DAY).unwrap().unwrap();
    q.cancel(SecurityUpdates).unwrap();
    q.finish(job.id, Report::Denied, DAY + 1).unwrap();
    assert!(q.poll(10 * DAY).unwrap().is_none());
    assert_eq!(q.history[1].report, Report::Denied);
}

fn restart_inv() -> crate::Inventory {
    crate::Inventory {
        platform: crate::Platform::Debian,
        console: Some(crate::ConsoleMode::Confirm),
        ..Default::default()
    }
}

fn update(q: &mut Queue, at: u64) {
    q.schedule(PackageUpdates, Once, at).unwrap();
    finish_next(
        q,
        at,
        Report::Updated {
            installed: 63,
            remaining: 1,
            reboot: true,
        },
    );
}

fn output(text: &str) -> Report {
    Report::Command(crate::ConsoleResult {
        code: 0,
        stdout: text.into(),
        stderr: String::new(),
        truncated: false,
    })
}

#[test]
fn old_update_receipt_is_not_current_reboot_state_or_user_command_output() {
    let inv = restart_inv();
    let mut q = Queue::default();
    update(&mut q, 10);
    let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
    let (probe, cmd) = q.check_reboot(&inv, 12, false).unwrap().unwrap();
    assert!(cmd.text.contains("/run/reboot-required"));
    q.finish(probe.id, output("1\n"), 13).unwrap();
    assert!(q.check_reboot(&inv, 27, false).unwrap().is_none());
    q.console(
        crate::Console {
            stage: None,
            maintenance: None,
            platform: inv.platform,
            text: "reboot".into(),
        },
        30,
        40,
        "scope",
        "user",
    )
    .unwrap();
    finish_next(&mut q, 31, output("ok"));
    assert!(q.check_reboot(&inv, 32, false).unwrap().is_none());
    assert_eq!(q.overview().warnings(), ["reboot", "remaining"]);
    let (second, _) = q.check_reboot(&inv, 47, false).unwrap().unwrap();
    assert!(q.overview().active.is_none());
    let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
    q.finish(second.id, output("0\n"), 49).unwrap();
    q.finish(second.id, output("0\n"), 50).unwrap();
    assert_eq!(q.overview().warnings(), ["remaining"]);
    assert_eq!(q.history.len(), 2);
    assert!(matches!(
        q.history[0].report,
        Report::Updated { reboot: true, .. }
    ));
    assert_eq!(q.reply(40, "user").unwrap().stdout, "ok");
    assert!(q.check_reboot(&inv, 700, true).unwrap().is_none());
    assert!(
        serde_json::to_value(q.overview())
            .unwrap()
            .get("reboot")
            .is_none()
    );
    update(&mut q, 701);
    assert_eq!(q.overview().warnings(), ["reboot", "remaining"]);
    assert_eq!(q.dismiss_reboot(1), Err(Error::Changed));
    q.dismiss_reboot(q.sequence).unwrap();
    let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
    assert_eq!(q.overview().warnings(), ["remaining"]);
    assert!(q.check_reboot(&inv, 710, true).unwrap().is_none());
    update(&mut q, 712);
    assert_eq!(q.overview().warnings(), ["reboot", "remaining"]);
}

#[test]
fn failed_late_or_untrusted_observations_cannot_resolve_a_reboot() {
    let mut inv = restart_inv();
    inv.platform = crate::Platform::Windows;
    let mut q = Queue::default();
    update(&mut q, 10);
    for console in [None, Some(crate::ConsoleMode::Read)] {
        assert!(
            q.check_reboot(
                &crate::Inventory {
                    console,
                    ..inv.clone()
                },
                12,
                true
            )
            .unwrap()
            .is_none()
        );
    }
    for (i, bad) in [
        Report::Interrupted,
        output(""),
        output("0\n1"),
        output("0"),
        output("0"),
        output("0"),
        output("0"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bad = bad;
        if let Report::Command(out) = &mut bad {
            match i {
                3 => out.truncated = true,
                4 => out.code = 1,
                5 => out.stderr = "failed".into(),
                _ => (),
            }
        }
        let t = 100 * (1 + i as u64);
        let (job, cmd) = q.check_reboot(&inv, t, true).unwrap().unwrap();
        assert!(cmd.text.contains("Microsoft.Update.SystemInfo"));
        q.finish(job.id, bad, t + if i == 6 { 61 } else { 1 })
            .unwrap();
        assert_eq!(q.overview().warnings(), ["reboot", "remaining"]);
        assert_eq!(
            serde_json::to_value(q.overview().reboot).unwrap()["status"],
            "unknown"
        );
    }
    assert!(q.check_reboot(&inv, 999, false).unwrap().is_none());
    let (probe, _) = q.check_reboot(&inv, 1000, false).unwrap().unwrap();
    update(&mut q, 1001);
    q.finish(probe.id, output("0"), 1002).unwrap();
    assert_eq!(q.overview().warnings(), ["reboot", "remaining"]);
}
