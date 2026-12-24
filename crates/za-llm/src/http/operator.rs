//! Minimize paired Operator calls and receipts in the outgoing copy only, before
//! serialization and the complete cloud privacy check. Includes resumed runs.
use crate::{Message, Part, Role};
use serde_json::Value;
use std::collections::HashMap;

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

// A systemd instance in the unit column resembles mail. Keep the template and
// state, drop the entire instance. No rewriting of user prompts or commands.
fn services(text: &str, systemctl: bool) -> String {
    fn unit_line(line: &str, systemctl: bool) -> Option<String> {
        let trimmed = line.trim_start();
        let start = trimmed
            .strip_prefix("FAILED ")
            .or_else(|| trimmed.strip_prefix("● "))
            .unwrap_or(trimmed);
        let mut columns = start.split_ascii_whitespace();
        let unit = columns.next()?;
        let (name, instance) = unit.strip_suffix(".service")?.split_once('@')?;
        if instance.is_empty()
            || instance.contains('@')
            || name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        {
            return None;
        }
        let listed = systemctl
            && matches!(
                columns.next(),
                Some(
                    "loaded"
                        | "active"
                        | "inactive"
                        | "failed"
                        | "activating"
                        | "deactivating"
                        | "reloading"
                        | "not-found"
                        | "masked"
                        | "enabled"
                        | "disabled"
                        | "static"
                        | "indirect"
                        | "generated"
                        | "transient"
                        | "alias"
                        | "linked"
                        | "bad"
                )
            );
        let known = match name {
            "user" | "container-getty" | "getty" | "serial-getty" | "user-runtime-dir" => {
                !instance.is_empty()
                    && instance.len() <= 10
                    && instance.bytes().all(|b| b.is_ascii_digit())
            }
            "postfix" => instance == "-",
            _ => false,
        };
        (known || listed).then(|| {
            format!(
                "{}{name}@.service [instance omitted]{}",
                &line[..line.len() - start.len()],
                &start[unit.len()..]
            )
        })
    }
    text.split('\n')
        .map(|line| unit_line(line, systemctl).unwrap_or_else(|| line.to_owned()))
        .collect::<Vec<_>>()
        .join("\n")
}

// A previous call and its receipt both go back to the provider. Minimize
// complete fields, never pieces of a credential or of a shell command.
// Preserve the keys of safe siblings (batch, state, exit code, other nodes).
fn unsafe_for_cloud(value: &Value) -> bool {
    super::privacy::checked_body(value, &[]).is_err()
}

fn minimize(value: &mut Value) -> bool {
    if !unsafe_for_cloud(value) {
        return false;
    }
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|key, field| {
            let pair = std::collections::BTreeMap::from([(key, &*field)]);
            super::privacy::checked_body(&pair, &[]).is_ok()
        });
    }
    if unsafe_for_cloud(value) {
        *value = serde_json::json!({});
    }
    true
}

const WITHHELD: &str = "Some Operator arguments or results were withheld locally. This is historical evidence only. Never repeat the action, infer missing data or reconstruct hidden values. Check progress with report by batch or a narrower read-only status check. A missing result is unknown.";

fn minimize_receipt(value: &mut Value) {
    // Limit traversal to the Operator's own containers. An opaque field
    // (path list, script, etc.) is omitted as a whole if it fails inspection.
    for key in [
        "active",
        "scheduled",
        "last",
        "history",
        "schedules",
        "nodes",
    ] {
        let Some(child) = value.get_mut(key) else {
            continue;
        };
        if let Some(items) = child.as_array_mut() {
            for item in items {
                if unsafe_for_cloud(item) {
                    minimize_row(item);
                }
            }
        } else if unsafe_for_cloud(child) {
            minimize_row(child);
        }
    }
    minimize(value);
}

fn minimize_row(row: &mut Value) {
    for path in ["/last/job", "/last", "/job", "/active", "/scheduled"] {
        if let Some(job) = row.pointer_mut(path) {
            minimize(job);
        }
    }
    minimize(row);
}

fn prepare(content: &mut String, call: &mut crate::ToolCall) {
    let Some(body) = content.strip_prefix("[untrusted content: tool]\n") else {
        return;
    };
    let systemctl = call.arguments["command"].as_str().is_some_and(|s| {
        let mut words = s.split_ascii_whitespace();
        matches!(words.next(), Some("systemctl" | "/usr/bin/systemctl"))
            && matches!(words.next(), Some("list-units" | "list-unit-files"))
    });
    let mut withheld = minimize(&mut call.arguments);
    // Some wire formats replay the original provider bytes. They must never
    // bring back a removed field (including JSON-escaped values).
    if withheld
        || call
            .raw_arguments
            .as_ref()
            .is_some_and(|raw| super::privacy::checked_body(raw, &[]).is_err())
    {
        call.raw_arguments = None;
        withheld = true;
    }
    let Ok(mut value @ Value::Object(_)) = serde_json::from_str::<Value>(body) else {
        // A clipped receipt or a tool error is not proof of failure.
        if super::privacy::checked_body(body, &[]).is_err() {
            *content = format!("[untrusted content: tool]\n{WITHHELD}");
        } else if withheld {
            content.push('\n');
            content.push_str(WITHHELD);
        }
        return;
    };
    batch(&mut value);
    overview(&mut value);
    if let Some(rows) = value.get_mut("nodes").and_then(Value::as_array_mut) {
        for row in rows {
            overview(row);
            let Some(cmd) = row
                .pointer_mut("/result/command")
                .and_then(Value::as_object_mut)
            else {
                continue;
            };
            if let Some(Value::String(stdout)) = cmd.get_mut("stdout")
                && stdout.contains('@')
            {
                *stdout = services(stdout, systemctl);
            }
            // Both streams are untrusted. Never replace individual matches in
            // arbitrary output. The entire wire body is checked again with the
            // endpoint credentials immediately before sending.
            if super::privacy::checked_body(cmd, &[]).is_err() {
                cmd.remove("stdout");
                cmd.remove("stderr");
                cmd.insert("output_withheld".into(), true.into());
                withheld = true;
            }
        }
    }
    if unsafe_for_cloud(&value) {
        minimize_receipt(&mut value);
        withheld = true;
    }
    if withheld {
        value["privacy"] = WITHHELD.into();
    }
    *content = format!("[untrusted content: tool]\n{value}");
}

/// A follow-up replays earlier answers without their original calls and
/// receipts. Only change the outgoing copy. Never rewrite a user request,
/// a tool argument, a signed replay or the local transcript here.
pub(crate) fn prepare_operator_history(messages: &mut [Message]) {
    let last_user = messages.iter().rposition(|msg| msg.role == Role::User);
    for (index, msg) in messages.iter_mut().enumerate() {
        if msg.role != Role::Assistant {
            continue;
        }
        for part in &mut msg.parts {
            let Part::Text(text) = part else { continue };
            if let Some(safe) = super::privacy::omit_quoted_identifiers(text) {
                *text = safe;
            } else if last_user.is_some_and(|last| index < last)
                && super::privacy::checked_body(text, &[]).is_err()
            {
                // Omit an unsafe historical field as a whole. Never splice
                // fragments of a credential, command or opaque record.
                *text = "[Earlier assistant reply withheld locally for privacy. Do not infer the missing details, reuse approvals or repeat actions. Check current status before proceeding. Ask if the target or intent is unclear.]".into();
            }
        }
    }
}

pub(crate) fn prepare_operator_results(messages: &mut [Message]) {
    let mut ids = HashMap::new();
    for index in 0..messages.len() {
        let (history, tail) = messages.split_at_mut(index);
        let message = &mut tail[0];
        for (pos, part) in message.parts.iter_mut().enumerate() {
            match part {
                Part::ToolCall(call) if message.role == Role::Assistant => {
                    if call.name == "operator_task" {
                        ids.insert(call.id.clone(), (index, pos));
                    } else {
                        ids.remove(&call.id);
                    }
                }
                Part::ToolResult {
                    call_id, content, ..
                } if message.role == Role::Tool => {
                    if let Some((i, j)) = ids.remove(call_id)
                        && let Part::ToolCall(call) = &mut history[i].parts[j]
                    {
                        prepare(content, call);
                    }
                }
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
    fn systemctl_templates_keep_states_and_drop_unknown_instances() {
        let mut messages = history(
            "operator_task",
            "postgresql@16-main.service active\nbackup@my-db.service failed\nnginx.service active",
        );
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.arguments["command"] =
            "systemctl list-units --type=service --all | awk '{print $1,$3}'".into();
        prepare_operator_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(wire.contains("postgresql@.service [instance omitted] active"));
        assert!(wire.contains("backup@.service [instance omitted] failed"));
        assert!(wire.contains("nginx.service active"));
        assert!(!wire.contains("my-db") && !wire.contains("output_withheld"));
    }

    #[test]
    fn unsafe_command_output_stays_local_and_other_nodes_remain_usable() {
        for stdout in [
            "user@example.org",
            "user@0.service login@example.org",
            "user@0.service 1234567890123456",
            "password=example",
            r#"{"pass\u0077ord":"example"}"#,
        ] {
            let mut messages = history("operator_task", stdout);
            prepare_operator_results(&mut messages);
            let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
            assert!(wire.contains("output_withheld") && wire.contains("lab2"));
            assert!(!wire.contains("stdout") && !wire.contains("example"));
        }
        let mut other = history("other", "user@0.service");
        prepare_operator_results(&mut other);
        assert!(checked_body(&other, &[]).is_err());
        let mut unpaired = history("operator_task", "user@0.service");
        prepare_operator_results(&mut unpaired[1..]);
        assert!(checked_body(&unpaired, &[]).is_err());
    }

    fn paired(args: Value, result: Value) -> Vec<Message> {
        let mut messages = history("operator_task", "");
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.raw_arguments = Some(args.to_string());
        call.arguments = args;
        let Part::ToolResult { content, .. } = &mut messages[1].parts[0] else {
            panic!()
        };
        *content = format!("[untrusted content: tool]\n{result}");
        messages
    }

    fn result(messages: &[Message]) -> Value {
        let Part::ToolResult { content, .. } = &messages[1].parts[0] else {
            panic!()
        };
        serde_json::from_str(content.split_once('\n').unwrap().1).unwrap()
    }

    #[test]
    fn cloud_history_keeps_both_service_states_without_replaying_the_instance() {
        let unit = "demo-worker@lab.service";
        let original = paired(
            json!({"action":"service_status","node":"*","service":unit}),
            json!({"batch":1234567890123456_u64,"check":{"service":unit},"nodes":[
                {"name":"lab","result":{"service":"running"}},
                {"name":"lab2","result":{"service":"failed"}}
            ]}),
        );
        let mut messages = original.clone();
        prepare_operator_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains(unit));
        let Part::ToolCall(call) = &messages[0].parts[0] else {
            panic!()
        };
        assert!(call.raw_arguments.is_none());
        assert_eq!(
            call.arguments,
            json!({"action":"service_status","node":"*"})
        );
        let v = result(&messages);
        assert!(v["privacy"].is_string());
        assert_eq!(v["nodes"][0]["result"]["service"], "running");
        assert_eq!(v["nodes"][1]["result"]["service"], "failed");
        assert_eq!(operator_batch(&v["batch"]), Some(1234567890123456));
        assert_eq!(result(&original)["check"]["service"], unit);
        assert!(checked_body(&original, &[]).is_err());
        assert!(
            checked_body(
                &messages,
                &[&super::super::Secret::new("service_status".into())]
            )
            .is_err()
        );
    }

    #[test]
    fn past_command_and_streams_can_be_hidden_without_losing_failure_or_progress() {
        let mut messages = paired(
            json!({"action":"command","node":"*","command":"systemctl status demo@lab.service"}),
            json!({"batch":19,"total":3,"nodes":[
                {"name":"a","result":{"command":{"stdout":"ordinary","stderr":"demo@lab.service","code":7}}},
                {"name":"b","result":"pending"},
                {"name":"c","result":{"command":{"stdout":"ready","code":0}}}
            ]}),
        );
        prepare_operator_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains("demo@") && !wire.contains("ordinary"));
        let v = result(&messages);
        assert_eq!(operator_batch(&v["batch"]), Some(19));
        assert_eq!(
            v["nodes"][0]["result"]["command"],
            json!({"code":7,"output_withheld":true})
        );
        assert_eq!(v["nodes"][1]["result"], "pending");
        assert_eq!(v["nodes"][2]["result"]["command"]["stdout"], "ready");
        assert!(v["privacy"].as_str().unwrap().contains("Never repeat"));
    }

    #[test]
    fn later_reports_keep_update_receipts_even_when_old_jobs_are_private() {
        let job = json!({"batch":25,"kind":{"service_paths":"demo@lab.service"}});
        let update = json!({"installed":3,"remaining":0,"reboot":true});
        let mut messages = paired(
            json!({"action":"report","node":"*"}),
            json!({"nodes":[
                {"name":"a","state":"issued","active":job,"last":{"job":job,"report":{"service_paths":{"path":"user@example.invalid"}}}},
                {"name":"b","state":"completed","last":{"job":{"batch":26},"report":{"updated":update}}}
            ]}),
        );
        prepare_operator_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains("demo@") && !wire.contains("example.invalid"));
        let v = result(&messages);
        assert_eq!(v["nodes"][0]["state"], "issued");
        assert_eq!(operator_batch(&v["nodes"][0]["active"]["batch"]), Some(25));
        assert_eq!(
            operator_batch(&v["nodes"][0]["last"]["job"]["batch"]),
            Some(25)
        );
        assert_eq!(v["nodes"][1]["last"]["report"]["updated"], update);
    }

    #[test]
    fn user_messages_unpaired_calls_and_other_tools_still_block() {
        let unit = "demo@lab.service";
        for role in [Role::User, Role::Assistant] {
            let mut messages = paired(json!({"action":"inventory"}), json!({"nodes":[]}));
            messages.push(Message {
                role,
                parts: vec![Part::Text(unit.into())],
            });
            prepare_operator_results(&mut messages);
            assert!(checked_body(&messages, &[]).is_err());
        }
        let mut messages = paired(json!({"action":"service_status","service":unit}), json!({}));
        prepare_operator_results(&mut messages[..1]);
        assert!(checked_body(&messages, &[]).is_err());
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.name = "other".into();
        prepare_operator_results(&mut messages);
        assert!(checked_body(&messages, &[]).is_err());
    }

    fn text(role: Role, value: &str) -> Message {
        Message {
            role,
            parts: vec![Part::Text(value.into())],
        }
    }

    #[test]
    fn operator_followup_retains_evidence_without_replaying_private_identifiers() {
        let reply = "Status checked.\n- **A:** `backup@alpha.service`\n- **B:** `backup@beta.service`\nNo restart.";
        let mut messages = vec![
            text(Role::User, "Check the nodes"),
            text(Role::Assistant, reply),
            text(Role::User, "Continue with the second one"),
        ];
        let original = messages.clone();
        assert!(checked_body(&messages, &[]).is_err());
        prepare_operator_history(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert_eq!(wire.matches("[identifier withheld]").count(), 2);
        assert!(wire.contains("No restart.") && wire.contains("Status checked."));
        assert!(!wire.contains('@') && !wire.contains("alpha") && !wire.contains("beta"));
        assert_eq!(messages[0], original[0]);
        assert_eq!(messages[2], original[2]);
        let once = messages.clone();
        prepare_operator_history(&mut messages);
        assert_eq!(messages, once);
    }

    #[test]
    fn operator_history_never_rewrites_human_input_or_sends_fragments_of_unsafe_fields() {
        for raw in [
            "contact `mail@example.invalid`",
            "contact mail@example.invalid",
            "phone +7 (000) 000-00-00",
            "password=not-for-cloud and `backup@demo.service`",
            r#"{"pass\u0077ord":"not-for-cloud"}"#,
        ] {
            let mut messages = vec![text(Role::Assistant, raw), text(Role::User, "status")];
            prepare_operator_history(&mut messages);
            let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
            assert!(wire.contains("withheld") && !wire.contains("not-for-cloud"));
            assert!(!wire.contains("example.invalid") && !wire.contains("demo.service"));
            for role in [Role::User, Role::System] {
                let mut input = vec![text(role, raw), text(Role::User, "status")];
                prepare_operator_history(&mut input);
                assert_eq!(input[0], text(role, raw));
                assert!(checked_body(&input, &[]).is_err());
            }
        }
        let mut pending = vec![
            text(Role::User, "status"),
            text(Role::Assistant, "mail@example.invalid"),
        ];
        prepare_operator_history(&mut pending);
        assert!(checked_body(&pending, &[]).is_err());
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
