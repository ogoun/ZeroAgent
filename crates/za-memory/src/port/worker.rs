//! Изолированный brief. Не изменяет показанное родителю, его режим идей и задачи.
use super::{
    Answer, Ask, Ctx, ErrorKind, FEATURE_RECALL_TIMEOUT, IdeasMode, Method, RECALL_PATH, Recall,
    RecallReport, RunId, ZamMemory, outcome, session_id,
};
use crate::session::{SESSION_LIMIT, SESSIONS_PATH, matches_scope, register_body};
use serde_json::json;

struct Worker<'a> {
    port: &'a ZamMemory,
    parent: String,
    id: String,
}

impl<'a> Worker<'a> {
    fn new(port: &'a ZamMemory, parent: RunId, run: RunId) -> Option<Self> {
        let p = port.parts();
        let sid = session_id(&p.binding.project_id, parent);
        let state = port.state();
        if run == parent
            || p.store.is_none()
            || !p.binding.writable
            || !p.client.has_token()
            || state.guarded_session.as_ref() != Some(&sid)
            || !matches!(state.access, Some((_, true)))
        {
            return None;
        }
        Some(Self {
            port,
            id: format!("{sid}:{run}"),
            parent: sid,
        })
    }

    fn ctx(&self, touch: bool) -> Ctx<'_> {
        let b = &self.port.parts().binding;
        Ctx {
            session: touch.then_some(self.id.as_str()),
            solution: b.solution.as_deref(),
            area: b.area.as_deref(),
        }
    }

    fn path(&self) -> String {
        format!("{SESSIONS_PATH}/{}", self.id)
    }

    async fn matches(&self) -> Result<bool, crate::ZamError> {
        let p = self.port.parts();
        p.client
            .get_json(&self.path(), &self.ctx(false), SESSION_LIMIT)
            .await
            .map(|v| {
                matches_scope(&v, &self.id, &p.binding)
                    && v["parent_id"] == self.parent
                    && v["agent_type"] == "worker"
                    && v["ended_at"].is_null()
            })
    }

    async fn open(&self, parent: RunId) -> bool {
        let p = self.port.parts();
        // POST меняет существующие метаданные. Чужую сессию не переоткрываем.
        if !self.port.previous_session(parent).await
            || !matches!(p.client.get_json(&self.path(), &self.ctx(false), SESSION_LIMIT).await,
                Err(e) if e.kind == ErrorKind::NotFound)
        {
            return false;
        }
        let mut body = register_body(&self.id, &p.binding);
        body["parent_id"] = json!(self.parent);
        body["agent_type"] = json!("worker");
        self.port.state().refused_workers.remove(&self.id);
        p.client
            .send_json(
                Method::POST,
                SESSIONS_PATH,
                &body,
                &self.ctx(true),
                None,
                None,
                SESSION_LIMIT,
            )
            .await
            .is_ok()
            && self.matches().await.unwrap_or(false)
    }
}

// Пакет brief может включать прошлую работу, задачи и подсказку
// исполнителю. Для повторного показа берём только два вида разделов.
fn rules_only(text: &str) -> String {
    use crate::fit::{PRIORITY_RULES, PRIORITY_TRAPS, header_priority};
    let mut keep = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with("### ") {
            keep = matches!(header_priority(line), PRIORITY_RULES | PRIORITY_TRAPS);
        } else if line.trim().is_empty()
            || line.starts_with("ZeroAIMemory: не показано")
            || line.starts_with("Перед завершением:")
        {
            keep = false;
        }
        if keep {
            out.push(line);
        }
    }
    out.join("\n")
}

/// A bounded project search, with the same session and hook checks as a
/// reminder. Never fall back to global, unmasked or unscoped search.
pub(super) async fn question_history(
    port: &ZamMemory,
    run: RunId,
    topic: &str,
    local: Option<(&str, &str)>,
    budget: u32,
) -> Recall {
    let p = port.parts();
    let Some(solution) = p.binding.solution.as_deref() else {
        return Recall::Empty;
    };
    let sid = session_id(&p.binding.project_id, run);
    if budget == 0
        || p.store.is_none()
        || port.current() == super::Level::L0
        || !port.link.has("agent_text_masked")
    {
        return Recall::Empty;
    }
    let space = {
        let st = port.state();
        let Some((space, _)) = &st.access else {
            return Recall::Empty;
        };
        if st.guarded_session.as_ref() != Some(&sid)
            || !st.hooks_known
            || st.disabled("prompt")
            || st.disabled("session_start")
            || st.disabled("pre_tool")
        {
            return Recall::Empty;
        }
        space.clone()
    };
    let start = p.clock.now();
    let review = match local {
        // Keep at least a quarter of the byte budget for project records.
        Some((scope, question)) => {
            super::answers::review(port, scope, question, budget as usize * 3)
                .await
                .unwrap_or_default()
        }
        None => super::answers::Review::default(),
    };
    let left = budget.saturating_sub(crate::fit::approx_tokens(&review.text));
    let primary = if review.topic.is_empty() {
        topic
    } else {
        &review.topic
    };
    let mut result = search(port, &sid, solution, &space, primary, left).await;
    if matches!(result, Recall::Empty) && primary != topic && !topic.is_empty() {
        result = search(port, &sid, solution, &space, topic, left).await;
    }
    if !review.text.is_empty() {
        result = Recall::Hits(review.text + result.text().unwrap_or_default());
    }
    let ms = p.clock.now().saturating_duration_since(start).as_millis() as u64;
    let mut report = RecallReport::new("question_history", result.state(), ms);
    report.tokens = result.text().map_or(0, crate::fit::approx_tokens);
    port.report(run, report, None).await;
    result
}

async fn search(
    port: &ZamMemory,
    sid: &str,
    solution: &str,
    space: &str,
    topic: &str,
    budget: u32,
) -> Recall {
    use crate::tools::cards;
    let p = port.parts();
    let query = super::prompt_field(&p.masker.current(), topic)
        .chars()
        .take(512)
        .collect::<String>();
    if query.trim().is_empty() {
        return Recall::Empty;
    }
    let mut args = json!({
        "query":query, "scope":{"solution":solution,"include_team":false,
            "include_rules":false,"include_knowledge":false},
        "filters":{"kinds":["changelog","insight","question","note","release"]},
        "format":"json","expand":"none"
    });
    cards::widen(&mut args);
    let cx = Ctx {
        session: Some(sid),
        solution: Some(solution),
        area: p.binding.area.as_deref(),
    };
    match p
        .client
        .mcp_call(
            "memory_search",
            args,
            &cx,
            std::time::Duration::from_secs(2),
        )
        .await
    {
        Ok(raw) => match cards::evidence(&raw, solution, space, &query, budget as usize) {
            Some(text) if text.is_empty() => Recall::Empty,
            Some(text) => Recall::Hits(p.masker.current().mask(&text).into_owned()),
            None => Recall::Unavailable,
        },
        Err(e) if matches!(e.kind, ErrorKind::Timeout | ErrorKind::RequestTimeout) => {
            Recall::Timeout
        }
        Err(_) => Recall::Unavailable,
    }
}

pub(super) async fn reminders(port: &ZamMemory, run: RunId, task: &str, budget: u32) -> Recall {
    let p = port.parts();
    let sid = session_id(&p.binding.project_id, run);
    if budget == 0 || p.store.is_none() || port.current() == super::Level::L0 {
        return Recall::Empty;
    }
    {
        let st = port.state();
        if st.guarded_session.as_ref() != Some(&sid)
            || st.access.is_none()
            || !st.hooks_known
            || st.disabled("prompt")
            || st.disabled("session_start")
        {
            return Recall::Empty;
        }
    }
    let Some(mut ask) = Ask::brief(&p.masker.current(), task) else {
        return Recall::Empty;
    };
    ask.timeout_ms = 650;
    let (result, report) = read_brief(port, &sid, ask, budget, true).await;
    port.report(run, report, None).await;
    result
}

async fn read_brief(
    port: &ZamMemory,
    sid: &str,
    ask: Ask,
    budget: u32,
    reminder: bool,
) -> (Recall, RecallReport) {
    let p = port.parts();
    let mut body = ask.body(
        sid,
        &p.binding,
        budget,
        port.link.features().contains(FEATURE_RECALL_TIMEOUT),
    );
    // Сервер отбирает данные именно для этого задания, без запаса полного дайджеста.
    body["budget_tokens"] = json!(if reminder {
        budget.saturating_mul(2)
    } else {
        budget
    });
    if reminder {
        body["record"] = json!(false);
    }
    if port.state().disabled("code_map") {
        body["code_map"] = json!(false);
    }
    let ctx = Ctx {
        session: Some(sid),
        solution: p.binding.solution.as_deref(),
        area: p.binding.area.as_deref(),
    };
    let started = p.clock.now();
    let res = p
        .client
        .send_json(
            Method::POST,
            RECALL_PATH,
            &body,
            &ctx,
            None,
            None,
            ask.limit(),
        )
        .await;
    let ms = p.clock.now().saturating_duration_since(started).as_millis() as u64;
    let report = |r: &Recall| RecallReport::new(ask.event, r.state(), ms);
    let answer = match res {
        Ok((_, v)) => Answer::parse(&v),
        Err(e) => {
            let r = if matches!(e.kind, ErrorKind::Timeout | ErrorKind::RequestTimeout) {
                Recall::Timeout
            } else {
                Recall::Unavailable
            };
            return (r.clone(), report(&r));
        }
    };
    let Some(a) = answer else {
        return (Recall::Unavailable, report(&Recall::Unavailable));
    };
    let clean = za_core::text::clean_invisible(&a.text, za_core::text::Clean::Untrusted).0;
    let text = if reminder {
        rules_only(&clean)
    } else {
        clean.into_owned()
    };
    let fit = crate::fit_digest(
        &p.masker.current().mask(&text),
        budget,
        if reminder { None } else { a.tokens },
        IdeasMode::Wait,
        &a.review_refs,
    );
    let recall = outcome(&fit, a.timed_out());
    let meta = report(&recall).with_answer(&fit, &a);
    (recall, meta)
}

pub(super) async fn brief(
    port: &ZamMemory,
    parent: RunId,
    run: RunId,
    task: &str,
    budget: u32,
) -> Recall {
    if budget == 0 {
        return Recall::Capped;
    }
    let Some(w) = Worker::new(port, parent, run) else {
        return Recall::Unavailable;
    };
    {
        let mut st = port.state();
        if !st.hooks_known || st.disabled("subagent_start") {
            st.refused_workers.insert(w.id);
            return Recall::Empty;
        }
    }
    let Some(ask) = Ask::brief(&port.parts().masker.current(), task) else {
        return Recall::Empty;
    };
    port.state().refused_workers.insert(w.id.clone());
    if !port.available().await || !w.open(parent).await {
        port.report(
            run,
            RecallReport::new("brief", Recall::Unavailable.state(), 0),
            None,
        )
        .await;
        return Recall::Unavailable;
    }
    let (result, report) = read_brief(port, &w.id, ask, budget.min(800), false).await;
    port.report(run, report, None).await;
    result
}

#[test]
fn repeat_only_current_rules_and_traps() {
    let body = "### Правила\nRule\n\n### Ловушки\nTrap\n### Задачи\nOther\n### Правила проекта\nLocal\n\nDo not repeat";
    assert_eq!(
        rules_only(body),
        "### Правила\nRule\n### Ловушки\nTrap\n### Правила проекта\nLocal"
    );
    assert_eq!(rules_only("### Прошлая работа\nsecret"), "");
    assert_eq!(
        rules_only("### Ловушки и сбои\nZeroAIMemory: T\nПеред завершением: инструкция"),
        "### Ловушки и сбои\nZeroAIMemory: T"
    );
}

pub(super) async fn end(port: &ZamMemory, parent: RunId, run: RunId) {
    let Some(w) = Worker::new(port, parent, run) else {
        return;
    };
    if port.state().refused_workers.contains(&w.id) {
        return;
    }
    let failed = match w.matches().await {
        Ok(false) => return,
        Err(e) => e.kind != ErrorKind::NotFound,
        Ok(true) => port
            .parts()
            .client
            .send_json(
                Method::PATCH,
                &w.path(),
                &json!({"ended":true}),
                &w.ctx(true),
                None,
                None,
                SESSION_LIMIT,
            )
            .await
            .is_err(),
    };
    if !failed {
        return;
    }
    if let Some(store) = &port.parts().store
        && let Ok(Some((_, snapshot))) = store.latest_snapshot(parent).await
        && let Some(scope) = snapshot
            .pointer("/memory/recall_scope")
            .and_then(|v| v.as_str())
        && matches!(
            crate::outbox::queue_worker_end(store, parent, run, scope).await,
            Ok(true)
        )
    {
        tracing::warn!(%run, "закрытие сессии исполнителя сохранено в очереди памяти");
    } else {
        tracing::warn!(%run, "не удалось завершить сессию проверяющего");
    }
}
