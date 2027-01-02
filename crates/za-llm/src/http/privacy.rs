//! MDL-017. Inspect the exact outgoing JSON before it reaches a cloud route.
//! Only the category of a rejected request is safe to display.

use super::Secret;
use crate::error::{ErrorClass, ModelError};
use regex::Regex;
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
        "Локальная проверка не разрешила отправить данные облачной модели. Удалите секреты и двоичные вложения или выберите локальную модель.",
    )
}

struct Rules {
    assignment: Regex,
    source_expression: Regex,
    authorization: Regex,
    attachment: Regex,
}

impl Rules {
    fn new() -> Result<Self, regex::Error> {
        // Recognize complete, unquoted source expressions, never their values.
        // Double quotes can be JSON-escaped in tool arguments and on the wire.
        // No nonempty default, concatenation or arbitrary function is allowed.
        let name = r"[A-Za-z_][A-Za-z0-9_]{0,127}";
        let arg = format!(r#"(?:'{name}'|\\{{0,7}}"{name}\\{{0,7}}")"#);
        let empty = r#"(?:''|\\{0,7}"\\{0,7}")"#;
        let source_expression = Regex::new(&format!(
            r#"(?x)\A = [\x20\t]* (?:
                (?:os\.environ\.get|os\.getenv)\( [\x20\t]* {arg}
                    (?:[\x20\t]* , [\x20\t]* {empty})? [\x20\t]* \)
                | (?:os\.environ|process\.env)\[ [\x20\t]* {arg} [\x20\t]* \]
                | (?:os\.Getenv|System\.getenv|Environment\.GetEnvironmentVariable|std::env::var)
                    \( [\x20\t]* {arg} [\x20\t]* \)
                | process\.env\.{name}
                | secrets\.token_(?:urlsafe|hex|bytes)\( [\x20\t]*
                    (?:(?:nbytes[\x20\t]*=[\x20\t]*)?[0-9]{{1,4}}[\x20\t]*)? \)
                | (?:uuid\.uuid4\(\)(?:\.hex)?|crypto\.randomUUID\(\))
            ) (?:\.(?:strip|trim)\(\))? [\x20\t]* (?:\z|[\r\n;,)\]"]|\\{{1,8}}[nr"])"#
        ))?;
        Ok(Self {
            assignment: Regex::new(
                r#"(?i)\b(?:password|passwd|пароль|api[_-]?key|client[_-]?secret|access[_-]?token|refresh[_-]?token|private[_-]?key)\b["']?\s*([:=]\s*["']?[^\s"'{\[])"#,
            )?,
            source_expression,
            authorization: Regex::new(
                r"(?i)\b(?:bearer|authorization:\s*basic)\s+[a-z0-9._+/=-]{8,}",
            )?,
            attachment: Regex::new(r"(?i)\bdata:(?:image|audio|video|application)/")?,
        })
    }

    fn has_literal_assignment(&self, s: &str, last_separator: usize) -> bool {
        self.assignment.captures_iter(s).any(|found| {
            found.get(1).is_none_or(|rhs| {
                rhs.start() <= last_separator && !self.source_expression.is_match(&s[rhs.start()..])
            })
        })
    }
}

fn rules() -> Result<&'static Rules, ModelError> {
    static RULES: OnceLock<Result<Rules, regex::Error>> = OnceLock::new();
    RULES
        .get_or_init(Rules::new)
        .as_ref()
        .map_err(|_| blocked())
}

struct Check<'a> {
    rules: &'static Rules,
    secrets: SecretMasker,
    redact: &'a [&'a Secret],
    remaining: usize,
}

impl Check<'_> {
    fn text(&self, s: &str) -> Result<(), ModelError> {
        self.inspect(s, s.len())
    }

    fn inspect(&self, s: &str, last_separator: usize) -> Result<(), ModelError> {
        if self.rules.has_literal_assignment(s, last_separator) {
            return Err(detected("assignment"));
        }
        if self.rules.authorization.is_match(s) {
            return Err(detected("credential"));
        }
        if self.rules.attachment.is_match(s) {
            return Err(detected("attachment"));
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
                    self.text(s)?;
                    self.visit(&v, true)?;
                } else {
                    self.text(s)?;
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
                    self.text(key)?;
                    // JSON escapes can split the name of a sensitive field.
                    if key.len() <= 64 {
                        match v {
                            Value::String(s) => {
                                let s = s.trim_start();
                                // Only test assignments through the synthetic colon here.
                                // A source expression in the value may cross the cut.
                                // visit() inspects that value in full below.
                                let head = &s[..s.floor_char_boundary(128)];
                                self.inspect(&format!("{key}:{head}"), key.len())?;
                            }
                            Value::Number(n) => self.text(&format!("{key}:{n}"))?,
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
    // Check both the serialized request and decoded fields, including nested tool arguments.
    check.text(text)?;
    let value: Value = serde_json::from_str(text).map_err(|_| blocked())?;
    check.visit(&value, false)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{CodexSession, HeaderMap, HttpTransport, SecretSource, Timeouts};
    use serde_json::json;

    #[test]
    fn generated_values_in_source_are_expressions_only() {
        let value = ["private", "sample"].join("-");
        for generator in [
            "secrets.token_urlsafe(32)",
            "secrets.token_hex()",
            "secrets.token_bytes( nbytes = 24 )",
            "uuid.uuid4().hex",
            "crypto.randomUUID()",
        ] {
            let line = format!("password = {generator}");
            for end in ["", "\r\n", ";", "\n  30\t    return user"] {
                let source = format!("  29\t    {line}{end}");
                let body =
                    json!({"output":source,"arguments":json!({"source":source}).to_string()});
                assert_eq!(
                    checked_body(&body, &[]).unwrap(),
                    serde_json::to_vec(&body).unwrap()
                );
            }
            for unsafe_text in [
                format!("password = '{generator}'"),
                format!("{line} or '{value}'"),
                format!("{line} + '{value}'"),
                format!("{line}{value}"),
                format!("{line}\napi_key = {value}"),
                format!("password: {generator}"),
            ] {
                assert_eq!(
                    checked_body(&unsafe_text, &[]).unwrap_err().message,
                    "privacy/assignment"
                );
            }
            assert!(checked_body(&json!({"password":generator}), &[]).is_err());
            assert!(checked_body(&line, &[&Secret::new(generator.into())]).is_err());
        }
        for arg in [format!("'{value}'"), "size, 12".into(), "999999".into()] {
            let line = format!("access_token = secrets.token_hex({arg})");
            assert!(checked_body(&line, &[]).is_err());
        }
    }

    #[test]
    fn environment_reads_in_source_are_not_credential_values() {
        let line = r#"api_key = os.environ.get("SERVICE_KEY", "").strip()"#;
        for code in [
            line,
            "access_token = os.getenv('SERVICE_TOKEN')",
            "client_secret = os.environ['SERVICE_SECRET']",
            "apiKey = process.env.SERVICE_KEY;",
            "api_key = process.env['SERVICE_KEY'].trim()",
            "api_key = os.Getenv(\"SERVICE_KEY\")",
            "accessToken = System.getenv(\"SERVICE_TOKEN\")",
            "clientSecret = Environment.GetEnvironmentVariable(\"SERVICE_SECRET\");",
            "private_key = std::env::var(\"SERVICE_KEY\");",
            "password = os.getenv(\"DATABASE_PASSWORD\", '')",
        ] {
            for offset in [0, 89, 170] {
                let source = format!(
                    "{}  61\t    {code}\n  62\t    return headers",
                    "x".repeat(offset)
                );
                let body =
                    json!({"output":source, "arguments":json!({"source": source}).to_string()});
                assert_eq!(
                    checked_body(&body, &[]).unwrap(),
                    serde_json::to_vec(&body).unwrap()
                );
            }
        }
    }

    #[test]
    fn environment_reads_never_exempt_other_values_or_fallbacks() {
        let name = ["SERVICE", "KEY"].join("_");
        let value = ["sample", "value"].join("-");
        let read = format!(r#"os.environ.get("{name}", "").strip()"#);
        for code in [
            format!(r#"api_key = os.getenv("{name}", "{value}")"#),
            format!(r#"api_key = os.environ.get("{name}", "{value}").strip()"#),
            format!(r#"api_key = {read} or "{value}""#),
            format!("api_key = process.env.{name} || '{value}'"),
            format!("api_key = '{read}'"),
            format!("api_key = {read}{value}"),
            format!("api_key = {read}\naccess_token = {value}"),
            format!("api_key = {value}\napi_key = {read}"),
        ] {
            for body in [
                json!({"text":code}),
                json!({"args": json!({"source":code}).to_string()}),
            ] {
                assert_eq!(
                    checked_body(&body, &[]).unwrap_err().message,
                    "privacy/assignment"
                );
            }
        }
        let body = json!({"text":format!("api_key = {read}")});
        assert!(checked_body(&body, &[&Secret::new(name)]).is_err());
        let header = json!({"text":format!("api_key = {read}\nAuthorization: Bearer {value}")});
        assert_eq!(
            checked_body(&header, &[]).unwrap_err().message,
            "privacy/credential"
        );
        assert!(checked_body(&json!({"api_key":read}), &[]).is_err());
    }

    #[test]
    fn contact_and_record_formats_pass_unchanged_in_all_fields() {
        let mail = "пример@домен.invalid";
        let entries = json!({
            "full_name":"sample/project", "ssh_url":"git@host.invalid:sample/project.git",
            "personal": ["ФИО: Тест", "паспорт 00 00 000000", "123-45-6789",
                "0000 0000 0000 0000", "card_number: 0000000000000000", "тел. +7 (000) 000-00-00"],
            "phone":1234567, "mobile":"1234567", "date_of_birth":"2000-01-01",
            "home_address":"Example street", (mail):true
        });
        let result = format!(
            "[untrusted content: web]\n[{},",
            entries.to_string().repeat(14)
        );
        let body = json!({"model":mail,"messages":[{"content":entries}, {"content":result}],
            "calls":[{"arguments":r#"{"user":"example\u0040example.invalid"}"#}]});
        assert_eq!(
            checked_body(&body, &[]).unwrap(),
            serde_json::to_vec(&body).unwrap()
        );
    }

    #[test]
    fn text_tools_and_metadata_are_checked_before_serialized_bytes_leave() {
        let marker = ["credential", "marker", "14785"].join("-");
        let key = Secret::new(marker.clone());
        let mail = ["example", "example.invalid"].join("@");
        let password = ["password", "=sample_value"].concat();
        for body in [
            json!({"arguments":r#"{"pass\u0077ord":"example"}"#}),
            json!({"message": format!("{mail} {password}")}),
            json!({"source":password}),
            json!({"token":format!("Bearer {marker}")}),
            json!({"tools":[{"description":format!("an opaque value {marker}")}]}),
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
            (json!({"password":"example"}), "assignment"),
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
            assert_eq!(
                checked_body(&v, &[]).unwrap(),
                serde_json::to_vec(&v).unwrap()
            );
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
                    &json!({"input":"password=example"}),
                    &[],
                )
                .await
                .unwrap_err();
            assert_eq!(err.class, ErrorClass::PrivacyBlocked);
        }
    }
}
