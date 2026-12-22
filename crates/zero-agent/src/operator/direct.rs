//! Explicit human requests for a managed node. No project grants are created.
//! Resolve against the local registry, pin the enrolled identity and capabilities,
//! then recheck them inside the queue transaction after each approval.
use super::{
    Controller, Error, Registry,
    fleet::{self, Args, Members},
    tool::NAME,
};
use crate::interactive::copy;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};
use za_core::{
    Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry, ToolSchema,
    ToolSpec,
};
use za_protocol::{EffectClass, RunRole, Tier};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    One(String),
    Project,
    Unclear,
}

// Only parse the new human message. A follow-up may keep the destination
// of an isolated conversation. It never inherits a permission or approval.
pub(crate) fn route(task: &str) -> Option<Route> {
    static ONE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix)\b(?:
                на\s+(?:узле|сервере|хосте)
                |узел|узла
                |(?:сервер|сервера|хост|хоста)\s+(?:с\s+меткой|по\s+метке)
                |(?:on|to|of)\s+(?:the\s+)?(?:node|host|server)
                |(?:check|update|upgrade|restart|reboot|inspect)\s+(?:the\s+)?node
                |node:
            ):?\s+(?:(?:с\s+(?:меткой|именем)|по\s+метке|tagged|named|with\s+tag)\s+)?[«"'“\x60@]?([a-z0-9_-]+)\b"#,
        )
        .unwrap()
    });
    static GROUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)\b(?:
                на\s+(?:(?:всех|выбранных|внешних|локальных)\s+)?(?:узлах|серверах|хостах)
                |(?:все|всех|группу)\s+(?:узлы|узлов|серверы|серверов|хосты|хостов)
                |(?:all|on|across)\s+(?:the\s+)?(?:all\s+)?(?:(?:project|linux|windows|debian|ubuntu)\s+)?(?:nodes|servers|hosts)
            )\b",
        ).unwrap()
    });
    let group = GROUP.is_match(task);
    let mut found = ONE.captures_iter(task);
    let Some(first) = found.next() else {
        return group.then_some(Route::Project);
    };
    let name = first.get(1)?;
    let target = name.as_str().to_ascii_lowercase();
    if matches!(
        target.as_str(),
        "dependencies" | "modules" | "version" | "packages" | "npm"
    ) && first[0].to_ascii_lowercase().contains("node ")
    {
        return group.then_some(Route::Project);
    }
    if group
        || found.next().is_some()
        || !za_operator::label(name.as_str())
        || task[name.end()..].starts_with(['/', '\\'])
        || task[name.end()..]
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
    {
        return Some(Route::Unclear);
    }
    Some(Route::One(target))
}

fn resolve(hub: &Controller, target: &str) -> Result<String, Error> {
    let mut name = None;
    for status in hub.status() {
        let matches = status.name.eq_ignore_ascii_case(target)
            || hub
                .details(&status.name)
                .is_some_and(|d| d.tags.iter().any(|tag| tag.eq_ignore_ascii_case(target)));
        if matches && name.replace(status.name).is_some() {
            return Err(Error::Name);
        }
    }
    name.ok_or(Error::Offline)
}

#[derive(Clone)]
struct Selection {
    home: PathBuf,
    target: String,
    name: String,
    version: String,
    nodes: Arc<Members>,
    security: bool,
}

impl Selection {
    fn parse(&self, value: &Value) -> Option<Args> {
        if !self.security && value["action"] == "security_updates_once" {
            return None;
        }
        let mut args = serde_json::from_value::<Args>(value.clone()).ok()?;
        if args.node.eq_ignore_ascii_case(&self.target)
            || args.node.eq_ignore_ascii_case(&self.name)
        {
            args.node.clone_from(&self.name);
            if args.direct_allowed(&self.nodes) {
                return Some(args);
            }
        }
        None
    }

    fn perform(&self, args: Args) -> Result<Value, Error> {
        let db = Registry::open(&self.home, false)?;
        let checked = |hub: &mut Controller| {
            let nodes = fleet::direct_member(hub, &self.name).ok_or(Error::Changed)?;
            if version(&self.target, &nodes, self.security)? != self.version {
                return Err(Error::Changed);
            }
            args.direct_run(hub, &nodes)
        };
        if args.read() {
            checked(&mut db.node(&self.name)?)
        } else {
            db.change(&self.name, checked)
        }
    }
}

fn version(target: &str, nodes: &Members, security: bool) -> Result<String, Error> {
    let role = if security {
        "direct-security-v1"
    } else {
        "direct-v1"
    };
    Ok(format!("direct:{}", fleet::digest(role, target, nodes)?))
}

struct Direct {
    spec: ToolSpec,
    selection: Selection,
}
impl Tool for Direct {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn approval_for(&self, args: &Value) -> Option<String> {
        let s = &self.selection;
        let action = s.parse(args)?.approval(&s.nodes)?;
        Some(if s.target.eq_ignore_ascii_case(&s.name) {
            action
        } else {
            format!("{} «{}» → {action}", copy("Tag", "Метка"), s.target)
        })
    }
    fn scope_denial(&self, args: &Value) -> Option<&'static str> {
        self.selection.parse(args).is_none().then_some("Outside the selected node or its allowed actions. Explain the limitation. Never switch to SSH.")
    }
    fn call(&self, args: Value, _cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let selection = self.selection.clone();
        Box::pin(async move {
            let result = tokio::task::spawn_blocking(move || {
                let args = selection.parse(&args).ok_or(Error::Job)?;
                selection.perform(args)
            })
            .await;
            match result {
                Ok(Ok(value)) => ToolOutput::ok(value.to_string()),
                _ => ToolOutput::error(
                    "Operator request not confirmed. Check the node in Settings. Do not retry automatically.",
                ),
            }
        })
    }
}

// Read only the requested alias into the schema. Recipes and reports are
// returned after approval. No address, SSH identity or credential is needed.
pub(crate) async fn register(
    home: &Path,
    target: &str,
    task: &str,
    expected: Option<&str>,
    reg: &mut ToolRegistry,
) -> Result<(String, String), &'static str> {
    let task = task.to_lowercase();
    let security = task.contains("безопасност") || task.contains("security");
    let (home, target) = (home.to_owned(), target.to_owned());
    let result = tokio::task::spawn_blocking(move || {
        if !super::CONTROLLER.exists(&home) {
            return Err(Error::Offline);
        }
        let db = Registry::open(&home, false)?;
        let hub = db.enrolled()?;
        let name = resolve(&hub, &target)?;
        let nodes = fleet::direct_member(&hub, &name).ok_or(Error::Offline)?;
        let version = version(&target, &nodes, security)?;
        let info = &hub.details(&name).ok_or(Error::Job)?.inventory;
        let mut actions = vec!["inventory", "report"];
        if info.listeners {
            actions.push("listeners_once")
        }
        if security && info.allows(za_operator::Kind::SecurityUpdates) {
            actions.push("security_updates_once")
        }
        if !info.recipes.is_empty() {
            actions.push("recipe_once")
        }
        Ok((
            Selection {
                home,
                target,
                name,
                version,
                nodes: Arc::new(nodes),
                security,
            },
            actions,
        ))
    })
    .await;
    let (selection, actions) = result.unwrap_or(Err(Error::Storage)).map_err(|e| match e {
        Error::Name => copy(
            "Several nodes match. Use the unique name shown in Settings → Nodes.",
            "Подходят несколько узлов. Укажите уникальное имя из «Настройки → Узлы».",
        ),
        Error::Offline => copy(
            "No enrolled node matches this name or tag. Check Settings → Nodes.",
            "Нет подключённого узла с таким именем или меткой. Проверьте «Настройки → Узлы».",
        ),
        _ => copy(
            "Cannot read the Operator registry.",
            "Не удалось прочитать реестр Оператора.",
        ),
    })?;
    if expected.is_some_and(|v| v != selection.version) {
        return Err(changed());
    }
    let mut names = vec![&selection.name];
    if selection.name != selection.target {
        names.push(&selection.target);
    }
    let spec = ToolSpec {
        schema: ToolSchema {
            name: NAME.into(),
            description: format!(
                "Use only this Operator for the requested node '{}', resolved to '{}'. Follow-ups refer to the same node. Recheck inventory for OS and permitted actions, even after an access change. Project access does not enable worker actions. security_updates=false means security patches are disabled. Neither inventory nor report (past jobs) checks for pending packages. No SSH, credentials, command text or local discovery. Use only a matching advertised recipe. Security patches alone cannot perform a full package upgrade. If unsupported explain what is missing. A chat message is never approval. Queued is not completed.",
                selection.target, selection.name
            ),
            parameters: json!({"type":"object","properties":{
                "node":{"type":"string","enum":names},
                "action":{"type":"string","enum":actions},
                "recipe":{"type":"string","description":"Exact advertised name, only for recipe_once"}
            },"required":["node","action"],"additionalProperties":false}),
        },
        class: EffectClass::NonIdempotent,
        kind: ToolKind::Remote,
        approval: Approval::Always,
        risk: RiskClass::Irreversible,
        roles: vec![RunRole::Top],
        min_tier: Tier::Small,
        timeout: Duration::from_secs(10),
        output_limit: Some(16384),
        tainted: true,
    };
    let version = selection.version.clone();
    let binding = selection.nodes[&selection.name].binding.clone();
    reg.register(Arc::new(Direct { spec, selection }))
        .map_err(|_| changed())?;
    Ok((version, binding))
}

pub(crate) fn changed() -> &'static str {
    copy(
        "The node or its permissions changed. Send a new request in chat.",
        "Узел или его разрешения изменились. Отправьте новый запрос в чат.",
    )
}

pub(crate) fn restrict(deps: &mut za_agent::LoopDeps) {
    let mut reg = ToolRegistry::default();
    if let Some(tool) = deps.tools.get(NAME) {
        reg.register(tool).expect("empty registry");
    } else {
        reg.withdraw(NAME, "Operator access must be checked in a new run.");
    }
    deps.tools = Arc::new(reg);
    deps.capabilities.clear();
    deps.checkpointer = None;
    deps.skills = None;
}

#[test]
fn explicit_targets_only() {
    for task in [
        "Обнови Debian на узле «Office-1», сохрани данные",
        "Check node office-1",
        "На узле с именем office-1 проверь отчёт",
        "На узле: office-1",
        "On node named office-1",
        "Run on the host tagged OFFICE-1",
        "Узла с меткой office-1 нет в списке",
    ] {
        assert_eq!(route(task), Some(Route::One("office-1".into())));
    }
    for task in [
        "Исправь обработку узлов в UI",
        "Update Node.js",
        "Update node dependencies",
        "Создай сервер на Node.js",
        "Перезапусти сервер bfg",
        "Fix server.rs",
        "Прочитай src/node.rs",
        "Покажи историю Git",
    ] {
        assert_eq!(route(task), None);
    }
    assert_eq!(route("На всех узлах с меткой office"), Some(Route::Project));
    assert_eq!(route("Check on all Debian nodes"), Some(Route::Project));
    assert_eq!(route("Inspect all project nodes"), Some(Route::Project));
    assert_eq!(
        route("Restart on node a and on node b"),
        Some(Route::Unclear)
    );
    assert_eq!(route("Проверь на узле app.example"), Some(Route::Unclear));
    assert_eq!(
        route("Обнови Debian и пакеты на узле photos, сохрани сервис"),
        Some(Route::One("photos".into()))
    );
}
