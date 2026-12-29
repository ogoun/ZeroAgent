//! Rank by reciprocal position and local term coverage, then diversify.
//! Use a separate identity key so the actual link remains byte-for-byte intact.

use std::collections::{BTreeMap, BTreeSet};

use url::Url;

use super::{SearchHit, Source};
use crate::rank::{specialist_matches, term_scores};

struct Candidate {
    hit: SearchHit,
    host: String,
    sources: Vec<&'static str>,
    already_eligible: bool,
    votes: BTreeMap<usize, usize>,
    score: usize,
}

pub(super) fn identity(link: &str) -> Option<(String, String)> {
    let mut url = Url::parse(link).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?.to_owned();
    if let Some(q) = url.query() {
        // Preserve order, escaping, repeated keys, versions and hash routes.
        let fields: Vec<_> = q
            .split('&')
            .filter(|field| {
                let key = field.split('=').next().unwrap_or("").to_ascii_lowercase();
                !key.starts_with("utm_") && key != "gclid" && key != "fbclid"
            })
            .collect();
        let key = (!fields.is_empty()).then(|| fields.join("&"));
        url.set_query(key.as_deref());
    }
    Some((url.into(), host))
}

pub(super) fn rank(query: &str, lists: Vec<(Source, Vec<SearchHit>)>) -> Vec<SearchHit> {
    let mut positions = BTreeMap::<String, usize>::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for (source, hits) in lists {
        let mut seen = BTreeSet::new();
        for hit in hits {
            let Some((key, host)) = identity(&hit.url) else {
                continue;
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            let index = *positions.entry(key).or_insert_with(|| {
                candidates.push(Candidate {
                    hit,
                    host,
                    sources: Vec::new(),
                    already_eligible: false,
                    votes: BTreeMap::new(),
                    score: 0,
                });
                candidates.len() - 1
            });
            let c = &mut candidates[index];
            if !c.sources.contains(&source.label()) {
                c.sources.push(source.label());
            }
            // Project hits already passed the same evidence check on the full
            // indexed text. A short displayed excerpt may omit the version.
            c.already_eligible |= source.general() || source == Source::Project;
            let vote = 60_000 / (60 + seen.len());
            let best = c.votes.entry(source.family() as usize).or_default();
            *best = (*best).max(vote);
            // A prior read is not a second independent live result.
            c.score = c
                .votes
                .iter()
                .filter(|(family, _)| c.votes.len() == 1 || **family != Source::Project as usize)
                .map(|(_, vote)| *vote)
                .sum();
        }
    }
    let texts: Vec<_> = candidates
        .iter()
        .map(|c| format!("{} {}", c.hit.title, c.hit.snippet))
        .collect();
    let scores = term_scores(query, texts.iter().map(String::as_str));
    let matches = specialist_matches(query);
    // Keep web results even if they use paraphrases. Vertical indexes can
    // search full texts we do not see, so insist on evidence in their metadata.
    let mut eligible: Vec<_> = candidates
        .into_iter()
        .zip(scores)
        .zip(&texts)
        .filter(|((c, s), text)| c.already_eligible || matches(text, *s))
        .map(|(pair, _)| pair)
        .collect();
    let best = eligible
        .iter()
        .map(|(_, score)| *score)
        .max()
        .unwrap_or(0)
        .max(1);
    for (candidate, score) in &mut eligible {
        candidate.score += *score * 500 / best;
    }
    let mut candidates: Vec<_> = eligible.into_iter().map(|(c, _)| c).collect();
    candidates.sort_by_key(|c| std::cmp::Reverse(c.score));
    // Defer third and later links per host instead of dropping good results
    // when the query only has useful answers on a single site.
    let mut per_host = BTreeMap::new();
    let (mut front, rest): (Vec<_>, Vec<_>) = candidates.into_iter().partition(|c| {
        let count = per_host.entry(c.host.clone()).or_insert(0);
        *count += 1;
        *count <= 2
    });
    front.extend(rest);
    front
        .into_iter()
        .map(|mut c| {
            c.hit.title = format!("[{}] {}", c.sources.join(", "), c.hit.title);
            c.hit
        })
        .collect()
}
