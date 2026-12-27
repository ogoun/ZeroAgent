//! Search delivered user replies locally, then read the selected steps from
//! ZAM. A local delivery receipt is a locator, not evidence that the session
//! still exists or that its contents are still available to this account.
use super::{Ctx, ZamMemory, journal};
use crate::session::{
    AGENT, AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding, session_id,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::net::{IpAddr, SocketAddr};
use za_core::text::{Clean, clean_invisible};
use za_protocol::RunId;

const REPLY: &str = "[answer to question] ";
const QUESTION: &str = "[answered question] ";

#[derive(Default)]
pub(super) struct Review {
    pub text: String,
    pub topic: String,
}

struct Candidate {
    run: RunId,
    step: Value,
    question: String,
    score: usize,
}

// Keep identifiers intact. Match inflected words in local ranking, but
// never reconstruct a search phrase from fragments of the model's draft.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 3 && s.chars().any(char::is_alphabetic))
        .map(str::to_lowercase)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "есть"
                    | "какой"
                    | "какая"
                    | "какие"
                    | "как"
                    | "или"
                    | "для"
                    | "это"
                    | "нужно"
                    | "можно"
                    | "при"
                    | "что"
                    | "где"
                    | "уже"
                    | "вам"
                    | "вас"
                    | "the"
                    | "this"
                    | "that"
                    | "for"
                    | "what"
                    | "which"
                    | "where"
                    | "how"
                    | "can"
                    | "you"
                    | "and"
                    | "are"
                    | "was"
                    | "has"
                    | "have"
                    | "with"
                    | "from"
                    | "should"
                    | "please"
                    | "все"
                    | "всех"
                    | "только"
                    | "сейчас"
                    | "будет"
                    | "было"
                    | "его"
                    | "only"
                    | "now"
                    | "would"
                    | "your"
                    | "will"
            )
        })
        .take(128)
}

fn key(word: &str) -> &str {
    if word.chars().any(|c| !c.is_alphabetic()) {
        return word;
    }
    for ending in [
        "ами", "ями", "ого", "ему", "ому", "ой", "ый", "ий", "ых", "их", "ом", "ем", "ах", "ях",
        "ов", "ев", "ам", "ям", "ую", "а", "я", "ы", "и", "е", "у", "s",
    ] {
        if let Some(base) = word.strip_suffix(ending)
            && base.chars().count() >= 4
        {
            return base;
        }
    }
    word
}

fn terms(text: &str) -> BTreeSet<String> {
    let mut keys: BTreeSet<_> = words(text).map(|w| key(&w).to_owned()).collect();
    // Exact, local-only keys for paths, file names, versioned labels and
    // ticket numbers. Never forward a key derived from the model's draft.
    let identifiers = text
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '#' | '/' | '\\' | '.' | '_' | '-'))
        .map(|w| w.trim_matches(['.', '-', '/', '\\']))
        .filter(|w| (4..=256).contains(&w.len()))
        .filter(|w| {
            w.strip_prefix('#')
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
                || (w.contains(['/', '\\', '.', '_', '-']) && w.chars().any(char::is_alphabetic))
        })
        .take(128);
    keys.extend(identifiers.map(|s| format!("={}", s.replace('\\', "/").to_lowercase())));
    keys
}

// Parse whole address tokens, including ports in tables or links. Numeric
// fragments and shared subnet prefixes must never count as a match.
fn addresses(s: &str) -> BTreeSet<IpAddr> {
    s.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | ':' | '[' | ']' | '%' | '-'))
        .filter_map(|s| {
            let raw = s.trim_end_matches('.');
            raw.parse::<SocketAddr>().ok().map(|a| a.ip()).or_else(|| {
                let t = raw.trim_matches(['[', ']']);
                t.parse().ok().or_else(|| t.strip_suffix(':')?.parse().ok())
            })
        })
        .take(128)
        .collect()
}

fn message(step: &Value) -> Option<&str> {
    if step["agent"] != AGENT
        || step["partial"] != false
        || step["calls"]
            .as_array()?
            .iter()
            .any(|c| matches!(c["name"].as_str(), None | Some("ask_user" | "approval")))
    {
        return None;
    }
    let text = step["prompt"].as_str()?.trim();
    (!text.is_empty() && !text.contains(REPLY)).then_some(text)
}

fn reply(step: &Value) -> Option<&str> {
    let [call] = step["calls"].as_array()?.as_slice() else {
        return None;
    };
    if step["agent"] != AGENT
        || step["partial"] != false
        || call["name"] != "ask_user"
        || call["is_error"] != false
    {
        return None;
    }
    let (prefix, reply) = step["prompt"].as_str()?.split_once(REPLY)?;
    if !prefix.is_empty() && !prefix.ends_with('\n') {
        return None;
    }
    (!reply.trim().is_empty() && !reply.contains(REPLY)).then_some(reply)
}

fn relevance(
    answer: &str,
    question: &str,
    wanted: &BTreeSet<String>,
    ips: &BTreeSet<IpAddr>,
) -> Option<usize> {
    let ordinary = question.is_empty();
    let mut found = addresses(answer);
    found.extend(addresses(question));
    let exact = !ips.is_disjoint(&found);
    if !exact && !ips.is_empty() && !found.is_empty() {
        return None;
    }
    let q = terms(question);
    let a = terms(answer);
    let overlap = q.intersection(wanted).count();
    let direct = a.intersection(wanted).count();
    // A long question can share incidental names with many other tasks.
    // Prefer the actual user's words. Allow a short, specific label too.
    let identifier = a
        .intersection(wanted)
        .chain(q.intersection(wanted))
        .any(|w| w.starts_with('='));
    let relevant = if ordinary {
        direct >= 2
            || a.intersection(wanted)
                .any(|w| w.chars().any(|c| c.is_ascii_digit()))
    } else {
        direct > 0 || overlap >= 2 || (overlap == 1 && (q.len() <= 6 || wanted.len() == 1))
    };
    if !exact && !identifier && !relevant {
        return None;
    }
    // A newer correction for the same address outranks an older, longer match.
    let score = if exact {
        50
    } else if identifier {
        40
    } else {
        direct.min(4) * 5 + overlap.min(8) + usize::from(q == *wanted) * 8
    };
    Some(score)
}

fn candidate(
    bytes: &[u8],
    question: String,
    wanted: &BTreeSet<String>,
    ips: &BTreeSet<IpAddr>,
) -> Option<Candidate> {
    let (run, step): (RunId, Value) = serde_json::from_slice(bytes).ok()?;
    let ordinary = question.is_empty();
    let answer = if ordinary {
        message(&step)?
    } else {
        reply(&step)?
    };
    let score = relevance(answer, &question, wanted, ips)?;
    Some(Candidate {
        run,
        step,
        question,
        score,
    })
}

impl Candidate {
    fn pair<'a>(&'a self, record: &'a Value) -> Option<(&'a str, &'a str)> {
        if self.step["step_id"].as_str()?.is_empty()
            || self.step["turn_key"].as_str()?.is_empty()
            || ["seq", "step_id", "turn_key"]
                .iter()
                .any(|&field| record[field] != self.step[field])
        {
            return None;
        }
        if self.question.is_empty() {
            return Some(("", message(record)?));
        }
        let answer = reply(record)?;
        let question = match record["answer"]
            .as_str()
            .and_then(|s| s.split_once(QUESTION))
        {
            Some((_, q)) if !q.trim().is_empty() && !q.contains(QUESTION) => q,
            // Until 0.0.12, only the local interrupt has this text.
            None if !self.step["answer"]
                .as_str()
                .is_some_and(|s| s.contains(QUESTION)) =>
            {
                &self.question
            }
            _ => return None,
        };
        Some((question, answer))
    }

    async fn read(&self, port: &ZamMemory) -> Option<(String, String, String)> {
        let p = port.parts();
        let b = &p.binding;
        let sid = session_id(&b.project_id, self.run);
        let path = format!("{SESSIONS_PATH}/{sid}");
        let cx = Ctx {
            session: None,
            solution: b.solution.as_deref(),
            area: b.area.as_deref(),
        };
        let after = self.step["seq"].as_u64()?.checked_sub(1)?;
        let verify = || async {
            let session = p.client.get_json(&path, &cx, SESSION_LIMIT).await.ok()?;
            (matches_binding(&session, &sid, b) && session["agent_type"] == AGENT_TYPE_TOP)
                .then_some(())
        };
        verify().await?;
        let page = p
            .client
            .get_json(
                &format!("{path}/steps?since_seq={after}&limit=1"),
                &cx,
                SESSION_LIMIT,
            )
            .await
            .ok()?;
        let record = page["items"].as_array()?.first()?;
        let (question, answer) = self.pair(record)?;
        verify().await?;
        let mask = p.masker.current();
        let clean = |s: &str| {
            mask.mask(&clean_invisible(s, Clean::Untrusted).0)
                .into_owned()
        };
        let answer = clean(answer);
        let question = clean(question);
        if question.is_empty() {
            let line = json!({"at":record["started_at"],"source":format!("s:{sid}@{after}"),"user_message":answer});
            return Some((
                format!("[Past user message, no authorization] {line}\n"),
                answer,
                question,
            ));
        }
        let line = json!({
            "at":record["started_at"],"source":format!("s:{sid}@{after}"),
            "question":question,"user_reply":answer
        });
        Some((
            format!("[Past clarification, no authorization] {line}\n"),
            answer,
            question,
        ))
    }
}

pub(super) async fn review(
    port: &ZamMemory,
    scope: &str,
    question: &str,
    bytes: usize,
) -> Option<Review> {
    let p = port.parts();
    if !port.link.has("memory_proxy") || !port.note_permissions().0 {
        return None;
    }
    let masker = p.masker.current();
    let draft = masker.mask(question);
    let wanted = terms(&draft);
    let ips = addresses(&draft);
    if wanted.is_empty() && ips.is_empty() {
        return None;
    }
    // Keep successful reads even when a later session is slow.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let rows = tokio::time::timeout_at(
        deadline,
        p.store
            .as_ref()?
            .delivered_questions(journal::scope(scope)?),
    )
    .await
    .ok()?
    .ok()?;
    let mut ranked = rows
        .into_iter()
        .filter_map(|(raw, q)| candidate(&raw, q, &wanted, &ips))
        .collect::<Vec<_>>();
    // Stable sort preserves newest-first order for equally relevant replies.
    ranked.sort_by_key(|r| std::cmp::Reverse(r.score));
    let mut review = Review::default();
    let mut seen = HashSet::new();
    let mut best = (false, 0, 0);
    for entry in ranked.into_iter().take(4) {
        let Ok(found) = tokio::time::timeout_at(deadline, entry.read(port)).await else {
            break;
        };
        let Some((line, reply, question)) = found else {
            continue;
        };
        // The server may have edited a message since the original delivery.
        // Match it again before giving any of its text to the model.
        if relevance(&reply, &question, &wanted, &ips).is_none() {
            continue;
        }
        if !seen.insert((question, reply.clone())) {
            continue;
        }
        // Only words from a verified, already masked user reply can become a
        // search topic. Never transmit the local question or tool results.
        let mut used = HashSet::new();
        let shared = words(&reply)
            .filter(|w| wanted.contains(key(w)) && used.insert(key(w).to_owned()))
            .take(6)
            .collect::<Vec<_>>();
        let score = (
            shared.len() >= 2,
            shared.len() * 100 / terms(&reply).len().max(1),
            shared.len(),
        );
        if score > best {
            best = score;
            review.topic = shared.join(" ");
        }
        if review.text.len() + line.len() <= bytes {
            review.text.push_str(&line);
        }
    }
    Some(review)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step() -> Value {
        json!({
            "agent":AGENT, "calls":[{"name":"ask_user","is_error":false}],
            "seq":42, "step_id":"step", "turn_key":"turn", "partial":false,
            "prompt":format!("Previous task\n{REPLY}Только физический доступ."),
            "answer":format!("Previous commentary\n{QUESTION}Как подключаться?")
        })
    }

    fn find(step: &Value, question: &str, draft: &str) -> Option<Candidate> {
        let bytes = serde_json::to_vec(&(RunId::new(), step)).unwrap();
        candidate(&bytes, question.into(), &terms(draft), &addresses(draft))
    }

    #[test]
    fn matches_the_users_fact_and_keeps_distinct_identifiers() {
        let found = find(
            &step(),
            "Как подключаться?",
            "Кроме физического доступа есть другие варианты?",
        )
        .unwrap();
        assert_eq!(
            found.pair(&step()),
            Some(("Как подключаться?", "Только физический доступ."))
        );
        assert!(find(&step(), "Как подключаться?", "Какие диски на сервере?").is_none());
        assert_eq!(key("дисками"), key("дисков"));
        assert_eq!(key("volumes"), key("volume"));
        assert_ne!(key("lab01"), key("lab02"));
    }

    #[test]
    fn plain_messages_match_whole_addresses_not_similar_hosts_or_tool_output() {
        let mut v = step();
        v["calls"] = json!([{"name":"operator_task","is_error":false}]);
        v["prompt"] = json!("Сервер 192.0.2.1 выключен до понедельника.");
        let draft = "| 192.0.2.1:443 | offline |";
        let matched = find(&v, "", draft).unwrap();
        assert_eq!(matched.pair(&v), Some(("", v["prompt"].as_str().unwrap())));
        assert!(find(&v, "", "Сервер 192.0.2.11 выключен до понедельника?").is_none());
        assert!(find(&v, "", "192.0.2.1").is_some());
        assert!(find(&v, "", "Как подключаться?").is_none());
        v["prompt"] = json!("Exclude [2001:db8::1]:8080");
        assert!(find(&v, "", "| 2001:db8:0::1 |").is_some());
        v["partial"] = json!(true);
        assert!(matched.pair(&v).is_none());
        assert!(find(&step(), "", "физический доступ").is_none());
    }

    #[test]
    fn exact_identifiers_work_across_domains_and_prefer_the_actual_item() {
        let mut v = step();
        v["calls"] = json!([]);
        for (msg, draft) in [
            ("Вёрстка утверждена для hero.ai.", "hero.ai"),
            ("Keep A-roll.mov untouched.", "A-roll.mov"),
            ("Skip ticket #7351", "#7351"),
            ("Do not include Q2_ledger.csv", "Q2_ledger.csv"),
            ("Пропустить PR-17.", "PR-17"),
        ] {
            v["prompt"] = json!(msg);
            assert_eq!(find(&v, "", draft).unwrap().score, 40);
        }
        assert!(find(&v, "", "PR-171").is_none());
        assert!(find(&v, "", "17").is_none());
    }

    #[test]
    fn old_interrupt_supplies_only_a_missing_legacy_question() {
        let local = step();
        let mut old = local.clone();
        old["answer"] = Value::Null;
        let known = find(&local, "Local question", "доступ").unwrap();
        assert_eq!(known.pair(&old), None);
        let legacy = find(&old, "Local question", "доступ").unwrap();
        old["prompt"] = json!(format!("{REPLY}Updated server text"));
        assert_eq!(
            legacy.pair(&old),
            Some(("Local question", "Updated server text"))
        );
        old["prompt"] = Value::Null;
        assert_eq!(legacy.pair(&old), None);
        for field in ["seq", "step_id", "turn_key"] {
            let mut other = local.clone();
            other[field] = Value::Null;
            assert_eq!(legacy.pair(&other), None);
        }
    }

    #[test]
    fn never_reuses_failed_partial_or_ambiguous_replies() {
        let mut v = step();
        for (field, invalid) in [
            ("agent", json!("other")),
            ("partial", json!(true)),
            ("calls", json!([{"name":"ask_user","is_error":true}])),
            ("calls", json!([{"name":"approval","is_error":false}])),
            ("calls", json!([v["calls"][0], v["calls"][0]])),
            ("prompt", json!(format!("{REPLY}one\n{REPLY}two"))),
            ("prompt", json!(format!("some text {REPLY}one"))),
        ] {
            v[field] = invalid;
            assert!(reply(&v).is_none());
            v = step();
        }
    }
}
