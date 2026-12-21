//! Single-path Git worktree for a leased edit. The repository is the agent's
//! checkpoint store. Each attempt gets its own GIT_INDEX_FILE and GIT_WORK_TREE.
//! No checkout, filters, project scripts, or changes to the project's .git.
use super::{CHECKPOINT_REF_PREFIX, Call, CheckpointRequest, Repo, Session, valid_id};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use za_core::paths::{self, ResolvedPath};
use za_protocol::RunId;

const DENY: &str = "denied: cannot verify worker edit against its Git checkpoint";
const LIMIT: usize = 8 << 20;

struct Stage {
    dir: PathBuf,
    index: ResolvedPath,
    candidate: ResolvedPath,
}

fn local(path: PathBuf) -> ResolvedPath {
    ResolvedPath {
        path,
        inside: true,
        protected: false,
    }
}

impl Stage {
    fn create(root: &Path, run: RunId, rel: &str, bytes: &[u8]) -> io::Result<Self> {
        let worker = paths::work_dir(root, &format!("worktrees/{run}"))?;
        let dir = worker.join(RunId::new().to_string());
        std::fs::create_dir(&dir)?;
        let stage = Self {
            index: local(dir.join("index")),
            candidate: local(dir.join("tree").join(rel)),
            dir,
        };
        paths::create_parents_checked(&stage.candidate)?;
        paths::create_new_checked(&stage.candidate)?.write_all(bytes)?;
        Ok(stage)
    }
    fn call(&self) -> Call {
        Call {
            index: Some(self.index.path.clone()),
            ..Call::default()
        }
    }
    fn unchanged(&self, expected: &[u8]) -> io::Result<bool> {
        let file = paths::open_checked(&self.candidate, false)?;
        if !paths::single_link(&file)? {
            return Ok(false);
        }
        let mut bytes = Vec::new();
        file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
        Ok(bytes == expected)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // Only remove these private files and empty directories. Never recurse
        // through a project directory or discard unexpected files on a race.
        let _ = paths::remove_checked(&self.candidate);
        let _ = paths::remove_checked(&self.index);
        for dir in self.candidate.path.ancestors().skip(1) {
            if !dir.starts_with(&self.dir) {
                break;
            }
            let _ = std::fs::remove_dir(dir);
        }
        if let Some(worker) = self.dir.parent() {
            let _ = std::fs::remove_dir(worker);
        }
    }
}

impl Session {
    pub(in crate::checkpoint) async fn check_candidate(
        &mut self,
        mut repo: Repo,
        req: CheckpointRequest,
        args: serde_json::Value,
        basis: String,
    ) -> Result<String, &'static str> {
        let (id, _) = super::super::names(&req);
        let rel = args["path"].as_str().ok_or(DENY)?.to_owned();
        if !valid_id(&id)
            || rel.len() > 512
            || rel.contains(['\\', ':'])
            || rel.chars().any(char::is_control)
            || rel.split('/').any(|p| {
                p.is_empty()
                    || p.starts_with('.')
                    || p.ends_with(['.', ' '])
                    || paths::secret_name(p)
            })
        {
            return Err(DENY);
        }
        let [path] = req.paths.as_slice() else {
            return Err(DENY);
        };
        if repo.top.join(&rel) != *path {
            return Err(DENY);
        }
        let base = format!("{CHECKPOINT_REF_PREFIX}/{id}");
        let obj = format!("{base}:{rel}");
        let before = self
            .run(
                &repo,
                &["cat-file", "blob", &obj],
                Call {
                    capture: Some(LIMIT),
                    ..Call::default()
                },
                &[],
            )
            .await
            .map_err(|_| DENY)?
            .stdout;
        let hash = blake3::hash(&before).to_hex().to_string();
        if za_core::read_basis(req.run, path, &hash) != basis {
            return Err("read the current file before editing it");
        }
        let bytes =
            tokio::task::spawn_blocking(move || crate::edit::worker_candidate(&before, args))
                .await
                .map_err(|_| DENY)?
                .ok_or("worker edit does not apply to the checkpoint")?;
        if bytes.len() > LIMIT || bytes.contains(&0) || self.scan.matches(&bytes) {
            return Err(DENY);
        }
        if rel.to_ascii_lowercase().ends_with(".json")
            && serde_json::from_slice::<serde_json::Value>(
                bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes),
            )
            .is_err()
        {
            return Err("denied: invalid JSON after worker edit");
        }
        let stage = Stage::create(&repo.top, req.run, &rel, &bytes).map_err(|_| DENY)?;
        repo.top = stage.dir.join("tree");
        self.run(&repo, &["read-tree", &base], stage.call(), &[])
            .await
            .map_err(|_| DENY)?;
        // A successful --check with no diff would prove nothing. Check that
        // this worktree and index really compare the assigned file.
        let changed = self
            .run(
                &repo,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--name-only",
                    "-z",
                    "--",
                    &rel,
                ],
                stage.call(),
                &[],
            )
            .await
            .map_err(|_| DENY)?
            .stdout;
        if changed != format!("{rel}\0").as_bytes() {
            return Err(DENY);
        }
        self.run(
            &repo,
            &[
                "-c",
                "core.whitespace=cr-at-eol",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--check",
                "--",
                &rel,
            ],
            stage.call(),
            &[],
        )
        .await
        .map_err(|_| "denied: Git check failed, check whitespace and conflict markers")?;
        if !stage.unchanged(&bytes).unwrap_or(false) {
            return Err(DENY);
        }
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }
}
