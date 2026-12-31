//! Settings for the current project. Never send TOML, arbitrary keys, paths, or URLs.
use super::{Code, Shared, check, profile::SETTINGS};
use crate::config::{self, PROJECT_CONFIG, ProjectConfig};
use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::path::Path;

use config::{AgentConfig, AppConfigError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod inventory;
mod policy;

// Only explicit scalar controls. The model port always creates a new, keyless
// loopback endpoint. Never accept URLs, credentials, policy rules or commands.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Ord, PartialOrd, PartialEq, Eq)]
enum Field {
    #[serde(rename = "ui.llama_port")]
    LlamaPort,
    #[serde(rename = "advisor.endpoint")]
    Advisor,
    #[serde(rename = "web.enabled")]
    Web,
    #[serde(rename = "web.search.provider")]
    Search,
    #[serde(rename = "web.robots")]
    Robots,
    #[serde(rename = "web.search.fallback")]
    Fallback,
    #[serde(rename = "web.search.registries")]
    Registries,
    #[serde(rename = "web.search.project_index")]
    ProjectIndex,
    #[serde(rename = "web.requests_per_minute")]
    Requests,
    #[serde(rename = "web.max_bytes")]
    Bytes,
    #[serde(rename = "skills.enabled")]
    Skills,
    #[serde(rename = "skills.max_entries")]
    Entries,
    #[serde(rename = "context.compact_at")]
    Compact,
    #[serde(rename = "context.prune_at")]
    Prune,
    #[serde(rename = "context.spill_share")]
    Spill,
    #[serde(rename = "context.table_replies")]
    Tables,
    #[serde(rename = "context.text_replies")]
    Text,
    #[serde(rename = "context.log_replies")]
    Logs,
    #[serde(rename = "context.read_history")]
    ReadHistory,
    #[serde(rename = "context.dialogue_history")]
    DialogueHistory,
    #[serde(rename = "context.tool_search")]
    ToolSearch,
    #[serde(rename = "budgets.run.tokens")]
    Tokens,
    #[serde(rename = "budgets.run.steps")]
    Steps,
    #[serde(rename = "budgets.run.gpu_ms")]
    Gpu,
    #[serde(rename = "budgets.run.duration_ms")]
    Time,
    #[serde(rename = "budgets.run.usd")]
    Cost,
    #[serde(rename = "resources.ram_reserve_mib")]
    Ram,
    #[serde(rename = "resources.ram_floor_mib")]
    RamFloor,
    #[serde(rename = "resources.vram_reserve_mib")]
    Vram,
    #[serde(rename = "resources.vram_floor_mib")]
    VramFloor,
    #[serde(rename = "resources.disk_margin_mib")]
    Disk,
    #[serde(rename = "resources.journal_low_mib")]
    Journal,
    #[serde(rename = "resources.cpu_busy_percent")]
    Cpu,
    #[serde(rename = "resources.cpu_busy_for_s")]
    Busy,
    #[serde(rename = "resources.hysteresis")]
    Hysteresis,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
struct Preferences(BTreeMap<Field, String>);

#[derive(Clone, Default)]
pub(super) struct Profile {
    values: Preferences,
    saved: Option<Vec<u8>>,
    broken: bool,
}

impl Profile {
    pub(super) fn open(home: &Path) -> Self {
        let saved = match SETTINGS.read(home) {
            Ok(None) => return Self::default(),
            Ok(Some(bytes)) => bytes,
            Err(_) => {
                return Self {
                    broken: true,
                    ..Self::default()
                };
            }
        };
        let valid = serde_json::from_slice::<Preferences>(&saved)
            .ok()
            .filter(|values| {
                base(home).is_some_and(|(mut cfg, _, _)| values.apply(&mut cfg).is_ok())
            });
        Self {
            broken: valid.is_none(),
            values: valid.unwrap_or_default(),
            saved: Some(saved),
        }
    }

    pub(super) fn apply(&self, cfg: &mut AgentConfig) -> Result<(), AppConfigError> {
        self.values.apply(cfg)
    }

    // Called with the session's current ready prompt locked, after validation.
    fn commit(&mut self, home: &Path, values: Preferences, remember: bool) -> Result<(), ()> {
        let saved = (remember && !values.0.is_empty())
            .then(|| serde_json::to_vec(&values))
            .transpose()
            .map_err(|_| ())?;
        SETTINGS.replace(home, self.saved.as_deref(), saved.as_deref())?;
        *self = Self {
            values,
            saved,
            broken: false,
        };
        Ok(())
    }
}

impl Preferences {
    pub(super) fn apply(&self, cfg: &mut AgentConfig) -> Result<(), AppConfigError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let invalid = || AppConfigError::Section {
            at: "UI".into(),
            reason: "проверьте значение и диапазон".into(),
        };
        for (field, raw) in &self.0 {
            if !matches!(field, Field::Advisor | Field::Search)
                && (raw.len() > 24
                    || (!matches!(raw.as_str(), "true" | "false")
                        && !raw.bytes().all(|b| b.is_ascii_digit() || b == b'.')))
            {
                return Err(invalid());
            }
            macro_rules! number {
                ($t:ty) => {
                    raw.parse::<$t>().map_err(|_| invalid())?
                };
            }
            match field {
                Field::Advisor => {
                    // A leading hyphen cannot be a profile ID. Empty reverts to TOML.
                    cfg.advisor = if raw == "-" {
                        None
                    } else {
                        let endpoint = cfg
                            .models
                            .as_ref()
                            .and_then(|m| m.endpoints.iter().find(|e| visible(e) && e.id.0 == *raw))
                            .ok_or_else(invalid)?;
                        Some(config::OptionalModel {
                            enabled: true,
                            endpoint: endpoint.id.clone(),
                        })
                    };
                }
                Field::LlamaPort => {
                    let port = raw.parse::<u16>().ok().filter(|n| *n > 0).ok_or_else(|| {
                        AppConfigError::Section {
                            at: "ui.llama_port".into(),
                            reason: "ожидается порт 1–65535".into(),
                        }
                    })?;
                    let models = cfg.models.as_mut().ok_or_else(invalid)?;
                    let mut local = config::llama_url_models(&format!("http://127.0.0.1:{port}"))
                        .endpoints
                        .pop()
                        .ok_or_else(invalid)?;
                    local.id.0 = format!("ui-llama-{port}");
                    models.roles.insert("top".into(), local.id.clone());
                    models.endpoints.push(local);
                }
                Field::Web => cfg.web.enabled = number!(bool),
                Field::Robots => cfg.web.robots = number!(bool),
                Field::Search => {
                    // Clearing the override restores the configured provider, including a
                    // private SearXNG. A public selection must never reuse its URL.
                    cfg.web.search = match raw.as_str() {
                        "off" => None,
                        config::DUCKDUCKGO => Some(config::SearchSettings {
                            provider: config::DUCKDUCKGO.into(),
                            native: Default::default(),
                            ..config::SearchSettings::native()
                        }),
                        config::NATIVE_SEARCH => Some(
                            cfg.web
                                .search
                                .take()
                                .filter(|s| s.provider == config::NATIVE_SEARCH)
                                .unwrap_or_else(config::SearchSettings::native),
                        ),
                        _ => return Err(invalid()),
                    };
                }
                // Validate inactive preferences as well. Apply them after provider
                // selection so iteration order cannot enable another recipient.
                Field::Fallback | Field::Registries | Field::ProjectIndex => {
                    number!(bool);
                }
                Field::Requests => cfg.web.requests_per_minute = number!(u32),
                Field::Bytes => cfg.web.max_bytes = number!(u64),
                Field::Skills => cfg.skills.enabled = number!(bool),
                Field::Entries => cfg.skills.max_entries = number!(usize),
                Field::Compact => cfg.context.compact_at = number!(f32) / 100.0,
                Field::Prune => cfg.context.prune_at = number!(f32) / 100.0,
                Field::Spill => cfg.context.spill_share = number!(f32) / 100.0,
                Field::Tables => cfg.context.table_replies = number!(bool),
                Field::Text => cfg.context.text_replies = number!(bool),
                Field::Logs => cfg.context.log_replies = number!(bool),
                Field::ReadHistory => cfg.context.read_history = number!(bool),
                Field::DialogueHistory => cfg.context.dialogue_history = number!(bool),
                Field::ToolSearch => cfg.context.tool_search = number!(bool),
                Field::Tokens => cfg.budgets.run.tokens = Some(number!(u64)),
                Field::Steps => cfg.budgets.run.steps = Some(number!(u32)),
                Field::Gpu => cfg.budgets.run.gpu_ms = Some(number!(u64)),
                Field::Time => cfg.budgets.run.duration_ms = Some(number!(u64)),
                Field::Cost => cfg.budgets.run.usd = Some(number!(f64)),
                Field::Ram => cfg.resources.ram_reserve_mib = Some(number!(u64)),
                Field::RamFloor => cfg.resources.ram_floor_mib = number!(u64),
                Field::Vram => cfg.resources.vram_reserve_mib = number!(u64),
                Field::VramFloor => cfg.resources.vram_floor_mib = number!(u64),
                Field::Disk => cfg.resources.disk_margin_mib = number!(u64),
                Field::Journal => cfg.resources.journal_low_mib = number!(u64),
                Field::Cpu => cfg.resources.cpu_busy_percent = number!(f32),
                Field::Busy => cfg.resources.cpu_busy_for_s = number!(u64),
                Field::Hysteresis => cfg.resources.hysteresis = number!(f32) / 100.0,
            }
        }
        if let Some(search) = cfg
            .web
            .search
            .as_mut()
            .filter(|s| s.provider == config::NATIVE_SEARCH)
        {
            for (field, toggle) in [
                (Field::Fallback, &mut search.native.firecrawl),
                (Field::Registries, &mut search.native.registries),
                (Field::ProjectIndex, &mut search.native.project_index),
            ] {
                if let Some(value) = self.0.get(&field) {
                    *toggle = value == "true";
                }
            }
        }
        if !(1..=config::WEB_MAX_BYTES_CEILING).contains(&cfg.web.max_bytes)
            || cfg.web.requests_per_minute == 0
            || !(1..=config::MAX_SKILL_ENTRIES).contains(&cfg.skills.max_entries)
        {
            return Err(invalid());
        }
        config::validate(cfg)
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Show(u64),
    CheckModel {
        id: u64,
        check_model: bool,
    },
    Reference {
        id: u64,
        reference: String,
    },
    Policy {
        id: u64,
        policy: bool,
    },
    Audit {
        id: u64,
        audit: bool,
        before: Option<String>,
        #[serde(default)]
        verify: bool,
    },
    Resources {
        id: u64,
        resources: bool,
    },
    Connections {
        id: u64,
        connections: bool,
    },
    Task {
        id: u64,
        details: bool,
        run: Option<za_protocol::RunId>,
    },
    Progress {
        id: u64,
        progress: bool,
        run: Option<za_protocol::RunId>,
    },
    Context {
        id: u64,
        context: bool,
        run: Option<za_protocol::RunId>,
    },
    Evidence {
        id: u64,
        evidence: bool,
        run: Option<za_protocol::RunId>,
    },
    PackDiff {
        id: u64,
        #[serde(rename = "packDiff")]
        pack_diff: (String, u16),
    },
    Inventory {
        id: u64,
        page: u16,
        #[serde(default)]
        filter: String,
    },
    Projects {
        id: u64,
        projects: u16,
    },
    Schedule {
        id: u64,
        schedule: bool,
        preview: Option<[String; 2]>,
    },
    Probe {
        id: u64,
        port: String,
        #[serde(default)]
        gpu: bool,
    },
    Save {
        id: u64,
        values: Preferences,
        #[serde(default)]
        remember: bool,
    },
}

fn loopback_port(ep: &za_llm::config::EndpointConfig) -> Option<u16> {
    if ep.backend != za_llm::BackendKind::LlamaCpp || ep.key_refs().next().is_some() {
        return None;
    }
    let url = url::Url::parse(&ep.effective_base_url()).ok()?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.port_or_known_default()
}

fn visible(ep: &za_llm::config::EndpointConfig) -> bool {
    !ep.id.0.to_ascii_lowercase().contains("zam_")
}

// Read the session's effective profiles. No model calls, connection URLs,
// credentials, arbitrary model names or Vault access when opening the picker.
pub(super) fn connections(cfg: &AgentConfig, current: Option<&str>, general: bool) -> Value {
    let mut rows = Vec::new();
    for ep in cfg
        .models
        .iter()
        .flat_map(|m| &m.endpoints)
        .filter(|ep| visible(ep))
    {
        let port = if general { None } else { loopback_port(ep) };
        let backend = match ep.backend {
            za_llm::BackendKind::LlamaCpp => "llama.cpp".into(),
            other => format!("{other:?}"),
        };
        rows.push(json!({
            "id": ep.id.0,
            "active": Some(ep.id.0.as_str()) == current,
            "local": ep.pool() == za_llm::PoolKind::Local,
            "helper": !general && crate::split::eligible(ep),
            "backend": backend,
            "port": port,
            "context": ep.context_tokens,
            "parallel": ep.max_parallel,
            "budget": ep.daily_budget_usd,
            "price": ep.price.map(|p| [p.input_per_mtok, p.output_per_mtok])
        }));
    }
    json!({"rows":rows,"general":general})
}

pub(super) fn base(home: &Path) -> Option<(AgentConfig, String, bool)> {
    let env = std::env::var(crate::doctor::LLAMA_URL_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty());
    let (cfg, src) = config::load_snapshot(
        home,
        Some(env.as_deref().unwrap_or(crate::interactive::LOCAL)),
    )
    .ok()?;
    Some((cfg, src, env.is_some()))
}

pub(super) fn response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

fn profile_note(info: &za_llm::slots::LocalProfile, english: bool) -> String {
    let context = info.context;
    let mut line = if english {
        format!("llama.cpp is reachable. Context window {context} tokens")
    } else {
        format!("llama.cpp отвечает. Контекст {context} токенов")
    };
    if let Some(total) = info.slots {
        let slots = if english { "slots" } else { "слотов" };
        line.push_str(&format!(" · {slots} {total}"));
    }
    if let Some(free) = info.free {
        let label = if english { "free" } else { "свободно" };
        line.push_str(&format!(" · {label} {free}"));
    }
    line.push_str(" · ");
    line.push_str(crate::models::image_input_status(info.vision, english));
    line
}

fn progress_summary(report: za_store::progress::Progress) -> Value {
    let agents: Vec<_> = report
        .agents
        .iter()
        .take(100)
        .map(|a| {
            serde_json::json!({
                "id": a.id, "parent": a.parent, "role": a.role, "status": a.status,
                "context": a.context, "plan": a.plan, "forecast": a.forecast, "team": a.team,
                "review": a.review, "work": a.work, "queue": a.queue,
                "pending": a.pending_messages, "counters": a.counters,
            })
        })
        .collect();
    serde_json::json!({
        "root":report.root, "totals":report.totals, "agents":agents,
        "more":report.agents.len() > 100
    })
}

pub(super) async fn show(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    app.session.set_language(&headers);
    let english = headers
        .get("x-zeroagent-lang")
        .is_some_and(|lang| lang == "en");
    let preferences = |data| {
        response(if english {
            super::labels::preferences(data)
        } else {
            data
        })
    };
    let request = serde_json::from_str::<Request>(&input).map_err(|_| Code::BAD_REQUEST)?;
    let evidence = matches!(request, Request::Evidence { .. });
    let progress = matches!(request, Request::Progress { .. });
    let (id, save) = match request {
        Request::Show(id) => (id, None),
        Request::CheckModel { id, check_model } => {
            if !check_model || app.session.ready_id() != Some(id) {
                return Err(Code::CONFLICT);
            }
            let choices = app.session.model_choices(id).ok_or(Code::CONFLICT)?;
            let current = choices["rows"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["active"] == true))
                .and_then(|row| row["id"].as_str())
                .ok_or(Code::CONFLICT)?;
            let ready = crate::models::probe_ready(&app.home, current).await;
            if app.session.ready_id() != Some(id) {
                return Err(Code::CONFLICT);
            }
            return Ok(response(json!({"ready": ready})));
        }
        Request::Reference { id, reference } => {
            app.session.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(match reference.as_str() {
                "/help" => {
                    json!({"help": if english {include_str!("../interactive/help.en.txt")} else {crate::interactive::HELP}})
                }
                "/schedule status" => {
                    json!({"scheduler": app.session.scheduler.as_ref().map(|d| d.status())})
                }
                _ => return Err(Code::BAD_REQUEST),
            }));
        }
        Request::Resources { id, resources } => {
            if !resources {
                return Err(Code::BAD_REQUEST);
            }
            return Ok(response(super::resources::read(&app.session, id).await?));
        }
        Request::Connections { id, connections } => {
            if !connections {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let mut rows = s.model_choices(id).ok_or(Code::CONFLICT)?;
            // Timing is optional. A busy or absent journal must not prevent
            // opening the picker. Only enrich aliases the UI already knows.
            if rows["general"] == false
                && let Some((home, project)) = s.visible_project(id)
                && let Ok(guard) = s.reading_journal.clone().try_lock_owned()
                && let Ok(Some(stats)) = tokio::task::spawn_blocking(move || {
                    let _guard = guard;
                    let dir = crate::run::existing_journal(&home, &project).ok()?;
                    za_store::progress::profile_timing(&dir).ok()
                })
                .await
                && let Some(choices) = rows["rows"].as_array_mut()
            {
                for row in choices {
                    let Some(t) = row["id"].as_str().and_then(|id| stats.get(id)) else {
                        continue;
                    };
                    let speed = za_agent::output_tps(t.output, Some(t.ttft_ms), t.duration_ms);
                    row["timing"] =
                        json!({"calls": t.calls, "first":t.ttft_ms / t.calls, "speed":speed});
                }
            }
            s.model_choices(id).ok_or(Code::CONFLICT)?;
            return Ok(response(rows));
        }
        Request::Context {
            id,
            context: show,
            run,
        }
        | Request::Evidence {
            id,
            evidence: show,
            run,
        } => {
            if !show {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let _guard = s.journal_reader().await?;
            let run = run.or_else(|| s.viewed_run(id));
            let task = tokio::task::spawn_blocking(move || {
                let dir = match crate::run::existing_journal(&home, &project) {
                    Ok(dir) => dir,
                    Err(crate::run::RunError::NoJournal(_)) if run.is_none() => return Ok(None),
                    Err(_) => return Err(Code::SERVICE_UNAVAILABLE),
                };
                let root = za_store::progress::task_root(&dir, run)
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                Ok(root.map(|root| (dir, root)))
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
            let data = match task {
                Some((dir, root)) => {
                    let store = match s.view_store(id) {
                        Some(store) if store.journal_directory() == dir => store,
                        Some(_) => return Err(Code::CONFLICT),
                        None => crate::journal::open_read_only_async(&dir)
                            .await
                            .map_err(|_| Code::SERVICE_UNAVAILABLE)?,
                    };
                    if evidence {
                        let report = super::dialog::in_language(
                            !english,
                            crate::inspect::evidence(&store, root),
                        )
                        .await
                        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                        serde_json::to_value(report.bounded())
                    } else {
                        let report = za_agent::context_overview(&store, root)
                            .await
                            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                        serde_json::to_value(report)
                    }
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                }
                None => Value::Null,
            };
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(data));
        }
        Request::Task { id, details, run }
        | Request::Progress {
            id,
            progress: details,
            run,
        } => {
            if !details {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let run = run.or_else(|| s.viewed_run(id));
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let guard = s.journal_reader().await?;
            let data = tokio::task::spawn_blocking(move || {
                let _guard = guard;
                let dir = match crate::run::existing_journal(&home, &project) {
                    Ok(dir) => dir,
                    Err(crate::run::RunError::NoJournal(_)) if run.is_none() => {
                        return Ok(Value::Null);
                    }
                    Err(_) => return Err(Code::SERVICE_UNAVAILABLE),
                };
                if progress {
                    let report = za_store::progress::overview(&dir, run)
                        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                    return Ok(report.map_or(Value::Null, progress_summary));
                }
                let report = za_store::progress::task_details(&dir, run)
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                serde_json::to_value(report).map_err(|_| Code::INTERNAL_SERVER_ERROR)
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(data));
        }
        Request::Schedule {
            id,
            schedule,
            preview,
        } => {
            if !schedule {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let guard = s.journal_reader().await?;
            let value = tokio::task::spawn_blocking(move || {
                let _guard = guard;
                super::dialog::with_language(!english, || {
                    if let Some([rule, zone]) = preview {
                        Ok(crate::schedule::dates(rule, zone))
                    } else {
                        crate::schedule::overview(&home, &project)
                    }
                })
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::Projects { id, projects } => {
            let s = &app.session;
            let (home, current, general) = s.catalog(id).ok_or(Code::CONFLICT)?;
            let guard = s.journal_reader().await?;
            let value = tokio::task::spawn_blocking(move || {
                let _guard = guard;
                super::dialog::with_language(!english, || {
                    crate::interactive::overview(&home, &current, projects, general)
                        .map_err(|_| Code::SERVICE_UNAVAILABLE)
                })
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
            s.catalog(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::Audit {
            id,
            audit,
            before,
            verify,
        } => {
            if !audit {
                return Err(Code::BAD_REQUEST);
            }
            let before = before
                .map(|s| {
                    s.parse::<i64>()
                        .ok()
                        .filter(|n| *n > 0 && n.to_string() == s)
                        .ok_or(Code::BAD_REQUEST)
                })
                .transpose()?;
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let guard = s.journal_reader().await?;
            let value = tokio::task::spawn_blocking(move || {
                let _guard = guard;
                let dir = match crate::run::existing_journal(&home, &project) {
                    Ok(dir) => dir,
                    Err(crate::run::RunError::NoJournal(_)) => return Ok(Value::Null),
                    Err(_) => return Err(Code::SERVICE_UNAVAILABLE),
                };
                let page = za_store::progress::access_page(&dir, before, verify)
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                serde_json::to_value(page).map_err(|_| Code::INTERNAL_SERVER_ERROR)
            })
            .await
            .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::Policy { id, policy } => {
            if !policy {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let _guard = s.journal_reader().await?;
            let value = policy::read(&home, &project, s.view_store(id).as_ref())
                .await
                .ok_or(Code::CONFLICT)?;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::PackDiff { id, pack_diff } => {
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let _guard = s.journal_reader().await?;
            let value = inventory::diff(
                &home,
                &project,
                s.memory.token(),
                pack_diff,
                s.view_store(id).as_ref(),
            )
            .await
            .ok_or(Code::CONFLICT)?;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::Inventory { id, page, filter } => {
            if filter.len() > 512 || filter.chars().any(char::is_control) {
                return Err(Code::BAD_REQUEST);
            }
            let s = &app.session;
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            let _guard = s.journal_reader().await?;
            let prefs = s
                .preferences
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let value = inventory::read(
                &home,
                &project,
                &prefs,
                s.memory.token(),
                page,
                &filter,
                s.view_store(id).as_ref(),
            )
            .await
            .ok_or(Code::CONFLICT)?;
            s.visible_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(value));
        }
        Request::Probe { id, port, gpu } => {
            let s = &app.session;
            s.current_project(id).ok_or(Code::CONFLICT)?;
            let mut include_gpu = false;
            let guard = s
                .reading_journal
                .try_lock()
                .map_err(|_| Code::TOO_MANY_REQUESTS)?;
            let note = if let Ok(port) = port.parse::<std::num::NonZeroU16>() {
                if let Some(info) = za_llm::slots::local_profile(port).await {
                    if gpu {
                        let choices = s.model_choices(id).ok_or(Code::CONFLICT)?;
                        include_gpu = choices["rows"]
                            .as_array()
                            .is_some_and(|rows| rows.iter().any(|r| r["port"] == port.get()));
                    }
                    profile_note(&info, english)
                } else {
                    "Нет ответа llama.cpp. Проверьте номер порта и убедитесь, что сервер запущен."
                        .to_owned()
                }
            } else {
                "Введите порт от 1 до 65535.".to_owned()
            };
            drop(guard);
            let note = if english {
                super::labels::english(&note)
            } else {
                &note
            };
            let mut result = json!({"note":note});
            if include_gpu {
                result["gpu"] = json!(super::resources::probe_gpu(s, id).await);
            }
            s.current_project(id).ok_or(Code::CONFLICT)?;
            return Ok(response(result));
        }
        Request::Save {
            id,
            values,
            remember,
        } => (id, Some((values, remember))),
    };
    let s = &app.session;
    let (home, project) = if save.is_some() {
        s.current_project(id)
    } else {
        s.visible_project(id)
    }
    .ok_or(Code::CONFLICT)?;
    let _guard = if save.is_some() {
        s.reading_journal
            .clone()
            .try_lock_owned()
            .map_err(|_| Code::TOO_MANY_REQUESTS)?
    } else {
        s.journal_reader().await?
    };
    if let Some((values, remember)) = save {
        let Some((mut cfg, _, _)) = base(&home) else {
            return Ok(preferences(json!({"error":"Проверьте config.toml."})));
        };
        if let Err(e) = values.apply(&mut cfg) {
            let error = match e {
                AppConfigError::Section { ref at, .. } if at == "ui.llama_port" => {
                    "Для локального llama.cpp введите номер порта от 1 до 65535."
                }
                AppConfigError::Models(_) => {
                    "Проверьте подключение в config.toml. Имя ui-llama с этим портом уже может быть занято."
                }
                AppConfigError::Context(_) => {
                    "Сжатие от 70 до 80 %, очистка выше 0 и ниже сжатия, доля вывода от 15 до 20 %."
                }
                AppConfigError::Resources(_) => {
                    "Проверьте пороги ресурсов. Нагрузка CPU выше 0 и до 100 %, длительность от 1 с."
                }
                _ => {
                    "Проверьте диапазоны чисел. Размер ответа, частота запросов и лимит записей должны быть положительными."
                }
            };
            return Ok(preferences(json!({"error":error})));
        }
        return s.with_update(id, "/settings refresh", |_| {
            let mut profile = s.preferences.lock().unwrap_or_else(|e| e.into_inner());
            match profile.commit(&home, values, remember) {
                Ok(()) => (response(json!({"ok":true})), true),
                Err(()) => (preferences(json!({"error":"Не удалось сохранить параметры. Проверьте доступ к ZA_HOME и изменения в другом окне bfg."})), false)
            }
        });
    }
    let prefs = s
        .preferences
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let data = snapshot(&home,&project,&s.memory,s.current_memory_mode(),&prefs,english,s.view_store(id).as_ref())
        .await
        .unwrap_or_else(|| {
            json!({"error":"Не удалось прочитать настройки. Проверьте конфигурацию и журнал проекта."})
        });
    s.visible_project(id).ok_or(Code::CONFLICT)?;
    Ok(preferences(data))
}

pub(super) async fn trusted_files(
    home: &Path,
    project: &Path,
    active: Option<&za_store::ProjectStore>,
) -> Result<Option<crate::trust::TrustSet>, ()> {
    Ok(trusted_snapshot(home, project, active)
        .await?
        .map(|(_, trust)| trust))
}

pub(super) async fn trusted_snapshot(
    home: &Path,
    project: &Path,
    active: Option<&za_store::ProjectStore>,
) -> Result<Option<(za_store::ProjectStore, crate::trust::TrustSet)>, ()> {
    let dir = match crate::run::existing_journal(home, project) {
        Ok(dir) => dir,
        Err(crate::run::RunError::NoJournal(_)) => return Ok(None),
        Err(_) => return Err(()),
    };
    // The active run owns journal.lock. Reuse its readers only for this project.
    let store = match active {
        Some(store) if store.journal_directory() == dir => store.clone(),
        Some(_) => return Err(()),
        None => crate::journal::open_read_only_async(&dir)
            .await
            .map_err(|_| ())?,
    };
    let check = crate::trust::trust_check(&store, project)
        .await
        .map_err(|_| ())?;
    Ok(check.trusted.then_some((store, check.set)))
}

enum Binding {
    Untrusted,
    Missing,
    Unreadable,
    Linked(String),
}

async fn project_config(
    home: &Path,
    project: &Path,
    memory: &super::memory::Profile,
    active: Option<&za_store::ProjectStore>,
) -> Option<(ProjectConfig, Binding)> {
    let Some(set) = trusted_files(home, project, active).await.ok()? else {
        return Some((ProjectConfig::default(), Binding::Untrusted));
    };
    let cfg = if let Some(src) = crate::trust::read_trusted(project, &set, PROJECT_CONFIG).ok()? {
        config::parse_project_config(&src).ok()?
    } else {
        ProjectConfig::default()
    };
    let binding = if set.files.contains_key(crate::memory::SOLUTION_FILE) {
        super::memory::trusted_solution(memory, project, &set)
            .map(|(_, name)| Binding::Linked(name))
            .unwrap_or(Binding::Unreadable)
    } else {
        Binding::Missing
    };
    Some((cfg, binding))
}

fn flag(b: bool) -> String {
    if b { "Да" } else { "Нет" }.into()
}
fn limit(n: Option<impl ToString>) -> String {
    n.map_or_else(|| "Без лимита".into(), |x| x.to_string())
}
fn percent(n: f32) -> String {
    format!("{} %", (n * 10000.).round() / 100.)
}

const DEFAULT: &str = "По умолчанию";
const GLOBAL: &str = "config.toml";

async fn snapshot(
    home: &Path,
    project: &Path,
    memory: &super::memory::Profile,
    mode: crate::memory::MemoryMode,
    profile_settings: &Profile,
    english: bool,
    active: Option<&za_store::ProjectStore>,
) -> Option<Value> {
    let prefs = &profile_settings.values;
    let remembered = profile_settings.saved.is_some();
    let (mut cfg, src, has_env) = base(home)?;
    let search_base = cfg
        .web
        .search
        .as_ref()
        .map_or_else(|| "off".to_owned(), |s| s.provider.clone());
    let builtin = if english {
        "Built-in"
    } else {
        "Встроенный"
    };
    let off = if english { "Off" } else { "Выключен" };
    let provider_label = |key: &str| match key {
        config::NATIVE_SEARCH => builtin,
        config::SEARXNG => "SearXNG",
        config::DUCKDUCKGO => "DuckDuckGo",
        _ => off,
    };
    let inherited = provider_label(&search_base);
    let original = if english {
        "Original"
    } else {
        "Исходное"
    };
    let base_options = cfg
        .web
        .search
        .as_ref()
        .map(|s| s.native)
        .unwrap_or_default();
    prefs.apply(&mut cfg).ok()?;
    let raw = toml::Value::Table(toml::from_str(&src).ok()?);
    let source = |path: &str| {
        let field = serde_json::from_value::<Field>(json!(path)).ok();
        let name = if field.is_some_and(|k| prefs.0.contains_key(&k)) {
            if remembered {
                "Сохранено в UI"
            } else {
                "Это окно"
            }
        } else if path.split('.').try_fold(&raw, |v, k| v.get(k)).is_some() {
            GLOBAL
        } else {
            DEFAULT
        };
        (name, field)
    };
    let (profile, enabled, token) = memory.origin();
    let (local, binding) = project_config(home, project, memory, active).await?;
    let trusted = !matches!(binding, Binding::Untrusted);
    let file = match &binding {
        Binding::Untrusted => "Нужно доверие".to_owned(),
        Binding::Missing => "Нет".to_owned(),
        Binding::Unreadable => "Проверьте привязку".to_owned(),
        Binding::Linked(name) => {
            if name.chars().count() <= 80
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
            {
                format!("Есть · {name}")
            } else {
                "Есть".to_owned()
            }
        }
    };
    use crate::memory::MemoryMode;
    let (access_label, guidance) = if local.memory_enabled == Some(false) {
        ("Запрещено проектом", "Проверьте настройки проекта.")
    } else if !enabled || !token {
        (
            "Подключите сервер",
            "Откройте «Память» и укажите адрес и токен.",
        )
    } else if !trusted {
        (
            "Подтвердите доверие",
            "Проверьте папку и нажмите «Доверие».",
        )
    } else if matches!(binding, Binding::Unreadable) {
        (
            "Проверьте привязку",
            "Откройте «Решение проекта» для проверки файла.",
        )
    } else if matches!(binding, Binding::Missing) {
        (
            "Выберите решение",
            "Откройте «Решение проекта» и выберите существующее решение или создайте новое.",
        )
    } else {
        match mode {
            MemoryMode::Off => (
                "Выберите доступ",
                "Папка уже привязана. Для чтения и записи нажмите «Полный доступ» и подтвердите выбор.",
            ),
            MemoryMode::Hints => (
                mode.label(),
                "Агент получает подсказки без записи в память.",
            ),
            MemoryMode::Read => (
                mode.label(),
                "Агент может искать и читать. Запись отключена.",
            ),
            MemoryMode::Full => (
                mode.label(),
                "Чтение и запись включены в этом окне. Права на сервере проверьте через «Состояние памяти».",
            ),
        }
    };
    let on = |global, origin, override_value| {
        if override_value == Some(false) {
            ("Нет".to_string(), (PROJECT_CONFIG, None))
        } else {
            (flag(global), origin)
        }
    };
    let (mem, mem_src) = on(enabled, (profile, None), local.memory_enabled);
    let web = &cfg.web;
    let options = web
        .search
        .as_ref()
        .filter(|s| s.provider == config::NATIVE_SEARCH)
        .map_or(base_options, |s| s.native);
    let (access, access_src) = on(web.enabled, source("web.enabled"), local.web_enabled);
    let model_source = if !cfg.llama_url_fallback {
        GLOBAL
    } else if has_env {
        "LLAMA_URL"
    } else {
        DEFAULT
    };
    let models = cfg.models.as_ref()?;
    let choices = models
        .endpoints
        .iter()
        .filter(|ep| visible(ep))
        .map(|ep| (&ep.id.0, crate::interactive::model_label_for(ep, !english)))
        .collect::<Vec<_>>();
    let port = prefs.0.get(&Field::LlamaPort);
    let model_source = if port.is_some() {
        "Профили и UI"
    } else {
        model_source
    };
    let model_types = models
        .endpoints
        .iter()
        .map(|ep| format!("{:?}", ep.backend))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(", ");
    let context = &cfg.context;
    let budget = &cfg.budgets.run;
    let res = &cfg.resources;
    let mut project_rows = vec![(
        "Доверие к каталогу",
        flag(trusted),
        ("Журнал проекта", None),
    )];
    if !local.policy.rules.is_empty() {
        project_rows.push((
            "Правил проекта",
            local.policy.rules.len().to_string(),
            (PROJECT_CONFIG, None),
        ));
    }
    let sections = vec![
        ("Проект", project_rows),
        (
            "ZeroAIMemory",
            vec![
                ("Подключение разрешено", mem, mem_src),
                (
                    "Сервер памяти",
                    if enabled && token {
                        "Настроен"
                    } else {
                        "Не подключён"
                    }
                    .to_owned(),
                    (profile, None),
                ),
                ("Файл привязки", file, ("Решение проекта", None)),
                ("Режим памяти", access_label.to_owned(), ("Это окно", None)),
                ("Для новых задач", guidance.to_owned(), ("ZeroAgent", None)),
                (
                    "Токен задан",
                    flag(token),
                    (
                        if token && profile == GLOBAL {
                            "ZA_MEMORY_TOKEN"
                        } else if !token && profile == GLOBAL {
                            "Не задан"
                        } else {
                            profile
                        },
                        None,
                    ),
                ),
            ],
        ),
        (
            "Модели",
            vec![
                (
                    "Порт llama.cpp на этом ПК для новых задач",
                    port.cloned().unwrap_or_else(|| "Не задан".into()),
                    source("ui.llama_port"),
                ),
                (
                    "Советник",
                    cfg.advisor
                        .as_ref()
                        .filter(|a| a.enabled)
                        .and_then(|a| models.endpoint(&a.endpoint))
                        .filter(|e| visible(e))
                        .map_or_else(|| "Выключен".into(), |e| e.id.0.clone()),
                    source("advisor.endpoint"),
                ),
                (
                    "Подключений",
                    models.endpoints.len().to_string(),
                    (model_source, None),
                ),
                ("Провайдеры", model_types, (model_source, None)),
                (
                    "Назначений по ролям",
                    models.roles.len().to_string(),
                    if port.is_some() {
                        (model_source, None)
                    } else {
                        source("models.roles")
                    },
                ),
            ],
        ),
        (
            "Веб",
            vec![
                ("Доступ разрешён", access, access_src),
                (
                    "Поиск",
                    web.search
                        .as_ref()
                        .map_or(off, |s| provider_label(&s.provider))
                        .into(),
                    {
                        let (mut origin, field) = source("web.search.provider");
                        if origin == DEFAULT
                            && raw.get("web").and_then(|v| v.get("search")).is_some()
                        {
                            origin = GLOBAL;
                        }
                        (origin, field)
                    },
                ),
                (
                    "Резервный поиск через Firecrawl",
                    flag(options.firecrawl),
                    source("web.search.fallback"),
                ),
                (
                    "Пакеты crates.io и npm",
                    flag(options.registries),
                    source("web.search.registries"),
                ),
                (
                    "Индекс страниц проекта",
                    flag(options.project_index),
                    source("web.search.project_index"),
                ),
                (
                    "Учитывать robots.txt",
                    flag(web.robots),
                    source("web.robots"),
                ),
                (
                    "Запросов в минуту",
                    web.requests_per_minute.to_string(),
                    source("web.requests_per_minute"),
                ),
                (
                    "Байт на ответ",
                    web.max_bytes.to_string(),
                    source("web.max_bytes"),
                ),
                (
                    "Разрешённые порты",
                    web.ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                    source("web.ports"),
                ),
            ],
        ),
        (
            "Навыки и MCP",
            vec![
                (
                    "Навыки разрешены",
                    flag(cfg.skills.enabled),
                    source("skills.enabled"),
                ),
                (
                    "Каталогов",
                    cfg.skills.dirs.len().to_string(),
                    source("skills.dirs"),
                ),
                (
                    "Лимит записей",
                    cfg.skills.max_entries.to_string(),
                    source("skills.max_entries"),
                ),
                ("Подключений MCP", cfg.mcp.len().to_string(), source("mcp")),
            ],
        ),
        (
            "Контекст",
            vec![
                (
                    "Читать большие числовые CSV по частям",
                    flag(context.table_replies),
                    source("context.table_replies"),
                ),
                (
                    "Читать блоки text и log по частям",
                    flag(context.text_replies),
                    source("context.text_replies"),
                ),
                (
                    "Читать строки журнала с датой и уровнем по частям",
                    flag(context.log_replies),
                    source("context.log_replies"),
                ),
                (
                    "Хранить старые результаты чтения файлов по строкам",
                    flag(context.read_history),
                    source("context.read_history"),
                ),
                (
                    "Читать давние длинные ответы агента по строкам",
                    flag(context.dialogue_history),
                    source("context.dialogue_history"),
                ),
                (
                    "Загружать подробную справку инструментов по запросу (от 32К)",
                    flag(context.tool_search),
                    source("context.tool_search"),
                ),
                (
                    "Размер",
                    context
                        .tier
                        .map_or_else(|| "Авто".into(), |t| format!("{t:?}")),
                    source("context.tier"),
                ),
                (
                    "Порог сжатия",
                    percent(context.compact_at),
                    source("context.compact_at"),
                ),
                (
                    "Порог очистки",
                    percent(context.prune_at),
                    source("context.prune_at"),
                ),
                (
                    "Доля для вывода инструмента",
                    percent(context.spill_share),
                    source("context.spill_share"),
                ),
            ],
        ),
        (
            "Лимиты задачи",
            vec![
                ("Токены", limit(budget.tokens), source("budgets.run.tokens")),
                ("Шаги", limit(budget.steps), source("budgets.run.steps")),
                (
                    "Время, мс",
                    limit(budget.duration_ms),
                    source("budgets.run.duration_ms"),
                ),
                (
                    "Время GPU, мс",
                    limit(budget.gpu_ms),
                    source("budgets.run.gpu_ms"),
                ),
                (
                    "Стоимость, USD",
                    limit(budget.usd),
                    source("budgets.run.usd"),
                ),
            ],
        ),
        (
            "Разрешения",
            vec![
                (
                    "Можно включить обход проверок",
                    flag(cfg.policy.allow_bypass),
                    source("policy.allow_bypass"),
                ),
                (
                    "Глобальных правил",
                    cfg.policy.rules.len().to_string(),
                    source("policy.rules"),
                ),
                (
                    "Выданных прав",
                    cfg.policy.grants.len().to_string(),
                    source("policy.grants"),
                ),
            ],
        ),
        (
            "Ресурсы",
            vec![
                (
                    "Резерв RAM, МиБ",
                    res.ram_reserve_mib
                        .map_or_else(|| "Авто".into(), |v| v.to_string()),
                    source("resources.ram_reserve_mib"),
                ),
                (
                    "Минимум RAM, МиБ",
                    res.ram_floor_mib.to_string(),
                    source("resources.ram_floor_mib"),
                ),
                (
                    "Резерв VRAM, МиБ",
                    res.vram_reserve_mib.to_string(),
                    source("resources.vram_reserve_mib"),
                ),
                (
                    "Минимум VRAM, МиБ",
                    res.vram_floor_mib.to_string(),
                    source("resources.vram_floor_mib"),
                ),
                (
                    "Запас диска, МиБ",
                    res.disk_margin_mib.to_string(),
                    source("resources.disk_margin_mib"),
                ),
                (
                    "Порог журнала, МиБ",
                    res.journal_low_mib.to_string(),
                    source("resources.journal_low_mib"),
                ),
                (
                    "Загрузка CPU, %",
                    res.cpu_busy_percent.to_string(),
                    source("resources.cpu_busy_percent"),
                ),
                (
                    "Длительность нагрузки, с",
                    res.cpu_busy_for_s.to_string(),
                    source("resources.cpu_busy_for_s"),
                ),
                (
                    "Гистерезис",
                    percent(res.hysteresis),
                    source("resources.hysteresis"),
                ),
                (
                    "Путь nvidia-smi",
                    if source("resources.nvidia_smi").0 == GLOBAL {
                        "Задан"
                    } else {
                        "Стандартный"
                    }
                    .into(),
                    source("resources.nvidia_smi"),
                ),
            ],
        ),
    ];
    let no = if english { "No" } else { "Нет" };
    let mut advisors = vec![json!(["", original]), json!(["-", no])];
    advisors.extend(choices.iter().map(|choice| json!(choice)));
    Some(
        json!({"groups":sections,"values":prefs,"remember":remembered,"broken":profile_settings.broken,"models":choices,
            "searchBase":search_base,
            "advisors":advisors,
            "flags":[["", original], ["true", if english { "Yes" } else { "Да" }], ["false", no]],
            "providers":[["", format!("{original} · {inherited}")], [config::NATIVE_SEARCH, builtin], [config::DUCKDUCKGO, "DuckDuckGo"], ["off", off]],
            "searchNote": if english {
                "Built-in search sends public queries to DuckDuckGo, GitHub and Crossref. By default, Firecrawl receives the query if DuckDuckGo fails or finds no usable links. Select No for Firecrawl to disable this fallback. The optional project index saves unencrypted excerpts on this device."
            } else {
                "Встроенный поиск отправляет публичные запросы в DuckDuckGo, GitHub и Crossref. По умолчанию при сбое DuckDuckGo или отсутствии пригодных ссылок запрос получает Firecrawl. Чтобы отключить резерв, выберите «Нет» для Firecrawl. Индекс проекта при включении сохраняет выдержки страниц без шифрования на этом устройстве."
            },
            "editNote": if english { "Expand a section and edit its fields for new tasks across all projects. Rows without fields show status or restrictions." } else { "Раскройте раздел и измените поля для новых задач во всех проектах. Строки без полей показывают состояние или ограничения." },
            "keepNote": if english { "Will persist after exit." } else { "Сохранится после выхода." },
            "sessionNote": match (remembered, english) {
                (true, true) => "Previous settings will be deleted. New settings last until exit.",
                (true, false) => "Прежние настройки удалятся. Новые до выхода.",
                (false, true) => "Until bfg ui exits.",
                (false, false) => "До выхода из bfg ui.",
            },
            "advice": if english {
                "Choose a different model. Requires the full tool set and a trusted folder. bfg asks before sending each question."
            } else {
                "Выберите другую модель. Нужны полный набор инструментов и доверие к папке. Перед отправкой каждого вопроса bfg попросит подтверждение."
            },
            "note":"Для новых задач проекта. Справа указан источник значения. Ключи и адреса скрыты.",
            "tip":"В ответе на вопрос агента выделите данные от 8 КиБ отдельными строками. Перед ними поставьте ```log или ```text, после них ```. Оставьте задание за пределами блока. Для журнала без разметки включите следующую настройку. Нужны от 64 строк вида 2026-01-01T10:00:00Z INFO событие."}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisor_accepts_only_existing_visible_profiles_and_explicit_disable() {
        let mut cfg = AgentConfig {
            models: Some(config::llama_url_models("http://127.0.0.1:8080")),
            ..AgentConfig::default()
        };
        let prefs = |value: &str| Preferences(BTreeMap::from([(Field::Advisor, value.into())]));
        let id = cfg.models.as_ref().unwrap().endpoints[0].id.clone();
        prefs(&id.0).apply(&mut cfg).unwrap();
        assert!(cfg.advisor.as_ref().unwrap().enabled);
        assert_eq!(cfg.advisor.as_ref().unwrap().endpoint, id);
        for invalid in ["", "http://127.0.0.1:8080", "missing", "local\n"] {
            assert!(prefs(invalid).apply(&mut cfg).is_err());
        }
        cfg.models.as_mut().unwrap().endpoints[0].id.0 = "zam_hidden".into();
        assert!(prefs("zam_hidden").apply(&mut cfg).is_err());
        assert!(prefs(&id.0).apply(&mut cfg).is_err());
        cfg.models.as_mut().unwrap().endpoints[0].id = id;
        prefs("-").apply(&mut cfg).unwrap();
        assert!(cfg.advisor.is_none());
    }

    #[test]
    fn picker_is_a_projection_and_only_probes_the_configured_local_root() {
        let mut cfg = AgentConfig {
            models: Some(config::llama_url_models("http://127.0.0.1:8080")),
            ..AgentConfig::default()
        };
        let view = |cfg: &AgentConfig, general| connections(cfg, Some("local"), general);
        assert_eq!(view(&cfg, false)["rows"][0]["port"], 8080);
        assert!(view(&cfg, true)["rows"][0]["port"].is_null());
        let private = ["fixture", "private"].join("-");
        for u in [
            "http://localhost:9000",
            "https://127.0.0.1",
            "http://127.0.0.1:9999/private",
            "http://192.0.2.1:9000",
        ] {
            let ep = &mut cfg.models.as_mut().unwrap().endpoints[0];
            ep.model = Some(private.clone());
            ep.base_url = Some(u.into());
            let row = view(&cfg, false);
            assert!(row["rows"][0]["port"].is_null());
            assert!(!row.to_string().contains(u));
            assert!(!row.to_string().contains(&private));
        }
        let ep = &mut cfg.models.as_mut().unwrap().endpoints[0];
        ep.base_url = Some("http://127.0.0.1:8080".into());
        ep.key_ref = Some(private.clone());
        let row = view(&cfg, false);
        assert!(row["rows"][0]["port"].is_null());
        assert!(!row.to_string().contains(&private));
    }

    #[test]
    fn local_port_cannot_retarget_an_existing_model_or_inherit_its_key() {
        let config = AgentConfig {
            models: Some(config::llama_url_models("http://127.0.0.1:8080")),
            ..AgentConfig::default()
        };
        let existing = config.models.as_ref().unwrap();
        let port = |raw: &str| Preferences(BTreeMap::from([(Field::LlamaPort, raw.into())]));
        for bad in [
            "0",
            "99999",
            "127.0.0.1:1234",
            "https://example.org",
            "1.5",
            "-1",
            "",
        ] {
            assert!(port(bad).apply(&mut config.clone()).is_err());
        }
        let mut cfg = config.clone();
        port("12345").apply(&mut cfg).unwrap();
        let updated = cfg.models.as_ref().unwrap();
        assert_eq!(updated.default, existing.default);
        assert_eq!(updated.endpoints[0], existing.endpoints[0]);
        let local = updated.endpoint(&updated.roles["top"]).unwrap();
        assert_eq!(local.id.0, "ui-llama-12345");
        assert_eq!(local.pool(), za_llm::PoolKind::Local);
        assert_eq!(local.base_url.as_deref(), Some("http://127.0.0.1:12345"));
        assert!(local.key_ref.is_none() && local.zam_proxy.is_none());
        assert!(matches!(
            port("12345").apply(&mut cfg),
            Err(AppConfigError::Models(_))
        ));
    }

    #[test]
    fn remembered_settings_refuse_unknown_fields_and_stale_changes() {
        let home = std::env::temp_dir().join(super::super::token().unwrap());
        let invalid = br#"{"web.enabled":"true","policy.allow_bypass":"true"}"#;
        SETTINGS.replace(&home, None, Some(invalid)).unwrap();
        let mut a = Profile::open(&home);
        assert!(a.broken && a.values.0.is_empty());
        let mut b = Profile::open(&home);
        let values = Preferences(BTreeMap::from([(Field::Steps, "0".into())]));
        a.commit(&home, values, true).unwrap();
        assert!(b.commit(&home, Preferences::default(), false).is_err());
        assert!(b.broken && b.values.0.is_empty());
        let mut c = Profile::open(&home);
        assert!(!c.broken);
        assert_eq!(c.values.0[&Field::Steps], "0");
        c.commit(&home, c.values.clone(), false).unwrap();
        assert!(SETTINGS.read(&home).unwrap().is_none());
        assert_eq!(c.values.0[&Field::Steps], "0");
        assert!(Profile::open(&home).values.0.is_empty());
        std::fs::remove_file(home.join("ui-settings.lock")).unwrap();
        std::fs::remove_dir(home).unwrap();
    }

    #[test]
    fn web_preferences_switch_providers_without_reusing_a_private_endpoint() {
        let file = "[web.search]\nurl='http://127.0.0.1:8080'\n";
        for provider in [config::NATIVE_SEARCH, config::DUCKDUCKGO, "off"] {
            let mut cfg = config::parse_config(file).unwrap();
            let values: Preferences = serde_json::from_value(json!({
                "web.search.provider":provider,"web.robots":"false",
                "web.search.fallback":"true","web.search.registries":"true",
                "web.search.project_index":"true"
            }))
            .unwrap();
            values.apply(&mut cfg).unwrap();
            let gateway = crate::web::web_config(&cfg.web);
            assert!(!gateway.robots && gateway.search_endpoint.is_none());
            assert!(cfg.web.enabled);
            if provider == "off" {
                assert!(cfg.web.search.is_none());
            } else {
                let search = cfg.web.search.unwrap();
                assert_eq!(search.provider, provider);
                assert_eq!(search.url, za_web::duckduckgo_url());
                let native = provider == config::NATIVE_SEARCH;
                assert_eq!(search.native.firecrawl, native);
                assert_eq!(search.native.registries, native);
                assert_eq!(search.native.project_index, native);
            }
        }
        let mut cfg = config::parse_config(file).unwrap();
        Preferences::default().apply(&mut cfg).unwrap();
        assert!(crate::web::web_config(&cfg.web).search_endpoint.is_some());
    }

    #[test]
    fn native_preferences_preserve_base_options_and_independent_web_switch() {
        let mut cfg = config::parse_config(
            "[web]\nenabled=false\n[web.search]\nprovider='native'\nfallback='firecrawl'\nregistries=true"
        ).unwrap();
        let values: Preferences = serde_json::from_value(json!({
            "web.search.provider":"native","web.robots":"true","web.search.registries":"false"
        }))
        .unwrap();
        values.apply(&mut cfg).unwrap();
        assert!(!cfg.web.enabled && cfg.web.robots);
        let options = cfg.web.search.unwrap().native;
        assert!(options.firecrawl && !options.registries);
    }

    #[test]
    fn invalid_overrides_are_rejected_before_publication() {
        for (key, bad) in [
            ("web.enabled", "yes"),
            ("web.search.provider", "searxng"),
            ("web.search.provider", "http://127.0.0.1:8080"),
            ("web.search.provider", ""),
            ("web.robots", "0"),
            ("web.search.fallback", "firecrawl"),
            ("web.search.registries", "yes"),
            ("web.search.project_index", "1"),
            ("web.requests_per_minute", "0"),
            ("web.max_bytes", "4294967296"),
            ("skills.max_entries", "100001"),
            ("context.compact_at", "100"),
            ("context.prune_at", "0"),
            ("context.spill_share", "5"),
            ("budgets.run.tokens", "-1"),
            ("budgets.run.steps", "4294967296"),
            ("budgets.run.usd", "NaN"),
            ("resources.hysteresis", "101"),
            ("resources.cpu_busy_percent", "0"),
            ("resources.cpu_busy_for_s", "0"),
        ] {
            let values: Preferences = serde_json::from_value(json!({(key):bad})).unwrap();
            assert!(values.apply(&mut AgentConfig::default()).is_err(), "{key}");
        }
        for key in [
            "memory.url",
            "models",
            "resources.nvidia_smi",
            "web.ports",
            "web.search.url",
            "policy.allow_bypass",
            "skills.dirs",
        ] {
            assert!(serde_json::from_value::<Preferences>(json!({(key):"true"})).is_err());
        }
    }

    #[test]
    fn tool_search_switch_does_not_change_read_history() {
        let mut cfg = AgentConfig::default();
        assert!(!cfg.context.tool_search);
        for enabled in [true, false] {
            let prefs: Preferences =
                serde_json::from_value(json!({"context.tool_search":enabled.to_string()})).unwrap();
            prefs.apply(&mut cfg).unwrap();
            assert_eq!(cfg.context.tool_search, enabled);
            assert!(!cfg.context.read_history);
        }
    }

    #[test]
    fn older_answers_are_opt_in_and_independent_of_file_reads() {
        let mut cfg = AgentConfig::default();
        assert!(!cfg.context.dialogue_history);
        let patch: Preferences =
            serde_json::from_value(json!({"context.dialogue_history":"true"})).unwrap();
        patch.apply(&mut cfg).unwrap();
        assert!(cfg.context.dialogue_history && !cfg.context.read_history);
    }

    #[test]
    fn file_read_history_is_opt_in_and_independent_of_reply_settings() {
        let mut cfg = AgentConfig::default();
        assert!(!cfg.context.read_history);
        let prefs: Preferences =
            serde_json::from_value(json!({"context.read_history":"true"})).unwrap();
        prefs.apply(&mut cfg).unwrap();
        assert!(cfg.context.read_history && !cfg.context.text_replies);
        let off: Preferences =
            serde_json::from_value(json!({"context.read_history":"false"})).unwrap();
        off.apply(&mut cfg).unwrap();
        assert!(!cfg.context.read_history);
    }

    #[test]
    fn decimal_percentages_and_large_integer_budgets_are_lossless_for_the_ui() {
        let values:Preferences=serde_json::from_value(json!({"context.compact_at":"76.5","budgets.run.tokens":u64::MAX.to_string(),"web.enabled":"false"})).unwrap();
        let mut cfg = AgentConfig::default();
        values.apply(&mut cfg).unwrap();
        assert_eq!(cfg.budgets.run.tokens, Some(u64::MAX));
        assert!(!cfg.web.enabled);
        assert_eq!(percent(cfg.context.compact_at), "76.5 %");
    }
}
