//! Один план на запуск. Сетевой эффект возможен только для явно связанной
//! задачи и проходит тем же путём, что и обычная запись в память.
use super::*;
use za_core::PlanNotice;
use za_protocol::{Actor, EventKind, NewEvent};
use za_secrets::MaskCell;
use za_store::ProjectStore;

const PLAN: &str = "plan_update";
const REPORT: &str = "report_progress";
const STORE: &str = "cannot read or save local progress";
const CONFLICT: &str = "task changed or inactive; read it before reconciling the plan";
const LINK: &str =
    "use task k:id with current rev from memory, or omit task and rev for local steps";
const STATUS: &str = "expected pending, completed or one in_progress";

struct PlanError(PlanNotice, String);

impl From<&str> for PlanError {
    fn from(message: &str) -> Self {
        Self(
            match message {
                STORE => PlanNotice::Storage,
                CONFLICT => PlanNotice::TaskChanged,
                LINK => PlanNotice::InvalidLink,
                _ => PlanNotice::Unavailable,
            },
            message.into(),
        )
    }
}

pub fn local_planning(store: ProjectStore, mask: Arc<MaskCell>) -> Capability {
    Capability {
        name: "planning".into(),
        tools: tools(store, mask, None),
        ..Default::default()
    }
}

struct Planner {
    store: ProjectStore,
    mask: Arc<MaskCell>,
    rt: Option<Arc<Runtime>>,
    lock: tokio::sync::Mutex<()>,
}

struct PlanningTool {
    planner: Arc<Planner>,
    spec: ToolSpec,
    plan: bool,
}

pub(super) fn tools(
    store: ProjectStore,
    mask: Arc<MaskCell>,
    rt: Option<Arc<Runtime>>,
) -> Vec<Arc<dyn Tool>> {
    let linked = rt
        .as_ref()
        .is_some_and(|r| matches!(r.access, Some((_, true))));
    let planner = Arc::new(Planner {
        store,
        mask,
        rt,
        lock: tokio::sync::Mutex::new(()),
    });
    [true, false]
        .into_iter()
        .map(|plan| {
            Arc::new(PlanningTool {
                planner: planner.clone(),
                spec: spec(plan, linked),
                plan,
            }) as Arc<dyn Tool>
        })
        .collect()
}

pub(super) fn spec(plan: bool, linked: bool) -> ToolSpec {
    let schema = if plan {
        let mut props = json!({
            "items":{"type":"array","items":{"type":"object","properties":{
                "step":{"type":"string"},
                "status":{"enum":["pending","in_progress","completed"],"type":"string"}
            },"required":["step","status"]}}
        });
        if linked {
            props["task"] = json!({"type":"string"});
            props["rev"] = json!({"type":"integer"});
        }
        let description = if linked {
            "Send the full plan. Keep unfinished step names verbatim, even when completing them. Put findings in report_progress. Omit task and rev unless linking a memory task (k:id + current rev) to sync next_step."
        } else {
            "Send the full plan. Keep unfinished step names verbatim, even when completing them. Put findings in report_progress."
        };
        ToolSchema {
            name: PLAN.into(),
            description: description.into(),
            parameters: json!({"type":"object","properties":props,"required":["items"]}),
        }
    } else {
        ToolSchema {
            name: REPORT.into(),
            description: "Record milestone. Omit blocked unless work cannot proceed. Ask the user for required decisions via ask_user when available.".into(),
            parameters: json!({"type":"object","properties":{
                "done":{"type":"string"},"next":{"type":"string"},"blocked":{"type":"string"}
            },"required":["done","next"]}),
        }
    };
    ToolSpec {
        schema,
        class: EffectClass::Idempotent,
        kind: ToolKind::Control,
        approval: Approval::Mode,
        risk: RiskClass::Read,
        roles: if plan {
            vec![RunRole::Top, RunRole::Orchestrator]
        } else {
            vec![RunRole::Top, RunRole::Orchestrator, RunRole::Worker]
        },
        min_tier: if plan { Tier::Small } else { Tier::Standard },
        timeout: Duration::from_secs(40),
        output_limit: Some(1024),
        tainted: false,
    }
}

impl Tool for PlanningTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        self.call_in_run(
            args,
            cx,
            None,
            RunFacts {
                untrusted: true,
                ..Default::default()
            },
        )
    }
    fn call_in_run(
        &self,
        mut args: Value,
        cx: ToolCx,
        _basis: Option<String>,
        facts: RunFacts,
    ) -> BoxFuture<'static, ToolOutput> {
        let planner = self.planner.clone();
        let plan = self.plan;
        Box::pin(async move {
            let start = Instant::now();
            let mask = planner.mask.current();
            mask_value(&mask, &mut args);
            if !plan && fold_progress_lines(&mut args) {
                mask_value(&mask, &mut args);
            }
            let mut effect = MemoryEffect::default();
            let result = planner.record(plan, args, &cx, &facts, &mut effect).await;
            let mut out = match result {
                Ok((text, notice)) => ToolOutput {
                    plan_notice: notice,
                    ..ToolOutput::ok(mask.mask(&text).into_owned())
                },
                Err(PlanError(code, text)) => ToolOutput {
                    plan_notice: plan.then_some(code),
                    ..ToolOutput::error(mask.mask(&text).into_owned())
                },
            };
            if !effect.op.is_empty() {
                if effect.outcome.is_empty() {
                    effect.outcome = "refused".into();
                }
                effect.ms = start.elapsed().as_millis() as u64;
                out.memory = Some(Box::new(effect));
            }
            out
        })
    }
}

const FIELD_LIMIT: usize = 1024;

/// Short progress summaries can span lines. Keep journal fields on one
/// line without accepting oversized input, other controls or extra fields.
/// Plan step labels are compared verbatim and never pass through here.
fn fold_progress_lines(args: &mut Value) -> bool {
    let mut changed = false;
    for key in ["done", "next", "blocked"] {
        if let Some(Value::String(s)) = args.get_mut(key)
            && s.len() <= FIELD_LIMIT
            && s.contains(['\r', '\n', '\t'])
        {
            *s = s.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
            changed = true;
        }
    }
    changed
}

fn field<'a>(v: &'a Value, key: &str, empty: bool) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| {
            s.len() <= FIELD_LIMIT
                && (empty || !s.trim().is_empty())
                && !s.chars().any(char::is_control)
        })
        .ok_or_else(|| format!("invalid {key}: use one short line"))
}

fn validate_steps(args: &Value, plan: bool) -> Result<(), String> {
    let m = args.as_object().ok_or("expected object")?;
    if !plan {
        if m.keys()
            .any(|k| !matches!(k.as_str(), "done" | "next" | "blocked"))
        {
            return Err("unexpected progress field".into());
        }
        field(args, "done", false)?;
        field(args, "next", true)?;
        if m.contains_key("blocked") {
            field(args, "blocked", true)?;
        }
        return Ok(());
    }
    if m.keys()
        .any(|k| !matches!(k.as_str(), "items" | "task" | "rev"))
    {
        return Err("unexpected plan field".into());
    }
    let items = args["items"]
        .as_array()
        .filter(|a| (1..=24).contains(&a.len()))
        .ok_or("expected 1..24 steps")?;
    let mut titles = std::collections::BTreeSet::new();
    let mut active = false;
    for item in items {
        let title = field(item, "step", false)?.trim();
        if !titles.insert(title) || item.as_object().is_none_or(|m| m.len() != 2) {
            return Err("use unique steps with only step and status".into());
        }
        match item["status"].as_str() {
            Some("pending" | "completed") => {}
            Some("in_progress") if !active => active = true,
            _ => return Err(STATUS.into()),
        }
    }
    Ok(())
}

// Some models add a human-readable task title to an ordinary local plan.
// Never infer a memory target or silently replace an existing link.
fn normalize_link(args: &mut Value, old: &Value) -> Result<Option<PlanNotice>, PlanError> {
    let Some(value) = args.get("task") else {
        return if args.get("rev").is_some() {
            Err(LINK.into())
        } else {
            Ok(None)
        };
    };
    let task = value.as_str().ok_or(LINK)?;
    if args.get("rev").is_some() {
        if !matches!(reference(task), Ok(("k", _))) || args["rev"].as_i64().is_none_or(|n| n < 1) {
            return Err(LINK.into());
        }
        return Ok(None);
    }
    if old.get("task").is_some() || old.get("rev").is_some() {
        return Err(PlanError(
            PlanNotice::ExistingLink,
            "plan already linked; omit task and rev to keep the current link".into(),
        ));
    }
    if task.len() > 1024
        || task.contains([':', '：'])
        || task.chars().any(char::is_control)
        || task
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_alphabetic))
            .take(2)
            .count()
            < 2
        || task
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 26)
    {
        return Err(LINK.into());
    }
    args.as_object_mut().ok_or(LINK)?.remove("task");
    Ok(Some(PlanNotice::LocalTitle))
}

fn next_step<'a>(previous: &Value, current: &'a Value) -> Option<&'a str> {
    let old = previous["items"].as_array()?;
    let items = current["items"].as_array()?;
    let advanced = items.iter().any(|i| {
        i["status"] == "completed"
            && old
                .iter()
                .any(|p| p["step"] == i["step"] && p["status"] != "completed")
    });
    if !advanced {
        return None;
    }
    items
        .iter()
        .find(|i| i["status"] == "in_progress")
        .or_else(|| items.iter().find(|i| i["status"] == "pending"))
        .and_then(|i| i["step"].as_str())
}

// Контракт za_agent::quality::plan_sha256. Сверяем локально до первого
// обращения к связанной задаче. Статусы могут меняться, порядок и имена нет.
fn approved_steps(turn: &Value, items: &[Value]) -> bool {
    use sha2::{Digest, Sha256};
    if turn["goal"] != true || turn["plan"]["approved"] == false {
        return true;
    }
    let Some(steps) = items
        .iter()
        .map(|i| i["step"].as_str())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Ok(bytes) = serde_json::to_vec(&steps) else {
        return false;
    };
    turn["plan"]["approved"] == true
        && turn["plan"]["sha256"] == format!("{:x}", Sha256::digest(bytes))
}

impl Planner {
    async fn record(
        &self,
        plan: bool,
        mut args: Value,
        cx: &ToolCx,
        facts: &RunFacts,
        e: &mut MemoryEffect,
    ) -> Result<(String, Option<PlanNotice>), PlanError> {
        validate_steps(&args, plan).map_err(|text| {
            PlanError(
                if text == STATUS {
                    PlanNotice::InvalidStatus
                } else {
                    PlanNotice::InvalidSteps
                },
                text,
            )
        })?;
        let _lock = self.lock.lock().await;
        let kind = if plan {
            EventKind::PlanUpdated
        } else {
            EventKind::ProgressReported
        };
        let previous = self
            .store
            .latest_event(cx.run, kind.clone())
            .await
            .map_err(|_| STORE)?;
        let old = previous
            .as_ref()
            .map(|evt| &evt.payload)
            .unwrap_or(&Value::Null);
        if old["effect_key"] == cx.effect_key.0 {
            return Ok(("already recorded".into(), None));
        }
        let mut reply = "progress recorded".to_owned();
        let mut notice = None;
        if plan {
            notice = normalize_link(&mut args, old)?;
            if let Some(task) = old["task"].as_str() {
                if args.get("task").is_some() && args["task"] != task {
                    return Err(PlanError(
                        PlanNotice::ExistingLink,
                        "plan already linked to another task".into(),
                    ));
                }
                if args.get("task").is_none() {
                    args["task"] = old["task"].clone();
                    args["rev"] = old["rev"].clone();
                    // Принимаем квитанцию автозаписи только для этой версии
                    // плана. Явно переданный rev модель должна сверить сама.
                    if let Some(sync) = self
                        .store
                        .latest_event(cx.run, EventKind::PlanSynced)
                        .await
                        .map_err(|_| STORE)?
                        && sync.actor == Actor::Runtime
                        && sync.payload["task"] == task
                        && previous
                            .as_ref()
                            .is_some_and(|p| sync.payload["plan_seq"] == p.seq.0)
                    {
                        args["rev"] = sync.payload["rev"].clone();
                    }
                }
            }
            let items = args["items"].as_array().ok_or(STORE)?;
            let count = items.iter().filter(|i| i["status"] == "completed").count();
            reply = format!("plan {count}/{}", items.len());
            if notice == Some(PlanNotice::LocalTitle) {
                reply.push_str(
                    ". Saved local plan only. Title ignored. Omit task and rev on updates.",
                );
            }
            if let Some(task) = args["task"].as_str() {
                let rt = self.rt.as_ref().ok_or(UNAVAILABLE)?;
                if !matches!(rt.access, Some((_, true))) {
                    return Err(OUTSIDE.into());
                }
                e.op = "plan_link".into();
                let turn = self
                    .store
                    .latest_event(cx.run, EventKind::TurnStarted)
                    .await
                    .map_err(|_| STORE)?
                    .ok_or(STORE)?;
                if turn.actor != Actor::Runtime
                    || turn.tainted
                    || !approved_steps(&turn.payload, items)
                {
                    e.warnings.push("plan_changed".into());
                    return Err(PlanError(
                        PlanNotice::PlanChanged,
                        "linked plan differs from approved steps; restore all labels in order"
                            .into(),
                    ));
                }
                let target = rt
                    .target(task, true)
                    .await
                    .map_err(|text| PlanError(PlanNotice::Unavailable, text))?;
                if target["rev"] != args["rev"] || target["status"] != "in_progress" {
                    return Err(CONFLICT.into());
                }
                if let Some(next) = next_step(old, &args) {
                    let patch =
                        json!({"id":task,"action":"status","rev":args["rev"],"next_step":next});
                    let text = rt.execute(PATCH, patch, cx, facts, e).await.map_err(
                        |Refused(code, text)| {
                            e.refusal = Some(code);
                            PlanError(PlanNotice::Unavailable, text)
                        },
                    )?;
                    reply.push_str(&format!(", {text}"));
                    if let Some(rev) = e.rev {
                        args["rev"] = json!(rev);
                    }
                } else {
                    e.outcome = "read".into();
                    e.task_revs
                        .insert(task.to_owned(), args["rev"].as_u64().ok_or(CONFLICT)?);
                }
            }
            args["completed"] = json!(count);
        }
        args["effect_key"] = json!(cx.effect_key.0);
        self.store
            .append_durable(NewEvent {
                run_id: cx.run,
                parent_seq: None,
                actor: Actor::Model,
                kind,
                tainted: facts.untrusted,
                payload: args,
            })
            .await
            .map_err(|_| STORE)?;
        Ok((reply, notice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_accepts_line_breaks_but_retains_bounds_and_control_checks() {
        let mut v = json!({"done":"A\r\nB\nC","next":"ещё\tшаг","blocked":"no\rissue"});
        assert!(fold_progress_lines(&mut v));
        assert_eq!(
            v,
            json!({"done":"A B C","next":"ещё шаг","blocked":"no issue"})
        );
        assert!(!fold_progress_lines(&mut v));
        assert!(validate_steps(&v, false).is_ok());
        for done in ["\r\n\t".to_owned(), "x\n\u{1b}".into(), "x\r\n".repeat(342)] {
            let mut v = json!({"done":done,"next":""});
            fold_progress_lines(&mut v);
            assert!(validate_steps(&v, false).is_err());
        }
        let plan = json!({"items":[{"step":"A\nB","status":"pending"}]});
        assert!(validate_steps(&plan, true).is_err());
    }

    #[test]
    fn title_only_is_local_without_an_existing_link() {
        let link = json!({"task": format!("k:{}", "A".repeat(26)), "rev": 4});
        let mut explicit = link.clone();
        assert!(matches!(
            normalize_link(&mut explicit, &Value::Null),
            Ok(None)
        ));
        assert_eq!(explicit, link);
        let mut title = json!({"task":"Сверить список глав", "items":[]});
        let original = title.clone();
        assert!(matches!(
            normalize_link(&mut title, &link),
            Err(PlanError(PlanNotice::ExistingLink, _))
        ));
        assert_eq!(title, original);
        assert!(matches!(
            normalize_link(&mut title, &Value::Null),
            Ok(Some(PlanNotice::LocalTitle))
        ));
        assert_eq!(title, json!({"items":[]}));
        assert!(matches!(normalize_link(&mut title, &link), Ok(None)));
        for mut invalid in [
            json!({"task": link["task"]}),
            json!({"task": link["task"], "rev":0}),
            json!({"task": "k:broken id"}),
            json!({"task": "task title", "rev":1}),
            json!({"task": format!("task {}", "A".repeat(26))}),
            json!({"task": "one\ntwo"}),
            json!({"task": "  "}),
            json!({"task": null}),
            json!({"task": 7}),
            json!({"rev":4}),
        ] {
            let before = invalid.clone();
            assert!(matches!(
                normalize_link(&mut invalid, &Value::Null),
                Err(PlanError(PlanNotice::InvalidLink, _))
            ));
            assert_eq!(invalid, before);
        }
    }

    #[test]
    fn own_steps_only_and_one_current() {
        let mut args =
            json!({"items":[{"step":"A","status":"in_progress"},{"step":"B","status":"pending"}]});
        assert!(validate_steps(&args, true).is_ok());
        let old = args.clone();
        assert!(next_step(&old, &args).is_none());
        args["items"][1]["status"] = json!("in_progress");
        assert!(validate_steps(&args, true).is_err());
        args["items"][0]["status"] = json!("completed");
        assert_eq!(next_step(&old, &args), Some("B"));
        assert!(next_step(&args, &args).is_none());
        args["run"] = json!("foreign");
        assert!(validate_steps(&args, true).is_err());
        assert!(validate_steps(&json!({"done":"ok","next":"","agent":"other"}), false).is_err());
    }
}
