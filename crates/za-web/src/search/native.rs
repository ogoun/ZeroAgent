//! Explicit multi-source search. Every request goes through the public gateway.
//! The provider list also drives policy checks, including on resume.

#[cfg(feature = "test-hooks")]
pub mod benchmark;
mod fusion;
mod sources;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::{Instant, timeout_at};
use za_core::extract::Extractor;
use za_core::{NetRequest, Tool, ToolOutput};

use self::sources::Source;
use super::{Backend, DESCRIPTION, SearchHit, WebSearch, escaped_len, render, spec};
use crate::{Body, FetchError, PROVIDER_TIMEOUT, WebGateway};

pub const NATIVE_HOSTS: [&str; 3] = ["lite.duckduckgo.com", "api.github.com", "api.crossref.org"];
pub(super) const NOTICE: &str = "Queries go to DuckDuckGo Lite, GitHub repository search and Crossref publications. Counts precede filtering. Labels show discovery sources. Open pages to verify claims. Do not retry unavailable sources automatically.";
pub(super) const SAMPLE: &str = "Partial search. DuckDuckGo: HTTP 202; GitHub: 1; Crossref: 0\n1. [GitHub] Example\n   https://github.com/example/example";

pub fn native_search_tool(gw: Arc<WebGateway>, extractor: Arc<dyn Extractor>) -> Arc<dyn Tool> {
    let mut spec = spec();
    spec.schema.description = format!("{DESCRIPTION} {NOTICE}");
    Arc::new(WebSearch {
        spec,
        gw,
        provider: Backend::Native(extractor),
    })
}

struct Reply {
    source: Source,
    result: Result<Vec<SearchHit>, String>,
    requests: Vec<NetRequest>,
}

// Independent profiles in the same process share provider cooldowns. No queuing
// behind a busy provider, no automatic retry, no busy provider blocking a sibling.
static SLOTS: [Mutex<Option<Instant>>; 3] = [const { Mutex::const_new(None) }; 3];

pub(super) async fn search(
    gw: &WebGateway,
    ex: &Arc<dyn Extractor>,
    query: &str,
    count: u32,
    deadline: Instant,
    limit: usize,
) -> ToolOutput {
    let end = deadline.min(Instant::now() + PROVIDER_TIMEOUT);
    let load = |source| fetch(gw, ex, source, query, count, end);
    let (ddg, github, papers) = tokio::join!(
        load(Source::DuckDuckGo),
        load(Source::GitHub),
        load(Source::Crossref)
    );
    combine(query, [ddg, github, papers], count, limit)
}

async fn fetch(
    gw: &WebGateway,
    ex: &Arc<dyn Extractor>,
    source: Source,
    query: &str,
    count: u32,
    deadline: Instant,
) -> Reply {
    let skipped = |reason: &str| Reply {
        source,
        result: Err(reason.to_owned()),
        requests: vec![],
    };
    let Ok(mut slot) = SLOTS[source as usize].try_lock() else {
        return skipped("busy");
    };
    if slot.is_some_and(|until| until > Instant::now()) {
        return skipped("cooldown");
    }
    let url = source.url(query, count);
    let fetched = gw.public_search(&url, deadline).await;
    let status = fetched.result.as_ref().ok().map(|b| b.status);
    let mut pause = match source {
        Source::GitHub => Duration::from_millis(6100),
        Source::Crossref => Duration::from_millis(1100),
        Source::DuckDuckGo => Duration::from_secs(2),
    };
    if matches!(status, Some(202 | 403 | 429 | 503)) {
        pause = Duration::from_secs(60);
    }
    let result = match fetched.result {
        Ok(body) => timeout_at(deadline, parse(source, ex, body, count))
            .await
            .unwrap_or_else(|_| Err("timeout".into())),
        Err(FetchError::Timeout) => Err("timeout".into()),
        Err(FetchError::Robots(_)) => Err("robots.txt".into()),
        Err(FetchError::Blocked(_)) => Err("blocked by network policy".into()),
        Err(FetchError::ProviderRedirect) => Err("redirect refused".into()),
        Err(_) => Err("network error".into()),
    };
    if matches!(&result, Err(e) if e == "CAPTCHA") {
        pause = Duration::from_secs(60);
    }
    if status.is_some() {
        *slot = Some(Instant::now() + pause);
    }
    Reply {
        source,
        result,
        requests: fetched.requests,
    }
}

async fn parse(
    source: Source,
    ex: &Arc<dyn Extractor>,
    body: Body,
    count: u32,
) -> Result<Vec<SearchHit>, String> {
    if body.status != 200 {
        return Err(format!("HTTP {}", body.status));
    }
    if body.truncated {
        return Err("response too large".into());
    }
    if source == Source::DuckDuckGo {
        let html = String::from_utf8(body.bytes).map_err(|_| "invalid encoding")?;
        let rows = ex.duckduckgo(html).await.map_err(|e| {
            if e.to_string().contains("CAPTCHA") {
                "CAPTCHA"
            } else {
                "unreadable results"
            }
        })?;
        return super::lite_hits(rows, count).map_err(str::to_owned);
    }
    tokio::task::spawn_blocking(move || source.json(&body.bytes, count))
        .await
        .map_err(|_| "parser unavailable")?
        .map_err(str::to_owned)
}

fn combine(query: &str, replies: [Reply; 3], count: u32, limit: usize) -> ToolOutput {
    let mut requests = Vec::new();
    let mut rows = Vec::new();
    let mut statuses = Vec::new();
    for reply in replies {
        requests.extend(reply.requests);
        let status = match reply.result {
            Ok(hits) => {
                let n = hits.len();
                rows.push((reply.source, hits));
                n.to_string()
            }
            Err(reason) => reason,
        };
        statuses.push(format!("{}: {status}", reply.source.label()));
    }
    let heading = match rows.len() {
        0 => "Search unavailable.",
        3 => "Search results.",
        _ => "Partial search.",
    };
    let web_missing = !rows.is_empty() && !rows.iter().any(|(s, _)| *s == Source::DuckDuckGo);
    let raw: usize = rows.iter().map(|(_, h)| h.len()).sum();
    let mut summary = format!("{heading} {}", statuses.join("; "));
    if web_missing {
        summary.push_str(". General web unavailable. Specialist sources only.");
    }
    let failed = rows.is_empty();
    let hits = fusion::rank(query, rows);
    if raw > 0 && hits.is_empty() {
        summary.push_str(" No matching links after local filtering.");
    }
    let mut text = summary;
    if escaped_len(&text) > limit {
        text = heading.to_owned();
        text.truncate(limit.min(text.len()));
    } else if !failed {
        let rest = limit.saturating_sub(escaped_len(&text) + 1);
        let body = render(&hits, count, rest, &[]);
        if escaped_len(&body) <= rest {
            text.push('\n');
            text.push_str(&body);
        }
    }
    let mut out = if failed {
        ToolOutput::error(text)
    } else {
        ToolOutput::ok(text)
    };
    out.requests = requests.into_boxed_slice();
    out
}

#[cfg(test)]
mod tests;
