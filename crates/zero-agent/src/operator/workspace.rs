//! Project files stay on the controller. An upload is a content-bound job
//! for one enrollment, never a request to execute text supplied by a file.
use crate::{interactive::files::visible, secret::StoreSecrets};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
use za_core::{
    Access, Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolSchema,
    ToolSpec, paths,
};
use za_operator::{ConsoleResult, Report, Stage};
use za_protocol::{EffectClass, RunRole, Tier};
use za_store::ProjectStore;

pub(crate) const NAME: &str = "project_file";
const REFUSED: &str = "Check a regular, non-secret file inside this trusted project using its relative path. Maximum upload is 8 MiB. No transfer was queued.";
#[derive(Clone)]
pub(crate) struct Workspace {
    store: ProjectStore,
    trust: String,
    project: String,
    secrets: Arc<StoreSecrets>,
}
impl Workspace {
    pub(crate) fn new(
        store: &ProjectStore,
        trust: String,
        project: String,
        secrets: Arc<StoreSecrets>,
    ) -> Self {
        Self {
            store: store.clone(),
            trust,
            project,
            secrets,
        }
    }
    async fn current(&self, cx: &ToolCx) -> bool {
        cx.project_dir == cx.roots.project
            && crate::home::project_id(&cx.project_dir).is_ok_and(|id| id == self.project)
            && crate::trust::trust_check(&self.store, &cx.project_dir)
                .await
                .is_ok_and(|s| s.trusted && s.set.hash() == self.trust)
    }
    async fn load(&self, cx: &ToolCx, path: String) -> Result<Stage, &'static str> {
        if !self.current(cx).await {
            return Err(REFUSED);
        }
        let roots = cx.roots.clone();
        let secrets = self.secrets.clone();
        let data = tokio::task::spawn_blocking(move || source(&roots, &path, &secrets))
            .await
            .ok()
            .flatten()
            .ok_or(REFUSED)?;
        if !self.current(cx).await {
            return Err(REFUSED);
        }
        Ok(data)
    }
    pub(super) fn extend(&self, schema: &mut ToolSchema, download: bool) {
        schema.description.push_str(" For project to node, first call project_file, then action upload with one exact node, project-relative path and returned sha256. This stages bytes in a private temporary file on the node without executing them. Verify the receipt, then use command for deployment, verification and cleanup. Never reproduce file bytes in commands.");
        if download {
            schema.description.push_str(" To retrieve a backup or file from one node (Operator >=0.0.26), use action download with absolute remote_path and a NEW project-relative path. Up to 8 MiB, binary safe, no overwrite. Only downloaded with path, bytes and SHA-256 confirms a local copy. Never print file contents.");
        }
        let p = &mut schema.parameters["properties"];
        p["action"]["enum"]
            .as_array_mut()
            .expect("action enum")
            .push(json!("upload"));
        if download {
            p["action"]["enum"]
                .as_array_mut()
                .expect("action enum")
                .push(json!("download"));
            p["remote_path"] =
                json!({"type":"string","description":"download only, absolute file path on node"});
        }
        p["path"] =
            json!({"type":"string","description":"project-relative local file for transfer"});
        p["sha256"] =
            json!({"type":"string","description":"upload only, exact project_file digest"});
    }
    pub(crate) fn inspector(self) -> Arc<dyn Tool> {
        Arc::new(Inspect{workspace:self,spec:ToolSpec{
            schema:ToolSchema{name:NAME.into(),description:"Verify a local project file and get its size and SHA-256 without sending its contents to the model. For files created here use this before asking the user for another copy. Use paths relative to the project, even in a node conversation.".into(),
                parameters:json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false})},
            class:EffectClass::ReadOnly,kind:ToolKind::Read,approval:Approval::Mode,risk:RiskClass::Read,roles:vec![RunRole::Top],
            min_tier:Tier::Small,timeout:std::time::Duration::from_secs(30),output_limit:Some(1024),tainted:true,
        }})
    }
}
fn source(roots: &paths::Roots, path: &str, secrets: &StoreSecrets) -> Option<Stage> {
    if !visible(path) {
        return None;
    }
    let lex = paths::classify(&roots.project, path).ok()?;
    let r = paths::resolve(roots, &lex, Access::Read).ok()?;
    if !r.inside
        || r.protected
        || r.path != lex.as_path()
        || paths::protected_place(roots, &r.path)
        || !visible(&paths::display(&roots.project, &r.path))
    {
        return None;
    }
    let meta = paths::stat_checked(&r).ok()?;
    if !meta.is_file() || meta.len() > Stage::MAX as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    let file = paths::open_checked(&r, false).ok()?;
    if !paths::single_link(&file).ok()? {
        return None;
    }
    file.take(Stage::MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if meta.len() != bytes.len() as u64 || secrets.checkpoint_filter().matches(&bytes) {
        return None;
    }
    Stage::new(bytes).ok()
}
struct Inspect {
    workspace: Workspace,
    spec: ToolSpec,
}
impl Tool for Inspect {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let workspace = self.workspace.clone();
        Box::pin(async move {
            let Some(path) = args["path"].as_str() else {
                return ToolOutput::error(REFUSED);
            };
            match workspace.load(&cx,path.to_owned()).await {
                Ok(data)=>ToolOutput::ok(json!({"source":"project","path":path,"bytes":data.bytes().len(),"sha256":data.sha256()}).to_string()),
                Err(e)=>ToolOutput::error(e)
            }
        })
    }
}

pub(super) async fn prepare(
    workspace: Option<&Workspace>,
    args: &mut super::fleet::Args,
    cx: &ToolCx,
) -> Result<(), &'static str> {
    if args.action == super::fleet::Action::Upload {
        let data = workspace
            .ok_or(REFUSED)?
            .load(cx, args.path.clone().ok_or(REFUSED)?)
            .await?;
        if args.sha256.as_deref() != Some(data.sha256().as_str()) {
            return Err(
                "File digest changed or did not match. Nothing queued. Recheck project_file and the intended version before a new transfer.",
            );
        }
        args.stage = Some(data);
    }
    Ok(())
}

// The controller never supplies a shell command for the source. Open the
// checked handle once and reject special files before reading their bytes.
pub(super) fn read_download(home: &Path, source: &str) -> Option<Stage> {
    let path = Path::new(source);
    if !path.is_absolute() {
        return None;
    }
    let roots = paths::Roots::canonical(path.parent()?, home).ok()?;
    let roots = crate::home::with_user_home(roots).ok()?;
    let lex = paths::classify(&roots.project, source).ok()?;
    let resolved = paths::resolve(&roots, &lex, Access::Read).ok()?;
    if resolved.protected || !resolved.inside || resolved.path != lex.as_path() {
        return None;
    }
    let meta = paths::stat_checked(&resolved).ok()?;
    if !meta.is_file() || meta.len() > Stage::MAX as u64 {
        return None;
    }
    let file = paths::open_checked(&resolved, false).ok()?;
    if !paths::single_link(&file).ok()? {
        return None;
    }
    let before = file.metadata().ok()?;
    let mut bytes = Vec::new();
    (&file)
        .take(Stage::MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let after = file.metadata().ok()?;
    if before.len() != bytes.len() as u64
        || after.len() != before.len()
        || before.modified().ok() != after.modified().ok()
    {
        return None;
    }
    Stage::new(bytes).ok()
}

fn destination(roots: &paths::Roots, path: &str) -> Option<paths::ResolvedPath> {
    if !visible(path) {
        return None;
    }
    let lex = paths::classify(&roots.project, path).ok()?;
    let r = paths::resolve(roots, &lex, Access::Write).ok()?;
    (r.inside
        && !r.protected
        && r.path == lex.as_path()
        && visible(&paths::display(&roots.project, &r.path))
        && std::fs::symlink_metadata(&r.path)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
    .then_some(r)
}

fn save_download(roots: &paths::Roots, path: &str, file: &Stage) -> Option<Value> {
    let r = destination(roots, path)?;
    paths::create_parents_checked(&r).ok()?;
    let r = destination(roots, path)?;
    let mut out = paths::create_private_checked(&r).ok()?;
    if out
        .write_all(file.bytes())
        .and_then(|_| out.sync_all())
        .is_err()
    {
        drop(out);
        let _ = paths::remove_checked(&r);
        return None;
    }
    Some(json!({"path":path,"bytes":file.bytes().len(),"sha256":file.sha256()}))
}

pub(super) async fn download(
    workspace: Option<&Workspace>,
    home: &Path,
    nodes: &super::fleet::Members,
    project_scope: bool,
    args: super::fleet::Args,
    cx: &ToolCx,
    wait: super::probe::CommandWait,
) -> ToolOutput {
    const REFUSE: &str = "Download requires a NEW file inside the current trusted project. Check the destination and project trust. No file was overwritten.";
    let Some(ws) = workspace else {
        return ToolOutput::error(REFUSE);
    };
    let Some(path) = args.path.clone() else {
        return ToolOutput::error(REFUSE);
    };
    if !ws.current(cx).await || destination(&cx.roots, &path).is_none() {
        return ToolOutput::error(REFUSE);
    }
    let owner = cx.run.to_string();
    let effect = cx.effect_key.0.clone();
    let home = home.to_owned();
    // The project access digest covers the entire pinned roster.
    let nodes = nodes.clone();
    let access = project_scope.then(|| (ws.project.clone(), ws.trust.clone()));
    let received = tokio::task::spawn_blocking(move || {
        let scope = access.as_ref().map(|(p, t)| (p.as_str(), t.as_str()));
        let db = super::Registry::open(&home, false)?;
        let response =
            super::probe::await_command(&db, &args, &nodes, scope, &owner, &effect, wait)?;
        let batch = super::probe::command_batch(&effect);
        let file = if response["nodes"][0]["result"]["command"]["code"] == 0 {
            Some(db.change(&args.node, |hub| {
                super::probe::verify(hub, &args.node, &nodes[&args.node], scope)?;
                hub.take_download(&args.node, batch, &owner)
            })?)
        } else {
            None
        };
        Ok((response, file))
    })
    .await;
    let (mut response, file) = match received {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) => return super::tool::outcome(Ok(Err(e))),
        Err(e) => return super::tool::outcome(Err(e)),
    };
    if let Some(file) = file {
        if !ws.current(cx).await {
            return ToolOutput::error(REFUSE);
        }
        let roots = cx.roots.clone();
        let Ok(Some(receipt)) =
            tokio::task::spawn_blocking(move || save_download(&roots, &path, &file)).await
        else {
            return ToolOutput::error(
                "Could not save the download. Check permissions, free space and destination name. Existing files were not overwritten.",
            );
        };
        response["downloaded"] = receipt;
    } else {
        response["downloaded"] = Value::Null;
        response["note"] =
            json!("No project copy was saved. A node receipt alone is not a local download.");
    }
    super::tool::outcome(Ok(Ok(response)))
}

// The worker selects the path. create_new forbids overwrites, including
// symlinks. Report it only after the complete file has reached disk.
pub(super) fn receive(file: &Stage, dir: &Path) -> Report {
    let path = dir.join(format!("bfg-{}.stage", uuid::Uuid::now_v7().simple()));
    let Some(name) = path
        .to_str()
        .filter(|s| path.is_absolute() && s.len() < 2048 && !s.chars().any(char::is_control))
    else {
        return Report::Failed;
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let Ok(mut out) = opts.open(&path) else {
        return Report::Failed;
    };
    let result = out.write_all(file.bytes()).and_then(|_| out.sync_all());
    drop(out);
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
        return Report::Failed;
    }
    Report::Command(ConsoleResult {
        code: 0,
        stdout: json!({"staged":name,"bytes":file.bytes().len(),"sha256":file.sha256()})
            .to_string(),
        stderr: String::new(),
        truncated: false,
    })
}
