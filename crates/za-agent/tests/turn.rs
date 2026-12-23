//! Ход модели (задача 10): эффект `model` (D7), события журнала (D8), сигналы цикла
//! (D9, D26), отображение ошибок в состояние run (D11, D13), разбор ответа (D27).

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use support::*;

use serde_json::{Value, json};
use za_agent::{
    CallVerdict, Degenerate, LoopExit, RequestRefs, Signal, StreamWatch, TurnError,
    exit_for_effect_error, exit_for_model_error, model_turn, model_turn_with, report_parse_errors,
    review, signal_channel,
};
use za_core::{EffectError, EffectSource, EventBus, Journal, RunCtx};
use za_llm::normalize::CallSource;
use za_llm::{
    BackendKind, ChatRequest, Effort, EndpointId, ErrorClass, FinishReason, Message, ModelCall,
    ModelError, Part, QueueStatus, ReasoningMode, RequestMeta, Role, Sampling, ScriptedModel,
    StreamEvent, ToolCall, ToolChoice, ToolSchema, Usage, WaitState, default_caps,
};
use za_protocol::{BlobHash, EffectClass, EffectKey, EventKind, Priority, RunId, RunRole, Seq};
use za_store::{NewRun, ProjectStore, UsageTotals};

// ---- Общие помощники ----

/// Свой каталог теста: `CARGO_TARGET_TMPDIR/turn/<name>-<pid>-<n>`.
fn dir(name: &str) -> PathBuf {
    unique_dir("turn", name)
}

/// Хранилище, журнал с шиной и созданный в нём run.
async fn setup(name: &str) -> (ProjectStore, Journal, RunId) {
    let s = ProjectStore::open(&dir(name)).unwrap();
    let run = RunId::new();
    s.create_run(NewRun {
        id: run,
        project_id: "p".into(),
        parent_id: None,
        role: RunRole::Top,
        model_profile: None,
    })
    .await
    .unwrap();
    let j = Journal::new(s.clone(), EventBus::new(EventBus::DEFAULT_CAPACITY));
    (s, j, run)
}

fn model() -> ScriptedModel {
    ScriptedModel::new(default_caps(BackendKind::LlamaCpp))
}

fn call(run: RunId) -> ModelCall {
    ModelCall {
        endpoint: EndpointId("local".into()),
        meta: RequestMeta {
            run_id: run,
            priority: Priority::Top,
            session: None,
            max_wait: None,
        },
        request: ChatRequest {
            images: Default::default(),
            system: "s".into(),
            tools: vec![],
            messages: vec![text_msg(Role::User, "привет")],
            tool_choice: ToolChoice::Auto,
            max_output_tokens: None,
            sampling: Sampling::default(),
            reasoning: ReasoningMode::Default,
            cache_key: None,
        },
    }
}

fn refs() -> RequestRefs {
    RequestRefs {
        frozen: BlobHash("frozen".into()),
        messages: vec![BlobHash("m1".into())],
        prefix: "prefix-hash".into(),
        // Версия замороженного префикса, а не текущая PROMPT_VERSION (PRM-010).
        prompt_version: "r0.test".into(),
    }
}

fn text_msg(role: Role, t: &str) -> Message {
    Message {
        role,
        parts: vec![Part::Text(t.into())],
    }
}

fn finished(t: &str, finish: FinishReason, usage: Usage) -> Result<StreamEvent, ModelError> {
    Ok(StreamEvent::Finished {
        message: text_msg(Role::Assistant, t),
        finish,
        usage,
    })
}

fn delta(t: &str) -> Result<StreamEvent, ModelError> {
    Ok(StreamEvent::TextDelta(t.into()))
}

fn queued(position: u32) -> Result<StreamEvent, ModelError> {
    Ok(StreamEvent::Queued(QueueStatus {
        position,
        waited_ms: 0,
        state: WaitState::Queued,
    }))
}

/// События run без протокола эффектов (`effect.*`), по порядку.
async fn loop_events(s: &ProjectStore, run: RunId) -> Vec<(EventKind, Value)> {
    s.read_run(run, Seq(0), 10_000)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| !matches!(e.kind, EventKind::EffectIntent | EventKind::EffectReceipt))
        .map(|e| (e.kind, e.payload))
        .collect()
}

/// Сообщение отказа в квитанции эффекта.
async fn receipt_error(s: &ProjectStore, run: RunId, key: &EffectKey) -> String {
    let row = s.effect(run, key).await.unwrap().unwrap();
    let env = row.result.expect("квитанция");
    assert_eq!(env["outcome"], "error", "{env}");
    env["message"].as_str().unwrap().to_owned()
}

// ---- Отображение ошибок (D11) ----

#[test]
fn error_mapping_table() {
    use ErrorClass::*;
    for c in [
        Transport,
        Timeout,
        RateLimited,
        Overloaded,
        Server,
        StreamCut,
        CircuitOpen,
        Unreachable,
        Auth,
        NotFound,
        BadRequest,
        Malformed,
        ContentFilter,
        Inactive,
    ] {
        assert_eq!(
            exit_for_model_error(&ModelError::new(c, "x"), None),
            LoopExit::Paused("provider"),
            "{c:?}"
        );
    }
    assert_eq!(
        exit_for_model_error(&ModelError::new(PrivacyBlocked, "x"), None),
        LoopExit::Paused("privacy")
    );
    let q = |m: &str| ModelError::new(Queue, m);
    assert_eq!(
        exit_for_model_error(&q("wait_timeout"), None),
        LoopExit::Paused("queue")
    );
    let wr = WaitState::WaitingResource {
        kind: "vram".into(),
    };
    assert_eq!(
        exit_for_model_error(&q("wait_timeout"), Some(&wr)),
        LoopExit::Paused("resource")
    );
    assert_eq!(
        exit_for_model_error(&q("budget_exhausted"), None),
        LoopExit::Paused("budget")
    );
    assert_eq!(
        exit_for_model_error(&q("monitor_stopped"), None),
        LoopExit::Paused("resource")
    );
    assert_eq!(
        exit_for_model_error(&q("runtime_stopped"), None),
        LoopExit::Paused("internal")
    );
    assert_eq!(
        exit_for_model_error(&ModelError::new(Internal, "panic"), None),
        LoopExit::Paused("internal")
    );
    assert_eq!(
        exit_for_model_error(&ModelError::new(ContextOverflow, "x"), None),
        LoopExit::Paused("context")
    );
    // Прочие классы D11: RepeatedAfterParseError и Cancelled не по команде цикла.
    for c in [RepeatedAfterParseError, Cancelled] {
        assert_eq!(
            exit_for_model_error(&ModelError::new(c, "x"), None),
            LoopExit::Paused("internal"),
            "{c:?}"
        );
    }
}

#[test]
fn effect_errors_map_like_r0() {
    let mm = EffectError::ReplayMismatch {
        key: "r:1:1".into(),
        field: "args",
    };
    assert_eq!(
        exit_for_effect_error(&mm),
        Some(LoopExit::Paused("replay_mismatch"))
    );
    assert_eq!(
        exit_for_effect_error(&EffectError::Unknown {
            interrupt_id: "unk-r:1:0".into()
        }),
        Some(LoopExit::Suspended {
            reason: "needs_decision",
            interrupt: "unk-r:1:0".into()
        })
    );
    assert_eq!(
        exit_for_effect_error(&EffectError::Failed("x".into())),
        None
    );
    assert_eq!(exit_for_effect_error(&EffectError::Poisoned), None);
}

// ---- Сигналы (D9, D26) ----

#[tokio::test]
async fn signals_keep_last_flag_and_priority() {
    let (tx, mut rx) = signal_channel();
    tx.input();
    tx.input();
    tx.pause();
    tx.pause(); // повтор не теряется и не дублируется
    assert_eq!(within("сигнал pause", rx.recv()).await, Signal::Pause);
    assert_eq!(within("сигнал input", rx.recv()).await, Signal::Input);
    tx.cancel();
    assert_eq!(rx.drain(), Some(Signal::Cancel));
    assert_eq!(rx.drain(), None);
    tx.input();
    assert_eq!(rx.drain(), None); // Input на границе выбрасывается
    assert!(
        tokio::time::timeout(Duration::from_millis(20), rx.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn signals_wait_forever_when_senders_dropped() {
    let (tx, mut rx) = signal_channel();
    let flags = rx.flags();
    drop(tx);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), rx.recv())
            .await
            .is_err()
    );
    assert_eq!(*flags.borrow(), za_agent::ControlFlags::default());
}

// ---- Эффект model и события (D7, D8) ----

#[tokio::test]
async fn turn_journals_request_deltas_usage() {
    let (s, j, run) = setup("journal").await;
    let m = model();
    m.push(vec![
        queued(2),
        queued(1),
        Ok(StreamEvent::Started {
            endpoint: EndpointId("local".into()),
            slot: None,
            attempt: 1,
        }),
        delta("при"),
        delta("вет"),
        delta(" мир"),
        finished(
            "привет мир",
            FinishReason::Stop,
            Usage {
                input: 50,
                output: 3,
                ..Usage::default()
            },
        ),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let key = EffectKey::derive(run, 1, 0);
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.message, text_msg(Role::Assistant, "привет мир"));
    assert_eq!(out.finish, FinishReason::Stop);
    assert!(out.service.is_empty());

    let ev = loop_events(&s, run).await;
    let kinds: Vec<&str> = ev.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "run.created",
            "model.request",
            "agent.heartbeat",
            "agent.heartbeat",
            "model.delta",
            "model.usage"
        ]
    );
    let req = &ev[1].1;
    assert_eq!(req["turn"], 1);
    assert_eq!(req["endpoint"], "local");
    assert_eq!(req["effect_key"], key.0.as_str());
    assert_eq!(
        req["request"],
        za_agent::request_hash(&call(run).request).unwrap()
    );
    assert_eq!(req["prefix"], "prefix-hash");
    assert_eq!(req["frozen"], "frozen");
    assert_eq!(req["messages"], json!(["m1"]));
    assert_eq!(req["prompt_version"], "r0.test");
    assert_ne!(za_agent::PROMPT_VERSION, "r0.test");
    assert_eq!(ev[2].1["state"], "queued");
    assert_eq!(ev[2].1["position"], 2);
    assert_eq!(ev[2].1["turn"], 1);
    // Позиция 1 пришла быстрее секунды после 2 — без события; смена состояния — сразу.
    assert_eq!(ev[3].1["state"], "generating");
    assert_eq!(
        ev[4].1,
        json!({"turn": 1, "effect_key": key.0, "attempt": 1, "text": "привет мир"})
    );
    let usage = &ev[5].1;
    assert_eq!(usage["usage"]["input"], 50);
    assert_eq!(usage["effect_key"], key.0.as_str());
    assert_eq!(usage["endpoint"], "local");
    assert_eq!(usage["finish"], "stop");
    assert_eq!(usage["turn"], 1);

    assert_eq!(
        s.usage_totals(run).await.unwrap(),
        UsageTotals {
            calls: 1,
            metered: 1,
            input: 50,
            output: 3,
            ..UsageTotals::default()
        }
    );
    // Квитанция — успех с итогом хода.
    let row = s.effect(run, &key).await.unwrap().unwrap();
    assert_eq!(row.name, "model");
    assert_eq!(row.class, EffectClass::Idempotent);
    assert_eq!(row.args["prefix"], "prefix-hash");
    assert_eq!(row.result.unwrap()["outcome"], "ok");
}

#[tokio::test]
async fn restart_drops_partial_and_journals_restart() {
    let (s, j, run) = setup("restart").await;
    let m = model();
    m.push(vec![
        delta("обры"),
        Ok(StreamEvent::ServiceMessage(text_msg(
            Role::System,
            "старое",
        ))),
        Ok(StreamEvent::Restart {
            attempt: 2,
            reason: "StreamCut: x".into(),
        }),
        delta("целый"),
        finished("целый", FinishReason::Stop, Usage::default()),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let k = EffectKey::derive(run, 1, 0).0;
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.message, text_msg(Role::Assistant, "целый"));
    // Служебное сообщение прежней попытки сброшено вместе с ней.
    assert!(out.service.is_empty());
    let deltas: Vec<Value> = loop_events(&s, run)
        .await
        .into_iter()
        .filter(|(k, _)| *k == EventKind::ModelDelta)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        deltas,
        [
            json!({"turn": 1, "effect_key": k, "attempt": 1, "text": "обры"}),
            json!({"turn": 1, "effect_key": k, "attempt": 1, "restart": "StreamCut: x"}),
            json!({"turn": 1, "effect_key": k, "attempt": 2, "text": "целый"}),
        ]
    );
}

#[tokio::test]
async fn service_message_returned_with_turn() {
    let (s, j, run) = setup("service").await;
    let m = model();
    m.push(vec![
        Ok(StreamEvent::ServiceMessage(text_msg(Role::System, "x"))),
        finished("a", FinishReason::Stop, Usage::default()),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.service, vec![text_msg(Role::System, "x")]);
    assert_eq!(out.message, text_msg(Role::Assistant, "a"));
}

#[tokio::test]
async fn stream_error_after_deltas_is_model_error_without_commit() {
    let (s, j, run) = setup("stream-error").await;
    let m = model();
    m.push(vec![
        delta("часть"),
        Err(ModelError::new(ErrorClass::Server, "500")),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let key = EffectKey::derive(run, 1, 0);
    let (_tx, mut sig) = signal_channel();
    let err = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, TurnError::Model { error, last_wait: None } if error.class == ErrorClass::Server),
        "{err:?}"
    );
    assert!(!ctx.is_poisoned());
    let deltas: Vec<Value> = loop_events(&s, run)
        .await
        .into_iter()
        .filter(|(k, _)| *k == EventKind::ModelDelta)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        deltas,
        [json!({"turn": 1, "effect_key": key.0, "attempt": 1, "text": "часть"})]
    );
    assert!(
        receipt_error(&s, run, &key)
            .await
            .starts_with("model_error:")
    );
    // Нет `model.usage`: ход не завершён.
    assert_eq!(s.usage_totals(run).await.unwrap().calls, 0);

    // Реплей: тот же отказ из журнала, модель не вызывается.
    let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
    let again = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap_err();
    assert!(
        matches!(&again, TurnError::Model { error, .. } if error.class == ErrorClass::Server && error.message == "500"),
        "{again:?}"
    );
    assert_eq!(m.calls().len(), 1);
}

#[tokio::test]
async fn queue_error_keeps_last_wait() {
    let (s, j, run) = setup("queue-wait").await;
    let m = model();
    m.push(vec![
        Ok(StreamEvent::Queued(QueueStatus {
            position: 1,
            waited_ms: 10,
            state: WaitState::WaitingResource {
                kind: "vram".into(),
            },
        })),
        Err(ModelError::new(ErrorClass::Queue, "wait_timeout")),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let (_tx, mut sig) = signal_channel();
    let err = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap_err();
    let TurnError::Model { error, last_wait } = &err else {
        panic!("{err:?}")
    };
    assert_eq!(
        exit_for_model_error(error, last_wait.as_ref()),
        LoopExit::Paused("resource")
    );
    let hb: Vec<Value> = loop_events(&s, run)
        .await
        .into_iter()
        .filter(|(k, _)| *k == EventKind::AgentHeartbeat)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        hb,
        [
            json!({"turn": 1, "state": "waiting_resource", "position": 1, "waited_ms": 10, "kind": "vram"})
        ]
    );
    // Реплей восстанавливает и последний WaitState.
    let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
    let again = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap_err();
    assert!(
        matches!(&again, TurnError::Model { last_wait: Some(WaitState::WaitingResource { kind }), .. } if kind == "vram"),
        "{again:?}"
    );
}

#[tokio::test]
async fn refusal_is_reported_not_committed() {
    let (s, j, run) = setup("refusal").await;
    let m = model();
    m.push(vec![
        delta("частич"),
        finished("частич", FinishReason::Refusal, Usage::default()),
    ]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.finish, FinishReason::Refusal);
    assert_eq!(out.message, text_msg(Role::Assistant, "частич"));
}

/// NFR-03: обрыв стрима не позже 200 мс (× `ZA_TEST_TIME_SCALE`, как в `control.rs`).
fn nfr03() -> Duration {
    Duration::from_millis(200) * scale()
}

/// Обрыв хода сигналом (D7, NFR-03): drop стрима не позже 200 мс после сигнала,
/// квитанция `interrupted:*`; реплей отдаёт тот же обрыв из журнала без стрима.
async fn abort_with(name: &str, signal: Signal) {
    let (s, j, run) = setup(name).await;
    let m = Arc::new(model());
    m.push_open(vec![delta("a")]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let key = EffectKey::derive(run, 1, 0);
    let (tx, mut sig) = signal_channel();
    // Одна задача и шлёт сигнал, и замечает drop. Сигнал уходит только после того, как
    // стрим открыт и дельта `a` принята ходом (она видна в журнале после сброса по
    // сроку). Сценарий `push_open` держит стрим открытым до сигнала, поэтому момент
    // drop не может проскочить мимо опроса.
    let watched = m.clone();
    let store = s.clone();
    let observer = tokio::spawn(async move {
        loop {
            let delta_seen = loop_events(&store, run)
                .await
                .iter()
                .any(|(k, _)| *k == EventKind::ModelDelta);
            if watched.open_streams() > 0 && delta_seen {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        let at = tokio::time::Instant::now();
        match signal {
            Signal::Pause => tx.pause(),
            Signal::Cancel => tx.cancel(),
            Signal::Input => tx.input(),
        }
        // Момент drop стрима, а не возврата `model_turn`: записи журнала после обрыва
        // (квитанция) в предел NFR-03 не входят.
        while watched.open_streams() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        (tx, at, tokio::time::Instant::now())
    });
    let err = within(
        "обрыв хода сигналом",
        model_turn(&mut ctx, &j, m.as_ref(), call(run), &refs(), 1, &mut sig),
    )
    .await
    .unwrap_err();
    let (_tx, at, dropped) = within("сигнал и drop стрима", observer).await.unwrap();
    assert!(
        matches!(err, TurnError::Aborted { signal: s, source: EffectSource::Live } if s == signal),
        "{err:?}"
    );
    let lag = dropped.saturating_duration_since(at);
    assert!(lag <= nfr03(), "{lag:?}");
    assert_eq!(m.open_streams(), 0);
    let tag = match signal {
        Signal::Pause => "pause",
        Signal::Cancel => "cancel",
        Signal::Input => "input",
    };
    assert_eq!(
        receipt_error(&s, run, &key).await,
        format!("interrupted:{tag}")
    );
    // Дельта до обрыва записана в журнал ровно один раз.
    let deltas: Vec<Value> = loop_events(&s, run)
        .await
        .into_iter()
        .filter(|(k, _)| *k == EventKind::ModelDelta)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        deltas,
        [json!({"turn": 1, "effect_key": key.0, "attempt": 1, "text": "a"})]
    );

    // Реплей: квитанция обрыва из журнала, стрим не открывается.
    let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
    let (_tx2, mut sig2) = signal_channel();
    let again = within(
        "реплей обрыва",
        model_turn(&mut ctx, &j, m.as_ref(), call(run), &refs(), 1, &mut sig2),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(again, TurnError::Aborted { signal: s, source: EffectSource::Journal } if s == signal),
        "{again:?}"
    );
    assert_eq!(m.calls().len(), 1);
}

#[tokio::test]
async fn abort_drops_stream_fast() {
    abort_with("abort", Signal::Pause).await;
}

#[tokio::test]
async fn cancel_aborts_turn() {
    abort_with("abort-cancel", Signal::Cancel).await;
}

#[tokio::test]
async fn input_aborts_turn() {
    abort_with("abort-input", Signal::Input).await;
}

/// R1-B2 Ruling 1.9: квитанции `interrupted:repetition|thinking` разбираются в
/// `TurnError::Degenerate` до `Signal::parse` — вживую и при реплее (иначе
/// `TurnError::Effect` и `fail_reason::EFFECT`); `interrupted:pause` — как в R1-B1.
#[tokio::test]
async fn decode_failure_degenerate() {
    let line = "Проверяю файл config.toml ещё раз
";
    let cases = [
        (
            "degenerate-repetition",
            ReasoningMode::Default,
            (0..60).map(|_| delta(line)).collect(),
            Degenerate::Repetition,
            "interrupted:repetition",
        ),
        (
            "degenerate-thinking",
            ReasoningMode::Effort(Effort::Low),
            vec![Ok(StreamEvent::ReasoningDelta("r".repeat(2048 * 6 + 4)))],
            Degenerate::Thinking,
            "interrupted:thinking",
        ),
    ];
    for (name, reasoning, events, want, receipt) in cases {
        let (s, j, run) = setup(name).await;
        let m = model();
        m.push_open(events);
        let mut ctx = RunCtx::new(s.clone(), run);
        ctx.next_step();
        let key = EffectKey::derive(run, 1, 0);
        let (_tx, mut sig) = signal_channel();
        let mut watch = StreamWatch::new(&reasoning);
        let err = within(
            "обрыв по детектору",
            model_turn_with(
                &mut ctx,
                &j,
                &m,
                call(run),
                &refs(),
                1,
                &mut sig,
                Some(&mut watch),
                0,
            ),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, TurnError::Degenerate(d) if d == want),
            "{err:?}"
        );
        assert_eq!(m.open_streams(), 0, "стрим брошен");
        assert_eq!(receipt_error(&s, run, &key).await, receipt);

        // Реплей: тот же обрыв из квитанции, стрим не открывается, наблюдателя нет.
        let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
        let (_tx2, mut sig2) = signal_channel();
        let again = within(
            "реплей обрыва по детектору",
            model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig2),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(again, TurnError::Degenerate(d) if d == want),
            "{again:?}"
        );
        assert_eq!(m.calls().len(), 1);
    }
    // `interrupted:pause` — обрыв сигналом, как в R1-B1 (abort_with).
    abort_with("degenerate-pause", Signal::Pause).await;
}

#[tokio::test]
async fn alternating_channels_keep_wire_order_before_deadline() {
    let (store, j, run) = setup("switch-channel").await;
    let m = model();
    m.push(vec![
        Ok(StreamEvent::ReasoningDelta("r1".into())),
        delta("a"),
        Ok(StreamEvent::ReasoningDelta("r2".into())),
        delta("b"),
        finished("ab", FinishReason::Stop, Usage::default()),
    ]);
    let mut ctx = RunCtx::new(store.clone(), run);
    ctx.next_step();
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.message, text_msg(Role::Assistant, "ab"));
    let events = loop_events(&store, run).await;
    let chunks: Vec<_> = events
        .iter()
        .filter(|(k, _)| *k == EventKind::ModelDelta)
        .map(|(_, p)| (p["reasoning"].as_str(), p["text"].as_str()))
        .collect();
    assert_eq!(
        chunks,
        [
            (Some("r1"), None),
            (None, Some("a")),
            (Some("r2"), None),
            (None, Some("b"))
        ]
    );
}

#[tokio::test]
async fn reasoning_and_usage_timings_journaled() {
    let (s, j, run) = setup("reasoning").await;
    let m = model();
    // Первое событие сразу, следующие через 60 мс: длительность больше TTFT.
    m.push_paced(
        vec![
            Ok(StreamEvent::ReasoningDelta("думаю".into())),
            delta("ответ"),
            finished(
                "ответ",
                FinishReason::Stop,
                Usage {
                    output: 12,
                    ..Usage::default()
                },
            ),
        ],
        Duration::from_millis(60),
    );
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let k = EffectKey::derive(run, 1, 0).0;
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    let ev = loop_events(&s, run).await;
    let deltas: Vec<&Value> = ev
        .iter()
        .filter(|(kind, _)| *kind == EventKind::ModelDelta)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        deltas,
        [
            &json!({"turn": 1, "effect_key": k, "attempt": 1, "reasoning": "думаю"}),
            &json!({"turn": 1, "effect_key": k, "attempt": 1, "text": "ответ"}),
        ]
    );
    let usage = &ev
        .iter()
        .find(|(kind, _)| *kind == EventKind::ModelUsage)
        .unwrap()
        .1;
    let ttft = out.ttft_ms.expect("ttft");
    assert!(out.duration_ms >= ttft + 100, "{out:?}");
    assert_eq!(usage["ttft_ms"], ttft);
    assert_eq!(usage["duration_ms"], out.duration_ms);
    let tps = za_agent::output_tps(12, Some(ttft), out.duration_ms).unwrap();
    assert_eq!(usage["output_tps"].as_f64(), Some(tps));
}

/// Намерение без квитанции (сбой посреди хода): `Idempotent` выполняется заново
/// вживую под тем же ключом.
#[tokio::test]
async fn intent_without_receipt_is_retried_live() {
    let (s, j, run) = setup("retry").await;
    let m = model();
    m.push(vec![finished("a", FinishReason::Stop, Usage::default())]);
    let key = EffectKey::derive(run, 1, 0);
    let c = call(run);
    s.record_intent(
        run,
        &key,
        EffectClass::Idempotent,
        "model",
        json!({
            "endpoint": "local",
            "request": za_agent::request_hash(&c.request).unwrap(),
            "prefix": "prefix-hash",
        }),
    )
    .await
    .unwrap();
    let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
    let (_tx, mut sig) = signal_channel();
    let out = model_turn(&mut ctx, &j, &m, c, &refs(), 1, &mut sig)
        .await
        .unwrap();
    assert_eq!(out.message, text_msg(Role::Assistant, "a"));
    assert_eq!(m.calls().len(), 1);
    assert_eq!(
        s.effect(run, &key).await.unwrap().unwrap().result.unwrap()["outcome"],
        "ok"
    );
}

/// Будущее хода — `Send`: драйвер может его спавнить.
#[allow(dead_code)]
fn model_turn_future_is_send(
    ctx: &mut RunCtx,
    j: &Journal,
    m: &ScriptedModel,
    c: ModelCall,
    r: &RequestRefs,
    sig: &mut za_agent::Signals,
) {
    fn assert_send<T: Send>(_: &T) {}
    let f = model_turn(ctx, j, m, c, r, 1, sig);
    assert_send(&f);
}

#[tokio::test]
async fn changed_request_is_replay_mismatch() {
    let (s, j, run) = setup("mismatch").await;
    let m = model();
    m.push(vec![finished("a", FinishReason::Stop, Usage::default())]);
    let mut ctx = RunCtx::new(s.clone(), run);
    ctx.next_step();
    let (_tx, mut sig) = signal_channel();
    model_turn(&mut ctx, &j, &m, call(run), &refs(), 1, &mut sig)
        .await
        .unwrap();
    let mut other = call(run);
    other.request.system = "другой".into();
    let mut ctx = RunCtx::resume_at(s.clone(), run, 1, 0);
    let err = model_turn(&mut ctx, &j, &m, other, &refs(), 1, &mut sig)
        .await
        .unwrap_err();
    let TurnError::Effect(e) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(
        exit_for_effect_error(e),
        Some(LoopExit::Paused("replay_mismatch"))
    );
    assert!(ctx.is_poisoned());
}

// ---- Разбор ответа (D27) ----

fn schema(name: &str, props: Value, required: &[&str]) -> ToolSchema {
    ToolSchema {
        name: name.into(),
        description: format!("tool {name}"),
        parameters: json!({"type": "object", "properties": props, "required": required}),
    }
}

fn tools() -> Vec<ToolSchema> {
    vec![
        schema("read_file", json!({"path": {"type": "string"}}), &["path"]),
        schema(
            "write_file",
            json!({"path": {"type": "string"}, "content": {"type": "string"}}),
            &["path", "content"],
        ),
    ]
}

fn classes() -> BTreeMap<String, EffectClass> {
    BTreeMap::from([
        ("read_file".to_owned(), EffectClass::ReadOnly),
        ("write_file".to_owned(), EffectClass::NonIdempotent),
        ("write".to_owned(), EffectClass::NonIdempotent),
    ])
}

fn output(parts: Vec<Part>, finish: FinishReason) -> za_agent::TurnOutput {
    za_agent::TurnOutput {
        service: vec![],
        message: Message {
            role: Role::Assistant,
            parts,
        },
        finish,
        usage: Usage::default(),
        ttft_ms: None,
        duration_ms: 0,
    }
}

fn native(id: &str, name: &str, args: Value, raw: Option<&str>) -> Part {
    Part::ToolCall(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: args,
        raw_arguments: raw.map(Into::into),
    })
}

fn call_ids(m: &Message) -> Vec<String> {
    m.parts
        .iter()
        .filter_map(|p| match p {
            Part::ToolCall(c) => Some(c.id.clone()),
            _ => None,
        })
        .collect()
}

fn texts(m: &Message) -> Vec<String> {
    m.parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

fn reject_text(v: &CallVerdict) -> &str {
    match v {
        CallVerdict::Reject(s) => s,
        CallVerdict::Run | CallVerdict::Reuse(_) => panic!("ожидался отказ"),
    }
}

fn operator_schema() -> ToolSchema {
    schema(
        "operator_task",
        json!({
            "action":{"type":"string","enum":["inventory","command"]},
            "node":{"type":"string","enum":["lab"]},
            "command":{"type":"string"}
        }),
        &["node", "action"],
    )
}

#[test]
fn operator_split_is_lossless_and_visible_in_assistant_history() {
    let cmd = "  printf '%s\\n' \"пример > 'a'\"\ncat <<EOF\nvalue\nEOF\n";
    let args = json!({"node":"lab","action":format!("command\">{cmd}")});
    let raw = args.to_string();
    let joined = native("join", "operator_task", args, Some(&raw));
    let out = output(vec![joined.clone()], FinishReason::ToolCalls);
    let r = review(&out, &[operator_schema()], &classes(), 3);
    assert_eq!((r.repairs, r.rejected, r.calls.len()), (1, 0, 1));
    let call = &r.calls[0];
    assert_eq!(call.verdict, CallVerdict::Run);
    assert_eq!(call.source, CallSource::Native);
    assert_eq!(call.call.id, "join");
    assert_eq!(
        call.call.arguments,
        json!({"node":"lab","action":"command","command":cmd})
    );
    assert_eq!(call.call.raw_arguments, None);
    assert_eq!(r.assistant.parts, vec![Part::ToolCall(call.call.clone())]);
    assert_eq!(out.message.parts, vec![joined]);
}

#[test]
fn operator_split_requires_a_complete_unambiguous_scoped_native_call() {
    let joined = json!({"node":"lab","action":"command\">uname -s"});
    let check = |args, finish, tool| {
        let out = output(vec![native("a", "operator_task", args, None)], finish);
        let r = review(&out, &[tool], &classes(), 2);
        assert_eq!(r.repairs, 0);
        reject_text(&r.calls[0].verdict).to_owned()
    };
    for bad in [
        json!({"action":"command\">uname -s","node":"lab","command":"other"}),
        json!({"action":"command\">uname -s","node":"lab","batch":1}),
        json!({"action":"command\">uname -s</parameter>","node":"lab"}),
        json!({"action":"command\">  ","node":"lab"}),
        json!({"action":"command\">uname -s","node":"*"}),
        json!({"action":"command\">uname -s","node":"lab,second"}),
    ] {
        let mut project = operator_schema();
        project.parameters["properties"]["node"] = json!({"type":"string"});
        let hint = check(bad, FinishReason::ToolCalls, project);
        assert!(hint.contains("separate JSON fields") && !hint.contains("uname"));
    }
    check(joined.clone(), FinishReason::Length, operator_schema());
    let mut restricted = operator_schema();
    restricted.parameters["properties"]["action"]["enum"] = json!(["inventory"]);
    check(joined.clone(), FinishReason::ToolCalls, restricted);
    let wrong = json!({"node":"another","action":"command\">uname -s"});
    check(wrong, FinishReason::ToolCalls, operator_schema());
    let markup =
        format!(r#"<tool_call>{{"name":"operator_task","arguments":{joined}}}</tool_call>"#);
    let out = output(vec![Part::Text(markup)], FinishReason::ToolCalls);
    let r = review(&out, &[operator_schema()], &classes(), 2);
    assert!(r.calls.is_empty());
    assert_eq!(r.rejected, 1);
}

#[test]
fn operator_split_does_not_duplicate_a_native_operation_in_the_batch() {
    let joined = native(
        "a",
        "operator_task",
        json!({"node":"lab","action":"command\">pwd"}),
        None,
    );
    let normal = native(
        "b",
        "operator_task",
        json!({"node":"lab","action":"command","command":"pwd"}),
        None,
    );
    let out = output(vec![joined, normal], FinishReason::ToolCalls);
    let r = review(&out, &[operator_schema()], &classes(), 3);
    assert_eq!((r.repairs, r.rejected, r.calls.len()), (0, 1, 2));
    reject_text(&r.calls[0].verdict);
    assert_eq!(r.calls[1].verdict, CallVerdict::Run);
}

#[test]
fn review_blocks_extracted_mutation_and_records_ids() {
    let text = "Читаю.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}\n</tool_call>\n\
                <tool_call>\n{\"name\": \"write_file\", \"arguments\": {\"path\": \"b\", \"content\": \"c\"}}\n</tool_call>";
    let out = output(vec![Part::Text(text.into())], FinishReason::Stop);
    let r = review(&out, &tools(), &classes(), 3);
    assert_eq!(r.calls.len(), 2);
    assert_eq!(r.calls[0].call.name, "read_file");
    assert_eq!(r.calls[0].call.id, "xc-3-0");
    assert_eq!(r.calls[0].source, CallSource::Content);
    assert_eq!(r.calls[0].verdict, CallVerdict::Run);
    assert_eq!(r.calls[1].call.name, "write_file");
    assert_eq!(r.calls[1].call.id, "xc-3-1");
    assert_eq!(
        r.calls[1].verdict,
        CallVerdict::Reject(
            "blocked: calls that change state must use the tool-calling interface; this call was not executed"
                .into()
        )
    );
    assert_eq!(
        r.nudges,
        vec![
            "The tool call in your text was not executed: calls that change state must use the tool-calling interface. Make the call again as a tool call."
                .to_owned()
        ]
    );
    assert_eq!(call_ids(&r.assistant), ["xc-3-0", "xc-3-1"]);
    assert_eq!(texts(&r.assistant), ["Читаю."]);
    assert_eq!(r.text, "Читаю.");
    assert_eq!(r.parse_errors, 0);
    assert_eq!(r.assistant.role, Role::Assistant);
}

#[test]
fn review_matches_rejected_natives_by_order() {
    let out = output(
        vec![
            native("c1", "read_file", json!({"path": "a"}), None),
            native("c2", "read_file", Value::Null, Some("{bad")),
            native("", "zzz", json!({}), None),
        ],
        FinishReason::ToolCalls,
    );
    let tools = vec![schema(
        "read_file",
        json!({"path": {"type": "string"}}),
        &["path"],
    )];
    let r = review(&out, &tools, &classes(), 3);
    assert_eq!(r.calls.len(), 3);
    assert_eq!(r.calls[0].call.id, "c1");
    assert_eq!(r.calls[0].verdict, CallVerdict::Run);
    assert_eq!(r.calls[1].call.id, "c2");
    assert!(
        reject_text(&r.calls[1].verdict).starts_with("could not parse tool call arguments: {bad"),
        "{:?}",
        r.calls[1].verdict
    );
    assert_eq!(r.calls[2].call.id, "nc-3-2");
    assert_eq!(
        r.calls[2].verdict,
        CallVerdict::Reject("unknown tool \"zzz\"; nearest: none".into())
    );
    assert_eq!(call_ids(&r.assistant), ["c1", "c2", "nc-3-2"]);
    assert_eq!(r.parse_errors, 1);
    // Отказ нативного вызова уходит результатом-ошибкой, а не nudge.
    assert!(r.nudges.is_empty());
}

#[test]
fn review_invalid_native_args_listed() {
    let out = output(
        vec![native("c1", "write_file", json!({"path": "a"}), None)],
        FinishReason::ToolCalls,
    );
    let r = review(&out, &tools(), &classes(), 1);
    let t = reject_text(&r.calls[0].verdict);
    assert!(
        t.starts_with("invalid arguments for \"write_file\": "),
        "{t}"
    );
    assert!(t.contains("content"), "{t}");
    // Текст уходит модели — английский (D23).
    assert!(t.is_ascii(), "{t}");
}

#[test]
fn review_replacement_ids_are_unique() {
    let out = output(
        vec![
            native("nc-3-1", "read_file", json!({"path": "a"}), None),
            native("", "read_file", json!({"path": "b"}), None),
            native("xc-3-0", "read_file", json!({"path": "c"}), None),
            Part::Text(
                "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"d\"}}\n</tool_call>"
                    .into(),
            ),
        ],
        FinishReason::ToolCalls,
    );
    let r = review(&out, &tools(), &classes(), 3);
    assert_eq!(
        call_ids(&r.assistant),
        ["nc-3-1", "nc-3-2", "xc-3-0", "xc-3-1"]
    );
    assert!(r.calls.iter().all(|c| c.verdict == CallVerdict::Run));
}

#[test]
fn review_length_does_not_count_parse_errors() {
    let out = output(
        vec![native(
            "c1",
            "read_file",
            Value::Null,
            Some("{\"path\": \"a"),
        )],
        FinishReason::Length,
    );
    let r = review(&out, &tools(), &classes(), 1);
    assert_eq!(r.parse_errors, 0);
    assert!(reject_text(&r.calls[0].verdict).starts_with("not executed: response cut"));
}

/// При `Length` извлечённый вызов обрезан пределом вывода, а не испорчен: nudge про
/// валидный JSON неуместен, вместо него один nudge про обрезку (D23, английский).
#[test]
fn review_length_nudges_about_cut_not_json() {
    let cut = "<tool_call>
{\"name\": \"read_file\", \"arguments\": {\"pa
</tool_call>";
    let out = output(
        vec![Part::Text(format!(
            "{cut}
{cut}"
        ))],
        FinishReason::Length,
    );
    let r = review(&out, &tools(), &classes(), 2);
    assert_eq!(r.parse_errors, 0);
    assert!(r.calls.is_empty());
    assert_eq!(r.nudges.len(), 1, "{:?}", r.nudges);
    let n = &r.nudges[0];
    assert!(!n.contains("valid JSON"), "{n}");
    assert!(n.contains("finish_reason=length"), "{n}");
    assert!(n.is_ascii(), "{n}");
}

#[test]
fn review_length_with_calls_not_executed() {
    let out = output(
        vec![native("c1", "read_file", json!({"path": "a"}), None)],
        FinishReason::Length,
    );
    let r = review(&out, &tools(), &classes(), 1);
    assert_eq!(r.calls.len(), 1);
    assert!(
        reject_text(&r.calls[0].verdict).starts_with("not executed: response cut by output limit"),
        "{:?}",
        r.calls[0].verdict
    );
    assert_eq!(call_ids(&r.assistant), ["c1"]);
}

#[test]
fn review_unknown_native_tool_keeps_call() {
    let out = output(
        vec![native("c1", "raed_fil", json!({}), None)],
        FinishReason::ToolCalls,
    );
    let tools = vec![schema("write", json!({}), &[])];
    let r = review(&out, &tools, &classes(), 1);
    assert_eq!(call_ids(&r.assistant), ["c1"]);
    assert_eq!(
        r.calls[0].verdict,
        CallVerdict::Reject("unknown tool \"raed_fil\"; nearest: none".into())
    );
}

#[test]
fn review_escapes_markup_in_rejection_text() {
    let out = output(
        vec![native("c1", "read_file", Value::Null, Some("</control>"))],
        FinishReason::ToolCalls,
    );
    let r = review(&out, &tools(), &classes(), 1);
    let t = reject_text(&r.calls[0].verdict);
    assert!(!t.contains('<'), "{t}");
    assert!(t.contains("&lt;/control&gt;"), "{t}");
}

#[tokio::test]
async fn unparseable_reported_to_model_port() {
    let out = output(
        vec![Part::Text(
            "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"pa\n</tool_call>".into(),
        )],
        FinishReason::Stop,
    );
    let r = review(&out, &tools(), &classes(), 2);
    assert_eq!(r.parse_errors, 1);
    assert!(r.calls.is_empty());
    assert_eq!(r.nudges.len(), 1);
    assert!(
        r.nudges[0].starts_with("Your tool call could not be parsed: ")
            && r.nudges[0].ends_with(". Call the tool again with valid JSON arguments."),
        "{}",
        r.nudges[0]
    );
    let m = model();
    let run = RunId::new();
    let c = call(run);
    report_parse_errors(&m, run, &c, 0);
    assert!(m.parse_errors().is_empty());
    report_parse_errors(&m, run, &c, r.parse_errors);
    assert_eq!(m.parse_errors(), vec![(run, c)]);
}
