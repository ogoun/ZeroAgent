//! Public summary only. The raw /slots reply can contain another user's text.
use serde::Deserialize;
use std::collections::BTreeSet;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub struct SlotCapacity {
    pub total: u16,
    pub free: u16,
    pub context: u32,
}

#[derive(Deserialize)]
struct Status {
    id: u32,
    n_ctx: u32,
    is_processing: bool,
}

fn summarize(bytes: &[u8]) -> Option<SlotCapacity> {
    let rows: Vec<Status> = serde_json::from_slice(bytes).ok()?;
    let mut ids = BTreeSet::new();
    if rows.len() > 1024 || rows.iter().any(|r| r.n_ctx == 0 || !ids.insert(r.id)) {
        return None;
    }
    Some(SlotCapacity {
        total: rows.len() as u16,
        free: rows.iter().filter(|r| !r.is_processing).count() as u16,
        context: rows.iter().map(|r| r.n_ctx).min()?,
    })
}

/// Best effort for an explicitly shared llama.cpp endpoint. No keys, proxies or redirects.
pub async fn local_capacity(base: &str) -> Option<SlotCapacity> {
    summarize(&local_body(base, "/slots").await?)
}

/// Read-only check for the settings form. Neither /props nor /slots may reach the
/// browser in full. /props can include paths, templates and command arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct LocalProfile {
    pub context: u32,
    pub slots: Option<u32>,
    pub free: Option<u16>,
    pub vision: Option<bool>,
}

pub async fn local_profile(port: std::num::NonZeroU16) -> Option<LocalProfile> {
    let base = format!("http://127.0.0.1:{port}");
    let body = local_body(&base, "/props").await?;
    let props = crate::probe::parse_props(&serde_json::from_slice(&body).ok()?).ok()?;
    let capacity = local_capacity(&base).await;
    Some(LocalProfile {
        context: capacity
            .as_ref()
            .map_or(props.n_ctx, |s| s.context.min(props.n_ctx)),
        slots: capacity
            .as_ref()
            .map(|s| u32::from(s.total))
            .or(props.total_slots.filter(|n| *n > 0)),
        free: capacity.map(|s| s.free),
        vision: props.vision,
    })
}

async fn local_body(base: &str, path: &'static str) -> Option<Vec<u8>> {
    let mut url = reqwest::Url::parse(base).ok()?;
    let ip = url
        .host_str()?
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .ok()?;
    if !ip.is_loopback()
        || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return None;
    }
    url.set_path(path);
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()?;
    let mut response = client.get(url).send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > 256 * 1024 {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_observed_slots_and_the_smallest_context() {
        let reply = br#"[{"id":4,"n_ctx":8192,"is_processing":true,"prompt":"other user"},
                         {"id":5,"n_ctx":16384,"is_processing":false}]"#;
        assert_eq!(
            summarize(reply),
            Some(SlotCapacity {
                total: 2,
                free: 1,
                context: 8192
            })
        );
        for bad in [
            "[]",
            "{}",
            r#"[{"id":0,"n_ctx":1}]"#,
            r#"[{"id":0,"n_ctx":0,"is_processing":false}]"#,
            r#"[{"id":0,"n_ctx":1,"is_processing":true},{"id":0,"n_ctx":1,"is_processing":false}]"#,
        ] {
            assert_eq!(summarize(bad.as_bytes()), None);
        }
    }

    #[tokio::test]
    async fn only_numeric_loopback_at_root() {
        for s in [
            "http://localhost",
            "https://example.invalid",
            "http://127.0.0.1/other",
            "http://user@127.0.0.1",
            "http://127.0.0.1?a=b",
            "http://[::1]/#fragment",
        ] {
            assert_eq!(local_capacity(s).await, None);
        }
    }
}
