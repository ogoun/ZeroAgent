//! AC-SWM-4. Two independent owners race to edit the same real file.
//! Run explicitly with --ignored --nocapture. Uses Git, no model or network.
use serde_json::json;
use std::fs;
use std::sync::Arc;
use za_core::{Access, CheckpointRequest, Checkpointer, ToolCx, ToolKind, paths};
use za_jail::DirectRunner;
use za_protocol::{EffectKey, RunId, RunRole, checkpoint_kind};
use za_store::{
    NewRun, ProjectStore, StoreError,
    bus::{Address, Constraints, Kind, Mailbox, Work, WorkState},
};
use za_tools::{AgentHome, GitCheckpointer, ReadTracker, edit_tool};

#[path = "../../../test-support/unique_dir.rs"]
mod shared_dir;

async fn run(db: &ProjectStore, parent_id: Option<RunId>) -> RunId {
    let id = RunId::new();
    db.create_run(NewRun {
        id,
        parent_id,
        role: if parent_id.is_some() {
            RunRole::Worker
        } else {
            RunRole::Top
        },
        project_id: "0123456789abcdef".into(),
        model_profile: None,
    })
    .await
    .unwrap();
    id
}

fn mailbox(db: &ProjectStore, run: RunId) -> Mailbox {
    db.mailbox(run, str::to_owned)
}

async fn job(db: &ProjectStore, parent: RunId, scope: &str) -> (RunId, Mailbox, Work) {
    let worker = run(db, Some(parent)).await;
    let queue = mailbox(db, parent);
    let id = mailbox(db, worker)
        .send(
            EffectKey::derive(worker, 1, 1),
            Address::Run(parent),
            Kind::WorkItem,
            "update file",
        )
        .await
        .unwrap();
    let scoped = queue
        .configure(
            id,
            1,
            Constraints {
                writes: vec![scope.to_owned()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let ready = queue.approve(id, scoped.version).await.unwrap();
    (worker, queue, ready)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "100 local Git checkpoints, worktrees and native edits"]
async fn one_native_writer_at_a_time() {
    let base = shared_dir::unique_dir("zero-agent", "worktree-races");
    let project = base.join("project");
    let home = AgentHome {
        za_home: base.join("home"),
        project_id: "0123456789abcdef".into(),
    };
    fs::create_dir_all(&home.za_home).unwrap();
    fs::create_dir_all(project.join("src")).unwrap();
    let rel = "src/state.json";
    let path = project.join(rel);
    let mut before = "{\"revision\":0}\n".to_string();
    fs::write(&path, &before).unwrap();
    for args in [
        vec!["init", "--quiet", "--template="],
        vec!["add", "--", rel],
    ] {
        let mut git = std::process::Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
                git.env_remove(k);
            }
        }
        let output = git
            .current_dir(&project)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args(["-c", "core.hooksPath=", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let index = fs::read(project.join(".git/index")).unwrap();
    let roots = Arc::new(paths::Roots::canonical(&project, &home.za_home).unwrap());
    let cp = GitCheckpointer::new(Arc::new(DirectRunner), home.clone(), roots.clone());
    let edit = edit_tool(ReadTracker::new(), home);
    let db = ProjectStore::open(&base.join("journal")).unwrap();
    let parents = [run(&db, None).await, run(&db, None).await];
    let mut wins = [0u32; 2];
    let start = std::time::Instant::now();
    for step in 1..=100 {
        let scopes = match step % 4 {
            0 => [rel, rel],
            1 => ["src", rel],
            2 => [rel, r"SRC\state.json"],
            _ => [rel, "src"],
        };
        let gate = Arc::new(tokio::sync::Barrier::new(2));
        let mut jobs = Vec::new();
        for i in [step % 2, 1 - step % 2] {
            let (worker, queue, ready) = job(&db, parents[i], scopes[i]).await;
            let gate = gate.clone();
            jobs.push(tokio::spawn(async move {
                gate.wait().await;
                let claim = queue.assign(ready.id, ready.version, worker).await;
                (i, worker, queue, ready, claim)
            }));
        }
        let a = jobs.pop().unwrap().await.unwrap();
        let b = jobs.pop().unwrap().await.unwrap();
        let ((winner, worker, _, _, lease), (_, other, queue, waiting, denial)) =
            if a.4.is_ok() { (a, b) } else { (b, a) };
        let lease = lease.unwrap();
        assert!(matches!(
            denial,
            Err(StoreError::Bus("область записи занята"))
        ));
        let writer = mailbox(&db, worker);
        let resolved = paths::resolve(
            &roots,
            &paths::classify(&roots.project, rel).unwrap(),
            Access::Write,
        )
        .unwrap();
        let basis = za_core::read_basis(
            worker,
            &resolved.path,
            &blake3::hash(before.as_bytes()).to_hex(),
        );
        let next = format!("{{\"revision\":{step}}}");
        let args = json!({"path":rel, "old":before.trim_end(), "new":next});
        let effect_key = EffectKey::derive(worker, 2, 1);
        let request = CheckpointRequest {
            project_dir: roots.project.clone(),
            run: worker,
            effect_key: effect_key.clone(),
            kind: ToolKind::Edit,
            paths: vec![resolved.path.clone()],
            trusted: true,
        };
        let checkpoint = cp.create(request.clone()).await;
        assert_eq!(checkpoint.kind, checkpoint_kind::GIT, "{checkpoint:?}");
        let (checked, retry) = tokio::join!(
            cp.check_worker_edit(request, args.clone(), basis.clone()),
            queue.assign(waiting.id, waiting.version, other)
        );
        assert!(matches!(
            retry,
            Err(StoreError::Bus("область записи занята"))
        ));
        let expected = checked.unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        writer.heartbeat(lease.id, lease.lease_epoch).await.unwrap();
        let cx = ToolCx {
            run: worker,
            project_dir: roots.project.clone(),
            call_id: "edit".into(),
            effect_key,
            paths: vec![resolved],
            roots: roots.clone(),
            deadline: None,
            output_budget: None,
        };
        let result = edit.call_with_basis(args, cx, Some(basis)).await;
        assert!(!result.is_error, "round {step}");
        before = format!("{next}\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        assert_eq!(blake3::hash(before.as_bytes()).to_hex().as_str(), expected);
        assert_eq!(
            queue.work_item(waiting.id).await.unwrap().state,
            WorkState::Ready
        );
        writer.finish(lease.id, lease.lease_epoch).await.unwrap();
        wins[winner] += 1;
    }
    assert_eq!(fs::read(project.join(".git/index")).unwrap(), index);
    assert_eq!(
        fs::read_dir(project.join(".zero-agent/work/worktrees"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(wins.iter().sum::<u32>(), 100);
    println!(
        "races=100 accepted=100 denied=100 blocked_retries=100 writes=100 verified=100 left={} right={} elapsed_ms={}",
        wins[0],
        wins[1],
        start.elapsed().as_millis()
    );
}
