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

#[test]
fn baseline_is_accepted_by_id_only_and_compared_until_replaced() {
    let mut q = Queue::default();
    q.schedule(Listeners, Daily, 0).unwrap();
    let first = q.poll(0).unwrap().unwrap();
    for invalid in [vec![0], vec![443, 80], vec![80, 80], (1..=257).collect()] {
        assert_eq!(
            q.finish(first.id, Report::Ports { tcp: invalid }, 10),
            Err(Error::Protocol)
        );
    }
    q.finish(first.id, Report::Ports { tcp: vec![80, 443] }, 10)
        .unwrap();
    assert!(q.overview().baseline.is_none());
    q.baseline(first.id).unwrap();
    for i in 1..8 {
        let task = q.poll(i * DAY).unwrap().unwrap();
        q.finish(
            task.id,
            Report::Ports {
                tcp: vec![80, 8080],
            },
            i * DAY + 1,
        )
        .unwrap();
        assert_eq!(q.overview().added, [8080]);
        assert_eq!(q.overview().removed, [443]);
    }
    assert_eq!(q.baseline(first.id), Err(Error::Job));
    assert_eq!(q.history.len(), 5);
    q.baseline(8).unwrap();
    assert!(q.overview().added.is_empty());
}

#[test]
fn daily_updates_cannot_clear_weekly_alerts() {
    let mut q = Queue::default();
    let run = |q: &mut Queue, at, kind, report| {
        q.schedule(kind, Once, at).unwrap();
        let id = q.poll(at).unwrap().unwrap().id;
        q.finish(id, report, at).unwrap();
        id
    };
    let first = run(&mut q, 0, Listeners, Report::Ports { tcp: vec![80] });
    assert_eq!(q.overview().warnings(), ["baseline"]);
    q.baseline(first).unwrap();
    assert!(q.overview().warnings().is_empty());
    let second = run(&mut q, DAY, Listeners, Report::Ports { tcp: vec![443] });
    for day in 2..9 {
        run(
            &mut q,
            day * DAY,
            SecurityUpdates,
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
    q.baseline(second).unwrap();
    run(&mut q, 10 * DAY, Listeners, Report::Denied);
    run(&mut q, 10 * DAY, SecurityUpdates, Report::Failed);
    assert_eq!(
        q.overview().warnings(),
        ["listeners_failed", "updates_failed"]
    );
    run(
        &mut q,
        11 * DAY,
        Listeners,
        Report::Ports { tcp: vec![443] },
    );
    run(
        &mut q,
        11 * DAY,
        SecurityUpdates,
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
