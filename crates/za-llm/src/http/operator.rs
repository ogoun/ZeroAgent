//! Minimize structured Operator receipts in the outgoing copy only, before
//! serialization and the complete cloud privacy check. Includes resumed runs.
use crate::{Message, Part, Role};
use serde_json::Value;
use std::collections::HashSet;

// Batch numbers are minted by the controller (52 bits). Keep all bits, but
// distinguish them from phone and card numbers. No changes inside free text.
fn label(id: u64) -> String {
    format!("op_{:06x}_{:07x}", id >> 28, id & 0x0fff_ffff)
}

/// Accept local integer receipts and the exact handle shown to a cloud model.
pub fn operator_batch(value: &Value) -> Option<u64> {
    if let Some(id) = value.as_u64() {
        return Some(id);
    }
    let s = value.as_str()?;
    let (a, b) = s.strip_prefix("op_")?.split_once('_')?;
    if a.len() != 6 || b.len() != 7 {
        return None;
    }
    let id = (u64::from_str_radix(a, 16).ok()? << 28) | u64::from_str_radix(b, 16).ok()?;
    (label(id) == s).then_some(id)
}

fn batch(v: &mut Value) {
    if let Some(id) = v
        .get("batch")
        .and_then(Value::as_u64)
        .filter(|n| *n < (1 << 52))
    {
        v["batch"] = label(id).into();
    }
}

fn overview(v: &mut Value) {
    for path in ["/active", "/scheduled", "/last/job"] {
        if let Some(job) = v.pointer_mut(path) {
            batch(job);
        }
    }
    if let Some(rows) = v.get_mut("history").and_then(Value::as_array_mut) {
        for row in rows {
            if let Some(job) = row.get_mut("job") {
                batch(job);
            }
        }
    }
    if let Some(rows) = v.get_mut("schedules").and_then(Value::as_array_mut) {
        for row in rows {
            batch(row);
        }
    }
}

// Only known systemd instance formats in the unit column. Drop instance IDs,
// never encode an arbitrary address or rewrite a user's prompt/command.
fn services(text: &str) -> String {
    fn unit_line(line: &str) -> Option<String> {
        let trimmed = line.trim_start();
        let start = trimmed
            .strip_prefix("FAILED ")
            .or_else(|| trimmed.strip_prefix("● "))
            .unwrap_or(trimmed);
        let unit = start.split_ascii_whitespace().next()?;
        let (name, instance) = unit.strip_suffix(".service")?.split_once('@')?;
        let known = match name {
            "user" | "container-getty" | "getty" | "serial-getty" | "user-runtime-dir" => {
                !instance.is_empty()
                    && instance.len() <= 10
                    && instance.bytes().all(|b| b.is_ascii_digit())
            }
            "postfix" => instance == "-",
            _ => false,
        };
        known.then(|| {
            format!(
                "{}{name}@.service [instance omitted]{}",
                &line[..line.len() - start.len()],
                &start[unit.len()..]
            )
        })
    }
    text.split('\n')
        .map(|line| unit_line(line).unwrap_or_else(|| line.to_owned()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn prepare(content: &mut String) {
    let Some((prefix, body)) = content.split_once('\n') else {
        return;
    };
    if prefix != "[untrusted content: tool]" {
        return;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(body) else {
        return;
    };
    batch(&mut value);
    overview(&mut value);
    if let Some(rows) = value.get_mut("nodes").and_then(Value::as_array_mut) {
        for row in rows {
            overview(row);
            if let Some(Value::String(stdout)) = row.pointer_mut("/result/command/stdout")
                && stdout.contains('@')
            {
                *stdout = services(stdout);
            }
        }
    }
    *content = format!("{prefix}\n{value}");
}

pub(crate) fn prepare_operator_results(messages: &mut [Message]) {
    let mut ids = HashSet::new();
    for message in messages {
        for part in &mut message.parts {
            match part {
                Part::ToolCall(call) if message.role == Role::Assistant => {
                    if call.name == "operator_task" {
                        ids.insert(call.id.clone());
                    } else {
                        ids.remove(&call.id);
                    }
                }
                Part::ToolResult {
                    call_id, content, ..
                } if message.role == Role::Tool && ids.remove(call_id) => prepare(content),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::privacy::checked_body;
    use super::*;
    use serde_json::json;

    fn history(tool: &str, stdout: &str) -> Vec<Message> {
        let body = json!({"batch": 1234567890123456_u64,"nodes":[
            {"name":"lab","result":{"command":{"stdout":stdout,"code":0}}},
            {"name":"lab2","last":{"job":{"batch": 4000000000000001_u64}}}
        ]});
        vec![
            Message {
                role: Role::Assistant,
                parts: vec![Part::ToolCall(crate::ToolCall {
                    id: "call".into(),
                    name: tool.into(),
                    arguments: json!({"action":"command"}),
                    raw_arguments: None,
                })],
            },
            Message {
                role: Role::Tool,
                parts: vec![Part::ToolResult {
                    call_id: "call".into(),
                    content: format!("[untrusted content: tool]\n{body}"),
                    is_error: false,
                }],
            },
        ]
    }

    #[test]
    fn paired_results_keep_useful_service_names_and_receipts() {
        let mut messages = history(
            "operator_task",
            "user@0.service active\n  postfix@-.service running\nFAILED container-getty@1.service inactive",
        );
        assert!(checked_body(&messages, &[]).is_err());
        prepare_operator_results(&mut messages);
        assert!(checked_body(&messages, &[]).is_ok());
        let Part::ToolResult { content, .. } = &messages[1].parts[0] else {
            panic!()
        };
        assert!(
            content.contains("user@.service")
                && content.contains("postfix@.service")
                && content.contains("inactive")
        );
        let v: Value = serde_json::from_str(content.split_once('\n').unwrap().1).unwrap();
        assert_eq!(operator_batch(&v["batch"]), Some(1234567890123456));
        assert_eq!(
            operator_batch(&v["nodes"][1]["last"]["job"]["batch"]),
            Some(4000000000000001)
        );
    }

    #[test]
    fn arbitrary_output_and_unrelated_tools_still_block() {
        for (name, stdout) in [
            ("operator_task", "user@example.org"),
            ("operator_task", "user@0.service login@example.org"),
            ("operator_task", "user@0.service 1234567890123456"),
            ("operator_task", "password=example"),
            ("other", "user@0.service"),
        ] {
            let mut messages = history(name, stdout);
            prepare_operator_results(&mut messages);
            assert!(checked_body(&messages, &[]).is_err());
        }
        let mut unpaired = history("operator_task", "user@0.service");
        prepare_operator_results(&mut unpaired[1..]);
        assert!(checked_body(&unpaired, &[]).is_err());
    }

    #[test]
    fn batch_round_trip_is_exact_and_strict() {
        for id in [0, 1, (1 << 52) - 1] {
            assert_eq!(operator_batch(&json!(label(id))), Some(id));
            assert_eq!(operator_batch(&json!(id)), Some(id));
        }
        for s in ["op_1_2", "op_000000_000000Z", "op_+00000_0000001", "1234"] {
            assert_eq!(operator_batch(&json!(s)), None);
        }
    }
}
