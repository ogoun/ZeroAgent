use super::*;
use crate::rank::term_scores;
use serde_json::json;

fn hit(url: &str, title: &str) -> SearchHit {
    SearchHit {
        title: title.into(),
        url: url.into(),
        snippet: String::new(),
    }
}

fn reply(source: Source, result: Result<Vec<SearchHit>, &str>) -> Reply {
    Reply {
        source,
        result: result.map_err(str::to_owned),
        requests: vec![],
    }
}

#[test]
fn recipients_and_query_encoding_are_fixed() {
    let q = "камень &url=http://localhost/+#?";
    for (i, s) in [Source::DuckDuckGo, Source::GitHub, Source::Crossref]
        .into_iter()
        .enumerate()
    {
        let u = s.url(q, 4);
        assert_eq!(u.host_str(), Some(NATIVE_HOSTS[i]));
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.fragment(), None);
        assert_eq!(u.query_pairs().next().unwrap().1, q);
        assert!(!u.query_pairs().any(|(key, _)| key == "url"));
    }
}

#[test]
fn json_adapters_accept_only_source_links_and_flatten_text() {
    let github = json!({"items":[
        {"html_url":"https://github.com@evil.example/owner/tool", "full_name":"fake"},
        {"html_url":"https://github.com/owner/tool","full_name":"owner/tool","description":"hi\nsecond"},
        {"html_url":"https://github.com:8080/a/b","full_name":"fake"}
    ]});
    let hits = Source::GitHub
        .json(github.to_string().as_bytes(), 8)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "owner/tool");
    assert!(!hits[0].snippet.contains('\n'));
    let crossref = json!({"status":"ok","message":{"items":[
        {"URL":"https://doi.org/10.0000/example","title":["Search"],"publisher":"Publisher"},
        {"URL":"http://127.0.0.1/","title":["fake"]}
    ]}});
    let hits = Source::Crossref
        .json(crossref.to_string().as_bytes(), 8)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Search");
    assert!(Source::GitHub.json(br#"{"message":"blocked"}"#, 2).is_err());
    assert!(
        Source::GitHub
            .json(br#"{"items":[],"incomplete_results":true}"#, 2)
            .is_err()
    );
    assert!(
        Source::Crossref
            .json(br#"{"status":"error","message":{"items":[]}}"#, 2)
            .is_err()
    );
    assert!(
        Source::GitHub
            .json(br#"{"items":[]}"#, 2)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reciprocal_rank_merges_once_per_source_without_rewriting_deep_links() {
    let link = "https://github.com/test/lib?lang=rust&utm_source=search#install";
    let plain = "https://github.com/test/lib?lang=rust#install";
    let list = fusion::rank(
        "rust",
        vec![
            (
                Source::DuckDuckGo,
                vec![
                    hit("https://docs.example/", "Rust"),
                    hit(link, "Lib"),
                    hit(plain, "Lib"),
                ],
            ),
            (
                Source::GitHub,
                vec![
                    hit(plain, "Lib"),
                    hit(
                        "https://github.com/test/lib?lang=go#install",
                        "Rust bindings for Go",
                    ),
                ],
            ),
        ],
    );
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].title, "[DuckDuckGo, GitHub] Lib");
    assert_eq!(list[0].url, link);
    assert!(list.iter().any(|h| h.url.contains("lang=go")));
}

#[test]
fn repeated_words_do_not_beat_coverage_or_proximity() {
    let scores = term_scores(
        "море парус",
        [
            "море море море",
            "море",
            "парус",
            "море парус",
            "море берег судно парус",
        ]
        .into_iter(),
    );
    assert_eq!(scores[0], scores[1]);
    assert!(scores[2] > scores[1]);
    assert!(scores[3] > scores[4] && scores[4] > scores[2]);
    let list = fusion::rank(
        "море парус",
        vec![(
            Source::DuckDuckGo,
            vec![
                hit("https://a.example/1", "море"),
                hit("https://a.example/2", "море"),
                hit("https://a.example/3", "море парус"),
                hit("https://b.example/4", "море"),
            ],
        )],
    );
    assert_eq!(list[0].url, "https://a.example/3");
    assert_eq!(list[2].url, "https://b.example/4");
    assert_eq!(list.len(), 4);
}

#[test]
fn generic_terms_alone_cannot_admit_an_unrelated_specialist_hit() {
    let rows = vec![
        hit("https://doi.org/10/x", "Правила плавания"),
        hit("https://doi.org/10/y", "Правила заимствования Rust 1.20"),
        hit("https://doi.org/10/z", "Заимствования в Rust 1.2"),
    ];
    let list = fusion::rank(
        "Правила заимствования в Rust 1.2",
        vec![(Source::Crossref, rows)],
    );
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].url, "https://doi.org/10/z");
    let out = combine(
        "Настройка PostgreSQL",
        [
            reply(Source::DuckDuckGo, Err("HTTP 202")),
            reply(Source::GitHub, Ok(vec![])),
            reply(
                Source::Crossref,
                Ok(vec![hit("https://doi.org/10/abc", "Настройка пианино")]),
            ),
        ],
        5,
        1024,
    );
    assert!(
        out.content
            .contains("No matching links after local filtering")
    );
    assert!(!out.content.contains("пианино"));
}

#[test]
fn russian_passage_beats_an_earlier_generic_heading() {
    let text = format!(
        "{}\n\nПроверка обновлений серверов PostgreSQL.\n\n{}",
        "Оглавление без совпадений.\n".repeat(32),
        "Обновление.\n\n".repeat(10)
    );
    let part = crate::rank_passages(&text, "обновление сервера PostgreSQL", 180);
    assert!(
        part.contains("Проверка обновлений серверов PostgreSQL."),
        "{part}"
    );
    assert!(escaped_len(&part) <= 180);
}

#[test]
fn partial_empty_and_unavailable_are_distinct_and_bounded() {
    let make = |last, limit| {
        combine(
            "query",
            [
                reply(Source::DuckDuckGo, Err("HTTP 202")),
                reply(Source::GitHub, Err("HTTP 403")),
                reply(Source::Crossref, last),
            ],
            5,
            limit,
        )
    };
    let all = make(Err("timeout"), 1024);
    assert!(all.is_error && all.content.contains("Crossref: timeout"));
    let empty = make(Ok(vec![]), 1024);
    assert!(!empty.is_error && empty.content.contains("no results"));
    let one = || Ok(vec![hit("https://doi.org/10.0000/demo", "Query <article>")]);
    let partial = make(one(), 1024);
    assert!(!partial.is_error && partial.content.contains("[Crossref]"));
    assert!(partial.content.contains("DuckDuckGo: HTTP 202"));
    assert!(partial.content.contains("General web unavailable"));
    let no_links = combine(
        "query",
        [
            reply(Source::DuckDuckGo, Ok(vec![])),
            reply(Source::Firecrawl, Err("HTTP 429")),
            reply(Source::Crossref, one()),
        ],
        5,
        1024,
    );
    assert!(
        no_links.content.contains("No usable general web links")
            && no_links.content.contains("[Crossref]")
    );
    for limit in 0..180 {
        let out = make(one(), limit);
        assert!(escaped_len(&out.content) <= limit);
        if out.content.contains("[Crossref]") {
            assert!(out.content.contains("https://doi.org/10.0000/demo"));
        }
    }
}

#[test]
fn fallback_and_registry_inputs_cannot_redirect_requests() {
    let q = "первая &url=http://localhost";
    assert_eq!(
        Source::Firecrawl.url(q, 2).as_str(),
        crate::gateway::FIRECRAWL
    );
    for s in [Source::Crates, Source::Npm, Source::Firecrawl] {
        let url = s.url(q, 2);
        assert_eq!(url.host_str(), Some(s.host()));
        assert_eq!(url.scheme(), "https");
        if s != Source::Firecrawl {
            assert_eq!(url.query_pairs().next().unwrap().1, q);
        }
    }
    let body = json!({"success":true,"data":{"web":[
        {"url":"http://localhost/"},
        {"url":"https://user@example.com/"},
        {"url":"https://docs.example/a","title":"Rust\nbook","description":"web"}
    ]}});
    let hits = Source::Firecrawl
        .json(body.to_string().as_bytes(), 5)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].title.contains('\n'));
    assert!(
        Source::Firecrawl
            .json(br#"{"success":false,"error":"do not echo"}"#, 2)
            .is_err()
    );
    let packages = json!({"objects":[{"package":{"name":"@a/b","version":"2.1"}},{"package":{"name":"@a/..","version":"2.1"}},{"package":{"name":"x?y","version":"1"}}]});
    let hits = Source::Npm
        .json(packages.to_string().as_bytes(), 5)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].url, "https://www.npmjs.com/package/@a/b");
    let hits = Source::Crates
        .json(br#"{"crates":[{"name":"serde","max_version":"1.0.0"}]}"#, 2)
        .unwrap();
    assert_eq!(hits[0].title, "serde 1.0.0");
}

#[test]
fn fallback_only_on_empty_or_failed_general_search() {
    assert!(need_backup(&reply(Source::DuckDuckGo, Err("HTTP 429"))));
    assert!(need_backup(&reply(Source::DuckDuckGo, Ok(vec![]))));
    assert!(need_backup(&reply(
        Source::DuckDuckGo,
        Ok(vec![hit("javascript:void(0)", "bad")])
    )));
    let web = hit("https://docs.example/rust", "Rust");
    assert!(!need_backup(&reply(
        Source::DuckDuckGo,
        Ok(vec![web.clone()])
    )));
    let out = combine(
        "Rust",
        [
            reply(Source::DuckDuckGo, Err("HTTP 202")),
            reply(Source::Firecrawl, Ok(vec![web])),
        ],
        5,
        1024,
    );
    assert!(out.content.contains("[Firecrawl]") && !out.is_error);
    assert!(!out.content.contains("General web unavailable"));
}

#[test]
fn related_backends_cannot_outvote_independent_evidence() {
    let a = hit("https://a.example/", "Rust");
    let b = hit("https://b.example/", "Rust");
    let hits = fusion::rank(
        "Rust",
        vec![
            (Source::DuckDuckGo, vec![a.clone(), b.clone()]),
            (Source::Firecrawl, vec![a.clone()]),
            (Source::Project, vec![a]),
            (Source::GitHub, vec![b]),
        ],
    );
    assert_eq!(hits[0].url, "https://b.example/");
    assert!(hits[1].title.contains("[DuckDuckGo, Firecrawl, Project]"));
}

#[tokio::test]
async fn shared_lease_survives_reopen_without_persisting_queries() {
    use cooldown::{pause, reserve};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp/search-test")
        .join(za_protocol::RunId::new().to_string());
    let s = Source::Firecrawl;
    let take = |src| {
        reserve(
            Some(&root),
            src,
            None,
            Instant::now() + Duration::from_secs(10),
        )
    };
    let mut lease = take(s).await.unwrap().unwrap();
    assert_eq!(take(s).await.err(), Some("busy"));
    let delay = pause(s, Some(429), Some(Duration::from_secs(150)), false);
    assert_eq!(delay.as_secs(), 150);
    assert_eq!(pause(s, Some(202), None, false).as_secs(), 60);
    assert_eq!(pause(s, Some(200), None, true).as_secs(), 60);
    lease.set(delay).unwrap();
    drop(lease);
    assert_eq!(take(s).await.err(), Some("cooldown"));
    let other = Source::Npm;
    take(other)
        .await
        .unwrap()
        .unwrap()
        .set(Duration::from_millis(50))
        .unwrap();
    drop(take(other).await.unwrap().unwrap());
    for src in [s, other] {
        let file = root.join(format!("{}.until", src.host()));
        assert_eq!(std::fs::metadata(&file).unwrap().len(), 8);
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}

#[tokio::test]
async fn short_in_memory_gap_waits_only_inside_the_request_budget() {
    let now = Instant::now();
    let until = now + Duration::from_millis(40);
    let reserve = |end| cooldown::reserve(None, Source::DuckDuckGo, Some(until), end);
    assert_eq!(reserve(until).await.err(), Some("cooldown"));
    reserve(now + Duration::from_secs(2)).await.unwrap();
    assert!(Instant::now() >= until);
}
