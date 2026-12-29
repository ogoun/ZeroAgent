//! Predeclared public queries. The metric is a URL match, not a verified answer.
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use url::Url;
use za_core::extract::Extractor;
use za_jail::DirectRunner;
use za_web::{SearchHit, WebConfig, WebGateway, benchmark::Sample};
use zero_agent::extract::ProcessExtractor;

fn cases() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    let mut cases = Vec::new();
    for line in include_str!("search.tsv").lines() {
        let [topic, urls, ru, en]: [&str; 4] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        cases.push((topic, "ru", ru, urls));
        cases.push((topic, "en", en, urls));
    }
    cases
}

fn target(url: &str, prefixes: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    let Some(host) = url.domain() else {
        return false;
    };
    prefixes.split('|').any(|prefix| {
        let (domain, path) = prefix.split_once('/').unwrap();
        (host == domain || host.ends_with(&format!(".{domain}")))
            && url
                .path()
                .trim_start_matches('/')
                .to_ascii_lowercase()
                .starts_with(&path.to_ascii_lowercase())
    })
}

fn position(hits: &[SearchHit], urls: &str) -> usize {
    hits.iter()
        .take(5)
        .position(|h| target(&h.url, urls))
        .map_or(0, |i| i + 1)
}

#[test]
fn paired_search_cases() {
    assert_eq!(cases().len(), 40);
    for (_, _, q, urls) in cases() {
        assert!(!q.is_empty() && q.chars().count() <= 400);
        for prefix in urls.split('|') {
            assert!(target(&format!("https://{prefix}"), urls));
        }
    }
    assert!(!target("https://notpython.org/downloads/", "python.org/"));
    assert!(!target(
        "https://python.org.example/downloads/",
        "python.org/"
    ));
}

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/native-search")
}

#[tokio::test]
#[ignore = "public network, 40 fixed queries, run separately with BFG_SEARCH_EVAL=collect"]
async fn collect_native_search() {
    if std::env::var("BFG_SEARCH_EVAL").as_deref() != Ok("collect") {
        return;
    }
    let dir = folder();
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    assert!(
        !dir.join("00.json").exists(),
        "archive the previous sample first"
    );
    let ex: Arc<dyn Extractor> = Arc::new(ProcessExtractor::new(
        Arc::new(DirectRunner),
        env!("CARGO_BIN_EXE_bfg").into(),
        dir.clone(),
    ));
    let gw = WebGateway::new(WebConfig::default()).unwrap();
    let mut disabled = [false; 3];
    for (i, (topic, lang, query, _)) in cases().into_iter().enumerate() {
        if i > 0 && !disabled.iter().all(|off| *off) {
            tokio::time::sleep(Duration::from_millis(if disabled[1] { 2200 } else { 6200 })).await;
        }
        let sample = Sample::collect(&gw, &ex, query, &mut disabled).await;
        let counts = sample
            .sources
            .each_ref()
            .map(|r| r.hits.as_ref().map(Vec::len));
        println!("{i} {topic} {lang} {counts:?}");
        let mut file = fs::File::create_new(dir.join(format!("{i:02}.json"))).unwrap();
        serde_json::to_writer(&mut file, &sample).unwrap();
    }
}

#[test]
#[ignore = "offline replay of a previous collect_native_search run with BFG_SEARCH_EVAL=replay"]
fn replay_native_search() {
    if std::env::var("BFG_SEARCH_EVAL").as_deref() != Ok("replay") {
        return;
    }
    let mut totals = [0usize; 3];
    let mut paired = [0usize; 3];
    let mut available = [0usize; 3];
    let mut elapsed = Vec::new();
    let mut used = [0usize; 3];
    println!("id topic lang ddg rerank native ddg_count native_count requests millis");
    for (i, (topic, lang, query, urls)) in cases().into_iter().enumerate() {
        let sample: Sample =
            serde_json::from_slice(&fs::read(folder().join(format!("{i:02}.json"))).unwrap())
                .unwrap();
        assert_eq!(sample.query, query);
        let baseline = sample.sources[0].hits.as_deref().unwrap_or_default();
        let rerank = sample.ranked(true);
        let native = sample.ranked(false);
        let positions = [
            position(baseline, urls),
            position(&rerank, urls),
            position(&native, urls),
        ];
        for (j, source) in sample.sources.iter().enumerate() {
            available[j] += usize::from(source.hits.is_ok());
            used[j] += source.requests;
            totals[j] += usize::from(positions[j] > 0);
            paired[j] += usize::from(positions[j] > 0 && sample.sources[0].hits.is_ok());
        }
        let requests: usize = sample.sources.iter().map(|s| s.requests).sum();
        let millis = sample.sources.iter().map(|s| s.millis).max().unwrap();
        elapsed.push(millis);
        let [ddg, local, combined] = positions;
        println!(
            "{i} {topic} {lang} {ddg} {local} {combined} {} {} {requests} {millis}",
            baseline.len(),
            native.len().min(5)
        );
    }
    elapsed.sort_unstable();
    let pct = |p: usize| elapsed[(elapsed.len() * p).div_ceil(100) - 1];
    println!(
        "Available {available:?}, requests {used:?}, milliseconds p50={} p95={}",
        pct(50usize),
        pct(95)
    );
    println!(
        "Expected prefix at 5: all {totals:?}, comparable on {} queries {paired:?}",
        available[0]
    );
}
