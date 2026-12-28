//! Explicit, bounded session reads. Session IDs alone do not confer access.
use super::{OUTSIDE, Refused, Runtime, UNAVAILABLE};
use crate::session::{AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding};
use serde_json::{Value, json};
use za_core::text::{Clean, clean_invisible};

#[derive(Debug, PartialEq)]
pub(super) struct Page<'a> {
    sid: &'a str,
    after: Option<u64>,
    offset: usize,
}

fn number(s: &str) -> Result<u64, String> {
    s.parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == s && *n <= i64::MAX as u64)
        .ok_or_else(|| OUTSIDE.into())
}

pub(super) fn parse(id: &str) -> Result<Page<'_>, String> {
    let raw = id.strip_prefix("s:").ok_or(OUTSIDE)?;
    let (raw, offset) = match raw.split_once('+') {
        Some((base, n)) => (base, usize::try_from(number(n)?).map_err(|_| OUTSIDE)?),
        None => (raw, 0),
    };
    let (sid, after) = match raw.split_once('@') {
        Some((sid, n)) => (sid, Some(number(n)?)),
        None => (raw, None),
    };
    if sid == "recent" && after.is_none() {
        return Ok(Page { sid, after, offset });
    }
    let (project, run) = sid
        .strip_prefix("za-")
        .and_then(|v| v.split_once('-'))
        .ok_or(OUTSIDE)?;
    if project.len() != 16
        || !project.bytes().all(|c| c.is_ascii_hexdigit())
        || !crate::scope::is_guid(run)
    {
        return Err(OUTSIDE.into());
    }
    Ok(Page { sid, after, offset })
}

/// Partition an already validated read. Do not double the caller's budget
/// when cards and history are requested together.
pub(super) fn take(v: &mut Value) -> Result<Option<(String, usize)>, String> {
    let budget = v["budget_tokens"].as_u64().ok_or(OUTSIDE)? as usize;
    let items = v["items"].as_array_mut().ok_or(OUTSIDE)?;
    let mut sessions = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item["id"].as_str().is_some_and(|id| id.starts_with("s:")));
    let Some((index, _)) = sessions.next() else {
        return Ok(None);
    };
    if sessions.next().is_some() {
        return Err("read one session at a time".into());
    }
    let id = items.remove(index)["id"]
        .as_str()
        .ok_or(OUTSIDE)?
        .to_owned();
    let share = if items.is_empty() {
        budget
    } else {
        if budget < 2 {
            return Err("increase budget_tokens for a combined read".into());
        }
        v["budget_tokens"] = json!(budget - budget / 2);
        budget / 2
    };
    Ok(Some((id, share)))
}

fn page_text(
    reference: &str,
    text: &str,
    offset: usize,
    budget: usize,
    next: Option<&str>,
) -> Result<String, String> {
    // Mask and clean *before* paging, never split a scalar or a mask input.
    let mut chars = text.chars().skip(offset);
    let slice: String = chars
        .by_ref()
        .take(budget.saturating_mul(2).max(64))
        .collect();
    if slice.is_empty() && offset > 0 {
        return Err("page no longer available".into());
    }
    let base = reference.split('+').next().unwrap_or(reference);
    let more = if chars.next().is_some() {
        Some(format!("{base}+{}", offset + slice.chars().count()))
    } else {
        next.map(str::to_owned)
    };
    Ok(match more {
        None => slice,
        Some(cursor) => format!("{slice}\n[next memory_read id={cursor}]"),
    })
}

impl Runtime {
    pub(super) async fn session_page(&self, id: &str, budget: usize) -> Result<String, Refused> {
        let Page { sid, after, offset } = parse(id)?;
        let p = self.memory.parts();
        let b = &p.binding;
        let solution = b
            .solution
            .as_deref()
            .filter(|s| crate::scope::is_guid(s))
            .ok_or(OUTSIDE)?;
        let cx = self.cx();
        let allowed =
            |v: &Value, key: &str| matches_binding(v, key, b) && v["agent_type"] == AGENT_TYPE_TOP;
        let mut next = None;
        let data = if sid == "recent" {
            let v = p
                .client
                .get_json(
                    &format!("{SESSIONS_PATH}?solution={solution}&limit=100"),
                    &cx,
                    SESSION_LIMIT,
                )
                .await
                .map_err(|e| Refused::remote(e.kind, UNAVAILABLE))?;
            let items = v["items"].as_array().ok_or(UNAVAILABLE)?;
            let list=items.iter().filter_map(|s|{
                let key=s["id"].as_str()?;
                let reference=format!("s:{key}");
                (allowed(s,key) && key!=self.session && parse(&reference).is_ok_and(|r|r.sid==key)).then(||json!({
                    "id":reference,"seen":s["last_seen_at"],"ended":s["ended_at"],"snapshot":s["snapshot_at"]
                }))
            }).collect::<Vec<_>>();
            json!({"read":"s:ID for snapshot or s:ID@0 for steps","recent":list,"window_full":items.len()==100})
        } else {
            let path = format!("{SESSIONS_PATH}/{sid}");
            let verify = || p.client.get_json(&path, &cx, SESSION_LIMIT);
            if !verify().await.is_ok_and(|s| allowed(&s, sid)) {
                return Err(OUTSIDE.into());
            }
            let data = if let Some(seq) = after {
                let v = p
                    .client
                    .get_json(
                        &format!("{path}/steps?since_seq={seq}&limit=2"),
                        &cx,
                        SESSION_LIMIT,
                    )
                    .await
                    .map_err(|e| Refused::remote(e.kind, UNAVAILABLE))?;
                let items = v["items"].as_array().ok_or(UNAVAILABLE)?;
                if let Some(first) = items.first() {
                    let actual = first["seq"].as_u64().filter(|n| *n > seq).ok_or(OUTSIDE)?;
                    if first["agent"] != crate::session::AGENT {
                        return Err(OUTSIDE.into());
                    }
                    if items.len() > 1 {
                        next = Some(format!("s:{sid}@{actual}"))
                    }
                    json!({"seq":actual,"at":first["started_at"],"prompt":first["prompt"],"answer":first["answer"],"calls":first["calls"],"partial":first["partial"],"branch":first["turn_key"]})
                } else {
                    json!({"end":true})
                }
            } else {
                let v = p
                    .client
                    .get_json(&format!("{path}/snapshot"), &cx, SESSION_LIMIT)
                    .await
                    .map_err(|e| {
                        Refused::remote(e.kind, "session snapshot unavailable, try @0 for steps")
                    })?;
                if v["session_id"] != sid || v["agent"] != crate::session::AGENT {
                    return Err(OUTSIDE.into());
                }
                json!({"id":sid,"status":v["status"],"taken_at":v["taken_at"],"data":v["data"],"steps":format!("s:{sid}@0")})
            };
            if !verify().await.is_ok_and(|s| allowed(&s, sid)) {
                return Err(OUTSIDE.into());
            }
            data
        };
        let serialized = data.to_string();
        let (clean, _) = clean_invisible(&serialized, Clean::Untrusted);
        Ok(page_text(
            id,
            &p.masker.current().mask(&clean),
            offset,
            budget,
            next.as_deref(),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_reads_keep_order_and_share_one_budget() {
        let mut combined = json!({"items":[{"id":"a"},{"id":SID},{"id":"b"}],"budget_tokens":1901});
        assert_eq!(take(&mut combined).unwrap(), Some((SID.into(), 950)));
        assert_eq!(
            combined,
            json!({"items":[{"id":"a"},{"id":"b"}],"budget_tokens":951})
        );
        assert_eq!(take(&mut combined).unwrap(), None);
        let mut page = json!({"items":[{"id":"s:recent"}],"budget_tokens":98});
        assert_eq!(take(&mut page).unwrap(), Some(("s:recent".into(), 98)));
        let mut many = json!({"items":[{"id":SID},{"id":"s:recent"}],"budget_tokens":128});
        assert!(take(&mut many).is_err());
    }

    const SID: &str = "s:za-0123456789abcdef-019b37bf-250b-7518-be12-0ec2c480221b";
    #[test]
    fn strict_read_only_session_references() {
        for raw in [
            "s:other",
            "s:recent@0",
            "s:recent/../",
            "s:recent?x",
            "s:recent+-1",
            "s:recent+01",
        ] {
            assert!(parse(raw).is_err(), "{raw}")
        }
        for suffix in [
            "?",
            "#",
            "/../",
            "@-1",
            "@1+2+3",
            "@1/steps",
            "@1234567890123456789012345",
        ] {
            assert!(parse(&format!("{SID}{suffix}")).is_err())
        }
        assert_eq!(
            parse(&format!("{SID}@12+4")).unwrap(),
            Page {
                sid: &SID[2..],
                after: Some(12),
                offset: 4
            }
        );
    }
    #[test]
    fn page_cursor_preserves_non_ascii_and_does_not_skip_steps() {
        let text = "Ш".repeat(90);
        let id = format!("{SID}@0");
        let next = format!("{SID}@1");
        assert!(
            page_text(&id, &text, 0, 32, Some(&next))
                .unwrap()
                .ends_with(&format!("id={id}+64]"))
        );
        assert_eq!(
            page_text(&format!("{id}+64"), &text, 64, 32, Some(&next)).unwrap(),
            format!("{}\n[next memory_read id={next}]", "Ш".repeat(26))
        );
    }
}
