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
    pub(super) fn extend(&self, schema: &mut ToolSchema) {
        schema.description.push_str(" For a user-requested transfer, first call project_file, then action upload with one exact node, project-relative path and returned sha256. This stages bytes in a private temporary file on the node without executing them. Verify the receipt, then use command for deployment, verification and cleanup. Never reproduce file bytes in commands.");
        let p = &mut schema.parameters["properties"];
        p["action"]["enum"]
            .as_array_mut()
            .expect("action enum")
            .push(json!("upload"));
        p["path"] = json!({"type":"string","description":"upload only, relative to local project"});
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
