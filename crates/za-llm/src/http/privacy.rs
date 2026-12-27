//! MDL-017. Inspect the exact outgoing JSON before it reaches a cloud route.
//! Only the category of a rejected request is safe to display.

use super::Secret;
use crate::error::{ErrorClass, ModelError};
use regex::RegexSet;
use serde_json::Value;
use std::sync::OnceLock;
use za_secrets::SecretMasker;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_FIELDS: usize = 100_000;

// Only fixed categories may leave the scanner. No match text, JSON keys,
// endpoint labels or provider error strings are included in diagnostics.
fn detected(category: &'static str) -> ModelError {
    ModelError::new(ErrorClass::PrivacyBlocked, format!("privacy/{category}"))
}

fn blocked() -> ModelError {
    ModelError::new(
        ErrorClass::PrivacyBlocked,
        "Локальная проверка не разрешила отправить данные облачной модели. Удалите персональные данные, секреты и двоичные вложения или выберите локальную модель.",
    )
}

const EMAIL: &str = r"[\pL\pN._%+\-]+@[\pL\pN\-]+(?:\.[\pL\pN\-]+)+";

const PHONE: &str = r"(?:\+[1-9][0-9]{0,2}|\b[78])[ \x{a0}.-]?\(?[0-9]{3}\)?[ \x{a0}.-]?[0-9]{3}[ \x{a0}.-]?[0-9]{2}[ \x{a0}.-]?[0-9]{2}\b";

const LABELED_PHONE: &str =
    r"(?i)\b(?:phone|mobile|телефон|моб|тел)\b[^\r\n\pL\pN]{0,10}\+?[0-9](?:[ ().-]?[0-9]){6,14}\b";

fn rules() -> Result<&'static RegexSet, ModelError> {
    static RULES: OnceLock<Result<RegexSet, regex::Error>> = OnceLock::new();
    RULES.get_or_init(|| RegexSet::new([
        // Email, including internationalized addresses.
        EMAIL,
        // An international phone number or a domestic number with an area code.
        PHONE,
        LABELED_PHONE,
        // Identifiers in structured records and their common printed forms.
        r"(?i)\b(?:ssn|passport|паспорт|снилс|инн|tax_id|card_number|номер карты)\b[^\r\n\pL\pN]{0,10}[0-9](?:[ -]?[0-9]){5,18}\b",
        r"\b(?:[0-9]{3}-[0-9]{2}-[0-9]{4}|[0-9]{3}-[0-9]{3}-[0-9]{3} [0-9]{2}|[0-9]{4}([ -][0-9]{4}){3}|[0-9]{16})\b",
        r#"(?i)\b(?:full[_ ]?name|ф\.?и\.?о|home[_ ]?address|адрес проживания|дата рождения|date[_ ]?of[_ ]?birth)\b["']?\s*[:=]\s*["']?[\pL\pN]"#,
        r#"(?i)\b(?:password|passwd|пароль|api[_-]?key|client[_-]?secret|access[_-]?token|refresh[_-]?token|private[_-]?key)\b["']?\s*[:=]\s*["']?[^\s"'{\[]+"#,
        r"(?i)\b(?:bearer|authorization:\s*basic)\s+[a-z0-9._+/=-]{8,}",
        r"(?i)\bdata:(?:image|audio|video|application)/",
    ])).as_ref().map_err(|_| blocked())
}

/// A code-formatted identifier in a reply may look exactly like a real
/// address. Never classify it as public, even if it ends in ".service".
/// Omit the whole quoted value or leave the field for the normal check.
#[cfg(feature = "gateway")]
pub(super) fn omit_quoted_identifiers(text: &str) -> Option<String> {
    static QUOTED: OnceLock<Result<regex::Regex, regex::Error>> = OnceLock::new();
    if !text.contains('@') || !text.contains('`') || text.len() > MAX_BYTES {
        return None;
    }
    let pattern = QUOTED
        .get_or_init(|| regex::Regex::new(&format!("`{EMAIL}`")))
        .as_ref()
        .ok()?;
    if !pattern.is_match(text) || SecretMasker::new(Vec::new()).mask_counted(text).1 > 0 {
        return None;
    }
    let mut result = pattern
        .replace_all(text, "[identifier withheld]")
        .into_owned();
    result.push_str("\nSome quoted identifiers were withheld locally. Do not guess missing values. Verify the target and current status before acting.");
    checked_body(&result, &[]).ok()?;
    Some(result)
}

// A response encoded as JSON must stay parseable, even when the matched
// text spans a field label and a quoted or numeric phone number.
#[cfg(feature = "gateway")]
fn mask_fields(v: &mut Value, pattern: &regex::Regex, rules: &RegexSet) {
    match v {
        Value::Array(items) => {
            for item in items {
                mask_fields(item, pattern, rules);
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                let labelled = |s: &str| {
                    let s = s.trim_start();
                    key.len() <= 64
                        && rules
                            .matches(&format!("{key}:{}", &s[..s.floor_char_boundary(128)]))
                            .matched(2)
                };
                if item.as_str().is_some_and(labelled)
                    || item.as_number().is_some_and(|n| labelled(&n.to_string()))
                {
                    *item = Value::String("[contact withheld]".into());
                } else {
                    mask_fields(item, pattern, rules);
                }
            }
        }
        Value::String(s) if pattern.is_match(s) => {
            *s = pattern
                .replace_all(s.as_str(), "[contact withheld]")
                .into_owned();
        }
        Value::Number(n) if pattern.is_match(&n.to_string()) => {
            *v = Value::String("[contact withheld]".into());
        }
        _ => {}
    }
}

/// Only ordinary message text in the cloud copy may be changed. Provider
/// replay, tool arguments, routing identifiers and the journal stay intact.
/// The transport still checks the exact bytes with the endpoint credentials.
#[cfg(feature = "gateway")]
pub(crate) fn prepare_contacts(messages: &mut [crate::Message]) {
    use crate::{Part, Role};
    static CONTACTS: OnceLock<Result<regex::Regex, regex::Error>> = OnceLock::new();
    let Ok(pattern) = CONTACTS
        .get_or_init(|| regex::Regex::new(&format!("(?:{EMAIL})|(?:{PHONE})|(?:{LABELED_PHONE})")))
    else {
        return;
    };
    let Ok(rules) = rules() else { return };
    let check = Check {
        rules,
        secrets: SecretMasker::new(Vec::new()),
        redact: &[],
        remaining: MAX_FIELDS,
    };
    for msg in messages.iter_mut().filter(|m| m.role != Role::System) {
        for part in &mut msg.parts {
            let (Part::Text(text) | Part::ToolResult { content: text, .. }) = part else {
                continue;
            };
            if text.len() > MAX_BYTES
                || (!pattern.is_match(text) && !text.contains("\\u"))
                || check.text(text, false).is_err()
            {
                continue;
            }
            if text.trim_start().starts_with(['{', '['])
                && let Ok(mut v) = serde_json::from_str::<Value>(text)
            {
                if checked_body(&v, &[]).is_err() {
                    mask_fields(&mut v, pattern, rules);
                    if let Ok(bytes) = checked_body(&v, &[])
                        && let Ok(masked) = String::from_utf8(bytes)
                    {
                        *text = masked;
                    }
                }
                continue;
            }
            *text = pattern
                .replace_all(text.as_str(), "[contact withheld]")
                .into_owned();
        }
    }
}

struct Check<'a> {
    rules: &'static RegexSet,
    secrets: SecretMasker,
    redact: &'a [&'a Secret],
    remaining: usize,
}

impl Check<'_> {
    fn text(&self, s: &str, contacts: bool) -> Result<(), ModelError> {
        if self.rules.is_match(s)
            && let Some(index) = self
                .rules
                .matches(s)
                .into_iter()
                .find(|&i| contacts || i >= 3)
        {
            let category = match index {
                0 => "email",
                1 | 2 => "phone",
                3 | 4 => "identifier",
                5 => "personal",
                6 | 7 => "credential",
                8 => "attachment",
                _ => return Err(blocked()),
            };
            return Err(detected(category));
        }
        if self
            .redact
            .iter()
            .any(|key| !key.expose().is_empty() && key.expose() == s)
            || self.secrets.mask_counted(s).1 > 0
        {
            return Err(detected("credential"));
        }
        Ok(())
    }

    fn visit(&mut self, value: &Value, nested: bool) -> Result<(), ModelError> {
        self.remaining = self.remaining.checked_sub(1).ok_or_else(blocked)?;
        match value {
            Value::String(s) => {
                // Tool arguments can themselves be serialized JSON in a string.
                if !nested
                    && s.trim_start().starts_with(['{', '['])
                    && let Ok(v) = serde_json::from_str::<Value>(s)
                {
                    self.text(s, false)?;
                    self.visit(&v, true)?;
                } else {
                    self.text(s, true)?;
                }
            }
            Value::Object(fields) => {
                if matches!(
                    fields.get("type").and_then(Value::as_str),
                    Some(
                        "image"
                            | "image_url"
                            | "input_image"
                            | "input_audio"
                            | "input_file"
                            | "document"
                    )
                ) {
                    return Err(detected("attachment"));
                }
                for (key, v) in fields {
                    self.text(key, true)?;
                    // JSON escapes can split the name of a sensitive field.
                    if key.len() <= 64 {
                        match v {
                            Value::String(s) => {
                                let s = s.trim_start();
                                // Only labelled phones need the field name. Check all
                                // other contact patterns on the complete decoded value.
                                let pair = format!("{key}:{}", &s[..s.floor_char_boundary(128)]);
                                self.text(&pair, false)?;
                                if self.rules.matches(&pair).matched(2) {
                                    return Err(detected("phone"));
                                }
                            }
                            Value::Number(n) => self.text(&format!("{key}:{n}"), true)?,
                            _ => {}
                        }
                    }
                    self.visit(v, nested)?;
                }
            }
            Value::Array(values) => {
                for v in values {
                    self.visit(v, nested)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn checked_body<B: serde::Serialize + ?Sized>(
    body: &B,
    redact: &[&Secret],
) -> Result<Vec<u8>, ModelError> {
    let bytes = serde_json::to_vec(body).map_err(|_| blocked())?;
    if bytes.len() > MAX_BYTES {
        return Err(blocked());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| blocked())?;
    let mut check = Check {
        rules: rules()?,
        secrets: SecretMasker::new(
            redact
                .iter()
                .map(|s| ("credential".into(), s.expose().to_owned()))
                .collect(),
        ),
        redact,
        remaining: MAX_FIELDS,
    };
    // A JSON newline before @torch.no_grad becomes \n@torch.no_grad.
    // The escape's 'n' is not part of an address. Retain the wire-level
    // credential and record checks, then inspect contacts on decoded fields.
    check.text(text, false)?;
    let value: Value = serde_json::from_str(text).map_err(|_| blocked())?;
    check.visit(&value, false)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{CodexSession, HeaderMap, HttpTransport, SecretSource, Timeouts};
    use serde_json::json;

    #[cfg(feature = "gateway")]
    #[test]
    fn mask_contacts_keeps_nested_results_parseable() {
        let mut v = json!({"code":"import torch\n@torch.no_grad()", "rows":[{"phone":"1234567"},{"mobile":1234567}, {"contact":"a@example.invalid"}]});
        let pattern =
            regex::Regex::new(&format!("(?:{EMAIL})|(?:{PHONE})|(?:{LABELED_PHONE})")).unwrap();
        mask_fields(&mut v, &pattern, rules().unwrap());
        assert_eq!(v["code"], "import torch\n@torch.no_grad()");
        assert_eq!(v.to_string().matches("[contact withheld]").count(), 3);
        checked_body(&v, &[]).unwrap();
    }

    #[test]
    fn text_tools_and_metadata_are_checked_before_serialized_bytes_leave() {
        let marker = ["credential", "marker", "14785"].join("-");
        let key = Secret::new(marker.clone());
        let mail = ["example", "example.invalid"].join("@");
        let password = ["password", "=sample_value"].concat();
        for body in [
            json!({"model":"a","input":mail}),
            json!({"messages":[{"content":"Напишите на адрес пример@домен.invalid"}]}),
            json!({"data":{"private":"тел. +7 (000) 000-00-00"}}),
            json!({"a":"123-45-6789"}),
            json!({"a":"паспорт 00 00 000000"}),
            json!({"a":"card_number: 0000000000000000"}),
            json!({"a":"ФИО: Тестовый Пример"}),
            json!({"user":{"home_address":"Example street"}}),
            json!({"arguments":r#"{"pass\u0077ord":"example"}"#}),
            json!({"message":"0000000000000000"}),
            json!({"a":"0000 0000 0000 0000"}),
            json!({"source":password}),
            json!({"token":format!("Bearer {marker}")}),
            json!({"tools":[{"description":format!("an opaque value {marker}")}]}),
            json!({"calls":[{"arguments":r#"{"user":"example\u0040example.invalid"}"#}]}),
            json!({(mail.as_str()):true}),
            json!({"content":[{"type":"input_image","image_url":"somewhere"}]}),
            json!({"content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]}),
            json!({"content":[{"type":"image","source":{"type":"base64","data":"AA=="}}]}),
            json!({"type":"document","source":{}}),
            json!({"body":"data:audio/wav;base64,AA=="}),
        ] {
            let err = checked_body(&body, &[&key]).unwrap_err();
            assert_eq!(err.class, ErrorClass::PrivacyBlocked);
            assert!(!err.class.retryable() && !err.class.counts_for_breaker());
            assert!(!err.message.contains(&marker) && !err.message.contains(&mail));
        }
    }

    #[test]
    fn fixed_diagnostics_are_independent_of_the_matching_value() {
        for (v, code) in [
            (json!("user@example.invalid"), "email"),
            (json!("телефон +7 (000) 000-00-00"), "phone"),
            (json!("(120+12345678901+6500)/1GB"), "phone"),
            (json!("0000 0000 0000 0000"), "identifier"),
            (json!({"full_name":"Example"}), "personal"),
            (json!({"password":"example"}), "credential"),
            (json!({"type":"input_image"}), "attachment"),
        ] {
            assert_eq!(
                checked_body(&v, &[]).unwrap_err().message,
                format!("privacy/{code}")
            );
        }
    }

    #[test]
    fn cannot_inspect_means_cannot_send() {
        assert!(checked_body(&json!([0]), &[]).is_ok());
        let oversized = "x".repeat(MAX_BYTES);
        assert!(checked_body(&oversized, &[]).is_err());
        assert!(checked_body(&vec![0; MAX_FIELDS], &[]).is_err());
        let invalid = std::collections::BTreeMap::from([((3, 4), "not a JSON key")]);
        assert!(checked_body(&invalid, &[]).is_err());
    }

    #[test]
    fn escaped_line_breaks_do_not_create_contacts() {
        let code = "import torch\n@torch.no_grad()\ndef f(): pass\r\n@torch.compile()";
        let nested = json!({"code":code}).to_string();
        let body = json!({"messages":[{"content":code},{"arguments":nested}]});
        assert_eq!(
            checked_body(&body, &[]).unwrap(),
            serde_json::to_vec(&body).unwrap()
        );
        for v in [
            json!({"phone":"1234567890"}),
            json!({"id":"n@torch.no"}),
            json!({"arguments":json!({"code":"\nn@torch.no"}).to_string()}),
        ] {
            assert!(checked_body(&v, &[]).is_err());
        }
    }

    #[test]
    fn ordinary_text_preserves_wire_bytes() {
        let safe = json!({"model":"qwen","messages":[{"content":"Почта @local, +2, 2026-12-19, ab1234567890, версия 1.2.3.4, commit 78521365302452ef. Basic example code."}],"tools":[{"properties":{"password":{"type":"string"}}}]});
        assert_eq!(
            checked_body(&safe, &[]).unwrap(),
            serde_json::to_vec(&safe).unwrap()
        );
    }

    struct LocalProxy;
    impl SecretSource for LocalProxy {
        fn subscription(&self, _: &crate::EndpointId) -> Option<CodexSession> {
            Some(CodexSession {
                port: 1,
                key: Secret::new("e".repeat(32)),
                account: Secret::new(["test", "account"].join("-")),
                access: Secret::new(["test", "access"].join("-")),
            })
        }
        fn get(&self, _: &str) -> Option<Secret> {
            Some(Secret::new("d".repeat(32)))
        }
    }

    #[tokio::test]
    async fn subscription_and_explicit_public_host_are_checked_even_on_local_transport() {
        let transport = HttpTransport::local(Timeouts::probe_local());
        let endpoints = [
            json!({"id":"sub","backend":"codex_subscription","model":"test"}),
            json!({"id":"pub","backend":"llama_cpp","base_url":"https://model.invalid","model":"test","pool":"local"}),
            json!({"id":"routed","backend":"openai_responses","key_ref":"key","model":"test","zam_proxy":{"port":1,"key_ref":"relay"}}),
        ];
        for settings in endpoints {
            let ep: crate::config::EndpointConfig = serde_json::from_value(settings).unwrap();
            let http = transport.routed(&ep, &LocalProxy).unwrap();
            let url = format!("{}/responses", ep.effective_base_url());
            let err = http
                .post_json(
                    &url,
                    HeaderMap::new(),
                    &json!({"input":"user@example.invalid"}),
                    &[],
                )
                .await
                .unwrap_err();
            assert_eq!(err.class, ErrorClass::PrivacyBlocked);
        }
    }
}
