//! Явная передача одного завершённого хода. Ключ повтора — id события model.request.
//! Не ставим в очередь. Перед повтором читаем состояние на сервере.

use serde::Serialize;
use serde_json::{Value, json};
use za_core::text::{Clean, clean_invisible};
use za_protocol::{Event, EventKind};

use super::WriteGateway;
use crate::session::{
    AGENT, AGENT_TYPE_TOP, SESSION_LIMIT, SESSIONS_PATH, matches_binding, register,
};
use crate::{Ctx, ErrorKind, Method, ZamError, session_id};

/// Только поля завершённого хода. Не выводить исходные тексты через Debug.
pub struct JournalStep<'a> {
    pub request: &'a Event,
    pub prompt: &'a str,
    pub answer: &'a str,
    pub duration_ms: u64,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
}

/// Успехом служит подтверждённая запись или найденный на сервере ключ того же запроса.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StepOutcome {
    Recorded,
    AlreadyRecorded,
    Disabled,
    Unbound,
    Unsupported,
    Ineligible,
    Unavailable,
    Denied,
    Conflict,
    /// Запись могла состояться. Повторить ту же команду для сверки.
    Unknown,
}

fn failure(e: ZamError, writing: bool) -> StepOutcome {
    match e.kind {
        ErrorKind::Auth | ErrorKind::Forbidden => StepOutcome::Denied,
        ErrorKind::Conflict => StepOutcome::Conflict,
        _ if writing => StepOutcome::Unknown,
        _ => StepOutcome::Unavailable,
    }
}

impl WriteGateway {
    /// Отдельная операция рантайма. Модель не задаёт путь, сессию, ключ или поля произвольного JSON.
    /// После сетевого ожидания повторно проверяем локальное разрешение перед каждой записью.
    pub async fn send_step(
        &self,
        step: JournalStep<'_>,
        authorized: impl AsyncFn() -> bool,
    ) -> StepOutcome {
        let Some(solution) = self.guard.solution() else {
            return StepOutcome::Unbound;
        };
        let project = &self.binding.project_id;
        if !self.guard.writable()
            || project.len() != 16
            || !project.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return StepOutcome::Unbound;
        }
        let event = step.request;
        if event.kind != EventKind::ModelRequest || step.cached > step.input {
            return StepOutcome::Ineligible;
        }
        let client = self.link.client();
        if !client.has_token() {
            return StepOutcome::Denied;
        }
        if !self.link.available().await {
            return StepOutcome::Unavailable;
        }
        if !self.link.has("memory_proxy") || !self.link.has("context_blocks_v2") {
            return StepOutcome::Unsupported;
        }
        let mask = self.masker.current();
        let clean = |s: &str| {
            let (s, _) = clean_invisible(s, Clean::Untrusted);
            mask.mask(&s).into_owned()
        };
        let (prompt, answer) = (clean(step.prompt), clean(step.answer));
        // Не создавать сессию для текста, который сервер обрежет.
        if [&prompt, &answer]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 32 * 1024)
        {
            return StepOutcome::Ineligible;
        }
        let id = session_id(project, event.run_id);
        let cx = Ctx {
            session: Some(&id),
            solution: Some(solution),
            area: self.binding.area.as_deref(),
        };
        let path = format!("{SESSIONS_PATH}/{id}");
        let session = match client.get_json(&path, &cx, SESSION_LIMIT).await {
            Ok(s) => s,
            Err(e) if e.kind == ErrorKind::NotFound => {
                if !authorized().await {
                    return StepOutcome::Unbound;
                }
                if let Err(e) = register(client, &id, &self.binding, &cx).await {
                    return failure(e, true);
                }
                match client.get_json(&path, &cx, SESSION_LIMIT).await {
                    Ok(s) => s,
                    Err(e) => return failure(e, false),
                }
            }
            Err(e) => return failure(e, false),
        };
        if !matches_binding(&session, &id, &self.binding) || session["agent_type"] != AGENT_TYPE_TOP
        {
            return StepOutcome::Denied;
        }
        let path = format!("{path}/steps");
        let page = match client
            .get_json(&format!("{path}?limit=2"), &cx, SESSION_LIMIT)
            .await
        {
            Ok(v) => v,
            Err(e) => return failure(e, false),
        };
        let key = event.id.0.simple().to_string();
        match page["items"].as_array().map(Vec::as_slice) {
            Some([]) => {}
            Some([s]) if s["step_id"] == key && s["seq"] == 1 && s["agent"] == AGENT => {
                return StepOutcome::AlreadyRecorded;
            }
            _ => return StepOutcome::Conflict,
        }
        let body = json!({
            "agent": AGENT, "solution": solution, "steps": [{
                "agent": AGENT, "seq": 1, "step_id": key, "turn_key": "1",
                "class": "main", "mode": "normal", "started_at": event.ts.to_string(),
                "status": 200, "ms": step.duration_ms, "partial": false, "history_reset": false,
                "prompt": prompt, "answer": answer, "calls": [], "quota": {},
                "usage": {"input_fresh": step.input - step.cached, "cache_read": step.cached,
                          "output": step.output, "reasoning": step.reasoning}
            }]
        });
        if !authorized().await {
            return StepOutcome::Unbound;
        }
        match client
            .send_json(Method::POST, &path, &body, &cx, None, None, SESSION_LIMIT)
            .await
        {
            Ok((200, v)) => outcome(&v),
            Ok(_) => StepOutcome::Unknown,
            Err(e) => failure(e, true),
        }
    }
}

fn outcome(reply: &Value) -> StepOutcome {
    match (
        reply["accepted"].as_u64(),
        reply["duplicates"].as_u64(),
        reply["renumbered"].as_u64(),
    ) {
        (Some(1), Some(0), Some(0)) => StepOutcome::Recorded,
        (Some(0), Some(1), Some(0)) => StepOutcome::AlreadyRecorded,
        (Some(1), Some(0), Some(1)) => StepOutcome::Conflict,
        _ => StepOutcome::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_one_step_must_be_accounted_for() {
        let response = |a, d, r| outcome(&json!({"accepted":a,"duplicates":d,"renumbered":r}));
        assert_eq!(response(1, 0, 0), StepOutcome::Recorded);
        assert_eq!(response(0, 1, 0), StepOutcome::AlreadyRecorded);
        assert_eq!(response(1, 0, 1), StepOutcome::Conflict);
        assert_eq!(response(1, 1, 0), StepOutcome::Unknown);
        assert_eq!(response(0, 0, 0), StepOutcome::Unknown);
        assert_eq!(outcome(&json!({"accepted":1})), StepOutcome::Unknown);
        assert_eq!(outcome(&Value::Null), StepOutcome::Unknown);
    }
}
