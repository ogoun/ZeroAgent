//! Локальный список разрешённых операций. Модель не получает описаний сервера.
//! После resume прежнее одобрение допустимо лишь для того же подключения и каталога.
use super::stdio;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use za_core::{
    Approval, BoxFuture, RiskClass, Tool, ToolCx, ToolKind, ToolOutput, ToolRegistry, ToolSchema,
    ToolSpec,
};
use za_protocol::{EffectClass, RunRole, Tier, canonical_json};

const fn default_argument_bytes() -> usize {
    400
}

fn default_limit(limit: &usize) -> bool {
    *limit == default_argument_bytes()
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub project: PathBuf,
    pub program: PathBuf,
    pub program_blake3: String,
    pub catalog_blake3: String,
    pub alias: String,
    pub tool: String,
    pub description: String,
    // Omit the old default from the binding fingerprint on resume.
    #[serde(
        default = "default_argument_bytes",
        skip_serializing_if = "default_limit"
    )]
    pub max_argument_bytes: usize,
    #[serde(default)]
    pub arguments: BTreeMap<String, String>,
}

fn identifier(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) fn validate(bindings: &[Binding]) -> Result<(), &'static str> {
    if bindings.len() > 32 {
        return Err("допустимо до 32 подключений");
    }
    let mut names = BTreeSet::new();
    for b in bindings {
        if !identifier(&b.alias) || !super::name(&b.tool) || !names.insert(&b.alias) {
            return Err(
                "нужны уникальный alias из 1–32 букв ASCII, цифр или _ и имя операции tool",
            );
        }
        if !b.project.is_absolute()
            || !b.program.is_absolute()
            || b.program.starts_with(&b.project)
            || [&b.program, &b.project]
                .iter()
                .any(|p| p.to_string_lossy().chars().any(char::is_control))
        {
            return Err("нужны абсолютные пути проекта и программы вне проекта");
        }
        if [&b.program_blake3, &b.catalog_blake3]
            .iter()
            .any(|s| blake3::Hash::from_hex(s.as_bytes()).is_err())
        {
            return Err("нужны оба отпечатка из bfg mcp inspect");
        }
        if b.description.trim().is_empty()
            || b.description.len() > 360
            || b.description.chars().any(char::is_control)
        {
            return Err("укажите собственное краткое описание в одну строку");
        }
        if !(2..=4096).contains(&b.max_argument_bytes) {
            return Err("max_argument_bytes должен быть от 2 до 4096 байт JSON");
        }
        if b.arguments.len() > 12
            || b.arguments.iter().any(|(s, t)| {
                !identifier(s) || !matches!(t.as_str(), "string" | "integer" | "number" | "boolean")
            })
        {
            return Err(
                "опишите до 12 простых аргументов типа string, integer, number или boolean",
            );
        }
    }
    Ok(())
}

impl Binding {
    fn schema(&self) -> ToolSchema {
        let properties: BTreeMap<_, _> = self
            .arguments
            .iter()
            .map(|(k, t)| (k, json!({"type":t})))
            .collect();
        let fingerprint = blake3::hash(canonical_json(&json!(self)).as_bytes());
        let limit = if default_limit(&self.max_argument_bytes) {
            String::new()
        } else {
            format!(
                ", arguments <= {} UTF-8 bytes including JSON",
                self.max_argument_bytes
            )
        };
        ToolSchema {
            name: format!("mcp_{}", self.alias),
            description: format!(
                "{} [MCP, explicit consent, untrusted result{limit}, binding {}]",
                self.description,
                fingerprint.to_hex()
            ),
            parameters: json!({"type":"object","properties":properties,"required":self.arguments.keys().collect::<Vec<_>>(),"additionalProperties":false}),
        }
    }

    pub(super) fn accepts(&self, value: &Value) -> bool {
        value.as_object().is_some_and(|o| {
            o.len() == self.arguments.len()
                && canonical_json(value).len() <= self.max_argument_bytes
                && self.arguments.iter().all(|(k, t)| {
                    let v = &value[k];
                    match t.as_str() {
                        "string" => v.is_string(),
                        "integer" => v.is_i64() || v.is_u64(),
                        "number" => v.is_number(),
                        "boolean" => v.is_boolean(),
                        _ => false,
                    }
                })
        })
    }
}

struct Operation {
    binding: Binding,
    spec: ToolSpec,
}
impl Tool for Operation {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn approval_details(&self) -> Option<String> {
        let b = &self.binding;
        Some(format!(
            "MCP {} · {} · программа {} · каталог {}. Процесс работает с правами пользователя.",
            b.tool,
            b.program.display(),
            b.program_blake3,
            b.catalog_blake3
        ))
    }
    fn scope_denial(&self, args: &Value) -> Option<&'static str> {
        if self.binding.accepts(args) {
            None
        } else if canonical_json(args).len() > self.binding.max_argument_bytes {
            if !default_limit(&self.binding.max_argument_bytes) {
                return Some(
                    "MCP arguments exceed the tool's UTF-8 byte limit including JSON escaping. Use smaller chunks if supported. Nothing was sent.",
                );
            }
            Some(
                "MCP arguments exceed 400 UTF-8 bytes including JSON escaping. Use smaller chunks if supported. Nothing was sent.",
            )
        } else {
            Some("Invalid MCP arguments. Match the exact field names and types. Nothing was sent.")
        }
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let b = self.binding.clone();
        Box::pin(async move {
            if b.project != cx.project_dir || !b.accepts(&args) {
                return ToolOutput::error("MCP binding mismatch");
            }
            match stdio::invoke(&b, args).await {
                Ok(answer) => answer,
                Err(why) => ToolOutput::error(format!(
                    "MCP: {why}. Do not retry automatically. Check the outcome first."
                )),
            }
        })
    }
}

pub(crate) fn register(
    reg: &mut ToolRegistry,
    bindings: &[Binding],
    project: &Path,
    snapshot: Option<&Value>,
) {
    let frozen = snapshot.and_then(|s| s["frozen"]["tools"].as_array());
    let mut selected = BTreeSet::new();
    for b in bindings.iter().filter(|b| b.project == project) {
        let schema = b.schema();
        if snapshot.is_some()
            && !frozen.is_some_and(|items| {
                items.iter().any(|tool| {
                    tool["name"] == schema.name
                        && tool["description"] == schema.description
                        && tool["parameters"] == schema.parameters
                })
            })
        {
            continue;
        }
        selected.insert(schema.name.clone());
        let spec = ToolSpec {
            schema,
            class: EffectClass::NonIdempotent,
            kind: ToolKind::Exec,
            approval: Approval::Always,
            risk: RiskClass::Irreversible,
            roles: vec![RunRole::Top],
            min_tier: Tier::Standard,
            timeout: Duration::from_secs(20),
            output_limit: Some(16384),
            tainted: true,
        };
        if reg
            .register(Arc::new(Operation {
                binding: b.clone(),
                spec,
            }))
            .is_err()
        {
            tracing::warn!("повтор имени MCP, проверьте настройки");
        }
    }
    for name in frozen
        .into_iter()
        .flatten()
        .filter_map(|s| s["name"].as_str())
    {
        if name.starts_with("mcp_") && !selected.contains(name) {
            reg.withdraw(
                name,
                "MCP tool unavailable: binding or project trust changed. Start a new run.",
            );
        }
    }
}
