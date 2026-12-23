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
pub(super) const PATH_HELP: &str = "For storage, data or directory questions call service_paths with the application name (e.g. immich) first. It finds related systemd units. Use name.service for exact lookup. Cite returned directory keys. WorkingDirectory is code, not proof of data. Partial or empty results do not prove absence. ";
const DENIED: &str = "Operator unavailable or access changed. Check project permissions in Settings. Do not retry automatically.";

#[derive(Clone)]
struct Scope {
    home: PathBuf,
    lookup: bool,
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
        if self.lookup && args.action != super::fleet::Action::ServiceStatus {
            return None;
        }
        args.approval(&self.nodes)?;
        Some(args)
    }
}

impl Tool for Task {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn remote_observation(&self, args: &Value) -> bool {
        self.scope.parse(args).is_some_and(|a| a.observation())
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
            if !scope.lookup
                && (scope.dir != cx.project_dir
                    || !crate::home::project_id(&scope.dir).is_ok_and(|id| id == scope.project)
                    || !crate::trust::trust_check(&scope.store, &scope.dir)
                        .await
                        .is_ok_and(|s| s.trusted && s.set.hash() == scope.trust))
            {
                return ToolOutput::error(DENIED);
            }
            match tokio::task::spawn_blocking(move || {
                let db = Registry::open(&scope.home, false)?;
                if let Some(kind) = args.probe() {
                    let access =
                        (!scope.lookup).then_some((scope.project.as_str(), scope.trust.as_str()));
                    return super::probe::query(&db, &args, &scope.nodes, access, kind);
                }
                if scope.lookup {
                    return Err(super::Error::Job);
                }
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
    route: Option<&super::direct::Route>,
) -> Option<String> {
    let id = crate::home::project_id(project).ok()?;
    let db = Registry::open(home, false).ok()?;
    let lookup = route == Some(&super::direct::Route::Lookup);
    let nodes = if lookup {
        super::probe::registered(&db.enrolled().ok()?)
    } else {
        members(&db.project(&id).ok()?, &id, &trust)
    };
    if nodes.is_empty() {
        return None;
    }
    // Sorted aliases, pinned identities and per-grant nonces bind a resumed
    // approval to the grant the owner actually saw. Never send these to a model.
    let digest = if lookup {
        digest("service-lookup-v1", "", &nodes)
    } else {
        digest(&id, &trust, &nodes)
    }
    .ok()?;
    if expected.is_some_and(|v| v != digest) {
        return None;
    }
    let operations = [
        "inventory",
        "report",
        "service_status",
        "service_paths",
        "packages_check",
        "packages_update_once",
        "recipe_once",
        "recipe_daily",
        "recipe_weekly",
        "cancel_batch",
        "listeners_once",
        "listeners_weekly",
        "security_updates_once",
        "security_updates_daily",
    ];
    let mut parameters = json!({
        "type":"object",
        "properties":{
            "node":alias_schema(&nodes),
            "os":{"type":"string","enum":["debian","ubuntu","windows","linux","other","unknown"]},
            "tags":{"type":"array","items":{"type":"string"},"description":"Match ALL owner tags"},
            "service":{"type":"string","description":"Service name for service_status or service_paths only"},
            "recipe":{"type":"string","description":"Exact advertised local name for recipe_* only"},
            "batch":{"type":"integer","description":"For group report or cancel_batch (future runs only)"},
            "offset":{"type":"integer","minimum":0,"description":"next_offset from inventory/report"},
            "action":{"type":"string","enum":operations}
        },
        "required":["node","action"],"additionalProperties":false
    });
    if lookup {
        let props = parameters["properties"].as_object_mut()?;
        props.retain(|name, _| {
            matches!(
                name.as_str(),
                "service" | "node" | "os" | "tags" | "offset" | "action"
            )
        });
        props.insert(
            "service".into(),
            json!({"type":"string","description":"Exact service id"}),
        );
        props.insert(
            "node".into(),
            json!({"type":"string","description":"Use * for all enrolled nodes"}),
        );
        props.insert(
            "action".into(),
            json!({"type":"string","enum":["service_status"]}),
        );
        parameters["required"] = json!(["node", "action", "service"]);
    }
    let spec = ToolSpec {
        schema: ToolSchema {
            name: NAME.into(),
            description: if lookup {
                "Check an exact systemd or Windows service name on enrolled nodes, using * and next_offset. Missing means absent. Offline, pending, unsupported and failed checks are unknown. No project, shell, or container access.".into()
            } else {
                format!(
                    concat!(
                        "Manage project nodes. {} inventory lists names, OS, tags and available local recipes. ",
                        "Use exact recipe names only. Never send shell text. Security updates: Windows, Debian, Ubuntu. ",
                        "Listeners means local TCP. Linux includes Debian and Ubuntu. ",
                        "Use * only for explicit group requests. Queueing is not success. Check report by batch for results. ",
                        "service_status needs an exact service id. packages_check reads cached APT counts. packages_update_once refreshes APT and upgrades installed packages, services may restart. Request changes directly, UI confirms them. Never treat unsupported or pending as absent."
                    ),
                    PATH_HELP
                )
            },
            parameters,
        },
        class: EffectClass::NonIdempotent,
        kind: ToolKind::Remote,
        approval: Approval::Always,
        risk: RiskClass::Irreversible,
        roles: vec![RunRole::Top],
        min_tier: if route.is_some() {
            Tier::Small
        } else {
            Tier::Standard
        },
        timeout: Duration::from_secs(35),
        output_limit: Some(16384),
        tainted: true,
    };
    let scope = Scope {
        lookup,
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
