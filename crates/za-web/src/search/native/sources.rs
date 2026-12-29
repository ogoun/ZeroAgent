use serde::Deserialize;
use url::Url;

use super::super::{SNIPPET_MAX_CHARS, SearchHit, TITLE_MAX_CHARS, hit_url, plain};
use super::{FIRECRAWL_HOST, NATIVE_HOSTS, REGISTRIES};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Source {
    DuckDuckGo,
    GitHub,
    Crossref,
    Firecrawl,
    Crates,
    Npm,
    Project,
}

impl Source {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::GitHub => "GitHub",
            Self::Crossref => "Crossref",
            Self::Firecrawl => "Firecrawl",
            Self::Crates => "crates.io",
            Self::Npm => "npm",
            Self::Project => "Project",
        }
    }

    pub(super) fn host(self) -> &'static str {
        match self {
            Self::DuckDuckGo | Self::GitHub | Self::Crossref => NATIVE_HOSTS[self as usize],
            Self::Firecrawl => FIRECRAWL_HOST,
            Self::Crates => REGISTRIES[0],
            Self::Npm => REGISTRIES[1],
            Self::Project => unreachable!("offline index"),
        }
    }

    pub(super) fn general(self) -> bool {
        matches!(self, Self::DuckDuckGo | Self::Firecrawl)
    }

    /// The fallback's upstreams are not disclosed. Conservatively group it
    /// with general search. A cached page is evidence of a past read only.
    pub(super) fn family(self) -> Self {
        if self.general() {
            Self::DuckDuckGo
        } else {
            self
        }
    }

    pub(super) fn url(self, query: &str, count: u32) -> Url {
        let path = match self {
            Self::DuckDuckGo => "/lite/",
            Self::GitHub => "/search/repositories",
            Self::Crossref => "/works",
            Self::Crates => "/api/v1/crates",
            Self::Npm => "/-/v1/search",
            Self::Firecrawl => return Url::parse(crate::gateway::FIRECRAWL).expect("fixed URL"),
            Self::Project => unreachable!("offline index"),
        };
        let host = self.host();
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
            Self::Crates => {
                url.query_pairs_mut()
                    .append_pair("q", query)
                    .append_pair("per_page", &count);
            }
            Self::Npm => {
                url.query_pairs_mut()
                    .append_pair("text", query)
                    .append_pair("size", &count);
            }
            Self::Firecrawl | Self::Project => unreachable!(),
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
            Self::DuckDuckGo | Self::Project => return Err(invalid),
            Self::Firecrawl => return firecrawl(bytes, count),
            Self::Crates | Self::Npm => return packages(self, bytes, count),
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

fn firecrawl(bytes: &[u8], count: u32) -> Result<Vec<SearchHit>, &'static str> {
    #[derive(Deserialize)]
    struct Response {
        success: bool,
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        web: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        url: String,
        title: Option<String>,
        description: Option<String>,
    }
    let response: Response =
        serde_json::from_slice(bytes).map_err(|_| "invalid search response")?;
    if !response.success {
        return Err("provider rejected search");
    }
    let rows = response.data.ok_or("invalid search response")?.web;
    let mut hits = vec![];
    for row in rows.iter().take(count as usize) {
        let Some(url) = hit_url(&row.url) else {
            continue;
        };
        if crate::parse_url(&url).is_err() {
            continue;
        }
        hits.push(SearchHit {
            title: plain(row.title.as_deref().unwrap_or(&url), TITLE_MAX_CHARS),
            snippet: plain(
                row.description.as_deref().unwrap_or_default(),
                SNIPPET_MAX_CHARS,
            ),
            url,
        });
    }
    if !rows.is_empty() && hits.is_empty() {
        return Err("no usable links");
    }
    Ok(hits)
}

fn packages(source: Source, bytes: &[u8], count: u32) -> Result<Vec<SearchHit>, &'static str> {
    let invalid = "invalid registry response";
    let data: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid)?;
    let npm = source == Source::Npm;
    let (key, version, base) = if npm {
        ("objects", "version", "https://www.npmjs.com/package/")
    } else {
        ("crates", "max_version", "https://crates.io/crates/")
    };
    let rows = data[key].as_array().ok_or(invalid)?;
    let mut hits = vec![];
    for row in rows.iter().take(count as usize) {
        let item = if npm { &row["package"] } else { row };
        let Some(name) = item["name"].as_str() else {
            continue;
        };
        let valid = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        };
        if name.len() > 214
            || !(valid(name)
                || npm
                    && name
                        .strip_prefix('@')
                        .and_then(|s| s.split_once('/'))
                        .is_some_and(|(a, b)| valid(a) && valid(b)))
        {
            continue;
        }
        let Some(v) = item[version].as_str() else {
            continue;
        };
        hits.push(SearchHit {
            url: format!("{base}{name}"),
            title: plain(&format!("{name} {v}"), TITLE_MAX_CHARS),
            snippet: plain(
                item["description"].as_str().unwrap_or_default(),
                SNIPPET_MAX_CHARS,
            ),
        });
    }
    if !rows.is_empty() && hits.is_empty() {
        return Err("no usable packages");
    }
    Ok(hits)
}
