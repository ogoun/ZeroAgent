//! Узкий стенд для полных текстовых шагов. Не является разрешением на повторную выдачу.
use super::{AGENT, LIMIT, SESSIONS_PATH, context, fetch, summarize};
use crate::{Link, Method, RunBinding};
use serde::Serialize;
use serde_json::{Value, json};
use za_core::memory::ContextShadow;
use za_protocol::RunId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialError {
    Unsupported,
    Unavailable,
    Denied,
    Changed,
    Incomplete,
    Overflow,
}

/// Вместо передачи идентификатора квитанции вызывающему коду держим его в объекте
/// на один вызов вместе с исходной областью. Тексты и идентификатор не попадают в Debug.
pub struct ContextTrial<'a> {
    link: &'a Link,
    binding: &'a RunBinding,
    id: String,
    packet: Value,
    steps: Vec<String>,
    selected: Vec<(usize, bool)>,
}

impl ContextTrial<'_> {
    pub fn steps(&self) -> &[String] {
        &self.steps
    }

    /// Индексы в исходном окне (с нуля) и обязательность.
    pub fn selected(&self) -> &[(usize, bool)] {
        &self.selected
    }

    /// Только после завершения передачи всей подборки. Размеры после маски и экранирования.
    pub async fn included(self, required: usize, optional: usize, total: usize) -> bool {
        let Some(wrapper) = total
            .checked_sub(required)
            .and_then(|n| n.checked_sub(optional))
        else {
            return false;
        };
        let cap = self.packet["cost"]["cap"].as_u64().unwrap_or_default();
        if total == 0 || total as u64 > cap || (required == 0 && optional == 0) {
            return false;
        }
        let path = format!("{SESSIONS_PATH}/{}/context/receipts", self.id);
        let body = json!({
            "receipt":self.packet["receipt"],"epoch":self.packet["epoch"],"attempt":1,"phase":"included",
            "elapsed_ms":self.packet["elapsed_ms"],
            "gaps":self.packet["coverage"]["gaps"].as_array().map(Vec::len),
            "cost":{"estimated":true, "required":required, "optional":optional, "wrapper":wrapper,
                    "total":total,"cap":cap,"required_overflow":false,"duplicates":0,
                    "omitted":self.steps.len()-self.selected.len()}
        });
        let cx = context(&self.id, self.binding);
        matches!(self.link.client().send_json(Method::POST,&path,&body,&cx,None,None,LIMIT).await,
                 Ok((_, v)) if v["accepted"] == true)
    }
}

pub(crate) async fn prepare<'a>(
    link: &'a Link,
    binding: &'a RunBinding,
    run: RunId,
    budget: u32,
    revision: u64,
    epoch: u32,
) -> Result<ContextTrial<'a>, TrialError> {
    if !(1..=32).contains(&revision) || !(1..=16_384).contains(&budget) {
        return Err(TrialError::Incomplete);
    }
    let turn = format!("trial-{}", RunId::new());
    let (id, packet) = fetch(link, binding, run, budget, &turn, Some(revision), epoch)
        .await
        .map_err(|err| match err {
            ContextShadow::Unsupported => TrialError::Unsupported,
            ContextShadow::Unavailable => TrialError::Unavailable,
            ContextShadow::InvalidResponse => TrialError::Incomplete,
            _ => TrialError::Denied,
        })?;
    let Some(ContextShadow::Observed {
        latest_step,
        required_overflow,
        missing,
        blocks,
        ..
    }) = summarize(packet.clone(), budget, epoch)
    else {
        return Err(TrialError::Incomplete);
    };
    if latest_step != revision {
        return Err(TrialError::Changed);
    }
    if required_overflow {
        return Err(TrialError::Overflow);
    }
    if missing != 0 || blocks == 0 || blocks > revision as usize {
        return Err(TrialError::Incomplete);
    }
    // Одно и то же окно служит первоисточником и контрольной группой. Лишняя строка
    // обнаруживает рост истории между POST /context и чтением шагов.
    let cx = context(&id, binding);
    let path = format!("{SESSIONS_PATH}/{id}");
    let client = link.client();
    let page = client
        .get_json(&format!("{path}/steps?limit=33"), &cx, LIMIT)
        .await
        .map_err(|_| TrialError::Denied)?;
    let steps = originals(&page, revision).ok_or(TrialError::Changed)?;
    let selected = match_blocks(&packet, &steps).ok_or(TrialError::Incomplete)?;
    let session = client
        .get_json(&path, &cx, LIMIT)
        .await
        .map_err(|_| TrialError::Denied)?;
    if !crate::session::matches_binding(&session, &id, binding)
        || session["agent_type"] != crate::session::AGENT_TYPE_TOP
    {
        return Err(TrialError::Denied);
    }
    Ok(ContextTrial {
        link,
        binding,
        id,
        packet,
        steps,
        selected,
    })
}

fn originals(page: &Value, revision: u64) -> Option<Vec<String>> {
    let rows = page["items"].as_array()?;
    if rows.len() as u64 != revision {
        return None;
    }
    rows.iter()
        .enumerate()
        .map(|(i, s)| {
            let n = i + 1;
            if s["seq"] != n
                || s["agent"] != AGENT
                || s["class"] != "main"
                || !s["sub_id"].is_null()
                || s["partial"] != false
                || s["status"] != 200
                || s["history_reset"] != false
                || !s["calls"].as_array()?.is_empty()
            {
                return None;
            }
            let user = s["prompt"].as_str()?;
            let answer = s["answer"].as_str()?;
            if user.trim().is_empty()
                || answer.trim().is_empty()
                || user.trim_start().starts_with("/zam")
            {
                return None;
            }
            let turn = match &s["turn_key"] {
                Value::Null => String::new(),
                Value::String(t) if t.len() <= 64 && !t.contains(char::is_control) => {
                    format!(" · ход {t}")
                }
                _ => return None,
            };
            Some(format!(
                "### Шаг {n} · {AGENT} · main{turn}\nПользователь:\n{user}\nАссистент:\n{answer}\n"
            ))
        })
        .collect()
}

fn match_blocks(packet: &Value, steps: &[String]) -> Option<Vec<(usize, bool)>> {
    let mut selected = Vec::new();
    let mut seen = vec![false; steps.len()];
    for b in packet["blocks"].as_array()? {
        let seq = usize::try_from(b["seq"].as_u64()?).ok()?;
        let i = seq.checked_sub(1)?;
        if *seen.get(i)?
            || b["source"] != format!("step:{seq}")
            || b["kind"] != "step"
            || b["status"] != "answered"
            || b["stale"] != false
            || b["rev"] != 0
            || b.get("range")? != &Value::Null
            || b.get("files").is_some()
            || b["text"].as_str()? != steps[i]
        {
            return None;
        }
        seen[i] = true;
        selected.push((i, b["required"].as_bool()?));
    }
    let mut covered = vec![None; steps.len()];
    for (field, included) in [("included", true), ("gaps", false)] {
        for range in packet["coverage"][field].as_array()? {
            let [lo, hi]: [usize; 2] = serde_json::from_value(range.clone()).ok()?;
            if lo == 0 || lo > hi || hi > steps.len() {
                return None;
            }
            for slot in &mut covered[lo - 1..hi] {
                if slot.replace(included).is_some() {
                    return None;
                }
            }
        }
    }
    covered
        .into_iter()
        .eq(seen.into_iter().map(Some))
        .then_some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_changed_or_non_text_history() {
        let row = json!({"seq":1,"agent":AGENT,"class":"main","partial":false,
            "status":200,"history_reset":false,"calls":[],"prompt":"question","answer":"ok","turn_key":"t1"});
        let parse = |v| originals(&json!({"items":[v]}), 1);
        assert!(parse(row.clone()).is_some());
        assert!(originals(&json!({"items":[row.clone(),row.clone()]}), 1).is_none());
        for (k, v) in [
            ("seq", json!(2)),
            ("class", json!("helper")),
            ("agent", json!("other")),
            ("sub_id", json!("child")),
            ("partial", json!(true)),
            ("status", json!(500)),
            ("history_reset", json!(true)),
            ("calls", json!([{}])),
            ("prompt", json!("   /zam recall")),
            ("answer", json!(" ")),
            ("turn_key", json!("turn\nnext")),
        ] {
            let mut bad = row.clone();
            bad[k] = v;
            assert!(parse(bad).is_none(), "{k}");
        }
    }

    #[test]
    fn only_exact_sources_with_disjoint_complete_coverage() {
        let steps = vec!["a".into(), "b".into()];
        let p = json!({"blocks":[{"source":"step:2","seq":2,"rev":0,"status":"answered","text":"b",
            "stale":false,"kind":"step","range":null,"required":true}],
            "coverage":{"included":[[2,2]],"gaps":[[1,1]]}});
        assert_eq!(match_blocks(&p, &steps), Some(vec![(1, true)]));
        for (k, v) in [
            ("source", json!("step:1")),
            ("seq", json!(0)),
            ("rev", json!(3)),
            ("text", json!("c")),
            ("status", json!("failed")),
            ("files", json!({})),
            ("stale", json!(true)),
            ("range", json!([0, 1])),
        ] {
            let mut bad = p.clone();
            bad["blocks"][0][k] = v;
            assert!(match_blocks(&bad, &steps).is_none());
        }
        for gaps in [json!([]), json!([[1, 2]]), json!([[1, 3]]), json!([[0, 1]])] {
            let mut bad = p.clone();
            bad["coverage"]["gaps"] = gaps;
            assert!(match_blocks(&bad, &steps).is_none());
        }
        let mut dup = p.clone();
        dup["blocks"]
            .as_array_mut()
            .unwrap()
            .push(p["blocks"][0].clone());
        assert!(match_blocks(&dup, &steps).is_none());
    }
}
