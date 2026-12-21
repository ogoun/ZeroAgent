//! MEM-042. Только наблюдения из квитанций. Вывод и аргументы в трекере не хранятся.
use serde::{Deserialize, Serialize};
use za_core::ToolOutput;
use za_llm::ToolCall;

pub(crate) const REPEATED: &str = "The same command failed three times with a matching error. Check project memory for a known fix before another retry.";
pub(crate) const RECHECKED: &str = "A previously failing command passed after an edit. Verify the cause. If reusable, record a concise gotcha or failure with a specific error_regex. Skip incidental failures.";
const MAX_PENDING: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tracker {
    step: Option<String>,
    pending: Vec<Failure>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Failure {
    command: String,
    err_fp: String,
    count: u8,
    edited: bool,
}

#[derive(Debug)]
pub enum Observation {
    Step(Option<String>),
    Edit,
    Passed(String),
    Failed {
        call: String,
        command: String,
        err_fp: String,
    },
}

fn hash(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex()[..16].to_owned()
}

pub(crate) fn observation(call: &ToolCall, out: &ToolOutput) -> Option<Observation> {
    match call.name.as_str() {
        "bash" => {
            let passed = out.command_ok?;
            // Включаем cwd и остальные параметры. Идентификатор вызова при повторе меняется.
            let command = hash(&za_protocol::canonical_json(&call.arguments));
            if !passed {
                Some(Observation::Failed {
                    call: call.id.clone(),
                    command,
                    err_fp: hash(&normalize(&out.content)),
                })
            } else if !out.is_error {
                Some(Observation::Passed(command))
            } else {
                None
            }
        }
        "edit" | "multi_edit" if !out.is_error && !out.post.is_empty() => Some(Observation::Edit),
        "plan_update" if !out.is_error => {
            let items = call.arguments["items"].as_array()?;
            let active = items
                .iter()
                .find(|i| i["status"] == "in_progress")
                .or_else(|| items.iter().find(|i| i["status"] == "pending"));
            Some(Observation::Step(
                active.and_then(|i| i["step"].as_str()).map(hash),
            ))
        }
        _ => None,
    }
}

impl Tracker {
    pub(crate) fn empty(&self) -> bool {
        self.pending.is_empty() && self.step.is_none()
    }

    pub(crate) fn observe(&mut self, observations: &[Observation]) -> Option<&'static str> {
        // Если одна команда проверена несколько раз за ход, учитываем последний исход.
        let mut hint: Option<(&str, &'static str)> = None;
        for event in observations {
            match event {
                Observation::Step(step) if &self.step != step => {
                    self.step.clone_from(step);
                    self.pending.clear();
                    hint = None;
                }
                Observation::Step(_) => {}
                Observation::Edit => {
                    for old in &mut self.pending {
                        old.edited = true;
                    }
                }
                Observation::Passed(command) => {
                    if let Some(i) = self.pending.iter().position(|old| &old.command == command) {
                        let old = self.pending.remove(i);
                        if old.edited {
                            hint = Some((command, RECHECKED));
                        } else if hint.is_some_and(|(key, _)| key == command) {
                            hint = None;
                        }
                    }
                }
                Observation::Failed {
                    command, err_fp, ..
                } => {
                    let old = self
                        .pending
                        .iter()
                        .position(|p| &p.command == command)
                        .map(|i| self.pending.remove(i));
                    let count = old
                        .filter(|p| &p.err_fp == err_fp)
                        .map_or(1, |p| p.count.saturating_add(1));
                    if count == 3 {
                        hint = Some((command, REPEATED));
                    } else if hint.is_some_and(|(key, _)| key == command) {
                        hint = None;
                    }
                    if self.pending.len() >= MAX_PENDING {
                        self.pending.remove(0);
                    }
                    self.pending.push(Failure {
                        command: command.clone(),
                        err_fp: err_fp.clone(),
                        count,
                        edited: false,
                    });
                }
            }
        }
        hint.map(|(_, text)| text)
    }
}

// Совместимо с zam-cli cmd/hook/journal.rs, включая границу в байтах.
// Нормализация для полнотекстового поиска на сервере отличается.
fn normalize(text: &str) -> String {
    let mut chars = text[..text.floor_char_boundary(4096)].chars().peekable();
    let mut plain = String::new();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                chars.by_ref().find(|ch| ch.is_ascii_alphabetic());
            }
        } else {
            plain.push(if c.is_control() { ' ' } else { c });
        }
    }
    plain
        .split_whitespace()
        .map(word)
        .collect::<Vec<_>>()
        .join(" ")
}

fn word(mut token: &str) -> &str {
    if token.contains(['/', '\\']) {
        return "<path>";
    }
    if !token.chars().any(char::is_alphabetic) {
        return "<n>";
    }
    let body = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let prefixed = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X"));
    let hex = prefixed.unwrap_or(body);
    if !hex.is_empty()
        && hex.bytes().all(|c| c.is_ascii_hexdigit())
        && (prefixed.is_some() || (hex.len() >= 7 && hex.bytes().any(|c| c.is_ascii_digit())))
    {
        return "<hex>";
    }
    while let Some((base, n)) = token.rsplit_once(':') {
        if base.is_empty() || n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
            break;
        }
        token = base;
    }
    token
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(id: &str, cwd: &str, ok: bool, text: &str) -> Observation {
        let call = ToolCall {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"cmd":"run-private-check","cwd":cwd}),
            raw_arguments: None,
        };
        let out = ToolOutput {
            command_ok: Some(ok),
            ..ToolOutput::ok(text)
        };
        observation(&call, &out).unwrap()
    }

    #[test]
    fn zam_cli_normalization() {
        let a = normalize(
            "\u{1b}[31merror\u{1b}[0m: /tmp/x1/a.rs:12:5 line 42 at 0x7ffd1234 deadbeef1",
        );
        let b = normalize("error: C:\\t\\b.rs:3:1 line 7 at 0x10 0123abc9");
        assert_eq!(a, b);
        assert_eq!(a, "error: <path> line <n> at <hex> <hex>");
        assert_eq!(hash(&a).len(), 16);
        assert_eq!(
            normalize("E0425 \t in main.rs:3:12\n 50% DEADBEEF"),
            "E0425 in main.rs <n> DEADBEEF"
        );
        assert_eq!(normalize(&format!("{}я", "a".repeat(4095))).len(), 4095);
        assert_eq!(normalize(&format!("{}x", "я".repeat(2048))).len(), 4096);
    }

    #[test]
    fn count_is_bounded_and_survives_resume_without_text() {
        let mut t = Tracker::default();
        let fail = |i| {
            check(
                &format!("id{i}"),
                "private-dir",
                false,
                &format!("failure E0212 file.rs:{i}"),
            )
        };
        assert_eq!(t.observe(&[fail(1), fail(2)]), None);
        let data = serde_json::to_string(&t).unwrap();
        for item in ["E0212", "private", "file.rs", "id1"] {
            assert!(!data.contains(item));
        }
        let mut t: Tracker = serde_json::from_str(&data).unwrap();
        assert_eq!(t.observe(&[fail(3)]), Some(REPEATED));
        assert_eq!(t.observe(&[fail(4)]), None);
        for i in 0..40 {
            t.observe(&[check("id", &i.to_string(), false, "error")]);
        }
        assert_eq!(t.pending.len(), MAX_PENDING);
    }

    #[test]
    fn only_a_recheck_after_an_edit_in_the_same_step() {
        let mut t = Tracker::default();
        let fail = || check("x", ".", false, "error");
        let ok = || check("y", ".", true, "ok");
        let step = |name: &str| Observation::Step(Some(hash(name)));
        assert_eq!(t.observe(&[fail(), ok(), Observation::Edit, ok()]), None);
        assert_eq!(t.observe(&[fail(), Observation::Edit, fail(), ok()]), None);
        assert_eq!(
            t.observe(&[step("one"), fail(), Observation::Edit, step("two"), ok()]),
            None
        );
        assert_eq!(
            t.observe(&[fail(), Observation::Edit, check("z", "other", true, "ok")]),
            None
        );
        assert_eq!(t.observe(&[step("two"), ok()]), Some(RECHECKED));
        assert_eq!(t.observe(&[ok()]), None);
        assert_eq!(
            t.observe(&[fail(), fail(), check("b", ".", false, "different"), fail()]),
            None
        );
    }

    #[test]
    fn another_failure_in_the_batch_cancels_the_recheck() {
        let mut t = Tracker::default();
        let batch = [
            check("a", ".", false, "error"),
            Observation::Edit,
            check("b", ".", true, "ok"),
            check("c", ".", false, "error"),
        ];
        assert_eq!(t.observe(&batch), None);
    }

    #[test]
    fn legacy_or_refused_commands_cannot_forge_process_outcomes() {
        let call = ToolCall {
            id: "x".into(),
            name: "bash".into(),
            arguments: json!({"cmd":"check"}),
            raw_arguments: None,
        };
        for out in [
            ToolOutput::ok("exit code: 0"),
            ToolOutput::error("exit code: 1"),
        ] {
            assert!(observation(&call, &out).is_none());
            assert!(
                serde_json::to_value(out)
                    .unwrap()
                    .get("command_ok")
                    .is_none()
            );
        }
    }
}
