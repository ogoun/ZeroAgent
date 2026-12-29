//! Explicit multi-source search. Every request goes through the public gateway.
//! The provider list also drives policy checks, including on resume.

#[cfg(feature = "test-hooks")]
pub mod benchmark;
mod cooldown;
mod fusion;
mod sources;

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, timeout_at};
use za_core::extract::Extractor;
use za_core::{NetRequest, Tool, ToolOutput};

use self::sources::Source;
use super::{Backend, DESCRIPTION, SearchHit, WebSearch, escaped_len, render, spec};
use crate::{Body, FetchError, PROVIDER_TIMEOUT, WebGateway};

pub const NATIVE_HOSTS: [&str; 3] = ["lite.duckduckgo.com", "api.github.com", "api.crossref.org"];
pub(super) const NOTICE: &str = "Queries go to DuckDuckGo Lite, GitHub repository search and Crossref publications. Counts precede filtering. Labels show discovery sources. Open pages to verify claims. Do not retry unavailable sources automatically.";
pub(super) const SAMPLE: &str = "Partial search. DuckDuckGo: HTTP 202; GitHub: 1; Crossref: 0\n1. [GitHub] Example\n   https://github.com/example/example";

const FIRECRAWL_HOST: &str = "api.firecrawl.dev";
const REGISTRIES: [&str; 2] = ["crates.io", "registry.npmjs.org"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NativeOptions {
    pub firecrawl: bool,
    pub registries: bool,
    pub project_index: bool,
}

impl NativeOptions {
    /// Full description recorded in the run snapshot, including optional recipients and storage.
    pub fn description(self) -> String {
        format!("{DESCRIPTION} {}", self.notice())
    }

    pub fn hosts(self) -> Vec<String> {
        let mut hosts = NATIVE_HOSTS.map(str::to_owned).to_vec();
        if self.firecrawl {
            hosts.push(FIRECRAWL_HOST.into())
        }
        if self.registries {
            hosts.extend(REGISTRIES.map(str::to_owned))
        }
        hosts
    }
    fn enabled(self, source: Source) -> bool {
        match source {
            Source::Crates | Source::Npm => self.registries,
            Source::Project => self.project_index,
            Source::Firecrawl => self.firecrawl,
            _ => true,
        }
    }
    fn notice(self) -> String {
        let mut text = NOTICE.to_owned();
        if self.firecrawl {
            text.push_str(" Firecrawl receives the query only if DuckDuckGo fails or returns no usable links.");
        }
        text.push_str(" Use papers: or github: to query only Crossref or GitHub.");
        if self.registries {
            text.push_str(" Use crates: or npm: for just that package registry.");
        }
        if self.project_index {
            text.push_str(" First use local: to search previously read pages in this trusted project offline. Reopen for current facts.");
        }
        text
    }
}

fn route(query: &str) -> Option<(Source, &str)> {
    let (prefix, rest) = query.split_once(':')?;
    let source = match prefix.trim().to_ascii_lowercase().as_str() {
        "crates" => Source::Crates,
        "npm" => Source::Npm,
        "papers" => Source::Crossref,
        "github" => Source::GitHub,
        "local" => Source::Project,
        _ => return None,
    };
    Some((source, rest.trim()))
}

type Pending = std::collections::BTreeMap<
    (String, u32, usize),
    std::sync::Weak<tokio::sync::OnceCell<ToolOutput>>,
>;

pub(super) struct Native {
    opts: NativeOptions,
    ex: Arc<dyn Extractor>,
    pending: std::sync::Mutex<Pending>,
}

impl Native {
    pub(super) fn subjects(&self, args: &serde_json::Value) -> Vec<String> {
        if let Some((source, _)) = args["query"].as_str().and_then(route) {
            if source == Source::Project || !self.opts.enabled(source) {
                return vec![];
            }
            return vec![source.host().to_owned()];
        }
        let mut opts = self.opts;
        // A null argument enumerates every possible recipient for the audit.
        if !args.is_null() {
            opts.registries = false;
        }
        opts.hosts()
    }

    pub(super) fn notice(&self) -> String {
        self.opts.notice()
    }

    // One tool instance per run. Never share results across policies/projects.
    // Waiters do not re-log someone else's network requests.
    pub(super) async fn search(
        &self,
        gw: &WebGateway,
        query: &str,
        count: u32,
        deadline: Instant,
        limit: usize,
    ) -> ToolOutput {
        let key = (query.to_owned(), count, limit);
        let cell = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|_, v| v.strong_count() > 0);
            let slot = pending.entry(key).or_default();
            slot.upgrade().unwrap_or_else(|| {
                let cell = Arc::new(tokio::sync::OnceCell::new());
                *slot = Arc::downgrade(&cell);
                cell
            })
        };
        let mut leader = false;
        let output = cell.get_or_init(|| {
            leader = true;
            self.collect(gw, query, count, deadline, limit)
        });
        let mut out = match timeout_at(deadline, output).await {
            Ok(o) => o.clone(),
            Err(_) => return ToolOutput::error("Search timeout"),
        };
        if !leader {
            out.requests = Box::default();
        }
        out
    }

    async fn collect(
        &self,
        gw: &WebGateway,
        query: &str,
        count: u32,
        deadline: Instant,
        limit: usize,
    ) -> ToolOutput {
        let end = deadline.min(Instant::now() + PROVIDER_TIMEOUT);
        if let Some((source, terms)) = route(query) {
            if !self.opts.enabled(source) {
                return ToolOutput::error("Search source disabled. No query sent.");
            }
            if terms.is_empty() {
                return ToolOutput::error("Missing search terms. No query sent.");
            }
            let reply = if source == Source::Project {
                local(gw, terms, count).await
            } else {
                fetch(gw, &self.ex, source, terms, count, end).await
            };
            return combine(terms, [reply], count, limit);
        }
        let load = |s| fetch(gw, &self.ex, s, query, count, end);
        let web = async {
            let first = if self.opts.firecrawl {
                // Leave at least half the total budget for the fallback.
                let now = Instant::now();
                now + end.saturating_duration_since(now) / 2
            } else {
                end
            };
            let primary = fetch(gw, &self.ex, Source::DuckDuckGo, query, count, first).await;
            let backup = if self.opts.firecrawl && need_backup(&primary) && Instant::now() < end {
                Some(load(Source::Firecrawl).await)
            } else {
                None
            };
            (primary, backup)
        };
        let ((ddg, backup), github, papers) =
            tokio::join!(web, load(Source::GitHub), load(Source::Crossref));
        let mut replies = vec![ddg, github, papers];
        if let Some(r) = backup {
            replies.push(r);
        }
        if self.opts.project_index
            && gw.project_index.is_some()
            && !replies
                .iter()
                .any(|r| r.source.general() && !need_backup(r))
        {
            let read = local(gw, query, count).await;
            if !need_backup(&read) {
                replies.push(read);
            }
        }
        combine(query, replies, count, limit)
    }
}

async fn local(gw: &WebGateway, terms: &str, count: u32) -> Reply {
    Reply {
        source: Source::Project,
        requests: vec![],
        result: crate::index::lookup(gw, terms, count).await,
    }
}

pub fn native_search_tool(gw: Arc<WebGateway>, extractor: Arc<dyn Extractor>) -> Arc<dyn Tool> {
    native_with_options(gw, extractor, NativeOptions::default())
}

pub fn native_with_options(
    gw: Arc<WebGateway>,
    ex: Arc<dyn Extractor>,
    mut opts: NativeOptions,
) -> Arc<dyn Tool> {
    opts.project_index &= gw.project_index.is_some();
    let mut spec = spec();
    spec.schema.description = opts.description();
    Arc::new(WebSearch {
        spec,
        gw,
        provider: Backend::Native(Arc::new(Native {
            opts,
            ex,
            pending: Default::default(),
        })),
    })
}

struct Reply {
    source: Source,
    result: Result<Vec<SearchHit>, String>,
    requests: Vec<NetRequest>,
}

fn need_backup(reply: &Reply) -> bool {
    !matches!(&reply.result, Ok(v) if v.iter().any(|hit| fusion::identity(&hit.url).is_some()))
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
    let Ok(mut slot) = gw.native_slots[source as usize].try_lock() else {
        return skipped("busy");
    };
    if slot.is_some_and(|until| until > Instant::now()) {
        return skipped("cooldown");
    }
    let mut lease = if let Some(dir) = gw.search_dir.clone() {
        match tokio::task::spawn_blocking(move || cooldown::Lease::take(&dir, source)).await {
            Ok(Ok(l)) => Some(l),
            Ok(Err(reason)) => return skipped(reason),
            Err(_) => return skipped("cooldown storage unavailable"),
        }
    } else {
        None
    };
    let fetched = if source == Source::Firecrawl {
        gw.firecrawl(query, count, deadline).await
    } else {
        gw.public_search(&source.url(query, count), deadline).await
    };
    let status = fetched.result.as_ref().ok().map(|b| b.status);
    let retry = fetched.result.as_ref().ok().and_then(|b| b.retry_after);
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
    let pause = cooldown::pause(
        source,
        status,
        retry,
        matches!(&result,Err(e) if e=="CAPTCHA"),
    );
    let pause = if status.is_some() || fetched.requests.iter().any(|r| r.status.is_some()) {
        pause
    } else {
        Duration::ZERO
    };
    if !pause.is_zero() {
        *slot = Some(Instant::now() + pause);
    }
    if let Some(mut lease) = lease.take()
        && lease.set(pause).is_err()
    {
        tracing::warn!(
            provider = source.label(),
            "search cooldown could not be saved"
        );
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

fn combine(
    query: &str,
    replies: impl IntoIterator<Item = Reply>,
    count: u32,
    limit: usize,
) -> ToolOutput {
    let mut requests = Vec::new();
    let mut rows = Vec::new();
    let mut statuses = Vec::new();
    let mut general_requested = false;
    for reply in replies {
        general_requested |= reply.source.general();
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
        n if n == statuses.len() => "Search results.",
        _ => "Partial search.",
    };
    let web_missing =
        general_requested && !rows.is_empty() && !rows.iter().any(|(s, _)| s.general());
    let raw: usize = rows.iter().map(|(_, h)| h.len()).sum();
    let mut summary = format!("{heading} {}", statuses.join("; "));
    if web_missing {
        summary.push_str(". General web unavailable.");
    }
    if rows.iter().any(|(s, _)| *s == Source::Project) {
        summary.push_str(
            " Previously read pages may be stale. Reopen to verify versions and current facts.",
        );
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
