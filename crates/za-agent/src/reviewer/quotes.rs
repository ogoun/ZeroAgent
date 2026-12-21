//! QLT-010. Сверяем только дословные строки в выдаче read этого читателя.
//! В квитанцию границы попадают номера, без путей и второй копии исходников.
use super::{FinishArgs, ids, report_text};
use serde::{Deserialize, Serialize};
use za_protocol::{Actor, EffectClass, EffectKey, EventKind, RunId, SCHEMA_V, Seq};
use za_store::{
    EffectRow, ProjectStore, StoreError,
    bus::{Kind, Message},
};

pub(crate) const EVIDENCE: &str = "Use finish with facts, paths and gaps. For evidence copy up to 8 distinct, complete lines from read, one string per line. Omit line numbers and filenames. Preserve indentation.";
pub(crate) const VERIFY: &str = "Only exact_read_lines matched this reviewer's read output (evidence numbered from 1). Verify conclusions and unmatched evidence independently.\n";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Check {
    pub finding: Seq,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<FinishArgs>,
    pub exact_read_lines: Vec<Hit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Hit {
    evidence: usize,
    line: usize,
    receipt: Seq,
}

#[derive(PartialEq, Eq)]
struct Source {
    target: blake3::Hash,
    basis: blake3::Hash,
    line: usize,
}

fn line_at(s: &str) -> Option<(usize, &str)> {
    let (n, line) = s.split_once('\t')?;
    let number: usize = n.trim_start().parse().ok()?;
    (number != 0
        && n == format!("{number:>6}")
        && !line.trim().is_empty()
        && !line.ends_with("... [line cut]")
        && !line.contains('\r'))
    .then_some((number, line))
}

fn read_output(row: &EffectRow, before: Seq) -> Option<(Seq, blake3::Hash, blake3::Hash, &str)> {
    let receipt = row.receipt_seq?;
    let result = row.result.as_ref()?;
    let value = &result["value"];
    if receipt >= before
        || row.args["path"].as_str()?.is_empty()
        || result["outcome"] != "ok"
        || value["is_error"] != false
    {
        return None;
    }
    let stamp = &value["read_stamp"];
    Some((
        receipt,
        blake3::Hash::from_hex(stamp["target"].as_str()?).ok()?,
        blake3::Hash::from_hex(stamp["basis"].as_str()?).ok()?,
        value["content"].as_str()?,
    ))
}

fn report_for(row: EffectRow, peer: &Message) -> Option<FinishArgs> {
    let result = row.result?;
    if row.class != EffectClass::Pure
        || row.receipt_seq? >= peer.seq
        || result["outcome"] != "ok"
        || result["value"]["is_error"] != false
        || peer.body.len() > 2048
        || crate::driver::clean_input(&peer.body).is_some()
    {
        return None;
    }
    let report: FinishArgs = serde_json::from_value(row.args).ok()?;
    // Отчёт мог быть замаскирован или обрезан перед публикацией.
    (report.evidence.len() <= 8 && report_text(&report) == peer.body).then_some(report)
}

async fn matches(
    store: &ProjectStore,
    peer: &Message,
    typed: &mut Option<FinishArgs>,
) -> Result<Vec<Hit>, StoreError> {
    let child = peer.sender;
    let events = store
        .recent_by_kind(child, EventKind::ToolFinished, 66)
        .await?;
    let Some((finish, reads)) = events.split_first() else {
        return Ok(vec![]);
    };
    if reads.len() > 64
        || finish.actor != Actor::Tool
        || finish.tainted
        || finish.schema_v != SCHEMA_V
        || finish.payload["name"] != "finish"
        || finish.payload["is_error"] != false
    {
        return Ok(vec![]);
    }
    let Some(key) = finish.payload["effect_key"].as_str() else {
        return Ok(vec![]);
    };
    let Some(row) = store
        .verified_effect(child, &EffectKey(key.to_owned()), "finish", finish.seq)
        .await?
    else {
        return Ok(vec![]);
    };
    let before = row.intent_seq;
    let Some(report) = report_for(row, peer) else {
        return Ok(vec![]);
    };
    // В формате старой публикации одна запятая не отличает две строки
    // от одной с запятой внутри. Передаём модели исходный массив только
    // после точного совпадения всего опубликованного текста.
    let report = typed.insert(report);
    let mut hits = vec![];
    if report.evidence.is_empty() {
        return Ok(hits);
    }
    let mut sources: Vec<Option<(Source, Seq)>> =
        (0..report.evidence.len()).map(|_| None).collect();
    let mut ambiguous = [false; 8];
    for event in reads {
        if event.payload["name"] != "read" || event.payload["is_error"] == true {
            continue;
        }
        let Some(row) = crate::tools::verified_read(store, child, event).await? else {
            return Ok(vec![]);
        };
        let Some((receipt, target, basis, text)) = read_output(&row, before) else {
            return Ok(vec![]);
        };
        // Последняя строка без перевода строки могла быть обрезана по бюджету.
        for (line, literal) in text
            .split_inclusive('\n')
            .filter_map(|s| line_at(s.strip_suffix('\n')?))
        {
            for (i, quote) in report.evidence.iter().enumerate() {
                if literal != quote || ambiguous[i] {
                    continue;
                }
                let source = Source {
                    target,
                    basis,
                    line,
                };
                if let Some((old, _)) = &sources[i] {
                    if *old != source {
                        ambiguous[i] = true;
                    }
                } else {
                    sources[i] = Some((source, receipt));
                }
            }
        }
    }
    for (i, found) in sources.into_iter().enumerate() {
        if let Some((source, receipt)) = found
            && !ambiguous[i]
        {
            hits.push(Hit {
                evidence: i + 1,
                line: source.line,
                receipt,
            });
        }
    }
    Ok(hits)
}

pub(crate) async fn check(
    store: &ProjectStore,
    parent: RunId,
    peer: &Message,
) -> Result<Option<Check>, StoreError> {
    if peer.kind != Kind::Finding
        || !peer.tainted
        || peer.topic.is_some()
        || !ids(parent).contains(&peer.sender)
    {
        return Ok(None);
    }
    let Some(plan) = store.latest_event(parent, EventKind::ReviewPlanned).await? else {
        return Ok(None);
    };
    if plan.actor != Actor::Runtime
        || plan.tainted
        || plan.schema_v != SCHEMA_V
        || plan.seq >= peer.seq
        || plan.payload.get("audit").is_some()
        || !matches!(plan.payload["decision"]["selected"].as_u64(), Some(1 | 2))
    {
        return Ok(None);
    }
    let mut report = None;
    let exact_read_lines = matches(store, peer, &mut report).await?;
    Ok(Some(Check {
        finding: peer.seq,
        report,
        exact_read_lines,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_numbered_line_is_eligible() {
        assert_eq!(line_at("     2\t  test\t "), Some((2, "  test\t ")));
        for value in [
            "2\tfake",
            "     0\tfake",
            "     1\t   ",
            "     2\ta... [line cut]",
            "     2\ta\rb",
            "[truncated]",
        ] {
            assert_eq!(line_at(value), None);
        }
    }
}
