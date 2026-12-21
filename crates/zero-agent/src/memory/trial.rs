//! Изолированный парный опыт. Доступен только в сборке test-hooks. Извлекает
//! последний запрос синтетического run, не пишет в run и не исполняет ответ.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    AREA_FILE, JournalAccess, Memory, ProjectAccess, checked_binding, memory_runtime,
    project_access, step::same_grant,
};
use crate::config::{load_config, memory_token_from_env};
use crate::journal::open_read_only_async;
use crate::models::{CommandError, start_gateway_with_options};
use crate::run::{RunError, canonical_project, existing_journal, verify_head};
use crate::secret::StoreSecrets;
use crate::trust::trust_check;
use serde_json::{Value, json};
use za_agent::{SNAPSHOT_V, Snapshot, memory_block};
use za_core::text::{Clean, clean_invisible};
use za_llm::{BackendKind, GatewayOptions, Message, ModelCall, ModelPort, Part, RequestMeta, Role};
use za_memory::{TokioClock, TrialError, ZamMemory, ZamParts, process_mask};
use za_protocol::{Priority, RunId, RunRole, RunStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Base,
    Window,
    Selected,
}

fn local(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "http"
            && u.host_str() == Some("127.0.0.1")
            && u.port().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

pub async fn compare(
    home: &Path,
    project: &Path,
    run: RunId,
    mode: Mode,
    revision: u64,
    budget: u32,
) -> Result<Value, RunError> {
    let denied = || json!({"state":"denied"});
    let project = canonical_project(project)?;
    let cfg = load_config(home).map_err(CommandError::from)?;
    let Some([endpoint]) = cfg.models.as_ref().map(|m| m.endpoints.as_slice()) else {
        return Ok(denied());
    };
    if endpoint.backend != BackendKind::OpenAiCompatible
        || endpoint.model.as_deref() != Some("fixture")
        || !endpoint.base_url.as_deref().is_some_and(local)
        || endpoint.key_ref.is_some()
        || endpoint.zam_proxy.is_some()
        || !cfg
            .memory
            .as_ref()
            .is_some_and(|m| m.enabled && local(&m.url))
    {
        return Ok(denied());
    }
    let (bound, set) = checked_binding(home, &project, JournalAccess::ReadOnly, Some(run)).await?;
    let Some(set) = set else { return Ok(denied()) };
    if !matches!(project_access(&project, &set)?, ProjectAccess::Enabled)
        || !bound.binding.writable
        || bound.binding.solution.is_none()
        || (set.files.contains_key(AREA_FILE) && bound.binding.area.is_none())
    {
        return Ok(denied());
    }
    let dir = existing_journal(home, &project)?;
    let store = open_read_only_async(&dir).await?;
    let Some(row) = store.get_run(run).await? else {
        return Ok(denied());
    };
    let Some((seq, raw)) = store.latest_snapshot(run).await? else {
        return Ok(denied());
    };
    let Ok(snap) = serde_json::from_value::<Snapshot>(raw) else {
        return Ok(denied());
    };
    let Some(anchor) = snap.audit_head.as_ref() else {
        return Ok(denied());
    };
    verify_head(&store, anchor).await?;
    if row.role != RunRole::Top
        || row.parent_id.is_some()
        || row.status != RunStatus::Done
        || snap.v != SNAPSHOT_V
        || !snap.trusted
        || !snap.task.starts_with("[PR14 fixture] ")
        || snap.setup.project_id != bound.binding.project_id
        || snap.setup.project_dir != project
        || !same_grant(&store, &set, anchor.seq).await
    {
        return Ok(denied());
    }
    let Ok(Some(mut view)) = za_agent::inspect(&store, run, None).await else {
        return Ok(denied());
    };
    drop(store);
    if view.endpoint != endpoint.id
        || view.turn != snap.turn
        || view.input.is_none()
        || view
            .request
            .messages
            .iter()
            .flat_map(|m| &m.parts)
            .any(|p| matches!(p, Part::Reasoning { .. }))
    {
        return Ok(denied());
    }
    let token = memory_token_from_env();
    if token.is_none() {
        return Ok(denied());
    }
    let secrets = Arc::new(StoreSecrets::unrevealed(&cfg, token.as_ref()));
    let mask = Arc::new(process_mask(token.as_ref()));
    let solution = bound.vault();
    let Memory::On(rt) = memory_runtime(&cfg, bound.binding, solution, token, &mask).await else {
        return Ok(denied());
    };
    let port = ZamMemory::new(ZamParts {
        client: rt.client,
        discovery: rt.discovery,
        binding: rt.binding,
        masker: mask.clone(),
        store: None,
        clock: Arc::new(TokioClock),
    });
    // У HTTP-ответчика нет локального выделения VRAM. При ретрансляции в llama.cpp
    // стенд проверяет загрузку GPU и свободные слоты перед каждым запросом.
    // У сравнения одна попытка. После обрыва повтор потребовал бы новой проверки
    // прав, новой квитанции и отдельного учёта входа.
    let mut options = GatewayOptions::default();
    options.retry.max_retries = 0;
    let started = start_gateway_with_options(home, &cfg, false, secrets, options).await?;
    started.gateway.wait_probed(Duration::from_secs(5)).await;
    let before = Instant::now();
    let trial = if mode == Mode::Base {
        None
    } else {
        match port.context_trial(run, budget, revision, snap.epoch).await {
            Ok(t) => Some(t),
            Err(TrialError::Unsupported) => None,
            Err(e) => return Ok(json!({"state":e})),
        }
    };
    let mut required = 0;
    let mut optional = 0;
    let mut total = 0;
    let mut sources = Vec::new();
    if let Some(t) = &trial {
        let selection = if mode == Mode::Window {
            (0..t.steps().len()).map(|i| (i, false)).collect::<Vec<_>>()
        } else {
            t.selected().to_vec()
        };
        let mut text = String::new();
        for (i, mandatory) in selection {
            let clean = clean_invisible(&t.steps()[i], Clean::Untrusted).0;
            let filtered = mask.current().mask(&clean).into_owned();
            let bytes = za_agent::escape_untrusted(&filtered).len();
            if mandatory {
                required += bytes;
            } else {
                optional += bytes;
            }
            sources.push(json!({"seq":i+1, "rev":0, "required":mandatory}));
            text.push_str(&filtered);
        }
        let block = memory_block("history", &text);
        total = block.len();
        if total > budget as usize
            || view
                .estimate
                .saturating_add(total as u32)
                .saturating_add(view.request.max_output_tokens.unwrap_or(0))
                > view.n_ctx
        {
            return Ok(json!({"state":"overflow"}));
        }
        view.request.messages.push(Message {
            role: Role::User,
            parts: vec![Part::Text(block)],
        });
    }
    // Не держать блокировку проекта на время загрузки контекста и зонда модели.
    let authorized = async || -> Result<bool, RunError> {
        let store = open_read_only_async(&dir).await?;
        let check = trust_check(&store, &project).await?;
        Ok(check.trusted
            && check.set == set
            && same_grant(&store, &set, anchor.seq).await
            && store
                .latest_snapshot(run)
                .await?
                .is_some_and(|(now, _)| now == seq)
            && load_config(home).is_ok_and(|now| now == cfg))
    };
    if !authorized().await? {
        return Ok(denied());
    }
    let call = ModelCall {
        endpoint: view.endpoint,
        meta: RequestMeta {
            run_id: run,
            priority: Priority::Arena,
            session: None,
            max_wait: Some(Duration::from_secs(5)),
        },
        request: view.request,
    };
    let model_start = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(35), async {
        started.gateway.stream(call).await?.collect().await
    })
    .await;
    let response = match result {
        Ok(Ok(response)) => response,
        Ok(Err(err)) => return Ok(json!({"state":"model_error","class":err.class,"bytes":total})),
        Err(_) => return Ok(json!({"state":"model_error","class":"timeout","bytes":total})),
    };
    let model_ms = model_start.elapsed().as_millis();
    let acknowledged = match trial {
        Some(t) if mode == Mode::Selected && authorized().await? => {
            t.included(required, optional, total).await
        }
        _ => false,
    };
    Ok(
        json!({"state":"finished","fallback":mode!=Mode::Base && total==0,"bytes":total,
        "sources":sources,"turn":view.turn,"acknowledged":acknowledged,
        "expected_revision":revision,"epoch":snap.epoch,"budget_bytes":budget,"model":"fixture","role":"top",
        "usage":response.usage,"model_ms":model_ms,"elapsed_ms":before.elapsed().as_millis(),
        "text_only":response.message.parts.iter().all(|p|matches!(p,Part::Text(_))) }),
    )
}
