//! Capture once, rerank the same documents offline. Test builds only.

use super::{
    Arc, Extractor, Instant, PROVIDER_TIMEOUT, SearchHit, Source, WebGateway, fetch, fusion,
};

const SOURCES: [Source; 3] = [Source::DuckDuckGo, Source::GitHub, Source::Crossref];

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Observation {
    pub hits: Result<Vec<SearchHit>, String>,
    pub requests: usize,
    pub millis: u128,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sample {
    pub query: String,
    pub sources: [Observation; 3],
}

impl Sample {
    pub async fn collect(
        gw: &WebGateway,
        ex: &Arc<dyn Extractor>,
        query: &str,
        disabled: &mut [bool; 3],
    ) -> Self {
        let start = Instant::now();
        let inactive = *disabled;
        let load = |source| async move {
            if inactive[source as usize] {
                return Observation {
                    hits: Err("suspended".into()),
                    requests: 0,
                    millis: 0,
                };
            }
            let r = fetch(gw, ex, source, query, 5, start + PROVIDER_TIMEOUT).await;
            Observation {
                hits: r.result,
                requests: r.requests.len(),
                millis: start.elapsed().as_millis(),
            }
        };
        let (web, repos, works) =
            tokio::join!(load(SOURCES[0]), load(SOURCES[1]), load(SOURCES[2]));
        let sources = [web, repos, works];
        for (off, result) in disabled.iter_mut().zip(&sources) {
            if let Err(e) = &result.hits {
                *off |= matches!(
                    e.as_str(),
                    "CAPTCHA" | "HTTP 202" | "HTTP 403" | "HTTP 429" | "HTTP 503" | "robots.txt"
                );
            }
        }
        Self {
            query: query.to_owned(),
            sources,
        }
    }

    pub fn ranked(&self, web_only: bool) -> Vec<SearchHit> {
        let lists = SOURCES
            .into_iter()
            .zip(&self.sources)
            .take(if web_only { 1 } else { SOURCES.len() })
            .filter_map(|(source, r)| Some((source, r.hits.as_ref().ok()?.clone())))
            .collect();
        fusion::rank(&self.query, lists)
    }
}
