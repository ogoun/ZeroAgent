//! Top-level, explicitly authorized actions. The schema contains aliases only.
//! Grants, certificate fingerprints and transport details never reach the model.
use super::{
    Registry,
    fleet::{Args, Members, digest, members},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use za_core::{
    Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry, ToolSchema,
    ToolSpec,
};
use za_protocol::{EffectClass, RunRole, Tier};
use za_store::ProjectStore;

pub(crate) const NAME: &str = "operator_task";
const DENIED: &str = "Operator unavailable or access changed. Check project permissions in Settings. Do not retry automatically.";

#[derive(Clone)]
struct Scope {
    home: PathBuf,
    dir: PathBuf,
    store: ProjectStore,
    project: String,
    trust: String,
    nodes: Arc<Members>,
    version: String,
}

struct Task {
    spec: ToolSpec,
    scope: Scope,
}

impl Scope {
    fn parse(&self, value: &Value) -> Option<Args> {
        let args = serde_json::from_value::<Args>(value.clone()).ok()?;
        args.approval(&self.nodes)?;
        Some(args)
    }
}

impl Tool for Task {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn approval_for(&self, args: &Value) -> Option<String> {
        serde_json::from_value::<Args>(args.clone())
            .ok()?
            .approval(&self.scope.nodes)
    }
    fn scope_denial(&self, args: &Value) -> Option<&'static str> {
        self.scope.parse(args).is_none().then_some(DENIED)
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let scope = self.scope.clone();
        Box::pin(async move {
            let Some(args) = scope.parse(&args) else {
                return ToolOutput::error(DENIED);
            };
            if scope.dir != cx.project_dir
                || !crate::home::project_id(&scope.dir).is_ok_and(|id| id == scope.project)
                || !crate::trust::trust_check(&scope.store, &scope.dir)
                    .await
                    .is_ok_and(|s| s.trusted && s.set.hash() == scope.trust)
            {
                return ToolOutput::error(DENIED);
            }
            match tokio::task::spawn_blocking(move || {
                let db = Registry::open(&scope.home, false)?;
                args.perform(&db, &scope.project, &scope.trust, &scope.version)
            })
            .await
            {
                Ok(Ok(result)) => ToolOutput::ok(result.to_string()),
                _ => ToolOutput::error(
                    "Operator request not confirmed. Check access and existing jobs in Settings. Do not retry automatically.",
                ),
            }
        })
    }
}

// A large inventory must not consume the model's context. Aliases use
// only ASCII letters, digits, '-' and '_', so JSON adds at most three
// bytes per entry. Scope::parse always enforces the full authorized set.
fn alias_schema(nodes: &Members) -> Value {
    let names = if nodes.keys().map(|name| name.len() + 3).sum::<usize>() <= 1024 {
        nodes.keys().cloned().collect::<Vec<_>>().join(", ")
    } else {
        String::new()
    };
    json!({"type":"string","description":format!("Exact name, comma-separated names, or * for all authorized nodes (with optional os and tags). Known names: {names}")})
}

pub(crate) fn register(
    reg: &mut ToolRegistry,
    home: &Path,
    project: &Path,
    store: &ProjectStore,
    trust: String,
    expected: Option<&str>,
    group_only: bool,
) -> Option<String> {
    let id = crate::home::project_id(project).ok()?;
    let hub = Registry::open(home, false).ok()?.project(&id).ok()?;
    let nodes = members(&hub, &id, &trust);
    if nodes.is_empty() {
        return None;
    }
    // Sorted aliases, pinned identities and per-grant nonces bind a resumed
    // approval to the grant the owner actually saw. Never send these to a model.
    let digest = digest(&id, &trust, &nodes).ok()?;
    if expected.is_some_and(|v| v != digest) {
        return None;
    }
    let operations = [
        "inventory",
        "report",
        "recipe_once",
        "recipe_daily",
        "recipe_weekly",
        "cancel_batch",
        "listeners_once",
        "listeners_weekly",
        "security_updates_once",
        "security_updates_daily",
    ];
    let parameters = json!({
        "type":"object",
        "properties":{
            "node":alias_schema(&nodes),
            "os":{"type":"string","enum":["debian","ubuntu","windows","linux","other","unknown"]},
            "tags":{"type":"array","items":{"type":"string"},"description":"Match ALL owner tags"},
            "recipe":{"type":"string","description":"Exact advertised local name for recipe_* only"},
            "batch":{"type":"integer","description":"For group report or cancel_batch (future runs only)"},
            "offset":{"type":"integer","minimum":0,"description":"next_offset from inventory/report"},
            "action":{"type":"string","enum":operations}
        },
        "required":["node","action"],"additionalProperties":false
    });
    let spec = ToolSpec {
        schema: ToolSchema {
            name: NAME.into(),
            description: concat!(
                "Manage project nodes. inventory lists names, OS, tags and available local recipes. ",
            "Use exact recipe names only. Never send shell text. Security updates: Windows, Debian, Ubuntu. ",
            "Listeners means local TCP. Linux includes Debian and Ubuntu. ",
            "Use * only for explicit group requests. Queueing is not success. Check report by batch for results. ",
            "Confirm scope with the user if ambiguous."
            ).into(),
            parameters,
        },
        class: EffectClass::NonIdempotent,
        kind: ToolKind::Exec,
        approval: Approval::Always,
        risk: RiskClass::Irreversible,
        roles: vec![RunRole::Top],
        min_tier: if group_only { Tier::Small } else { Tier::Standard },
        timeout: Duration::from_secs(10),
        output_limit: Some(16384),
        tainted: true,
    };
    let scope = Scope {
        home: home.to_owned(),
        dir: project.to_owned(),
        store: store.clone(),
        project: id,
        trust,
        nodes: Arc::new(nodes),
        version: digest.clone(),
    };
    if reg.register(Arc::new(Task { spec, scope })).is_err() {
        tracing::warn!("повтор имени инструмента Оператора");
        return None;
    }
    Some(digest)
}

#[test]
fn large_grant_sets_do_not_fill_the_model_context() {
    let mut nodes = Members::new();
    nodes.insert("lab".to_string(), Default::default());
    assert!(alias_schema(&nodes).to_string().contains("lab"));
    for n in 1..=5000 {
        nodes.insert(format!("lab-{n}"), Default::default());
    }
    let schema = alias_schema(&nodes);
    assert!(schema.get("enum").is_none());
    assert!(schema.to_string().len() < 200);
}
