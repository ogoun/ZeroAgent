//! Top-level, explicitly authorized actions. The schema contains aliases only.
//! Grants, certificate fingerprints and transport details never reach the model.
use super::{Error, Registry, Result, now};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use za_core::{
    Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry, ToolSchema,
    ToolSpec,
};
use za_operator::{Frequency, Kind};
use za_protocol::{EffectClass, RunRole, Tier};
use za_store::ProjectStore;

pub(crate) const NAME: &str = "operator_task";
const DENIED: &str = "Operator unavailable or access changed. Check project permissions in Settings. Do not retry automatically.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    node: String,
    action: Action,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Report,
    ListenersOnce,
    ListenersWeekly,
    SecurityUpdatesOnce,
    SecurityUpdatesDaily,
}

#[derive(Clone)]
struct Scope {
    home: PathBuf,
    dir: PathBuf,
    store: ProjectStore,
    project: String,
    trust: String,
    nodes: Arc<BTreeMap<String, (String, String)>>,
}

struct Task {
    spec: ToolSpec,
    scope: Scope,
}

impl Scope {
    fn parse(&self, value: &Value) -> Option<Args> {
        let args = serde_json::from_value::<Args>(value.clone()).ok()?;
        self.nodes.contains_key(&args.node).then_some(args)
    }

    fn perform(&self, args: Args) -> Result<Value> {
        let (binding, grant) = self.nodes.get(&args.node).ok_or(Error::Job)?;
        let db = Registry::open(&self.home, false)?;
        let report = matches!(args.action, Action::Report);
        let run = |hub: &mut za_operator::Controller| {
            hub.check_binding(&args.node, binding)?;
            if hub.authorization(&args.node, &self.project, &self.trust) != Some(grant.as_str()) {
                return Err(Error::Job);
            }
            let (kind, frequency) = match args.action {
                Action::Report => {
                    let state = hub.overview(&args.node).ok_or(Error::Job)?;
                    return serde_json::to_value(state).map_err(|_| Error::Job);
                }
                Action::ListenersOnce => (Kind::Listeners, Frequency::Once),
                Action::ListenersWeekly => (Kind::Listeners, Frequency::Weekly),
                Action::SecurityUpdatesOnce => (Kind::SecurityUpdates, Frequency::Once),
                Action::SecurityUpdatesDaily => (Kind::SecurityUpdates, Frequency::Daily),
            };
            hub.schedule(&args.node, kind, frequency, now()?)?;
            Ok(json!({"node":args.node,"kind":kind,"frequency":frequency,"state":"queued"}))
        };
        if report {
            run(&mut db.node(&args.node)?)
        } else {
            db.change(&args.node, run)
        }
    }
}

impl Tool for Task {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn approval_for(&self, args: &Value) -> Option<String> {
        let args = self.scope.parse(args)?;
        let action = match args.action {
            Action::Report => {
                "Показать модели расписание, список TCP-портов и результаты проверок?"
            }
            Action::ListenersOnce => "Один раз проверить слушающие TCP-порты самого узла?",
            Action::ListenersWeekly => {
                "Проверять слушающие TCP-порты самого узла каждую неделю до отмены?"
            }
            Action::SecurityUpdatesOnce => {
                "Один раз установить обновления безопасности Windows без перезагрузки?"
            }
            Action::SecurityUpdatesDaily => {
                "Каждые сутки до отмены устанавливать обновления безопасности Windows без перезагрузки?"
            }
        };
        Some(format!("Узел «{}». {action}", args.node))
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
            match scope.perform(args) {
                Ok(result) => ToolOutput::ok(result.to_string()),
                Err(_) => ToolOutput::error(
                    "Operator request not confirmed. Check access and existing jobs in Settings. Do not retry automatically.",
                ),
            }
        })
    }
}

// A large inventory must not consume the model's context. Aliases use
// only ASCII letters, digits, '-' and '_', so JSON adds at most three
// bytes per entry. Scope::parse always enforces the full authorized set.
fn alias_schema(nodes: &BTreeMap<String, (String, String)>) -> Value {
    if nodes.keys().map(|name| name.len() + 3).sum::<usize>() <= 1024 {
        json!({"type":"string","enum":nodes.keys().collect::<Vec<_>>()})
    } else {
        json!({"type":"string","description":"Exact authorized node alias provided by the user. Ask if missing."})
    }
}

pub(crate) fn register(
    reg: &mut ToolRegistry,
    home: &Path,
    project: &Path,
    store: &ProjectStore,
    trust: String,
    expected: Option<&str>,
) -> Option<String> {
    let id = crate::home::project_id(project).ok()?;
    let hub = Registry::open(home, false).ok()?.project(&id).ok()?;
    let nodes: BTreeMap<_, _> = hub
        .status()
        .into_iter()
        .filter_map(|s| {
            let grant = hub.authorization(&s.name, &id, &trust)?.to_owned();
            Some((s.name, (s.binding, grant)))
        })
        .collect();
    if nodes.is_empty() {
        return None;
    }
    // Sorted aliases, pinned identities and per-grant nonces bind a resumed
    // approval to the grant the owner actually saw. Never send these to a model.
    let bytes = serde_json::to_vec(&(&id, &trust, &nodes)).ok()?;
    let digest = blake3::hash(&bytes).to_hex().to_string();
    if expected.is_some_and(|v| v != digest) {
        return None;
    }
    let operations = [
        "report",
        "listeners_once",
        "listeners_weekly",
        "security_updates_once",
        "security_updates_daily",
    ];
    let parameters = json!({
        "type":"object",
        "properties":{
            "node":alias_schema(&nodes),
            "action":{"type":"string","enum":operations}
        },
        "required":["node","action"],"additionalProperties":false
    });
    let spec = ToolSpec {
        schema: ToolSchema {
            name: NAME.into(),
            description: concat!(
                "Manage a named, owner-authorized node. report shows schedules, local TCP listener changes ",
                "and update reports. listeners checks only the node itself. security_updates installs Windows ",
                "security updates without reboot. A queued task has not executed yet. ",
                "Request only actions explicitly asked for by the user."
            ).into(),
            parameters,
        },
        class: EffectClass::NonIdempotent,
        kind: ToolKind::Exec,
        approval: Approval::Always,
        risk: RiskClass::Irreversible,
        roles: vec![RunRole::Top],
        min_tier: Tier::Standard,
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
    };
    if reg.register(Arc::new(Task { spec, scope })).is_err() {
        tracing::warn!("повтор имени инструмента Оператора");
        return None;
    }
    Some(digest)
}

#[test]
fn large_grant_sets_do_not_fill_the_model_context() {
    let mut nodes = BTreeMap::new();
    nodes.insert("lab".to_string(), ("pin".to_string(), "grant".to_string()));
    assert_eq!(alias_schema(&nodes)["enum"], json!(["lab"]));
    for n in 1..=5000 {
        nodes.insert(format!("lab-{n}"), Default::default());
    }
    let schema = alias_schema(&nodes);
    assert!(schema.get("enum").is_none());
    assert!(schema.to_string().len() < 200);
}
