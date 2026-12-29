use serde::Deserialize;
use url::Url;

use super::super::{SNIPPET_MAX_CHARS, SearchHit, TITLE_MAX_CHARS, hit_url, plain};
use super::NATIVE_HOSTS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Source {
    DuckDuckGo,
    GitHub,
    Crossref,
}

impl Source {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::GitHub => "GitHub",
            Self::Crossref => "Crossref",
        }
    }

    pub(super) fn url(self, query: &str, count: u32) -> Url {
        let path = match self {
            Self::DuckDuckGo => "/lite/",
            Self::GitHub => "/search/repositories",
            Self::Crossref => "/works",
        };
        let host = NATIVE_HOSTS[self as usize];
        let mut url = Url::parse(&format!("https://{host}{path}")).expect("fixed public source");
        let count = count.to_string();
        match self {
            Self::DuckDuckGo => {
                url.query_pairs_mut().append_pair("q", query);
            }
            Self::GitHub => {
                url.query_pairs_mut()
                    .append_pair("q", query)
                    .append_pair("per_page", &count);
            }
            Self::Crossref => {
                url.query_pairs_mut()
                    .append_pair("query.bibliographic", query)
                    .append_pair("rows", &count)
                    .append_pair("select", "title,URL,publisher");
            }
        }
        url
    }

    pub(super) fn json(self, bytes: &[u8], count: u32) -> Result<Vec<SearchHit>, &'static str> {
        let mut hits = Vec::new();
        let mut push = |link: &str, host: &str, title: &str, snippet: &str| {
            let Some(url) = hit_url(link) else { return };
            let Ok(parsed) = Url::parse(&url) else { return };
            if parsed.scheme() != "https"
                || parsed.host_str() != Some(host)
                || parsed.port().is_some()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.path() == "/"
            {
                return;
            }
            hits.push(SearchHit {
                url,
                title: plain(title, TITLE_MAX_CHARS),
                snippet: plain(snippet, SNIPPET_MAX_CHARS),
            });
        };
        let invalid = "invalid search response";
        let empty = match self {
            Self::DuckDuckGo => return Err(invalid),
            Self::GitHub => {
                let page: Page<Repository> = serde_json::from_slice(bytes).map_err(|_| invalid)?;
                if page.incomplete_results {
                    return Err("incomplete search response");
                }
                for row in page.items.iter().take(count as usize) {
                    push(
                        &row.html_url,
                        "github.com",
                        &row.full_name,
                        row.description.as_deref().unwrap_or(""),
                    );
                }
                page.items.is_empty()
            }
            Self::Crossref => {
                let response: Papers = serde_json::from_slice(bytes).map_err(|_| invalid)?;
                if response.status != "ok" {
                    return Err(invalid);
                }
                for row in response.message.items.iter().take(count as usize) {
                    let title = row.title.first().map_or("", String::as_str);
                    push(
                        &row.url,
                        "doi.org",
                        title,
                        row.publisher.as_deref().unwrap_or(""),
                    );
                }
                response.message.items.is_empty()
            }
        };
        if !empty && hits.is_empty() {
            return Err("no usable links");
        }
        Ok(hits)
    }
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default)]
    incomplete_results: bool,
    items: Vec<T>,
}
#[derive(Deserialize)]
struct Repository {
    full_name: String,
    html_url: String,
    description: Option<String>,
}
#[derive(Deserialize)]
struct Papers {
    status: String,
    message: Page<Paper>,
}
#[derive(Deserialize)]
struct Paper {
    #[serde(default)]
    title: Vec<String>,
    #[serde(rename = "URL")]
    url: String,
    publisher: Option<String>,
}
