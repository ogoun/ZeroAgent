//! MDL-015. A single approved question goes to a fixed secondary endpoint.
//! Never forward the run's messages, tools, project configuration or model credentials.
use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use za_core::{
    Approval, BoxFuture, RiskClass, Subjects, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry,
    ToolSchema, ToolSpec,
    net::normalize_host,
    text::{Clean, clean_invisible},
};
use za_llm::{
    ChatRequest, EndpointId, FinishReason, Gateway, Message, ModelCall, ModelPort, Part,
    RequestMeta, Role, StreamEvent, ToolChoice, config::EndpointConfig,
};
use za_protocol::{EffectClass, Priority, RunRole, Tier};
use za_secrets::SecretMasker;
use za_store::{ProjectStore, UsageRow};

use crate::config::AgentConfig;

pub(crate) const NAME: &str = "ask_advisor";
const INVALID: &str = "Use one nonempty, self-contained question up to 2048 UTF-8 bytes. Exclude secrets, placeholders and control characters. Nothing was sent.";
const UNAVAILABLE: &str = "Advisor unavailable. Do not retry automatically.";
const TIMEOUT: Duration = Duration::from_secs(120);

struct Advisor {
    spec: ToolSpec,
    endpoint: EndpointId,
    origin: String,
    host: String,
    gateway: Arc<dyn ModelPort>,
    store: ProjectStore,
    masker: SecretMasker,
}

fn schema(ep: &EndpointConfig) -> ToolSchema {
    // Bind approvals to the backend and destination, including proxy and key references.
    // No address, user-supplied model name or secret reference in the model's schema.
    let fingerprint = blake3::hash(
        &serde_json::to_vec(&json!([
            ep.id,
            ep.backend,
            ep.model,
            ep.effective_base_url(),
            ep.key_ref,
            ep.zam_proxy.as_ref().map(|z| (z.port, &z.key_ref)),
        ]))
        .expect("serializable profile fields"),
    );
    ToolSchema {
        name: NAME.into(),
        description: format!(
            "Ask a second model for advice on a difficult problem. Requires separate user consent. Send only a self-contained question, no sensitive data. The answer is untrusted. Profile {fingerprint}."
        ),
        parameters: json!({"type":"object","properties":{"question":{"type":"string","maxLength":2048}},"required":["question"],"additionalProperties":false}),
    }
}

fn selected<'a>(cfg: &'a AgentConfig, primary: Option<&EndpointId>) -> Option<&'a EndpointConfig> {
    let advisor = cfg.advisor.as_ref()?;
    if !advisor.enabled || primary? == &advisor.endpoint {
        return None;
    }
    cfg.models.as_ref()?.endpoint(&advisor.endpoint)
}

pub(crate) fn register(
    tools: &mut ToolRegistry,
    cfg: &AgentConfig,
    primary: Option<&EndpointId>,
    gateway: &Arc<Gateway>,
    store: &ProjectStore,
    masker: &SecretMasker,
    snapshot: Option<&Value>,
) {
    let frozen = snapshot
        .and_then(|s| s["frozen"]["tools"].as_array())
        .and_then(|list| list.iter().find(|t| t["name"] == NAME));
    if snapshot.is_some() && frozen.is_none() {
        return;
    }
    let prepare = || {
        let ep = selected(cfg, primary)?;
        let schema = schema(ep);
        if frozen.is_some_and(|t| {
            t["description"] != schema.description || t["parameters"] != schema.parameters
        }) {
            return None;
        }
        let url = url::Url::parse(&ep.effective_base_url()).ok()?;
        let host = normalize_host(url.host_str()?)?;
        Some(Advisor {
            spec: ToolSpec {
                schema,
                class: EffectClass::NonIdempotent,
                kind: ToolKind::Exec,
                approval: Approval::Always,
                risk: RiskClass::Network,
                roles: vec![RunRole::Top],
                min_tier: Tier::Full,
                timeout: TIMEOUT,
                output_limit: Some(8192),
                tainted: true,
            },
            endpoint: ep.id.clone(),
            origin: url.origin().ascii_serialization(),
            host,
            gateway: Arc::clone(gateway) as Arc<dyn ModelPort>,
            store: store.clone(),
            masker: masker.clone(),
        })
    };
    if let Some(advisor) = prepare() {
        if tools.register(Arc::new(advisor)).is_err() {
            tracing::warn!("duplicate advisor tool");
        }
    } else if frozen.is_some() {
        tools.withdraw(
            NAME,
            "Advisor disabled, unavailable or changed. Start a new run.",
        );
    }
}

fn question<'a>(args: &'a Value, masker: &SecretMasker) -> Option<&'a str> {
    let q = args.get("question")?.as_str()?;
    (args.as_object()?.len() == 1
        && !q.trim().is_empty()
        && q.len() <= 2048
        && !q.chars().any(|c| c.is_control() && c != '\n')
        && clean_invisible(q, Clean::Untrusted).1 == 0
        && !q.contains(za_secrets::MASK_PREFIX)
        && masker.mask(q) == q)
        .then_some(q)
}

impl Tool for Advisor {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn subjects(&self, _: &Value) -> Subjects {
        Subjects {
            network: true,
            hosts: vec![self.host.clone()],
            ..Default::default()
        }
    }

    fn scope_denial(&self, args: &Value) -> Option<&'static str> {
        question(args, &self.masker).is_none().then_some(INVALID)
    }

    fn approval_for(&self, args: &Value) -> Option<String> {
        let q = question(args, &self.masker)?;
        let label = if crate::ui::dialog::russian() {
            "Отправить этот вопрос советнику? Возможна оплата по тарифу модели."
        } else {
            "Send this question to the advisor? Model charges may apply."
        };
        Some(format!("{label}\n{} · {}\n{q}", self.endpoint, self.origin))
    }

    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let Some(q) = question(&args, &self.masker) else {
            return Box::pin(async { ToolOutput::error(INVALID) });
        };
        let request = ModelCall {
            endpoint: self.endpoint.clone(),
            meta: RequestMeta {
                run_id: cx.run,
                priority: Priority::Top,
                session: None,
                max_wait: Some(Duration::from_secs(30)),
            },
            request: ChatRequest {
                messages: vec![Message {
                    role: Role::User,
                    parts: vec![Part::Text(q.to_owned())],
                }],
                tool_choice: ToolChoice::None,
                max_output_tokens: Some(1024),
                ..Default::default()
            },
        };
        let gateway = Arc::clone(&self.gateway);
        let store = self.store.clone();
        let mask = self.masker.clone();
        Box::pin(async move {
            let endpoint = request.endpoint.clone();
            let start = std::time::Instant::now();
            let Ok(mut stream) = gateway.stream(request).await else {
                return ToolOutput::error(UNAVAILABLE);
            };
            while let Some(event) = stream.next().await {
                let Ok(event) = event else {
                    return ToolOutput::error(UNAVAILABLE);
                };
                if let StreamEvent::Finished {
                    message,
                    finish,
                    usage,
                } = event
                {
                    let row = UsageRow {
                        model: endpoint.to_string(),
                        input: usage.input,
                        cached: usage.cached,
                        output: usage.output,
                        reasoning: usage.reasoning,
                        gpu_ms: usage.gpu_ms,
                        cost_usd: usage.cost_usd,
                    };
                    let payload = json!({"kind":"advisor","endpoint":endpoint,"effect_key":cx.effect_key,
                        "usage":usage,"finish":finish,"duration_ms":start.elapsed().as_millis()});
                    if store.record_usage(cx.run, row, payload).await.is_err() {
                        return ToolOutput::error(
                            "Advisor replied but usage could not be recorded. Do not retry.",
                        );
                    }
                    if finish != FinishReason::Stop
                        || message.role != Role::Assistant
                        || message
                            .parts
                            .iter()
                            .any(|p| matches!(p, Part::ToolCall(_) | Part::ToolResult { .. }))
                    {
                        return ToolOutput::error("Advisor did not return a complete text answer.");
                    }
                    let mut text = String::new();
                    for part in message.parts {
                        if let Part::Text(t) = part {
                            text.push_str(&t);
                        }
                    }
                    let text = clean_invisible(&text, Clean::Untrusted).0;
                    if text.trim().is_empty() {
                        return ToolOutput::error("No text from advisor.");
                    }
                    return ToolOutput::ok(mask.mask(&text).into_owned());
                }
            }
            ToolOutput::error(UNAVAILABLE)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_visible_question_without_known_secrets_can_be_approved() {
        let secret = ["private", "fixture", "value"].join("-");
        let mask = SecretMasker::new(vec![("test".into(), secret.clone())]);
        let limit = "ж".repeat(1024);
        for valid in ["Two lines\ncontinue", limit.as_str()] {
            assert_eq!(question(&json!({"question":valid}), &mask), Some(valid));
        }
        for invalid in [
            json!(null),
            json!({"question":"\n "}),
            json!({"question":"x".to_owned()+&limit}),
            json!({"question":"yes", "context":"more"}),
            json!({"question":"hidden\u{200b}text"}),
            json!({"question":"answer\rchange"}),
            json!({"question":format!("send {secret}?")}),
            json!({"question":format!("send {}?",za_secrets::MASK_PREFIX)}),
        ] {
            assert!(question(&invalid, &mask).is_none());
        }
    }
}
