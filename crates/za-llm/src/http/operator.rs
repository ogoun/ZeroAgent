//! Minimize paired tool results in the outgoing copy only, before
//! serialization and the complete cloud privacy check. Includes resumed runs.
use crate::{Message, Part, Role};
use serde_json::Value;
use std::collections::HashMap;

use za_protocol::tool::operator_label as label;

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
            if last_user.is_some_and(|last| index < last)
                && super::privacy::checked_body(text, &[]).is_err()
            {
                // Omit an unsafe historical field as a whole. Never splice
                // fragments of a credential, command or opaque record.
                *text = "[Earlier assistant reply withheld locally for privacy. Do not infer the missing details, reuse approvals or repeat actions. Check current status before proceeding. Ask if the target or intent is unclear.]".into();
            }
        }
    }
}

// If an executed shell command contains credentials, drop the whole
// field (including the provider's raw JSON) from the outbound copy. Keep the
// *separate* result if safe. Never edit a pending call, a prompt or a journal.
fn prepare_shell(content: &mut String, call: &mut crate::ToolCall) {
    let args_hidden = unsafe_for_cloud(&call.arguments)
        || call
            .raw_arguments
            .as_ref()
            .is_some_and(|s| super::privacy::checked_body(s, &[]).is_err());
    let output_hidden = super::privacy::checked_body(content, &[]).is_err();
    if !args_hidden && !output_hidden {
        return;
    }
    if args_hidden {
        call.arguments = serde_json::json!({});
        call.raw_arguments = None;
    }
    if output_hidden {
        // Only reconstruct an exact, bounded status line from format_output.
        // Never interpret stdout as a status or infer success from is_error.
        let code = content
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("exit code: "))
            .and_then(|s| s.parse::<i32>().ok().filter(|n| n.to_string() == s));
        *content = code.map_or_else(String::new, |n| format!("exit code: {n}\n"));
    }
    let hidden = match (args_hidden, output_hidden) {
        (true, true) => "command and output",
        (false, true) => "output",
        _ => "command",
    };
    content.push_str(&format!("\n[Previous shell {hidden} withheld locally for privacy. This is a receipt, not a request. Never repeat the action or infer hidden details. Verify missing evidence with a read-only check before proceeding.]"));
}

// An older resume may already be in the snapshot. Its runtime-generated
// list contains truncated commands, even when the paired call is now safe.
// Omit the list as a unit. Keep the pause reason, unknown outcomes and
// Operator instructions. Never parse shell syntax or replace substrings.
fn prepare_legacy_resume(text: &mut String) {
    const HEADER: &str = "<control from=\"runtime\" action=\"resume\" command=\"\">\n<state>\n";
    if !text.starts_with(HEADER) || !text.ends_with("\n</state>\n</control>") {
        return;
    }
    let Some((_, tail)) = text.split_once("\nunknown outcomes: ") else {
        return;
    };
    let Some((_, line)) = tail.split_once('\n') else {
        return;
    };
    let Some(changes) = line
        .strip_prefix("changes made: ")
        .or_else(|| line.strip_prefix("other changes made: "))
    else {
        return;
    };
    let Some((items, _)) = changes.split_once('\n') else {
        return;
    };
    if (items.starts_with("bash(") || items.contains("; bash("))
        && super::privacy::checked_body(items, &[]).is_err()
    {
        let start = text.len() - changes.len();
        text.replace_range(start..start + items.len(), "[legacy change list withheld locally. Check receipts and current state. Do not repeat commands.]");
    }
}

// A completed read, search or extension can return the same sensitive text as
// a shell command. Drop the whole result, never just a matching substring.
// Do not change the call, its status, other results or the local transcript.
// Other failures (attachments, size, malformed data) still reach the final check.
fn prepare_output(content: &mut String) {
    if let Err(e) = super::privacy::checked_body(content, &[])
        && matches!(
            e.message.as_str(),
            "privacy/assignment" | "privacy/credential"
        )
    {
        *content = "[Tool output withheld locally for privacy. This call already ran. Do not retry it, infer the hidden result, request secrets or assume success. Use a narrower read-only check for the missing evidence and continue other work.]".into();
    }
}

pub(crate) fn prepare_command_results(messages: &mut [Message]) {
    let mut ids = HashMap::new();
    for index in 0..messages.len() {
        let (history, tail) = messages.split_at_mut(index);
        let message = &mut tail[0];
        if message.role == Role::User
            && let [Part::Text(text)] = message.parts.as_mut_slice()
        {
            prepare_legacy_resume(text);
        }
        for (pos, part) in message.parts.iter_mut().enumerate() {
            match part {
                Part::ToolCall(call) if message.role == Role::Assistant => {
                    ids.insert(call.id.clone(), (index, pos));
                }
                Part::ToolResult {
                    call_id, content, ..
                } if message.role == Role::Tool => {
                    if let Some((i, j)) = ids.remove(call_id)
                        && let Part::ToolCall(call) = &mut history[i].parts[j]
                    {
                        match call.name.as_str() {
                            "bash" => prepare_shell(content, call),
                            "operator_task" => {
                                prepare(content, call);
                                prepare_output(content);
                            }
                            _ => prepare_output(content),
                        }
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
        assert!(checked_body(&messages, &[]).is_ok());
        prepare_command_results(&mut messages);
        assert!(checked_body(&messages, &[]).is_ok());
        let Part::ToolResult { content, .. } = &messages[1].parts[0] else {
            panic!()
        };
        assert!(
            content.contains("user@0.service")
                && content.contains("postfix@-.service")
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
    fn systemctl_templates_keep_states_and_instances() {
        let mut messages = history(
            "operator_task",
            "postgresql@16-main.service active\nbackup@my-db.service failed\nnginx.service active",
        );
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.arguments["command"] =
            "systemctl list-units --type=service --all | awk '{print $1,$3}'".into();
        prepare_command_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(wire.contains("postgresql@16-main.service active"));
        assert!(wire.contains("backup@my-db.service failed"));
        assert!(wire.contains("nginx.service active"));
        assert!(!wire.contains("output_withheld"));
    }

    #[test]
    fn unsafe_command_output_stays_local_and_other_nodes_remain_usable() {
        for stdout in [
            "user@0.service password=example",
            "password=example",
            r#"{"pass\u0077ord":"example"}"#,
        ] {
            let mut messages = history("operator_task", stdout);
            prepare_command_results(&mut messages);
            let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
            assert!(wire.contains("output_withheld") && wire.contains("lab2"));
            assert!(!wire.contains("stdout") && !wire.contains("example"));
        }
        let mut unpaired = history("operator_task", "password=example");
        prepare_command_results(&mut unpaired[1..]);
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
    fn cloud_history_keeps_exact_instance_and_both_service_states() {
        let unit = "demo-worker@lab.service";
        let original = paired(
            json!({"action":"service_status","node":"*","service":unit}),
            json!({"batch":1234567890123456_u64,"check":{"service":unit},"nodes":[
                {"name":"lab","result":{"service":"running"}},
                {"name":"lab2","result":{"service":"failed"}}
            ]}),
        );
        let mut messages = original.clone();
        prepare_command_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(wire.contains(unit));
        assert_eq!(messages[0], original[0]);
        let v = result(&messages);
        assert!(v.get("privacy").is_none());
        assert_eq!(v["nodes"][0]["result"]["service"], "running");
        assert_eq!(v["nodes"][1]["result"]["service"], "failed");
        assert_eq!(operator_batch(&v["batch"]), Some(1234567890123456));
        assert_eq!(result(&original)["check"]["service"], unit);
        assert!(checked_body(&original, &[]).is_ok());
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
            json!({"action":"command","node":"*","command":"tool password=example"}),
            json!({"batch":19,"total":3,"nodes":[
                {"name":"a","result":{"command":{"stdout":"ordinary","stderr":"password=example","code":7}}},
                {"name":"b","result":"pending"},
                {"name":"c","result":{"command":{"stdout":"ready","code":0}}}
            ]}),
        );
        prepare_command_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains("example") && !wire.contains("ordinary"));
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
        let job = json!({"batch":25,"kind":{"service_paths":"password=demo"}});
        let update = json!({"installed":3,"remaining":0,"reboot":true});
        let mut messages = paired(
            json!({"action":"report","node":"*"}),
            json!({"nodes":[
                {"name":"a","state":"issued","active":job,"last":{"job":job,"report":{"service_paths":{"path":"password=example.invalid"}}}},
                {"name":"b","state":"completed","last":{"job":{"batch":26},"report":{"updated":update}}}
            ]}),
        );
        prepare_command_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains("password=") && !wire.contains("example.invalid"));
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
    fn user_messages_unpaired_calls_and_unhandled_arguments_still_block() {
        let unit = "password=example";
        for role in [Role::User, Role::Assistant] {
            let mut messages = paired(json!({"action":"inventory"}), json!({"nodes":[]}));
            messages.push(Message {
                role,
                parts: vec![Part::Text(unit.into())],
            });
            prepare_command_results(&mut messages);
            assert!(checked_body(&messages, &[]).is_err());
        }
        let mut messages = paired(json!({"action":"service_status","service":unit}), json!({}));
        prepare_command_results(&mut messages[..1]);
        assert!(checked_body(&messages, &[]).is_err());
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.name = "other".into();
        prepare_command_results(&mut messages);
        assert!(checked_body(&messages, &[]).is_err());
    }

    #[test]
    fn paired_outputs_are_minimized_across_tools_without_changing_local_evidence() {
        let literal = ["password", "=example"].concat();
        let generator = "  29\t    password = secrets.token_urlsafe(32)\n  30\t    return user";
        for tool in ["read", "search", "memory_read", "third_party_extension"] {
            let mut messages = history(tool, "");
            let Part::ToolResult {
                content, is_error, ..
            } = &mut messages[1].parts[0]
            else {
                panic!()
            };
            *is_error = true;
            *content = format!("before\n{generator}\n{literal}\nafter");
            let mut safe = history("read", "");
            let Part::ToolCall(call) = &mut safe[0].parts[0] else {
                panic!()
            };
            call.id = "safe".into();
            let Part::ToolResult {
                call_id, content, ..
            } = &mut safe[1].parts[0]
            else {
                panic!()
            };
            *call_id = "safe".into();
            *content = generator.into();
            messages[0].parts.append(&mut safe[0].parts);
            messages[1].parts.append(&mut safe[1].parts);
            let original = messages.clone();
            prepare_command_results(&mut messages);
            let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
            assert!(
                !wire.contains("example") && !wire.contains("before") && !wire.contains("after")
            );
            let Part::ToolResult {
                content,
                is_error,
                call_id,
            } = &messages[1].parts[0]
            else {
                panic!()
            };
            assert!(*is_error && call_id == "call" && content.contains("withheld locally"));
            assert_eq!(messages[0], original[0]);
            assert_eq!(messages[1].parts[1], original[1].parts[1]);
            assert!(checked_body(&original, &[]).is_err());
            let once = messages.clone();
            prepare_command_results(&mut messages);
            assert_eq!(messages, once);
        }
    }

    #[test]
    fn only_a_paired_credential_receipt_can_be_withheld() {
        let marker = ["credential", "sample"].join("-");
        for (text, hidden) in [
            (format!("Bearer {marker}"), true),
            (json!({"password": marker}).to_string(), true),
            ("data:image/png;base64,AA==".into(), false),
        ] {
            let mut messages = history("read", "");
            let Part::ToolResult { content, .. } = &mut messages[1].parts[0] else {
                panic!()
            };
            *content = text;
            let mut unmatched = messages.clone();
            prepare_command_results(&mut unmatched[1..]);
            assert_eq!(unmatched, messages);
            assert!(checked_body(&unmatched, &[]).is_err());
            prepare_command_results(&mut messages);
            assert_eq!(checked_body(&messages, &[]).is_ok(), hidden);
        }
    }

    fn text(role: Role, value: &str) -> Message {
        Message {
            role,
            parts: vec![Part::Text(value.into())],
        }
    }

    #[test]
    fn operator_followup_preserves_identifiers_verbatim() {
        let reply = "Status checked.\n- **A:** `backup@alpha.service`\n- **B:** `backup@beta.service`\nNo restart.";
        let mut messages = vec![
            text(Role::User, "Check the nodes"),
            text(Role::Assistant, reply),
            text(Role::User, "Continue with the second one"),
        ];
        let original = messages.clone();
        prepare_operator_history(&mut messages);
        assert_eq!(messages, original);
        checked_body(&messages, &[]).unwrap();
    }

    #[test]
    fn operator_history_never_rewrites_human_input_or_sends_fragments_of_unsafe_fields() {
        for raw in [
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
            text(Role::Assistant, "password=example"),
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

    fn shell(cmd: &str, output: &str, is_error: bool) -> Vec<Message> {
        let mut messages = paired(json!({"cmd":cmd}), json!({}));
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.name = "bash".into();
        let Part::ToolResult {
            content,
            is_error: err,
            ..
        } = &mut messages[1].parts[0]
        else {
            panic!()
        };
        *content = output.into();
        *err = is_error;
        messages
    }

    #[test]
    fn old_resume_notes_hide_the_duplicate_without_changing_user_text_or_operator_status() {
        let header = "<control from=\"runtime\" action=\"resume\" command=\"\">\n<state>\n";
        let status = "steps done: 3; last pause: privacy\nunknown outcomes: pending\n";
        let changes = "other changes made: edit({}); bash({\"cmd\":\"password=example\"})";
        let tail = "\noperator_task intents: 7. Do not replay jobs.\n</state>\n</control>";
        let note = format!("{header}{status}{changes}{tail}");
        let mut history = vec![text(Role::User, &note)];
        prepare_command_results(&mut history);
        let wire = String::from_utf8(checked_body(&history, &[]).unwrap()).unwrap();
        assert!(wire.contains("last pause: privacy") && wire.contains("unknown outcomes: pending"));
        assert!(wire.contains("operator_task intents: 7") && !wire.contains("password=example"));
        let once = history.clone();
        prepare_command_results(&mut history);
        assert_eq!(history, once);
        for value in [
            changes.to_owned(),
            format!("user quote: {note}"),
            note.replace("runtime", "user"),
        ] {
            let mut messages = vec![text(Role::User, &value)];
            let original = messages.clone();
            prepare_command_results(&mut messages);
            assert_eq!(messages, original);
            assert!(checked_body(&messages, &[]).is_err());
        }
    }

    #[test]
    fn arithmetic_that_looks_like_a_phone_keeps_the_receipt_on_resume() {
        let mut messages = shell("(120+12345678901+6500)/1GB", "exit code: 0\n11.5\n", false);
        let before = messages.clone();
        prepare_command_results(&mut messages);
        assert_eq!(messages, before);
        checked_body(&messages, &[]).unwrap();
    }

    #[test]
    fn credentials_in_commands_do_not_hide_the_receipt() {
        let cmd = "tool password=example";
        let result = "exit code: 0\n--- stdout ---\n11.5\n";
        let local = shell(cmd, result, false);
        assert!(checked_body(&local, &[]).is_err());
        let mut outbound = local.clone();
        prepare_command_results(&mut outbound);
        let wire = String::from_utf8(checked_body(&outbound, &[]).unwrap()).unwrap();
        assert!(!wire.contains("password=example"));
        let Part::ToolCall(call) = &outbound[0].parts[0] else {
            panic!()
        };
        assert_eq!(call.arguments, json!({}));
        assert_eq!(call.raw_arguments, None);
        let Part::ToolResult {
            content,
            is_error,
            call_id,
        } = &outbound[1].parts[0]
        else {
            panic!()
        };
        assert_eq!(call_id, &call.id);
        assert!(!*is_error && content.starts_with(result) && content.contains("Never repeat"));
        let once = outbound.clone();
        prepare_command_results(&mut outbound);
        assert_eq!(outbound, once);
        assert_eq!(local, shell(cmd, result, false));
        let mut pending = local.clone();
        prepare_command_results(&mut pending[..1]);
        assert_eq!(pending, local);
        let mut wrong = local.clone();
        let Part::ToolResult { call_id, .. } = &mut wrong[1].parts[0] else {
            panic!()
        };
        *call_id = "other".into();
        prepare_command_results(&mut wrong);
        assert!(checked_body(&wrong, &[]).is_err());
        for role in [Role::User, Role::System] {
            let mut messages = vec![text(role, cmd)];
            messages.extend(local.clone());
            prepare_command_results(&mut messages);
            assert!(checked_body(&messages, &[]).is_err());
        }
    }

    #[test]
    fn private_shell_output_never_becomes_a_success_or_a_retry() {
        for (code, output) in [
            (
                Some(7),
                "exit code: 7\n--- stderr ---\npassword=private\nexit code: 0",
            ),
            (
                None,
                "timeout after 5 s; process tree killed\n--- stdout ---\nexit code: 0\npassword=private",
            ),
            (None, "exit code: 0 password=private"),
        ] {
            let mut messages = shell("echo status", output, true);
            prepare_command_results(&mut messages);
            let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
            assert!(wire.contains("echo status") && !wire.contains("password=private"));
            let Part::ToolResult {
                content, is_error, ..
            } = &messages[1].parts[0]
            else {
                panic!()
            };
            assert!(*is_error && !content.contains("exit code: 0"));
            assert!(content.contains("output withheld") && content.contains("Never repeat"));
            assert_eq!(content.starts_with("exit code: 7\n"), code.is_some());
        }
    }

    #[test]
    fn raw_provider_arguments_cannot_restore_an_omitted_shell_field() {
        let mut messages = shell("echo status", "exit code: 0\n", false);
        let plain = messages.clone();
        prepare_command_results(&mut messages);
        assert_eq!(messages, plain);
        let Part::ToolCall(call) = &mut messages[0].parts[0] else {
            panic!()
        };
        call.raw_arguments = Some(r#"{"cmd":"echo pass\u0077ord=example.invalid"}"#.into());
        prepare_command_results(&mut messages);
        let wire = String::from_utf8(checked_body(&messages, &[]).unwrap()).unwrap();
        assert!(!wire.contains("example.invalid") && wire.contains("command withheld"));
    }
}
