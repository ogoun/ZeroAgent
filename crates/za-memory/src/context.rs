//! Диагностика context_blocks_v2 для уже зарегистрированной сессии. Только чтение.
//! Запрос фиксирован. Не передаём ввод пользователя и не сохраняем ответ в журнал.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use za_core::memory::ContextShadow;
use za_protocol::RunId;

use crate::scope::is_guid;
use crate::session::{AGENT, SESSIONS_PATH};
use crate::{Ctx, ErrorKind, Link, Method, RunBinding, ZamError, session_id};

const LIMIT: Duration = Duration::from_secs(3);

#[cfg(feature = "test-hooks")]
pub(crate) mod trial;

pub(crate) async fn shadow(
    link: &Link,
    binding: &RunBinding,
    run: RunId,
    budget: u32,
    epoch: u32,
) -> ContextShadow {
    let budget = budget.min(16_384);
    let (id, packet) = match fetch(link, binding, run, budget, "shadow", None, epoch).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let cx = context(&id, binding);
    let path = format!("{SESSIONS_PATH}/{id}/context");
    let client = link.client();
    let Some(mut report) = summarize(packet, budget, epoch) else {
        return ContextShadow::InvalidResponse;
    };
    // В v2 отсутствует фаза shadow. Новую квитанцию о доставке не создаём.
    if let ContextShadow::Observed {
        session_receipts, ..
    } = &mut report
    {
        match client
            .get_json(&format!("{path}/receipts"), &cx, LIMIT)
            .await
        {
            Ok(v) => *session_receipts = receipt_count(&v),
            Err(e)
                if matches!(
                    e.kind,
                    ErrorKind::Auth | ErrorKind::Forbidden | ErrorKind::NotFound
                ) =>
            {
                return ContextShadow::Denied;
            }
            Err(_) => {}
        }
    }
    report
}

fn context<'a>(id: &'a str, binding: &'a RunBinding) -> Ctx<'a> {
    Ctx {
        session: Some(id),
        solution: binding.solution.as_deref(),
        area: binding.area.as_deref(),
    }
}

async fn fetch(
    link: &Link,
    binding: &RunBinding,
    run: RunId,
    budget: u32,
    turn: &str,
    revision: Option<u64>,
    epoch: u32,
) -> Result<(String, Value), ContextShadow> {
    if !binding.solution.as_deref().is_some_and(is_guid)
        || !binding.writable
        || binding.project_id.len() != 16
        || !binding.project_id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(ContextShadow::Unbound);
    }
    if !link.client().has_token() {
        return Err(ContextShadow::Denied);
    }
    if !link.available().await {
        return Err(ContextShadow::Unavailable);
    }
    if !link.has("context_blocks_v2") {
        return Err(ContextShadow::Unsupported);
    }
    let id = session_id(&binding.project_id, run);
    let cx = context(&id, binding);
    let path = format!("{SESSIONS_PATH}/{id}");
    let client = link.client();
    let session = match client.get_json(&path, &cx, LIMIT).await {
        Ok(v) => v,
        Err(e) if e.kind == ErrorKind::NotFound => return Err(ContextShadow::NoSession),
        Err(e) => return Err(failure(e)),
    };
    // Не вызывать register при отсутствии или несовпадении: он меняет метаданные сессии.
    if !crate::session::matches_binding(&session, &id, binding)
        || (revision.is_some() && session["agent_type"] != crate::session::AGENT_TYPE_TOP)
    {
        return Err(ContextShadow::Denied);
    }
    let path = format!("{path}/context");
    let mut body = json!({
        "version": 2, "agent": AGENT, "epoch": epoch, "turn": turn, "query": "Продолжай",
        "timeout_ms": 1500, "budget_tokens": budget,
    });
    if let Some(rev) = revision {
        body["state_rev"] = json!(rev);
    }
    let (_, packet) = client
        .send_json(Method::POST, &path, &body, &cx, None, None, LIMIT)
        .await
        .map_err(failure)?;
    Ok((id, packet))
}

fn receipt_count(v: &Value) -> Option<u64> {
    match v.get("latest")? {
        Value::Null if v.get("count").is_none() => Some(0),
        Value::Object(_) => v["count"].as_u64().filter(|n| *n > 0),
        _ => None,
    }
}

fn failure(e: ZamError) -> ContextShadow {
    match e.kind {
        ErrorKind::Auth | ErrorKind::Forbidden => ContextShadow::Denied,
        ErrorKind::Protocol | ErrorKind::NotZam => ContextShadow::InvalidResponse,
        _ => ContextShadow::Unavailable,
    }
}

#[derive(Deserialize)]
struct Packet {
    version: u32,
    epoch: u64,
    receipt: String,
    blocks: Vec<Block>,
    coverage: Coverage,
    cost: Cost,
    missing: Vec<String>,
    elapsed_ms: u64,
}

#[derive(Deserialize)]
struct Block {
    text: String,
    required: bool,
}

#[derive(Deserialize)]
struct Coverage {
    latest: u64,
    included: Vec<[u64; 2]>,
    gaps: Vec<[u64; 2]>,
}

#[derive(Deserialize)]
struct Cost {
    estimated: bool,
    required: u64,
    optional: u64,
    wrapper: u64,
    total: u64,
    cap: u32,
    required_overflow: bool,
}

fn summarize(value: Value, budget: u32, epoch: u32) -> Option<ContextShadow> {
    let p: Packet = serde_json::from_value(value).ok()?;
    let c = p.cost;
    let coverage = p.coverage;
    if p.version != 2
        || p.epoch != u64::from(epoch)
        || p.receipt.len() != 64
        || !p.receipt.bytes().all(|b| b.is_ascii_hexdigit())
        || !c.estimated
        || c.cap != budget
        || c.required.checked_add(c.optional)?.checked_add(c.wrapper)? != c.total
        || c.required_overflow != (c.total > u64::from(c.cap))
        || (c.required_overflow && !p.blocks.is_empty())
        || p.blocks.iter().map(|b| b.text.len() as u64).sum::<u64>() > c.total
        || coverage
            .included
            .iter()
            .chain(&coverage.gaps)
            .any(|[lo, hi]| lo > hi || *hi > coverage.latest)
    {
        return None;
    }
    Some(ContextShadow::Observed {
        blocks: p.blocks.len(),
        required: p.blocks.iter().filter(|b| b.required).count(),
        latest_step: coverage.latest,
        gap_ranges: coverage.gaps.len(),
        missing: p.missing.len(),
        estimated_bytes: c.total,
        budget_bytes: budget,
        required_overflow: c.required_overflow,
        server_ms: p.elapsed_ms,
        session_receipts: None,
    })
}
