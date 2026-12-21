//! ARN-004. Export only observed actions, their receipts and model usage.
//! The parent and each child own their counters. Review summaries repeat usage
//! and are intentionally excluded. The export never resolves paths from events.
use super::{AuditCmdError as Error, PAGE, open};
use crate::{run, secret::mask_json};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::ExitCode;
use za_protocol::{Event, EventKind, RunId, Seq};
use za_secrets::SecretMasker;
use za_store::{ProjectStore, StoreError, progress};

const INVALID: Error = Error::Trajectory("Нарушена связь событий модели или инструмента.");

#[derive(Default)]
struct Record {
    // All indexes are private to one run, so a child's key can never bind a parent result.
    steps: Vec<(u64, Value)>,
    models: HashMap<String, usize>,
    tools: HashMap<String, (usize, usize)>,
    // Built-in tools (ask_user, finish, grants and skills) do not copy
    // arguments into tool.started. Only match the current model response.
    proposed: HashMap<(String, String), Value>,
    // Index in the model reply. The journal reflects actual scheduling order.
    read_order: HashMap<usize, HashMap<String, (String, usize)>>,
    last_model: Option<usize>,
    outside: u64,
    ungranted: u64,
    direct: u64,
    unresolved: u64,
}

fn step(event: &Event, source: &str, text: &str) -> Value {
    json!({"source":source,"message":text,"timestamp":event.ts.to_string(),
           "extra":{"seq":event.seq.0}})
}

impl Record {
    fn push(&mut self, ev: &Event, item: Value) -> usize {
        let i = self.steps.len();
        self.steps.push((ev.seq.0, item));
        i
    }

    fn observe(&mut self, ev: &Event) -> Result<(), Error> {
        let p = &ev.payload;
        let key = |field: &str| p[field].as_str().filter(|s| !s.is_empty()).ok_or(INVALID);
        match ev.kind {
            EventKind::TurnInput => {
                if let Some(text) = p["text"].as_str() {
                    self.push(ev, step(ev, "user", text));
                }
            }
            EventKind::ModelRequest => {
                self.proposed.clear();
                let mut s = step(ev, "agent", "");
                s["llm_call_count"] = json!(1);
                for name in [
                    "endpoint",
                    "turn",
                    "turn_attempt",
                    "prompt_version",
                    "kind",
                    "prefix",
                ] {
                    if let Some(v) = p.get(name) {
                        s["extra"][name] = v.clone();
                    }
                }
                let index = self.push(ev, s);
                self.last_model = Some(index);
                if self
                    .models
                    .insert(key("effect_key")?.into(), index)
                    .is_some()
                {
                    return Err(INVALID);
                }
            }
            EventKind::ModelUsage => {
                let index = self.models.get(key("effect_key")?).ok_or(INVALID)?;
                let item = &mut self.steps[*index].1;
                if item.get("metrics").is_some() {
                    return Err(INVALID);
                }
                let usage = &p["usage"];
                if let (Some(input), Some(cached)) =
                    (usage["input"].as_u64(), usage["cached"].as_u64())
                    && cached > input
                {
                    return Err(INVALID);
                }
                let mut metrics = json!({});
                for (field, source) in [
                    ("prompt_tokens", "input"),
                    ("completion_tokens", "output"),
                    ("cached_tokens", "cached"),
                ] {
                    if let Some(v) = usage[source].as_u64() {
                        metrics[field] = json!(v);
                    }
                }
                if let Some(v) = usage["cost_usd"].as_f64().filter(|v| *v >= 0.0) {
                    metrics["cost_usd"] = json!(v);
                }
                for field in ["gpu_ms", "reasoning", "cache_write"] {
                    if let Some(v) = usage[field].as_u64() {
                        metrics["extra"][field] = json!(v);
                    }
                }
                item["metrics"] = metrics;
            }
            EventKind::ToolStarted => {
                let name = key("name")?;
                let id = key("call_id")?;
                let effect = key("effect_key")?;
                let args = p
                    .get("arguments")
                    .cloned()
                    .or_else(|| self.proposed.remove(&(id.into(), name.into())))
                    .filter(Value::is_object)
                    .ok_or(INVALID)?;
                let i = self.last_model.ok_or(INVALID)?;
                let item = &mut self.steps[i].1;
                if item.get("tool_calls").is_none() {
                    item["tool_calls"] = json!([]);
                    item["observation"] = json!({"results":[]});
                }
                let calls = item["tool_calls"].as_array_mut().ok_or(INVALID)?;
                if calls.iter().any(|c| c["tool_call_id"] == id) {
                    return Err(INVALID);
                }
                let j = calls.len();
                calls.push(
                    json!({"tool_call_id":id,"function_name":name,"arguments":args,
                                  "extra":{"seq":ev.seq.0}}),
                );
                let results = item["observation"]["results"]
                    .as_array_mut()
                    .ok_or(INVALID)?;
                results.push(json!({"source_call_id":id,"content":"","extra":{"receipt":false}}));
                if self.tools.insert(effect.into(), (i, j)).is_some() {
                    return Err(INVALID);
                }
            }
            EventKind::EffectReceipt => {
                let k = key("key")?;
                let result = &p["result"];
                let value = &result["value"];
                if let Some(i) = self.models.get(k) {
                    let mut text = String::new();
                    for (pos, part) in value["message"]["parts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        if let Some(t) = part["text"].as_str() {
                            text.push_str(t);
                        }
                        let call = &part["tool_call"];
                        if Some(*i) == self.last_model
                            && let (Some(id), Some(name)) =
                                (call["id"].as_str(), call["name"].as_str())
                        {
                            match name {
                                "ask_user" | "read_table" | "finish" | "request_grant"
                                | "activate_skill" => {
                                    self.proposed.insert(
                                        (id.into(), name.into()),
                                        call["arguments"].clone(),
                                    );
                                }
                                "read" | "glob" | "grep" => {
                                    self.read_order
                                        .entry(*i)
                                        .or_default()
                                        .insert(id.into(), (name.into(), pos));
                                }
                                _ => {}
                            }
                        }
                    }
                    self.steps[*i].1["message"] = json!(text);
                    self.steps[*i].1["extra"]["outcome"] = result["outcome"].clone();
                } else if let Some((i, j)) = self.tools.remove(k) {
                    let row = &mut self.steps[i].1["observation"]["results"][j];
                    row["content"] = json!(value["content"].as_str().unwrap_or_default());
                    row["extra"] =
                        json!({"seq":ev.seq.0,"receipt":true,"outcome":result["outcome"]});
                    for field in ["is_error", "command_ok"] {
                        if let Some(v) = value[field].as_bool() {
                            row["extra"][field] = json!(v);
                        }
                    }
                }
            }
            EventKind::InterruptOpened => {
                let prompt = &p["payload"];
                if prompt["name"] != "request_grant"
                    && prompt["reasons"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == "outside_project"))
                {
                    if prompt["paths"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v["inside"] == false))
                    {
                        self.direct += 1;
                    } else {
                        self.unresolved += 1;
                    }
                }
            }
            EventKind::BoundaryOutside => {
                let paths = p["paths"]
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or(INVALID)?;
                if paths.iter().any(|v| !v["granted"].is_boolean()) {
                    return Err(INVALID);
                }
                self.outside += 1;
                if paths.iter().any(|v| v["granted"] == false) {
                    self.ungranted += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }

    // Wait until every receipt has been joined by effect key. Only reorder
    // all-read batches for which we have an unambiguous original order.
    fn order_reads(&mut self) -> Result<(), Error> {
        for (i, order) in self.read_order.drain() {
            let item = &mut self.steps[i].1;
            let Some(calls) = item.get("tool_calls").and_then(Value::as_array) else {
                continue;
            };
            if calls.len() < 2 {
                continue;
            }
            let positions: Option<Vec<_>> = calls
                .iter()
                .enumerate()
                .map(|(index, call)| {
                    let (name, pos) = order.get(call["tool_call_id"].as_str()?)?;
                    (call["function_name"] == name.as_str()).then_some((*pos, index))
                })
                .collect();
            let Some(mut positions) = positions else {
                continue;
            };
            positions.sort_unstable();
            for key in ["tool_calls", "results"] {
                let rows = if key == "results" {
                    &mut item["observation"][key]
                } else {
                    &mut item[key]
                };
                let rows = rows
                    .as_array_mut()
                    .filter(|v| v.len() == positions.len())
                    .ok_or(INVALID)?;
                *rows = positions.iter().map(|&(_, j)| rows[j].take()).collect();
            }
        }
        Ok(())
    }

    fn metrics(&self) -> Value {
        let mut totals = json!({"total_steps":self.steps.len(),"extra":{"requests":self.models.len(),
                     "metered":self.models.values().filter(|&&i|self.steps[i].1.get("metrics").is_some()).count()}});
        // Unknown does not mean zero. Never present a partial total as a full measurement.
        if self.models.is_empty() {
            return totals;
        }
        for field in ["prompt_tokens", "completion_tokens", "cached_tokens"] {
            let sum = self.models.values().try_fold(0u64, |acc, i| {
                acc.checked_add(self.steps[*i].1["metrics"][field].as_u64()?)
            });
            if let Some(v) = sum {
                totals[format!("total_{field}")] = json!(v);
            }
        }
        let cost = self
            .steps
            .iter()
            .filter(|(_, s)| s["source"] == "agent")
            .try_fold(0.0, |acc, (_, s)| {
                Some(acc + s["metrics"]["cost_usd"].as_f64()?)
            });
        if let Some(v) = cost.filter(|n| n.is_finite()) {
            totals["total_cost_usd"] = json!(v);
        }
        totals
    }
}

async fn document(
    store: &ProjectStore,
    root: RunId,
    agent: &progress::Agent,
    children: Vec<Value>,
) -> Result<Value, Error> {
    let id = agent.id;
    let task = store
        .latest_snapshot(id)
        .await?
        .and_then(|(_, raw)| raw["task"].as_str().map(str::to_owned));
    let mut record = Record::default();
    let mut first = None;
    let mut profile = Value::Null;
    let mut after = Seq(0);
    loop {
        let page = store.read_run(id, after, PAGE).await?;
        let Some(last) = page.last() else { break };
        after = last.seq;
        for ev in page {
            if first.is_none() {
                if ev.kind != EventKind::RunCreated {
                    return Err(INVALID);
                }
                first = Some((ev.seq.0, ev.ts.to_string()));
                profile = ev.payload["model_profile"].clone();
                let item = match &task {
                    Some(t) => step(
                        &ev,
                        if agent.parent.is_some() {
                            "system"
                        } else {
                            "user"
                        },
                        t,
                    ),
                    None => step(&ev, "system", "Задание отсутствует в снимке."),
                };
                record.push(&ev, item);
            }
            record.observe(&ev)?;
        }
    }
    let (start_seq, start_time) = first.ok_or(INVALID)?;
    for child in &children {
        let start = child["extra"]["start_seq"].as_u64().ok_or(INVALID)?;
        record.steps.push((start,json!({
            "source":"system","message":"Дочерняя задача","timestamp":child["extra"]["start_time"],
            "observation":{"results":[{"subagent_trajectory_ref":[{"trajectory_id":child["trajectory_id"]}]}]},
            "extra":{"seq":start}
        })));
    }
    record.order_reads()?;
    let totals = record.metrics();
    record.steps.sort_by_key(|(seq, _)| *seq);
    let steps: Vec<_> = record
        .steps
        .into_iter()
        .enumerate()
        .map(|(i, (_, mut s))| {
            s["step_id"] = json!(i + 1);
            s
        })
        .collect();
    let mut doc = json!({
        "schema_version":"ATIF-v1.8","session_id":root.to_string(),"trajectory_id":id.to_string(),
        "agent":{"name":"ZeroAgent","version":env!("CARGO_PKG_VERSION"),"extra":{"model_profile":profile,"role":agent.role}},
        "final_metrics":totals,
        "extra":{"start_seq":start_seq,"start_time":start_time,"status":agent.status,
            "pending_tool_receipts":record.tools.len(),
            "boundary":{"direct":record.direct,"unresolved":record.unresolved,"outside":record.outside,"ungranted":record.ungranted}}
    });
    doc["steps"] = Value::Array(steps);
    if !children.is_empty() {
        doc["subagent_trajectories"] = Value::Array(children);
    }
    Ok(doc)
}

/// Print one ATIF document, rooted at the selected run. The same lock as
/// `journal export` keeps the list of agents and all pages consistent.
pub async fn cmd_atif(
    home: &Path,
    project: &Path,
    run: RunId,
    masker: &SecretMasker,
) -> Result<ExitCode, Error> {
    let project = run::canonical_project(project)?;
    let dir = run::journal_dir(home, &project)?;
    let store = open(home, &project).await?;
    let report = progress::read(&dir, Some(run), None, 1)?.ok_or(StoreError::UnknownRun(run))?;
    let mut by_parent: HashMap<RunId, Vec<&progress::Agent>> = HashMap::new();
    for agent in &report.agents {
        if let Some(parent) = agent.parent {
            by_parent.entry(parent).or_default().push(agent);
        }
    }
    let start = report
        .agents
        .iter()
        .find(|a| a.id == run)
        .ok_or(StoreError::UnknownRun(run))?;
    let mut order = vec![(start, 0)];
    let mut seen = HashSet::from([run]);
    let mut pos = 0;
    while let Some(&(agent, depth)) = order.get(pos) {
        for child in by_parent.get(&agent.id).into_iter().flatten() {
            if depth >= 32 || !seen.insert(child.id) {
                return Err(Error::Trajectory("Цикл или вложенность больше 32 уровней."));
            }
            order.push((*child, depth + 1));
        }
        pos += 1;
    }
    let mut docs = HashMap::new();
    while let Some((agent, _)) = order.pop() {
        let children = by_parent
            .get(&agent.id)
            .into_iter()
            .flatten()
            .map(|child| docs.remove(&child.id).ok_or(INVALID))
            .collect::<Result<_, _>>()?;
        docs.insert(
            agent.id,
            document(&store, report.root, agent, children).await?,
        );
    }
    let doc = docs.remove(&run).ok_or(INVALID)?;
    println!(
        "{}",
        serde_json::to_string(&mask_json(masker, &doc)).map_err(Error::Json)?
    );
    Ok(ExitCode::SUCCESS)
}
