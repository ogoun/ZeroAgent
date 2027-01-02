//! `Gateway` (задача 15): единственный путь к модели — зонды, очередь, слоты, повторы,
//! предохранитель, защита от повтора после ошибки разбора, стоимость, выбор модели.
//! Поддельный axum-сервер, реальное время с короткими параметрами `GatewayOptions` (D41),
//! облачных ключей нет. Все длительности теста умножаются на `ZA_TEST_TIME_SCALE`
//! (по умолчанию 1, в CI 4): запас для медленного раннера без изменения соотношений.

mod support;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use support::{FakeServer, Reply, fixture};
use tokio::sync::watch;
use tokio::time::Instant;
use za_llm::config::{ConfigError, ModelsConfig};
use za_llm::http::{Secret, SecretSource, Timeouts};
use za_llm::profile::{EndpointState, ProfileStore};
use za_llm::resilience::{BreakerOptions, RetryPolicy};
use za_llm::{
    ChatRequest, CostSource, DEFAULT_REPROBE_MAX, DEFAULT_REPROBE_MIN, EndpointId, ErrorClass,
    Gateway, GatewayOptions, Message, ModelCall, ModelError, ModelPort, ModelStream, Part,
    RequestMeta, Role, SelectError, Selection, StreamEvent, WaitState,
};
use za_protocol::{Priority, RunId, RunRole};
use za_res::{Admission, CpuSample, GpuStatus, MemSample, ResourceSnapshot, ResourcesConfig};

type Ev = Result<StreamEvent, ModelError>;

const CHAT: &str = "POST /v1/chat/completions";
const PROPS: &str = "GET /props";
const MODEL_A: &str = "Qwen3.8-27B-Q4_K_M.gguf";
const MODEL_B: &str = "gemma-4-12b-it-IQ3_XXS.gguf";

/// Ключи теста по `key_ref`.
#[derive(Default)]
struct MapSecrets(HashMap<String, String>);

impl SecretSource for MapSecrets {
    fn get(&self, key_ref: &str) -> Option<Secret> {
        self.0.get(key_ref).cloned().map(Secret::new)
    }
}

fn secrets(pairs: &[(&str, &str)]) -> Arc<dyn SecretSource> {
    Arc::new(MapSecrets(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    ))
}

/// Миллисекунды с множителем `ZA_TEST_TIME_SCALE` ([`support::time_scale`]).
fn ms(n: u64) -> Duration {
    support::scaled(Duration::from_millis(n))
}

/// Секунды с множителем `ZA_TEST_TIME_SCALE`.
fn secs(n: u64) -> Duration {
    support::scaled(Duration::from_secs(n))
}

/// D41: повторы 1–5 мс, таймауты 10 с, зонд до 30 с, пауза предохранителя 500 мс.
/// Таймауты и предел зонда здесь не проверяются (для этого — `wire`-тесты и
/// `start_returns_without_waiting_for_probes` со своими значениями), поэтому они
/// щедрые: под нагрузкой медленный ответ поддельного сервера не превращается в
/// `Timeout`, повтор или `Unreachable`. Пауза предохранителя должна с запасом
/// перекрывать промежуток между отказом и следующей заявкой теста.
fn opts() -> GatewayOptions {
    let t = Timeouts {
        connect: secs(10),
        first_byte: secs(10),
        idle: secs(10),
    };
    GatewayOptions {
        retry: RetryPolicy {
            base: ms(1),
            cap: ms(5),
            ..RetryPolicy::default()
        },
        timeouts_local: t,
        timeouts_cloud: t,
        breaker: BreakerOptions {
            cooldown: ms(500),
            ..BreakerOptions::default()
        },
        probe_deadline: patience(),
        reprobe_min: DEFAULT_REPROBE_MIN,
        reprobe_max: DEFAULT_REPROBE_MAX,
    }
}

/// Без повторов.
fn opts_no_retry() -> GatewayOptions {
    let mut o = opts();
    o.retry.max_retries = 0;
    o
}

/// Долгий idle: зависший стрим держит место, пока тест его не отпустит.
fn opts_long_idle() -> GatewayOptions {
    let mut o = opts();
    o.timeouts_local.idle = secs(30);
    o
}

/// Каталоги прогонов старше этого удаляются первым `store()` следующего прогона.
/// Прогон бинарника длится минуты, поэтому каталог идущего соседнего прогона не
/// трогается.
const STALE_RUN: Duration = Duration::from_secs(30 * 60);

/// Каталог хранилищ этого прогона: `gateway/<pid>`. Одновременные прогоны одного
/// тестового бинарника (два `cargo test` в одном `target`) не стирают друг другу
/// каталоги; каталоги прошлых прогонов (старше [`STALE_RUN`]) удаляются один раз за
/// прогон.
fn run_dir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("gateway");
        let pid = std::process::id().to_string();
        if let Ok(entries) = std::fs::read_dir(&root) {
            for e in entries.flatten() {
                let stale = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > STALE_RUN);
                if stale && e.file_name() != pid.as_str() {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let dir = root.join(pid);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    })
}

/// Хранилище профилей теста в каталоге прогона.
fn store(name: &str) -> ProfileStore {
    let d = run_dir().join(name);
    let _ = std::fs::remove_dir_all(&d);
    ProfileStore::open(&d).unwrap()
}

fn models(v: Value) -> ModelsConfig {
    serde_json::from_value(v).unwrap()
}

fn fixture_json(path: &str) -> Value {
    serde_json::from_slice(&fixture(path)).unwrap()
}

fn props(path: &str) -> Reply {
    Reply::Json(200, fixture_json(path))
}

/// Фикстура SSE, разрезанная по событиям (`\n\n`).
fn sse_events(bytes: &[u8]) -> Vec<Vec<u8>> {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    text.split_inclusive("\n\n")
        .map(|s| s.as_bytes().to_vec())
        .collect()
}

fn llama_text() -> Reply {
    Reply::sse(sse_events(&fixture("chat/llama_text.sse")))
}

/// SSE: первый чанк (роль и первый текст) сразу, остальные — через 10 с каждый. Сервер
/// считает отключением drop тела до последнего чанка.
fn hang_after_first() -> Reply {
    let ev = sse_events(&fixture("chat/llama_text.sse"));
    let mut chunks = vec![[ev[0].clone(), ev[1].clone()].concat()];
    chunks.extend(ev[2..].iter().cloned());
    Reply::Sse {
        chunks,
        delay: secs(10),
        cut_after: None,
        then_hang: false,
    }
}

/// Сервер llama.cpp: `/props` и `/v1/chat/completions`.
async fn llama_server(props_replies: Vec<Reply>, chat: Vec<Reply>) -> FakeServer {
    FakeServer::start(vec![(PROPS, props_replies), (CHAT, chat)]).await
}

fn llama_cfg(base: &str, extra: Value) -> ModelsConfig {
    let mut ep = json!({"id": "local", "backend": "llama_cpp", "base_url": base});
    if let (Some(o), Some(e)) = (ep.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    models(json!({"default": "local", "endpoints": [ep]}))
}

/// `Gateway::start` и ожидание первых зондов (start их не ждёт).
async fn started(
    cfg: ModelsConfig,
    secrets: Arc<dyn SecretSource>,
    admission: Option<Admission>,
    store: ProfileStore,
    o: GatewayOptions,
) -> Result<Gateway, ConfigError> {
    let g = Gateway::start(cfg, secrets, admission, store, o).await?;
    assert!(g.wait_probed(patience()).await, "зонды не завершены");
    Ok(g)
}

async fn start(cfg: ModelsConfig, name: &str, o: GatewayOptions) -> Gateway {
    started(cfg, secrets(&[]), None, store(name), o)
        .await
        .unwrap()
}

fn id(s: &str) -> EndpointId {
    EndpointId(s.to_owned())
}

fn request(text: &str) -> ChatRequest {
    ChatRequest {
        system: "Ты агент.".into(),
        messages: vec![Message {
            role: Role::User,
            parts: vec![Part::Text(text.into())],
        }],
        ..ChatRequest::default()
    }
}

fn call_on(ep: &str, run: RunId, text: &str) -> ModelCall {
    ModelCall {
        endpoint: id(ep),
        meta: RequestMeta {
            run_id: run,
            priority: Priority::Interactive,
            session: None,
            max_wait: None,
        },
        request: request(text),
    }
}

/// Все события стрима до закрытия канала (не дольше [`patience`]).
async fn drain(mut s: ModelStream) -> Vec<Ev> {
    let mut out = Vec::new();
    tokio::time::timeout(patience(), async {
        while let Some(ev) = s.next().await {
            out.push(ev);
        }
    })
    .await
    .expect("стрим не закрылся");
    out
}

/// Предел ожидания события, которое должно произойти (зонд, запись профиля, закрытие
/// соединения, освобождение места). Успех возвращается сразу, поэтому предел щедрый:
/// он ловит только зависание, а не медленную машину. Окна «событие НЕ произошло» и
/// соотношения длительностей задаются отдельно, через [`ms`].
fn patience() -> Duration {
    secs(30)
}

/// Ждёт условия до [`patience`], проверяя каждые 10 мс.
async fn eventually(mut cond: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + patience();
    while Instant::now() < until {
        if cond() {
            return true;
        }
        tokio::time::sleep(ms(10)).await;
    }
    cond()
}

fn view_of(g: &Gateway, ep: &str) -> za_llm::EndpointView {
    g.endpoints()
        .into_iter()
        .find(|v| v.id == id(ep))
        .expect("эндпоинт в списке")
}

/// Снимок «всего вдоволь» для допуска.
fn fresh_snapshot() -> ResourceSnapshot {
    let now = jiff::Timestamp::now();
    ResourceSnapshot {
        sampled_at: now,
        sampled_mono: Some(Instant::now()),
        cpu: CpuSample {
            usage_percent: 5.0,
            cores: 16,
            busy_ms: 0,
        },
        ram: MemSample {
            total: 64 << 30,
            available: 32 << 30,
        },
        gpu_sampled_at: Some(now),
        gpu_sampled_mono: Some(Instant::now()),
        gpu: GpuStatus::Unavailable {
            reason: "тест".into(),
        },
        volumes_sampled_at: None,
        volumes_sampled_mono: None,
        volumes: vec![],
        categories_sampled_at: None,
        categories_sampled_mono: None,
        categories: vec![],
    }
}

fn vram_snapshot(free: u64) -> ResourceSnapshot {
    let mut snap = fresh_snapshot();
    snap.gpu = GpuStatus::Available(vec![za_res::GpuSample {
        index: 0,
        name: "test".into(),
        uuid: "test".into(),
        util_percent: None,
        temp_c: None,
        mem_total_mib: 24576,
        mem_free_mib: Some(free),
        mem_used_mib: Some(24576 - free),
    }]);
    snap
}

fn vram_admission(free: u64) -> (watch::Sender<ResourceSnapshot>, Admission) {
    let (tx, rx) = watch::channel(vram_snapshot(free));
    (
        tx,
        Admission::new(
            rx,
            ResourcesConfig::default(),
            std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
        ),
    )
}

#[tokio::test]
async fn vram_pressure_leaves_stream_intact_and_holds_new_http_calls() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![
            Reply::Gated(Arc::clone(&gate), Box::new(llama_text())),
            llama_text(),
            llama_text(),
        ],
    )
    .await;
    let (tx, admission) = vram_admission(4096);
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        Some(admission),
        store("vram-pressure"),
        opts_long_first_byte(),
    )
    .await
    .unwrap();
    let call = |p| {
        let mut c = call_on("local", RunId::new(), "проверка");
        c.meta.priority = p;
        g.stream(c)
    };
    let first = call(Priority::Top).await.unwrap();
    assert!(eventually(|| srv.requests(CHAT).len() == 1).await);
    tx.send(vram_snapshot(0)).unwrap();
    let worker = call(Priority::Worker).await.unwrap();
    let user = call(Priority::Interactive).await.unwrap();
    let blocked = |n| {
        let view = g.view();
        let group = &view.queue.groups[0];
        group.waiting.len() == n
            && group
                .waiting
                .iter()
                .all(|w| matches!(&w.state, WaitState::WaitingResource{kind} if kind=="vram"))
    };
    assert!(eventually(|| blocked(2)).await);
    assert_eq!(g.view().queue.groups[0].active, 1);
    assert_eq!(srv.requests(CHAT).len(), 1);
    gate.notify_one();
    let events = drain(first).await;
    assert!(
        matches!(events.last(), Some(Ok(StreamEvent::Finished { .. }))),
        "{events:?}"
    );
    assert!(eventually(|| g.view().queue.groups[0].active == 0 && blocked(2)).await);
    assert_eq!(srv.requests(CHAT).len(), 1);
    tx.send(vram_snapshot(176)).unwrap();
    let events = drain(user).await;
    assert!(
        matches!(events.last(), Some(Ok(StreamEvent::Finished { .. }))),
        "{events:?}"
    );
    assert!(blocked(1));
    assert_eq!(srv.requests(CHAT).len(), 2);
    tx.send(vram_snapshot(2048)).unwrap();
    let events = drain(worker).await;
    assert!(
        matches!(events.last(), Some(Ok(StreamEvent::Finished { .. }))),
        "{events:?}"
    );
    assert_eq!(srv.requests(CHAT).len(), 3);
    assert!(eventually(|| g.view().queue.groups[0].active == 0 && blocked(0)).await);
}

#[tokio::test]
async fn overflow_generation_uses_the_group_and_skips_when_exhausted() {
    for free in [0, 4096] {
        let gate = Arc::new(tokio::sync::Notify::new());
        let srv=FakeServer::start(vec![
            ("GET /v1/models",vec![Reply::Json(200,json!({"data":[{"id":"local-model"}]}))]),
            (CHAT,vec![Reply::Gated(Arc::clone(&gate), Box::new(Reply::Json(400,
                json!({"error":{"message":"This model's maximum context length is 16384 tokens. However, you requested 500001 tokens.","type":"invalid_request_error"}}))))]),
        ]).await;
        let cfg = models(json!({"default":"local","endpoints":[{
            "id":"local","backend":"openai_compatible","base_url":srv.url("/v1")
        }]}));
        let (_tx, admission) = vram_admission(free);
        let g = Gateway::start(
            cfg,
            secrets(&[]),
            Some(admission),
            store(&format!("overflow-{free}")),
            opts(),
        )
        .await
        .unwrap();
        if free > 0 {
            assert!(eventually(|| srv.requests(CHAT).len() == 1).await);
            assert_eq!(g.view().queue.groups[0].active, 1);
            let body = srv.requests(CHAT)[0].json();
            assert_eq!(body["max_tokens"], 1);
            assert_eq!(body["model"], "local-model");
            assert_eq!(
                body["messages"][0]["content"].as_str().unwrap().len(),
                za_llm::profile::OVERFLOW_PROBE_CHARS
            );
            gate.notify_one();
        }
        assert!(g.wait_probed(patience()).await);
        let EndpointState::Ready(profile) = g.initial_probe(&id("local")).await else {
            panic!("не готов")
        };
        assert_eq!(srv.requests("GET /v1/models").len(), 1);
        let v = view_of(&g, "local");
        assert_eq!(v.state, "ready");
        if free == 0 {
            assert!(srv.requests(CHAT).is_empty());
            assert_eq!(
                v.context_tokens,
                Some(za_llm::profile::CONSERVATIVE_CONTEXT)
            );
        } else {
            assert_eq!(v.context_tokens, Some(16384));
            assert_eq!(
                profile.caps().context_source,
                za_llm::caps::ContextSource::OverflowProbe
            );
        }
        let group = &g.view().queue.groups[0];
        assert_eq!(group.active, 0);
        assert!(group.waiting.is_empty());
    }
}

#[tokio::test]
async fn vision_follows_the_live_probe_and_rejects_images_before_http() {
    fn response(flag: serde_json::Value) -> Reply {
        let mut value = fixture_json("probe/llama_props.json");
        value["modalities"] = json!({"vision":flag});
        Reply::Json(200, value)
    }
    let srv = llama_server(
        vec![
            response(json!(true)),
            response(json!(false)),
            response(json!("false")),
            response(json!(true)),
        ],
        vec![llama_text(), llama_text()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "vision_reprobe",
        opts(),
    )
    .await;
    let local = id("local");
    assert_eq!(g.vision(&local), Some(true));
    let image = za_llm::vision::Image::from_url("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    let picture = || {
        let mut call = call_on("local", RunId::new(), "Describe");
        call.request.images.insert(0, vec![image.clone()]);
        call
    };
    let pending = picture();
    g.probe(&local).await;
    assert_eq!(g.vision(&local), Some(false));
    let err = g
        .stream(pending)
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::BadRequest);
    assert!(err.message.contains("--mmproj"));
    assert!(srv.requests(CHAT).is_empty());
    g.stream(call_on("local", RunId::new(), "Text only"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    g.probe(&local).await;
    assert_eq!(g.vision(&local), None);
    g.probe(&local).await;
    assert_eq!(g.vision(&local), Some(true));
    g.stream(picture()).await.unwrap().collect().await.unwrap();
    assert_eq!(srv.requests(CHAT).len(), 2);
    assert_eq!(srv.requests(PROPS).len(), 4);
}

#[tokio::test]
async fn stream_goes_through_queue() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let (_snap_tx, snap_rx) = watch::channel(fresh_snapshot());
    let admission = Admission::new(
        snap_rx,
        ResourcesConfig::default(),
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
    );
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        Some(admission),
        store("through_queue"),
        opts(),
    )
    .await
    .unwrap();
    let s = g
        .stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap();
    let evs = drain(s).await;
    assert!(evs.iter().all(Result::is_ok), "ошибки в стриме: {evs:?}");
    let evs: Vec<StreamEvent> = evs.into_iter().map(Result::unwrap).collect();
    let queued = evs
        .iter()
        .take_while(|e| matches!(e, StreamEvent::Queued(_)))
        .count();
    assert!(queued >= 1, "первым событием должен быть Queued: {evs:?}");
    match &evs[queued] {
        StreamEvent::Started {
            endpoint,
            slot,
            attempt,
        } => {
            assert_eq!(endpoint, &id("local"));
            assert!(slot.is_some());
            assert_eq!(*attempt, 1);
        }
        other => panic!("после Queued ожидался Started: {other:?}"),
    }
    assert!(matches!(evs[queued + 1], StreamEvent::TextDelta(_)));
    assert!(matches!(evs.last(), Some(StreamEvent::Finished { .. })));
    // Место освобождено.
    assert!(
        eventually(|| g.view().queue.groups[0].active == 0).await,
        "место очереди не освобождено"
    );
}

#[tokio::test]
async fn inactive_cloud_is_rejected_without_network() {
    let cloud = FakeServer::start(vec![]).await;
    let local = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let cfg = models(json!({
        "default": "local",
        "endpoints": [
            {"id": "local", "backend": "llama_cpp", "base_url": local.base_url},
            {"id": "cloud", "backend": "openrouter", "base_url": cloud.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"}
        ]
    }));
    let g = start(cfg, "inactive_cloud", opts()).await;
    let err = g
        .stream(call_on("cloud", RunId::new(), "Привет"))
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Inactive);
    assert_eq!(cloud.total_requests(), 0);
    assert_eq!(view_of(&g, "cloud").state, "inactive");
}

#[tokio::test]
async fn no_automatic_fallback() {
    let local = llama_server(
        vec![props("probe/llama_props.json")],
        vec![Reply::Json(500, json!({"error": "сбой"}))],
    )
    .await;
    let cloud = FakeServer::start(vec![
        ("GET /models", vec![props("probe/openrouter_models.json")]),
        (
            "POST /chat/completions",
            vec![Reply::sse(sse_events(&fixture("chat/openrouter_cost.sse")))],
        ),
    ])
    .await;
    let cfg = models(json!({
        "default": "local",
        "endpoints": [
            {"id": "local", "backend": "llama_cpp", "base_url": local.base_url},
            {"id": "cloud", "backend": "openrouter", "base_url": cloud.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"}
        ]
    }));
    let g = started(
        cfg,
        secrets(&[("openrouter", "sk-or-test-key")]),
        None,
        store("no_fallback"),
        opts(),
    )
    .await
    .unwrap();
    // Облако готово (зонд прошёл), но запрос к нему не уходит ни при каком исходе.
    assert_eq!(view_of(&g, "cloud").state, "ready");
    let cloud_before = cloud.total_requests();
    let err = g
        .stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Server);
    assert_eq!(local.requests(CHAT).len(), 6);
    assert_eq!(cloud.total_requests() - cloud_before, 0);
    assert_eq!(cloud.requests("POST /chat/completions").len(), 0);
}

#[tokio::test]
async fn stream_cut_midtool_then_success() {
    let ev = sse_events(&fixture("chat/llama_tool_calls.sse"));
    let cut = Reply::Sse {
        chunks: ev.clone(),
        delay: Duration::ZERO,
        cut_after: Some(2),
        then_hang: false,
    };
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![cut, Reply::sse(ev)],
    )
    .await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "cut_midtool", opts()).await;
    let evs = drain(
        g.stream(call_on("local", RunId::new(), "Прочитай"))
            .await
            .unwrap(),
    )
    .await;
    assert!(evs.iter().all(Result::is_ok), "{evs:?}");
    let evs: Vec<StreamEvent> = evs.into_iter().map(Result::unwrap).collect();
    let restart = evs
        .iter()
        .position(|e| matches!(e, StreamEvent::Restart { attempt: 2, .. }))
        .expect("нет Restart { attempt: 2 }");
    // Частичный вызов ушёл до Restart.
    assert!(
        evs[..restart]
            .iter()
            .any(|e| matches!(e, StreamEvent::ToolCallStart { .. }))
    );
    let Some(StreamEvent::Finished { message, .. }) = evs.last() else {
        panic!("нет Finished: {evs:?}");
    };
    let calls: Vec<_> = message
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::ToolCall(c) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "read_file");
    assert_eq!(calls[0].arguments, json!({"path": "a.txt"}));
    assert_eq!(srv.requests(CHAT).len(), 2);
}

/// Облако OpenRouter на поддельном сервере.
async fn openrouter_server(chat: Vec<Reply>) -> FakeServer {
    FakeServer::start(vec![
        ("GET /models", vec![props("probe/openrouter_models.json")]),
        ("POST /chat/completions", chat),
    ])
    .await
}

fn openrouter_cfg(base: &str) -> ModelsConfig {
    models(json!({
        "endpoints": [
            {"id": "cloud", "backend": "openrouter", "base_url": base,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"}
        ]
    }))
}

async fn start_cloud(base: &str, name: &str, o: GatewayOptions) -> Gateway {
    started(
        openrouter_cfg(base),
        secrets(&[("openrouter", "sk-or-test-key")]),
        None,
        store(name),
        o,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn cloud_preserves_decorators_contacts_and_repository_names() {
    let srv = openrouter_server(vec![Reply::Json(429, json!({"error":{"message":"slow"}}))]).await;
    let g = start_cloud(&srv.base_url, "contacts", opts_no_retry()).await;
    let prompt = "import torch\n@torch.no_grad()\n@pytest.fixture\n\t@pytest.fixture\nКонтакты person@example.invalid телефон +7 (000) 000-00-00";
    let err = g
        .stream(call_on("cloud", RunId::new(), prompt))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::RateLimited);
    let sent = srv.requests("POST /chat/completions");
    assert_eq!(sent.len(), 1);
    let text = String::from_utf8(sent[0].body.clone()).unwrap();
    assert!(text.contains("@torch.no_grad()"));
    assert_eq!(text.matches("@pytest.fixture").count(), 2);
    assert!(text.contains("person@example.invalid") && text.contains("000-00-00"));
}

#[tokio::test]
async fn cloud_rechecks_read_history_and_withholds_only_unsafe_outputs() {
    let srv = openrouter_server(vec![Reply::Json(429, json!({"error":{"message":"slow"}}))]).await;
    let g = start_cloud(&srv.base_url, "read-history", opts_no_retry()).await;
    let code = "  29\t    password = secrets.token_urlsafe(32)\n  61\t    api_key = os.environ.get(\"SERVICE_KEY\", \"\").strip()\n  62\t    return headers";
    let value = ["example", "value"].join("-");
    let mut call = call_on("cloud", RunId::new(), "Check the source");
    call.request.messages.push(Message {
        role: Role::Assistant,
        parts: vec![Part::ToolCall(za_llm::ToolCall {
            id: "read1".into(),
            name: "read".into(),
            arguments: json!({"path":"example.py"}),
            raw_arguments: None,
        })],
    });
    let mut second = call.request.messages.last().unwrap().parts[0].clone();
    let Part::ToolCall(read) = &mut second else {
        panic!()
    };
    read.id = "read2".into();
    read.arguments = json!({"path":"config.txt"});
    call.request.messages.last_mut().unwrap().parts.push(second);
    let receipt = |id: &str, source: &str| Part::ToolResult {
        call_id: id.into(),
        content: format!("[untrusted content: tool]\n{source}"),
        is_error: false,
    };
    call.request.messages.push(Message {
        role: Role::Tool,
        parts: vec![
            receipt("read1", code),
            receipt("read2", &format!("api_key = '{value}'")),
        ],
    });
    let mut risky = call.clone();
    risky.request.messages.push(Message {
        role: Role::User,
        parts: vec![Part::Text(format!("api_key = '{value}'"))],
    });
    let err = g.stream(risky).await.unwrap().collect().await.unwrap_err();
    assert_eq!(err.class, ErrorClass::PrivacyBlocked);
    assert!(srv.requests("POST /chat/completions").is_empty());
    let err = g.stream(call).await.unwrap().collect().await.unwrap_err();
    assert_eq!(err.class, ErrorClass::RateLimited);
    let sent = srv.requests("POST /chat/completions");
    assert_eq!(sent.len(), 1);
    let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
    assert!(body["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "tool" && m["content"].as_str().is_some_and(|s| s.contains(code))
    }));
    assert!(body.to_string().contains("withheld locally"));
    assert!(!body.to_string().contains(&value));
}

#[tokio::test]
async fn privacy_stops_before_cloud_request_without_affecting_the_next_call() {
    let srv = openrouter_server(vec![Reply::Json(429, json!({"error":{"message":"slow"}}))]).await;
    let g = start_cloud(&srv.base_url, "privacy", opts_no_retry()).await;
    for text in [
        "password=sample_value",
        "password=person@example.invalid",
        "access_token=sample_value",
    ] {
        let err = g
            .stream(call_on("cloud", RunId::new(), text))
            .await
            .unwrap()
            .collect()
            .await
            .unwrap_err();
        assert_eq!(err.class, ErrorClass::PrivacyBlocked);
        assert!(!err.message.contains(text));
        assert!(srv.requests("POST /chat/completions").is_empty());
    }
    let err = g
        .stream(call_on("cloud", RunId::new(), "Сколько минут в часе?"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::RateLimited);
    assert_eq!(srv.requests("POST /chat/completions").len(), 1);
}

#[tokio::test]
async fn rate_limit_sets_group_cooldown() {
    let srv = openrouter_server(vec![Reply::JsonWithHeaders(
        429,
        vec![("retry-after".into(), "3".into())],
        json!({"error": {"message": "rate limited"}}),
    )])
    .await;
    let g = start_cloud(&srv.base_url, "rate_limit", opts_no_retry()).await;
    let err = g
        .stream(call_on("cloud", RunId::new(), "раз"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::RateLimited);
    let mut s = g
        .stream(call_on("cloud", RunId::new(), "два"))
        .await
        .unwrap();
    match s.next().await {
        Some(Ok(StreamEvent::Queued(st))) => match st.state {
            WaitState::Cooldown { remaining_ms } => assert!(remaining_ms > 2000, "{remaining_ms}"),
            other => panic!("ожидался Cooldown: {other:?}"),
        },
        other => panic!("ожидался Queued: {other:?}"),
    }
    tokio::time::sleep(ms(100)).await;
    assert_eq!(srv.requests("POST /chat/completions").len(), 1);
}

#[tokio::test]
async fn exhausted_limits_set_cooldown_after_success() {
    let body: Vec<u8> = fixture("chat/openrouter_cost.sse");
    let srv = openrouter_server(vec![Reply::Raw(
        200,
        vec![
            ("content-type".into(), "text/event-stream".into()),
            ("x-ratelimit-remaining-requests".into(), "0".into()),
            ("x-ratelimit-reset-requests".into(), "2s".into()),
        ],
        body,
    )])
    .await;
    let g = start_cloud(&srv.base_url, "exhausted_limits", opts()).await;
    g.stream(call_on("cloud", RunId::new(), "раз"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    let mut s = g
        .stream(call_on("cloud", RunId::new(), "два"))
        .await
        .unwrap();
    match s.next().await {
        Some(Ok(StreamEvent::Queued(st))) => match st.state {
            WaitState::Cooldown { remaining_ms } => assert!(remaining_ms > 1000, "{remaining_ms}"),
            other => panic!("ожидался Cooldown: {other:?}"),
        },
        other => panic!("ожидался Queued: {other:?}"),
    }
}

#[tokio::test]
async fn breaker_opens_and_reset_closes() {
    breaker_opens_and_reset_closes_body("breaker").await;
}

/// То же на многопоточном runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn breaker_opens_and_reset_closes_mt() {
    breaker_opens_and_reset_closes_body("breaker_mt").await;
}

async fn breaker_opens_and_reset_closes_body(name: &str) {
    let mut chat = vec![Reply::Json(500, json!({"error": "сбой"})); 5];
    chat.push(llama_text());
    chat.push(Reply::Json(401, json!({"error": "ключ отвергнут"})));
    let srv = llama_server(vec![props("probe/llama_props.json")], chat).await;
    let g = start(llama_cfg(&srv.base_url, json!({})), name, opts_no_retry()).await;
    for i in 0..5 {
        let err = g
            .stream(call_on("local", RunId::new(), &format!("запрос {i}")))
            .await
            .unwrap()
            .collect()
            .await
            .unwrap_err();
        assert_eq!(err.class, ErrorClass::Server);
    }
    let err = g
        .stream(call_on("local", RunId::new(), "шестой"))
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::CircuitOpen);
    assert_eq!(srv.requests(CHAT).len(), 5);
    assert_eq!(view_of(&g, "local").state, "open");

    tokio::time::sleep(ms(520)).await;
    g.stream(call_on("local", RunId::new(), "проба"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(view_of(&g, "local").state, "ready");

    let err = g
        .stream(call_on("local", RunId::new(), "ключ"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Auth);
    assert_eq!(view_of(&g, "local").state, "disabled");
    g.reset(&id("local"));
    assert_eq!(view_of(&g, "local").state, "ready");
}

#[tokio::test]
async fn same_request_after_malformed_is_refused() {
    let bad = Reply::sse(vec![b"data: {not json\n\n".to_vec()]);
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![bad, llama_text()],
    )
    .await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "malformed", opts()).await;
    let run = RunId::new();
    let err = g
        .stream(call_on("local", run, "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Malformed);
    assert_eq!(srv.requests(CHAT).len(), 1);
    let err = g.stream(call_on("local", run, "Привет")).await.unwrap_err();
    assert_eq!(err.class, ErrorClass::RepeatedAfterParseError);
    assert_eq!(srv.requests(CHAT).len(), 1);
    // Изменённый запрос уходит.
    g.stream(call_on("local", run, "Привет, исправлено"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(CHAT).len(), 2);
    // После завершения run отпечатки забыты (ParseGuard::clear).
    g.finish_run(run);
    g.stream(call_on("local", run, "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(CHAT).len(), 3);
}

#[tokio::test]
async fn parse_error_reported_by_loop_blocks_repeat() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "loop_parse_error",
        opts(),
    )
    .await;
    let run = RunId::new();
    let call = call_on("local", run, "Привет");
    g.stream(call.clone())
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(CHAT).len(), 1);
    g.record_parse_error(run, &call);
    let err = g.stream(call).await.unwrap_err();
    assert_eq!(err.class, ErrorClass::RepeatedAfterParseError);
    assert_eq!(srv.requests(CHAT).len(), 1);
}

#[tokio::test]
async fn drop_stream_releases_slot_and_cancels_http() {
    drop_stream_releases_slot_and_cancels_http_body("drop_stream").await;
}

/// То же на многопоточном runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drop_stream_releases_slot_and_cancels_http_mt() {
    drop_stream_releases_slot_and_cancels_http_body("drop_stream_mt").await;
}

async fn drop_stream_releases_slot_and_cancels_http_body(name: &str) {
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![hang_after_first(), llama_text()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        name,
        opts_long_idle(),
    )
    .await;
    assert_eq!(g.view().queue.groups[0].max_parallel, 1);
    let mut s = g
        .stream(call_on("local", RunId::new(), "раз"))
        .await
        .unwrap();
    loop {
        match s.next().await {
            Some(Ok(StreamEvent::TextDelta(_))) => break,
            Some(Ok(_)) => continue,
            other => panic!("ожидался TextDelta: {other:?}"),
        }
    }
    drop(s);
    assert!(
        eventually(|| srv.disconnects(CHAT) == 1).await,
        "соединение не закрыто"
    );
    let evs = drain(
        g.stream(call_on("local", RunId::new(), "два"))
            .await
            .unwrap(),
    )
    .await;
    assert!(
        evs.iter()
            .any(|e| matches!(e, Ok(StreamEvent::Started { slot: Some(_), .. }))),
        "{evs:?}"
    );
    assert!(matches!(evs.last(), Some(Ok(StreamEvent::Finished { .. }))));
}

#[tokio::test]
async fn cancel_run_drops_waiting_requests() {
    cancel_run_drops_waiting_requests_body("cancel_run").await;
}

/// То же на многопоточном runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_run_drops_waiting_requests_mt() {
    cancel_run_drops_waiting_requests_body("cancel_run_mt").await;
}

async fn cancel_run_drops_waiting_requests_body(name: &str) {
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![hang_after_first()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        name,
        opts_long_idle(),
    )
    .await;
    let mut holder = g
        .stream(call_on("local", RunId::new(), "держит"))
        .await
        .unwrap();
    loop {
        match holder.next().await {
            Some(Ok(StreamEvent::Started { .. })) => break,
            Some(Ok(_)) => continue,
            other => panic!("ожидался Started: {other:?}"),
        }
    }
    let run = RunId::new();
    let mut waiting = Vec::new();
    for i in 0..2 {
        let mut s = g
            .stream(call_on("local", run, &format!("ждёт {i}")))
            .await
            .unwrap();
        assert!(matches!(s.next().await, Some(Ok(StreamEvent::Queued(_)))));
        waiting.push(s);
    }
    assert_eq!(g.cancel_run(run), 2);
    for s in waiting {
        let err = s.collect().await.unwrap_err();
        assert_eq!(err.class, ErrorClass::Cancelled);
    }
    let q = g.view().queue;
    assert!(
        q.groups
            .iter()
            .all(|gr| gr.waiting.iter().all(|w| w.run_id != run))
    );
    // `Started` уходит до отправки запроса: на многопоточном runtime он доходит позже.
    assert!(eventually(|| srv.requests(CHAT).len() == 1).await);
    tokio::time::sleep(ms(50)).await;
    assert_eq!(srv.requests(CHAT).len(), 1);
    drop(holder);
}

#[tokio::test]
async fn cancel_run_stops_running_request() {
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![hang_after_first()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "cancel_running",
        opts_long_idle(),
    )
    .await;
    let run = RunId::new();
    let mut s = g.stream(call_on("local", run, "долго")).await.unwrap();
    loop {
        match s.next().await {
            Some(Ok(StreamEvent::TextDelta(_))) => break,
            Some(Ok(_)) => continue,
            other => panic!("ожидался TextDelta: {other:?}"),
        }
    }
    // Забранное место и слот освобождаются при отмене run.
    assert_eq!(g.cancel_run(run), 1);
    let err = s.collect().await.unwrap_err();
    assert_eq!(err.class, ErrorClass::Cancelled);
    assert!(
        eventually(|| srv.disconnects(CHAT) == 1 && g.view().queue.groups[0].active == 0).await
    );
}

#[tokio::test]
async fn reprobe_after_stream_cut_picks_new_bundle() {
    let ev = sse_events(&fixture("chat/llama_text.sse"));
    let cut = Reply::Sse {
        chunks: ev,
        delay: Duration::ZERO,
        cut_after: Some(2),
        then_hang: false,
    };
    let srv = llama_server(
        vec![
            props("probe/llama_props.json"),
            props("probe/llama_props_other_model.json"),
        ],
        vec![cut],
    )
    .await;
    let st = store("reprobe_bundle");
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        None,
        st.clone(),
        opts(),
    )
    .await
    .unwrap();
    assert_eq!(view_of(&g, "local").model.as_deref(), Some(MODEL_A));
    let err = g
        .stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::StreamCut);
    assert!(
        eventually(|| view_of(&g, "local").model.as_deref() == Some(MODEL_B)).await,
        "профиль не обновлён повторным зондом"
    );
    // Хранилище пишется сразу после применения зонда.
    let stored_b = || {
        st.load_endpoint(&id("local"))
            .and_then(|f| st.load(&f.bundle_key))
            .is_some_and(|p| p.bundle.model == MODEL_B)
    };
    assert!(eventually(stored_b).await, "профиль B не сохранён");
    assert_eq!(srv.requests(PROPS).len(), 2);
}

#[tokio::test]
async fn unreachable_endpoint_gets_one_reprobe() {
    let down = || Reply::Json(503, json!({"error": "загрузка модели"}));
    let srv = llama_server(
        vec![down(), props("probe/llama_props.json")],
        vec![llama_text()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "unreachable_ok",
        opts(),
    )
    .await;
    assert_eq!(view_of(&g, "local").state, "unreachable");
    g.stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(PROPS).len(), 2);

    let srv = llama_server(vec![down()], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "unreachable_down",
        opts(),
    )
    .await;
    // Стрим возвращается сразу, отказ — в стриме после повторного зонда (I4):
    // типизированная недоступность, а не `Transport`; предохранителю не считается.
    let err = g
        .stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Unreachable);
    assert_eq!(srv.requests(PROPS).len(), 2);
    assert_eq!(srv.requests(CHAT).len(), 0);
}

#[tokio::test]
async fn selection_order() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let ep = |name: &str| json!({"id": name, "backend": "llama_cpp", "base_url": srv.base_url});
    let cfg = models(json!({
        "default": "d",
        "endpoints": [ep("d"), ep("w"), ep("j"), ep("r")],
        "roles": {"worker": "w"}
    }));
    let g = start(cfg.clone(), "selection", opts()).await;
    let sel = |run: Option<&str>, job: Option<&str>, role: Option<RunRole>| Selection {
        run_choice: run.map(id),
        job_choice: job.map(id),
        role,
    };
    assert_eq!(
        g.select(&sel(Some("r"), Some("j"), Some(RunRole::Worker))),
        Ok(id("r"))
    );
    assert_eq!(
        g.select(&sel(None, Some("j"), Some(RunRole::Worker))),
        Ok(id("j"))
    );
    assert_eq!(
        g.select(&sel(None, None, Some(RunRole::Worker))),
        Ok(id("w"))
    );
    assert_eq!(g.select(&sel(None, None, Some(RunRole::Top))), Ok(id("d")));
    assert_eq!(g.select(&sel(None, None, None)), Ok(id("d")));
    assert_eq!(
        g.select(&sel(Some("nope"), None, None)),
        Err(SelectError::Unknown(id("nope")))
    );

    let mut no_default = cfg.clone();
    no_default.default = None;
    let g = start(no_default, "selection_no_default", opts()).await;
    assert_eq!(
        g.select(&sel(None, None, None)),
        Err(SelectError::NoDefault)
    );

    let cloud = models(json!({
        "default": "c",
        "endpoints": [{"id": "c", "backend": "anthropic", "model": "claude-opus-5-5",
                       "key_ref": "anthropic"}]
    }));
    let r = started(cloud, secrets(&[]), None, store("selection_cloud"), opts()).await;
    assert!(matches!(r, Err(ConfigError::CloudDefault(_))));
}

#[tokio::test]
async fn three_named_profiles_use_selected_models_and_never_probe_with_a_prompt() {
    let list = json!({"data":[{"id":"other"},{"id":"a"},{"id":"b"},{"id":"c"}]});
    let srv = FakeServer::start(vec![
        ("GET /v1/models", vec![Reply::Json(200, list)]),
        (CHAT, vec![llama_text()]),
    ])
    .await;
    let profile = |name, model| {
        json!({"id":name,"backend":name,"model":model,
        "base_url":format!("{}/v1",srv.base_url)})
    };
    let cfg = models(json!({"default":"ollama","endpoints":[
        profile("ollama","a"),profile("strata","b"),profile("maya","c"),{"id":"missing","backend":"maya","model":"d","base_url":format!("{}/v1",srv.base_url)}
    ]}));
    let g = start(cfg, "named_profiles", opts_no_retry()).await;
    assert_eq!(srv.requests("GET /v1/models").len(), 4);
    assert!(srv.requests(CHAT).is_empty());
    assert!(
        g.stream(call_on("missing", RunId::new(), "hi"))
            .await
            .is_err()
    );
    for ep in ["maya", "ollama", "strata"] {
        g.stream(call_on(ep, RunId::new(), "hi"))
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
    }
    let models: Vec<_> = srv
        .requests(CHAT)
        .iter()
        .map(|r| r.json()["model"].clone())
        .collect();
    assert_eq!(models, vec![json!("c"), json!("a"), json!("b")]);
}

#[tokio::test]
async fn zam_routes_both_probes_and_streams_and_masks_two_keys() {
    let key = "ab".repeat(16);
    let api = ["provider", "credential"].join("-");
    let route =
        |method: &str, tail: &str| -> &'static str { format!("{method} /k/{key}/{tail}").leak() };
    let anthropic = route("POST", "claude/v1/messages");
    let codex = route("POST", "codex/v1/responses");
    let kimi = route("POST", "kimi/api.kimi.com/coding/v1/chat/completions");
    let kimi_probe = route("GET", "kimi/api.kimi.com/coding/v1/models");
    let srv = FakeServer::start(vec![
        (
            route("GET", "claude/v1/models/claude-opus-5-5"),
            vec![props("probe/anthropic_model.json")],
        ),
        (
            route("GET", "codex/v1/models/gpt-5.5"),
            vec![Reply::Json(200, json!({"id":"gpt-5.5"}))],
        ),
        (
            kimi_probe,
            vec![Reply::Json(200, json!({"data":[{"id":"kimi"}]}))],
        ),
        (anthropic, vec![Reply::sse(vec![anthropic_sse()])]),
        (
            codex,
            vec![Reply::sse(sse_events(&fixture("responses/text.sse")))],
        ),
        (
            kimi,
            vec![
                llama_text(),
                Reply::Json(400, json!({"error":{"message":format!("bad {api} {key}")}})),
            ],
        ),
    ])
    .await;
    let port = srv
        .base_url
        .rsplit(':')
        .next()
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let z = json!({"port":port,"key_ref":"proxy"});
    let cfg = models(json!({"endpoints":[
        {"id":"claude","backend":"anthropic","model":"claude-opus-5-5","key_ref":"api","zam_proxy":z},
        {"id":"codex","backend":"openai_responses","model":"gpt-5.5","key_ref":"api","zam_proxy":z},
        {"id":"kimi","backend":"openai_compatible","model":"kimi","base_url":"https://api.kimi.com/coding/v1","key_ref":"api","zam_proxy":z}
    ]}));
    let g = started(
        cfg.clone(),
        secrets(&[("api", &api), ("proxy", &key)]),
        None,
        store("zam"),
        opts_no_retry(),
    )
    .await
    .unwrap();
    for ep in ["claude", "codex", "kimi"] {
        g.stream(call_on(ep, RunId::new(), "hi"))
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
    }
    assert_eq!(
        srv.requests(anthropic)[0].header("x-api-key"),
        Some(api.as_str())
    );
    let auth = format!("Bearer {api}");
    for route in [codex, kimi, kimi_probe] {
        assert_eq!(
            srv.requests(route)[0].header("authorization"),
            Some(auth.as_str())
        );
    }
    let error = g
        .stream(call_on("kimi", RunId::new(), "hi"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    let rendered = format!("{error:?}");
    assert!(!rendered.contains(&api) && !rendered.contains(&key));

    let disabled = started(
        cfg,
        secrets(&[("api", &api)]),
        None,
        store("zam_no_key"),
        opts_no_retry(),
    )
    .await
    .unwrap();
    assert!(
        disabled
            .stream(call_on("kimi", RunId::new(), "hi"))
            .await
            .is_err()
    );
    assert_eq!(srv.requests(kimi_probe).len(), 1);
}

#[test]
fn zam_rejects_bad_routes_and_shared_key_refs() {
    for (url, port, key) in [
        ("https://example.org/v1", 1234, "proxy"),
        ("https://api.openai.com/v1", 0, "proxy"),
        ("https://api.openai.com/v1", 1234, "api"),
    ] {
        let cfg = models(
            json!({"endpoints":[{"id":"a","backend":"openai_chat","model":"m","base_url":url,
            "key_ref":"api","zam_proxy":{"key_ref":key,"port":port}}]}),
        );
        assert!(matches!(cfg.validate(), Err(ConfigError::BadZamProxy(_))));
    }
}

/// SSE Anthropic: вход 1000, выход 2000 токенов, без кэша.
fn anthropic_sse() -> Vec<u8> {
    let events = [
        (
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1000,"output_tokens":1}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Да."}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":2000}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    events
        .iter()
        .map(|(e, d)| format!("event: {e}\ndata: {d}\n\n"))
        .collect::<String>()
        .into_bytes()
}

#[tokio::test]
async fn usage_has_cost() {
    let with_cost = openrouter_server(vec![Reply::sse(sse_events(&fixture(
        "chat/openrouter_cost.sse",
    )))])
    .await;
    let no_cost_body = String::from_utf8(fixture("chat/openrouter_cost.sse"))
        .unwrap()
        .replace("\"cost\":0.00042,", "");
    let without_cost =
        openrouter_server(vec![Reply::sse(sse_events(no_cost_body.as_bytes()))]).await;
    let anthropic = FakeServer::start(vec![
        (
            "GET /models/claude-opus-5-5",
            vec![props("probe/anthropic_model.json")],
        ),
        ("POST /messages", vec![Reply::sse(vec![anthropic_sse()])]),
    ])
    .await;
    let cfg = models(json!({
        "endpoints": [
            {"id": "or", "backend": "openrouter", "base_url": with_cost.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"},
            {"id": "or2", "backend": "openrouter", "base_url": without_cost.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"},
            {"id": "an", "backend": "anthropic", "base_url": anthropic.base_url,
             "model": "claude-opus-5-5", "key_ref": "anthropic",
             "price": {"input_per_mtok": 3.0, "output_per_mtok": 15.0}}
        ]
    }));
    let g = started(
        cfg,
        secrets(&[
            ("openrouter", "sk-or-test-key"),
            ("anthropic", "sk-ant-test-key"),
        ]),
        None,
        store("usage_cost"),
        opts(),
    )
    .await
    .unwrap();
    let usage = |ep: &'static str| {
        let g = g.clone();
        async move {
            g.stream(call_on(ep, RunId::new(), "Привет"))
                .await
                .unwrap()
                .collect()
                .await
                .unwrap()
                .usage
        }
    };
    let u = usage("or").await;
    assert_eq!(u.cost_source, CostSource::Provider);
    assert_eq!(u.cost_usd, Some(0.00042));

    let u = usage("an").await;
    assert_eq!((u.input, u.output), (1000, 2000));
    assert_eq!(u.cost_source, CostSource::Computed);
    assert!(
        (u.cost_usd.unwrap() - 0.033).abs() < 1e-12,
        "{:?}",
        u.cost_usd
    );

    // Цены только в профиле (каталог OpenRouter): 20 × 3 + 5 × 15 за миллион.
    let u = usage("or2").await;
    assert_eq!(u.cost_source, CostSource::Computed);
    assert!(
        (u.cost_usd.unwrap() - 0.000135).abs() < 1e-12,
        "{:?}",
        u.cost_usd
    );
    // Расход учтён в группе облака.
    let spent: f64 = g
        .view()
        .queue
        .groups
        .iter()
        .map(|gr| gr.spent_today_usd)
        .sum();
    assert!(
        (spent - (0.00042 + 0.033 + 0.000135)).abs() < 1e-9,
        "{spent}"
    );
}

#[tokio::test]
async fn context_tokens_from_profile() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "context_tokens",
        opts(),
    )
    .await;
    assert_eq!(g.context_tokens(&id("local")), Some(32768));
    assert!(g.capabilities(&id("local")).is_some());
    assert_eq!(g.context_tokens(&id("nope")), None);
    assert!(!g.omit_disabled_tools(&id("local")));
    assert!(!g.omit_disabled_tools(&id("nope")));
    let v = view_of(&g, "local");
    assert_eq!((v.context_tokens, v.slots), (Some(32768), Some(4)));
}

#[tokio::test]
async fn disabled_catalog_requires_explicit_llama_off() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({"reasoning":"off"})),
        "disabled_catalog",
        opts(),
    )
    .await;
    assert!(g.omit_disabled_tools(&id("local")));
}

/// R1-B2 D41: точный счёт токенов у llama.cpp — `POST /tokenize`; у прочих бэкендов —
/// `None` без запроса; 404 — `None` сразу, без ожидания тайм-аута.
#[tokio::test]
async fn count_tokens_via_llama_tokenize() {
    let srv = FakeServer::start(vec![
        (PROPS, vec![props("probe/llama_props.json")]),
        (
            "POST /tokenize",
            vec![Reply::Json(200, json!({"tokens": [1, 2, 3]}))],
        ),
    ])
    .await;
    let cloud = FakeServer::start(vec![]).await;
    let cfg = models(json!({
        "default": "local",
        "endpoints": [
            {"id": "local", "backend": "llama_cpp", "base_url": srv.base_url},
            {"id": "an", "backend": "anthropic", "base_url": cloud.base_url,
             "model": "claude-opus-5-5", "key_ref": "anthropic"}
        ]
    }));
    let g = start(cfg, "count_tokens", opts()).await;
    assert_eq!(g.count_tokens(&id("an"), "abc").await, None);
    assert_eq!(cloud.total_requests(), 0);
    assert_eq!(g.count_tokens(&id("local"), "abc").await, Some(3));
    let reqs = srv.requests("POST /tokenize");
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].json(), json!({"content": "abc"}));
    assert_eq!(g.count_tokens(&id("nope"), "abc").await, None);

    // Сервер без `/tokenize` (404): `None` без ожидания тайм-аута.
    let bare = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&bare.base_url, json!({})),
        "count_tokens_404",
        opts(),
    )
    .await;
    let t0 = std::time::Instant::now();
    assert_eq!(g.count_tokens(&id("local"), "abc").await, None);
    assert!(
        t0.elapsed() < za_llm::TOKENIZE_TIMEOUT,
        "404 ждал тайм-аута: {:?}",
        t0.elapsed()
    );
}

#[tokio::test]
async fn view_serializes() {
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "view", opts()).await;
    let v = serde_json::to_value(g.view()).unwrap();
    for key in ["resources", "queue", "endpoints", "warnings"] {
        assert!(v.get(key).is_some(), "нет ключа {key}: {v}");
    }
    assert!(v["queue"]["groups"].is_array());
    assert_eq!(v["endpoints"][0]["state"], "ready");
    assert_eq!(v["endpoints"][0]["backend"], "llama_cpp");
}

#[tokio::test]
async fn slot_save_unsupported_is_recorded() {
    // Маршрута /slots нет (404, как без `--slot-save-path` у старых сборок): restore
    // новой сессии «не поддержан» → `slot_save = Some(false)` в фактах эндпоинта (D29).
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let st = store("slot_save");
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        None,
        st.clone(),
        opts(),
    )
    .await
    .unwrap();
    let mut c = call_on("local", RunId::new(), "Привет");
    c.meta.session = Some("sess-1".into());
    let before = srv.total_requests();
    g.stream(c.clone()).await.unwrap().collect().await.unwrap();
    // restore (404) и сам запрос.
    assert_eq!(srv.total_requests() - before, 2);
    assert_eq!(srv.requests(CHAT).len(), 1);
    assert!(
        eventually(|| st
            .load_endpoint(&id("local"))
            .is_some_and(|f| f.slot_save == Some(false)))
        .await,
        "slot_save не записан"
    );
    // Второй запрос той же сессии идёт без save/restore и проходит.
    let before = srv.total_requests();
    g.stream(c).await.unwrap().collect().await.unwrap();
    assert_eq!(srv.total_requests() - before, 1);
}

#[tokio::test]
async fn forced_tool_choice_rejection_updates_profile() {
    // D15: 400 с упоминанием tool_choice на `Required` → профиль без
    // `tool_choice_required`; тот же выбор дальше отвергается до отправки.
    let srv = llama_server(
        vec![props("probe/llama_props.json")],
        vec![Reply::Json(
            400,
            json!({"error": {"message": "tool_choice=required is not supported"}}),
        )],
    )
    .await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "tool_choice", opts()).await;
    assert!(g.capabilities(&id("local")).unwrap().tool_choice_required);
    let mut c = call_on("local", RunId::new(), "Прочитай");
    c.request.tools = vec![za_llm::ToolSchema {
        name: "read_file".into(),
        description: "Прочитать файл.".into(),
        parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
    }];
    c.request.tool_choice = za_llm::ToolChoice::Required;
    let err = g
        .stream(c.clone())
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::BadRequest);
    assert_eq!(srv.requests(CHAT).len(), 1);
    assert!(!g.capabilities(&id("local")).unwrap().tool_choice_required);
    c.request.messages[0].parts = vec![Part::Text("Прочитай ещё раз".into())];
    let err = g.stream(c).await.unwrap().collect().await.unwrap_err();
    assert_eq!(err.class, ErrorClass::BadRequest);
    assert_eq!(srv.requests(CHAT).len(), 1, "запрос не должен уйти");
}

/// Слот из события `Started`.
fn started_slot(evs: &[Ev]) -> Option<u32> {
    evs.iter().find_map(|e| match e {
        Ok(StreamEvent::Started { slot, .. }) => *slot,
        _ => None,
    })
}

fn session_call(session: Option<&str>, text: &str) -> ModelCall {
    let mut c = call_on("local", RunId::new(), text);
    c.meta.session = session.map(str::to_owned);
    c
}

/// Ждёт `Started` и возвращает его слот; стрим остаётся открытым.
async fn until_started(s: &mut ModelStream) -> Option<u32> {
    loop {
        match s.next().await {
            Some(Ok(StreamEvent::Started { slot, .. })) => return slot,
            Some(Ok(_)) => continue,
            other => panic!("ожидался Started: {other:?}"),
        }
    }
}

#[tokio::test]
async fn start_returns_without_waiting_for_probes() {
    // I3: облако не отвечает вовсе, локальный сервер отвечает на зонд только по сигналу
    // теста (R1-C1 D72): «зонд не завершён» проверяется событием, а не порогом времени.
    // Сигнал подаётся сразу после проверок — задолго до предела запроса зонда (5 с,
    // `probe::TOTAL_TIMEOUT`) и `probe_deadline`.
    let gate = Arc::new(tokio::sync::Notify::new());
    let cloud = FakeServer::start(vec![("GET /models", vec![Reply::Hang])]).await;
    let local = llama_server(
        vec![Reply::Gated(
            Arc::clone(&gate),
            Box::new(props("probe/llama_props.json")),
        )],
        vec![llama_text()],
    )
    .await;
    let cfg = models(json!({
        "default": "local",
        "endpoints": [
            {"id": "local", "backend": "llama_cpp", "base_url": local.base_url},
            {"id": "cloud", "backend": "openrouter", "base_url": cloud.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter"}
        ]
    }));
    let mut o = opts();
    o.probe_deadline = Duration::from_millis(4500);
    // `start` возвращается, пока зонд локального сервера ждёт сигнала: он не ждал зонды.
    let g = tokio::time::timeout(
        patience(),
        Gateway::start(
            cfg,
            secrets(&[("openrouter", "sk-or-test-key")]),
            None,
            store("start_no_wait"),
            o,
        ),
    )
    .await
    .expect("start ждал зонды")
    .unwrap();
    assert_eq!(view_of(&g, "local").state, "probing");
    assert_eq!(view_of(&g, "cloud").state, "probing");
    // Заявка к зондируемому эндпоинту ждёт итога зонда и проходит.
    let g = Arc::new(g);
    let req = {
        let g = Arc::clone(&g);
        tokio::spawn(async move {
            drain(
                g.stream(call_on("local", RunId::new(), "Привет"))
                    .await
                    .unwrap(),
            )
            .await
        })
    };
    gate.notify_one();
    assert!(eventually(|| view_of(&g, "local").state == "ready").await);
    let evs = tokio::time::timeout(patience(), req)
        .await
        .expect("заявка не завершилась в срок")
        .unwrap();
    assert!(
        matches!(evs.first(), Some(Ok(StreamEvent::Queued(_)))),
        "{evs:?}"
    );
    assert!(evs.iter().all(Result::is_ok), "{evs:?}");
    assert!(matches!(evs.last(), Some(Ok(StreamEvent::Finished { .. }))));
    assert_eq!(local.requests(PROPS).len(), 1);
    // Общий предел зонда облака → Unreachable.
    assert!(eventually(|| view_of(&g, "cloud").state == "unreachable").await);
    assert!(g.wait_probed(ms(100)).await);
}

#[tokio::test]
async fn reprobe_without_changes_keeps_slot_map() {
    // I1: зонд без изменений не трогает карту «сессия → слот» и `slot_save`.
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let st = store("slot_map");
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        None,
        st.clone(),
        opts(),
    )
    .await
    .unwrap();
    let slot_a =
        started_slot(&drain(g.stream(session_call(Some("a"), "раз")).await.unwrap()).await);
    let slot_b =
        started_slot(&drain(g.stream(session_call(Some("b"), "два")).await.unwrap()).await);
    assert!(slot_a.is_some() && slot_b.is_some() && slot_a != slot_b);
    assert!(
        eventually(|| st
            .load_endpoint(&id("local"))
            .is_some_and(|f| f.slot_save == Some(false)))
        .await
    );
    assert!(matches!(
        g.probe(&id("local")).await,
        EndpointState::Ready(_)
    ));
    assert_eq!(srv.requests(PROPS).len(), 2);
    assert_eq!(
        st.load_endpoint(&id("local")).and_then(|f| f.slot_save),
        Some(false),
        "slot_save потерян после зонда"
    );
    // Сессия b возвращается в свой слот; save/restore не пробуются (slot_save = false).
    let before = srv.total_requests();
    let slot_b2 =
        started_slot(&drain(g.stream(session_call(Some("b"), "три")).await.unwrap()).await);
    assert_eq!(slot_b2, slot_b);
    assert_eq!(srv.total_requests() - before, 1);
}

#[tokio::test]
async fn restart_resets_slots_without_double_occupancy() {
    // I1: сервер перезапущен с другими -c/-np → слоты сброшены, но слот идущего
    // запроса не выдаётся второму.
    let mut restarted = fixture_json("probe/llama_props.json");
    restarted["default_generation_settings"]["n_ctx"] = json!(16384);
    restarted["total_slots"] = json!(2);
    let srv = llama_server(
        vec![props("probe/llama_props.json"), Reply::Json(200, restarted)],
        vec![hang_after_first(), llama_text()],
    )
    .await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "slot_restart",
        opts_long_idle(),
    )
    .await;
    let mut holder = g.stream(session_call(Some("a"), "держит")).await.unwrap();
    let held = until_started(&mut holder).await;
    assert!(held.is_some());
    assert!(matches!(
        g.probe(&id("local")).await,
        EndpointState::Ready(_)
    ));
    let v = view_of(&g, "local");
    assert_eq!((v.slots, v.context_tokens), (Some(2), Some(16384)));
    assert_eq!(g.view().queue.groups[0].max_parallel, 2);
    let evs = drain(g.stream(session_call(None, "второй")).await.unwrap()).await;
    let second = started_slot(&evs);
    assert!(second.is_some());
    assert_ne!(second, held, "слот идущего запроса выдан второму");
    assert!(matches!(evs.last(), Some(Ok(StreamEvent::Finished { .. }))));
    drop(holder);
}

#[tokio::test]
async fn concurrent_probes_apply_fresh() {
    // I2: зонды одного эндпоинта идут по одному; второй, запрошенный во время первого,
    // выполняется после него, применяется свежий итог.
    let b = "probe/llama_props_other_model.json";
    let srv = llama_server(
        vec![
            props("probe/llama_props.json"),
            props("probe/llama_props.json"),
            props(b),
        ],
        vec![llama_text()],
    )
    .await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "probe_race", opts()).await;
    let local = id("local");
    let (_first, second) = tokio::join!(g.probe(&local), g.probe(&local));
    match second {
        EndpointState::Ready(p) => assert_eq!(p.profile.bundle.model, MODEL_B),
        other => panic!("ожидался Ready: {other:?}"),
    }
    assert_eq!(view_of(&g, "local").model.as_deref(), Some(MODEL_B));
    assert_eq!(srv.requests(PROPS).len(), 3);
}

#[tokio::test]
async fn waiting_requests_after_unreachable_probe_fail_without_breaker() {
    // I4/I5: пока заявки ждут места, зонд нашёл эндпоинт недоступным. Каждая получает
    // `Unreachable` без своего зонда (зонд после постановки уже ответил) и без запроса
    // модели; предохранитель (порог 5) не открывается — следующий запрос после
    // восстановления проходит.
    let down = || Reply::Json(503, json!({"error": "загрузка модели"}));
    let mut props_replies = vec![props("probe/llama_props.json")];
    props_replies.push(down());
    props_replies.push(props("probe/llama_props.json"));
    let srv = llama_server(props_replies, vec![hang_after_first(), llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        "unreachable_waiting",
        opts_long_idle(),
    )
    .await;
    let mut holder = g
        .stream(call_on("local", RunId::new(), "держит"))
        .await
        .unwrap();
    until_started(&mut holder).await;
    let mut waiting = Vec::new();
    for i in 0..5 {
        let mut s = g
            .stream(call_on("local", RunId::new(), &format!("ждёт {i}")))
            .await
            .unwrap();
        assert!(matches!(s.next().await, Some(Ok(StreamEvent::Queued(_)))));
        waiting.push(s);
    }
    assert!(matches!(
        g.probe(&id("local")).await,
        EndpointState::Unreachable { .. }
    ));
    drop(holder);
    for s in waiting {
        let err = s.collect().await.unwrap_err();
        assert_eq!(err.class, ErrorClass::Unreachable, "{err:?}");
        assert!(err.retry_after.is_some());
    }
    assert_eq!(srv.requests(CHAT).len(), 1);
    assert_eq!(srv.requests(PROPS).len(), 2, "ждущие не зондировали");
    g.stream(call_on("local", RunId::new(), "после"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(CHAT).len(), 2);
    assert_eq!(srv.requests(PROPS).len(), 3);
}

#[tokio::test]
async fn slot_actions_use_endpoint_key() {
    // Финальное ревью I1: сервер с `--api-key` требует ключ на всех маршрутах; restore
    // сессии идёт с тем же `Authorization`, что зонд и запрос, сохранение не отключается.
    let ok = Reply::Json(200, json!({"id_slot": 0, "n_restored": 10}));
    let srv = FakeServer::start_with_bearer(
        vec![
            (PROPS, vec![props("probe/llama_props.json")]),
            (CHAT, vec![llama_text()]),
            ("POST /slots/0", vec![ok]),
        ],
        "k-llama",
    )
    .await;
    let st = store("slot_key");
    let g = started(
        llama_cfg(&srv.base_url, json!({"key_ref": "llama"})),
        secrets(&[("llama", "k-llama")]),
        None,
        st.clone(),
        opts(),
    )
    .await
    .unwrap();
    let mut c = call_on("local", RunId::new(), "Привет");
    c.meta.session = Some("sess-1".into());
    g.stream(c).await.unwrap().collect().await.unwrap();
    let reqs = srv.requests("POST /slots/0");
    assert_eq!(reqs.len(), 1, "restore не дошёл до сервера");
    assert_eq!(reqs[0].header("authorization"), Some("Bearer k-llama"));
    assert_eq!(srv.unauthorized(), 0);
    assert_ne!(
        st.load_endpoint(&id("local")).and_then(|f| f.slot_save),
        Some(false)
    );
}

#[tokio::test]
async fn slot_auth_failure_disables_slot_save() {
    // Ruling I1: 401/403 на `/slots` → `slot_save = Some(false)`, дальше без save/restore.
    let denied = Reply::Json(
        401,
        json!({"error": {"code": 401, "message": "Invalid API Key"}}),
    );
    let srv = FakeServer::start(vec![
        (PROPS, vec![props("probe/llama_props.json")]),
        (CHAT, vec![llama_text()]),
        ("POST /slots/0", vec![denied]),
    ])
    .await;
    let st = store("slot_auth");
    let g = started(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        None,
        st.clone(),
        opts(),
    )
    .await
    .unwrap();
    let mut c = call_on("local", RunId::new(), "Привет");
    c.meta.session = Some("sess-1".into());
    g.stream(c.clone()).await.unwrap().collect().await.unwrap();
    assert!(
        eventually(|| st
            .load_endpoint(&id("local"))
            .is_some_and(|f| f.slot_save == Some(false)))
        .await,
        "slot_save не выключен после 401"
    );
    let before = srv.total_requests();
    g.stream(c).await.unwrap().collect().await.unwrap();
    assert_eq!(srv.total_requests() - before, 1, "save/restore после 401");
}

/// Ключ для зонда, паника — при запросе (сбой кода внутри задачи запроса).
struct PanicOnSecondGet(std::sync::atomic::AtomicUsize);

impl SecretSource for PanicOnSecondGet {
    fn get(&self, _key_ref: &str) -> Option<Secret> {
        if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 1 {
            panic!("ожидаемая паника теста: источник ключей");
        }
        Some(Secret::new("k".into()))
    }
}

#[tokio::test]
async fn panic_in_request_task_is_internal_error() {
    // M1: паника задачи запроса — `Internal` потребителю, место освобождено.
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = started(
        llama_cfg(&srv.base_url, json!({"key_ref": "k"})),
        Arc::new(PanicOnSecondGet(Default::default())),
        None,
        store("panic_task"),
        opts(),
    )
    .await
    .unwrap();
    let err = g
        .stream(call_on("local", RunId::new(), "Привет"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Internal);
    assert!(
        eventually(|| g.view().queue.groups[0].active == 0).await,
        "место не освобождено"
    );
    assert_eq!(srv.requests(CHAT).len(), 0);
}

#[tokio::test]
async fn waiting_requests_share_one_reprobe_with_rate_limit() {
    // I5: эндпоинт недоступен; пять заявок → ровно один повторный зонд на всех, каждая —
    // `Unreachable` с `retry_after`. Следующая заявка в пределах интервала — без зонда.
    let down = || Reply::Json(503, json!({"error": "загрузка модели"}));
    let srv = llama_server(vec![down()], vec![llama_text()]).await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "one_reprobe", opts()).await;
    assert_eq!(view_of(&g, "local").state, "unreachable");
    assert_eq!(srv.requests(PROPS).len(), 1);
    let mut streams = Vec::new();
    for i in 0..5 {
        streams.push(
            g.stream(call_on("local", RunId::new(), &format!("заявка {i}")))
                .await
                .unwrap(),
        );
    }
    for s in streams {
        let err = s.collect().await.unwrap_err();
        assert_eq!(err.class, ErrorClass::Unreachable, "{err:?}");
        let after = err.retry_after.expect("retry_after");
        assert!(
            after > Duration::ZERO && after <= DEFAULT_REPROBE_MIN,
            "{after:?}"
        );
    }
    assert_eq!(srv.requests(PROPS).len(), 2, "повторный зонд не один");
    // Интервал не истёк: без зонда, `retry_after` до следующего разрешённого.
    let err = g
        .stream(call_on("local", RunId::new(), "ещё"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Unreachable);
    assert!(err.retry_after.is_some_and(|d| d > Duration::ZERO));
    assert_eq!(srv.requests(PROPS).len(), 2);
    assert_eq!(srv.requests(CHAT).len(), 0);
}

#[tokio::test]
async fn reprobe_interval_doubles_and_resets_on_success() {
    // D40: интервал повторного зонда по заявкам удваивается и сбрасывается успехом.
    let down = || Reply::Json(503, json!({"error": "загрузка модели"}));
    let srv = llama_server(
        vec![down(), down(), down(), props("probe/llama_props.json")],
        vec![llama_text()],
    )
    .await;
    let mut o = opts();
    o.reprobe_min = ms(300);
    o.reprobe_max = ms(750);
    let g = start(llama_cfg(&srv.base_url, json!({})), "reprobe_backoff", o).await;
    let fail = |g: &Gateway| {
        let g = g.clone();
        async move {
            g.stream(call_on("local", RunId::new(), "x"))
                .await
                .unwrap()
                .collect()
                .await
                .unwrap_err()
        }
    };
    let e1 = fail(&g).await; // зонд №2, интервал 300 мс
    assert!(e1.retry_after.unwrap() <= ms(300));
    tokio::time::sleep(ms(320)).await;
    // Зонд №3, интервал 600 мс: остаток больше прежнего интервала, если от конца зонда
    // до ответа прошло меньше 300 мс.
    let e2 = fail(&g).await;
    assert!(e2.retry_after.unwrap() > ms(300), "{:?}", e2.retry_after);
    assert_eq!(srv.requests(PROPS).len(), 3);
    tokio::time::sleep(ms(620)).await;
    // Зонд №4 успешен: запрос проходит, интервал сброшен.
    g.stream(call_on("local", RunId::new(), "ok"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(srv.requests(PROPS).len(), 4);
}

/// Стрим до конца с моментом события `Started`.
async fn drain_timed(s: ModelStream) -> (Option<Instant>, Vec<Ev>) {
    let mut s = s;
    let mut started = None;
    let mut out = Vec::new();
    tokio::time::timeout(patience(), async {
        while let Some(ev) = s.next().await {
            if started.is_none() && matches!(ev, Ok(StreamEvent::Started { .. })) {
                started = Some(Instant::now());
            }
            out.push(ev);
        }
    })
    .await
    .expect("стрим не закрылся");
    (started, out)
}

#[tokio::test]
async fn probe_wait_keeps_priority_and_aging() {
    // I6: эндпоинт с одним местом ещё зондируется; первым поставлен Job, затем
    // Interactive. Обе стоят в очереди приостановленными (видны, со старением), после
    // зонда первым место получает Interactive.
    let chunks = sse_events(&fixture("chat/llama_text.sse"));
    let slow = Reply::Sse {
        chunks,
        delay: ms(50),
        cut_after: None,
        then_hang: false,
    };
    let srv = llama_server(
        vec![Reply::Delayed(
            ms(700),
            Box::new(props("probe/llama_props.json")),
        )],
        vec![slow],
    )
    .await;
    let g = Gateway::start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        secrets(&[]),
        None,
        store("probe_priority"),
        opts(),
    )
    .await
    .unwrap();
    let mut job_call = call_on("local", RunId::new(), "фон");
    job_call.meta.priority = Priority::Job;
    let job = g.stream(job_call).await.unwrap();
    tokio::time::sleep(ms(20)).await;
    let inter = g
        .stream(call_on("local", RunId::new(), "пользователь"))
        .await
        .unwrap();
    tokio::time::sleep(ms(100)).await;
    assert_eq!(view_of(&g, "local").state, "probing");
    let snap = g.view().queue;
    let waiting = &snap.groups[0].waiting;
    assert_eq!(waiting.len(), 2, "заявки не видны в очереди во время зонда");
    assert_eq!(snap.groups[0].active, 0, "место занято во время зонда");
    assert_eq!(waiting[0].priority, Priority::Interactive);
    let (job, inter) = tokio::join!(drain_timed(job), drain_timed(inter));
    let (job_started, job_evs) = job;
    let (inter_started, inter_evs) = inter;
    assert!(job_evs.iter().all(Result::is_ok), "{job_evs:?}");
    assert!(inter_evs.iter().all(Result::is_ok), "{inter_evs:?}");
    assert!(
        inter_started.unwrap() < job_started.unwrap(),
        "Job обогнал Interactive"
    );
    // Старение и время ожидания не сбросились: Job ждал и зонд, и запрос Interactive.
    let waited = job_evs
        .iter()
        .filter_map(|e| match e {
            Ok(StreamEvent::Queued(st)) => Some(st.waited_ms),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    assert!(
        u128::from(waited) >= ms(500).as_millis(),
        "waited_ms Job: {waited}"
    );
}

#[tokio::test]
async fn reprobe_interval_counts_from_probe_end() {
    // Раунд 3: долгий зонд (500 мс) при интервале 300 мс — `retry_after` после него
    // около 300 мс, а не ноль (отсчёт от конца зонда, не от запуска).
    let slow_down = || {
        Reply::Delayed(
            ms(500),
            Box::new(Reply::Json(503, json!({"error": "загрузка модели"}))),
        )
    };
    let srv = llama_server(vec![slow_down()], vec![llama_text()]).await;
    let mut o = opts();
    o.reprobe_min = ms(300);
    o.reprobe_max = ms(1200);
    let g = start(llama_cfg(&srv.base_url, json!({})), "reprobe_from_end", o).await;
    let err = g
        .stream(call_on("local", RunId::new(), "x"))
        .await
        .unwrap()
        .collect()
        .await
        .unwrap_err();
    assert_eq!(err.class, ErrorClass::Unreachable);
    let after = err.retry_after.unwrap();
    assert!(after > ms(150) && after <= ms(300), "{after:?}");
    assert_eq!(srv.requests(PROPS).len(), 2);
}

// ---- Задача 6 R1-B1: `max_wait`, разрешение предохранителя при выдаче места ----

/// Ошибка вызова: отказ до стрима или итог стрима.
async fn call_error(g: &Gateway, c: ModelCall) -> ModelError {
    match g.stream(c).await {
        Err(e) => e,
        Ok(s) => s.collect().await.expect_err("ожидалась ошибка"),
    }
}

#[tokio::test]
async fn max_wait_times_out_in_queue() {
    // M1: заявка с `max_wait` не ждёт места дольше предела — `Queue` / `wait_timeout`.
    // Первый запрос висит без ответа: место занято, пока тест не бросит его стрим.
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![Reply::Hang]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        "max_wait",
        opts_long_first_byte(),
    )
    .await;
    let mut holder = g
        .stream(call_on("local", RunId::new(), "держит"))
        .await
        .unwrap();
    until_started(&mut holder).await;
    let mut c = call_on("local", RunId::new(), "ждёт");
    c.meta.max_wait = Some(ms(50));
    let err = call_error(&g, c).await;
    assert_eq!(err.class, ErrorClass::Queue, "{err:?}");
    assert_eq!(err.message, "wait_timeout");
    drop(holder);
    assert!(
        eventually(|| g.view().queue.groups[0].active == 0).await,
        "место не освобождено"
    );
    assert_eq!(srv.requests(CHAT).len(), 1);
}

/// Долгий `first_byte`: висящий или медленный сервер держит место без таймаута.
fn opts_long_first_byte() -> GatewayOptions {
    let mut o = opts_no_retry();
    o.timeouts_local.first_byte = secs(30);
    o.timeouts_cloud.first_byte = secs(30);
    o
}

#[tokio::test]
async fn breaker_permit_taken_at_grant() {
    // M6: два облачных эндпоинта одной группы (один хост, одно место). Предохранитель x
    // открыт, место группы держит запрос к y. После паузы заявки A и B к x ждут места без
    // разрешения: ни одна не получает `CircuitOpen`; A берёт пробу при выдаче, проба
    // успешна, B обслужен при закрытом предохранителе.
    let mut x_chat = vec![Reply::Json(500, json!({"error": "сбой"})); 5];
    x_chat.push(Reply::sse(sse_events(&fixture("chat/openrouter_cost.sse"))));
    let x = openrouter_server(x_chat).await;
    // Запрос к y висит без ответа: место группы занято, пока тест не бросит его стрим.
    let y = openrouter_server(vec![Reply::Hang]).await;
    let cfg = models(json!({
        "endpoints": [
            {"id": "x", "backend": "openrouter", "base_url": x.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter", "max_parallel": 1},
            {"id": "y", "backend": "openrouter", "base_url": y.base_url,
             "model": "qwen/qwen3.8-235b", "key_ref": "openrouter", "max_parallel": 1}
        ]
    }));
    let mut o = opts_long_first_byte();
    o.breaker.cooldown = ms(20);
    let g = started(
        cfg,
        secrets(&[("openrouter", "sk-or-test-key")]),
        None,
        store("breaker_at_grant"),
        o,
    )
    .await
    .unwrap();
    assert_eq!(g.view().queue.groups.len(), 1, "x и y — одна группа");
    for i in 0..5 {
        let err = call_error(&g, call_on("x", RunId::new(), &format!("сбой {i}"))).await;
        assert_eq!(err.class, ErrorClass::Server);
    }
    assert_eq!(view_of(&g, "x").state, "open");
    let mut holder = g
        .stream(call_on("y", RunId::new(), "держит"))
        .await
        .unwrap();
    until_started(&mut holder).await;
    tokio::time::sleep(ms(30)).await;
    let a = g.stream(call_on("x", RunId::new(), "A")).await.unwrap();
    let b = g.stream(call_on("x", RunId::new(), "B")).await.unwrap();
    let a = tokio::spawn(a.collect());
    let b = tokio::spawn(b.collect());
    tokio::time::sleep(ms(100)).await;
    assert!(
        !a.is_finished() && !b.is_finished(),
        "заявка завершилась до выдачи места"
    );
    drop(holder);
    let (a, b) = tokio::join!(a, b);
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(a.is_ok(), "A: {a:?}");
    assert!(b.is_ok(), "B: {b:?}");
    assert_eq!(x.requests("POST /chat/completions").len(), 7);
    assert_eq!(view_of(&g, "x").state, "ready");
}

#[tokio::test]
async fn breaker_refusal_at_grant_releases_place() {
    // M6: проба A (взята при выдаче места) отвечает отказом — предохранитель снова
    // открыт. B получает место и `CircuitOpen` при выдаче; место B отпущено: C после
    // паузы получает место и ответ.
    let mut chat = vec![Reply::Json(500, json!({"error": "сбой"})); 5];
    chat.push(Reply::Delayed(
        ms(1000),
        Box::new(Reply::Json(500, json!({"error": "сбой пробы"}))),
    ));
    chat.push(llama_text());
    let srv = llama_server(vec![props("probe/llama_props.json")], chat).await;
    let mut o = opts_long_first_byte();
    o.breaker.cooldown = ms(250);
    let g = start(
        llama_cfg(&srv.base_url, json!({"max_parallel": 1})),
        "breaker_refusal_at_grant",
        o,
    )
    .await;
    for i in 0..5 {
        let err = call_error(&g, call_on("local", RunId::new(), &format!("сбой {i}"))).await;
        assert_eq!(err.class, ErrorClass::Server);
    }
    tokio::time::sleep(ms(270)).await;
    let mut a = g.stream(call_on("local", RunId::new(), "A")).await.unwrap();
    until_started(&mut a).await;
    let mut b = g
        .stream(call_on("local", RunId::new(), "B"))
        .await
        .expect("B ждёт места без разрешения предохранителя");
    assert!(matches!(b.next().await, Some(Ok(StreamEvent::Queued(_)))));
    let a_err = a.collect().await.unwrap_err();
    assert_eq!(a_err.class, ErrorClass::Server);
    let b_err = b.collect().await.unwrap_err();
    assert_eq!(b_err.class, ErrorClass::CircuitOpen, "{b_err:?}");
    assert!(
        eventually(|| g.view().queue.groups[0].active == 0).await,
        "место B не отпущено"
    );
    // Пауза после отказа пробы — удвоенная (500 мс).
    tokio::time::sleep(ms(520)).await;
    let evs = drain(g.stream(call_on("local", RunId::new(), "C")).await.unwrap()).await;
    assert!(
        matches!(evs.last(), Some(Ok(StreamEvent::Finished { .. }))),
        "{evs:?}"
    );
    assert_eq!(srv.requests(CHAT).len(), 7);
}

#[tokio::test]
async fn finish_run_through_trait() {
    // Carry R1-A progress:183: `finish_run` доступен через `ModelPort`.
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(
        llama_cfg(&srv.base_url, json!({})),
        "finish_run_trait",
        opts(),
    )
    .await;
    let run = RunId::new();
    let call = call_on("local", run, "Привет");
    g.record_parse_error(run, &call);
    let err = g.stream(call.clone()).await.unwrap_err();
    assert_eq!(err.class, ErrorClass::RepeatedAfterParseError);
    let port: &dyn ModelPort = &g;
    port.finish_run(run);
    g.stream(call).await.unwrap().collect().await.unwrap();
    assert_eq!(srv.requests(CHAT).len(), 1);
}

#[tokio::test]
async fn max_wait_fires_during_probe() {
    // Ревью задачи 6, Minor 1: очередь снимает приостановленную заявку по `max_wait`, пока
    // идёт зонд, — отказ `wait_timeout` приходит сразу, а не после зонда.
    let srv = llama_server(
        vec![Reply::Delayed(
            ms(700),
            Box::new(props("probe/llama_props.json")),
        )],
        vec![llama_text()],
    )
    .await;
    let g = Gateway::start(
        llama_cfg(&srv.base_url, json!({})),
        secrets(&[]),
        None,
        store("max_wait_probe"),
        opts(),
    )
    .await
    .unwrap();
    let mut c = call_on("local", RunId::new(), "ждёт");
    c.meta.max_wait = Some(ms(100));
    let err = call_error(&g, c).await;
    assert_eq!(err.class, ErrorClass::Queue, "{err:?}");
    assert_eq!(err.message, "wait_timeout");
    assert_eq!(
        view_of(&g, "local").state,
        "probing",
        "отказ пришёл только после зонда"
    );
    assert_eq!(srv.requests(CHAT).len(), 0);
}

#[tokio::test]
async fn zero_max_wait_gives_only_error() {
    // Ревью задачи 6, Minor 4: заявка, снятая очередью уже при постановке, не получает
    // `Queued` со статусом `Failed` — в стриме только итоговая ошибка.
    let srv = llama_server(vec![props("probe/llama_props.json")], vec![llama_text()]).await;
    let g = start(llama_cfg(&srv.base_url, json!({})), "zero_max_wait", opts()).await;
    let mut c = call_on("local", RunId::new(), "сразу");
    c.meta.max_wait = Some(Duration::ZERO);
    let evs = drain(g.stream(c).await.unwrap()).await;
    assert_eq!(evs.len(), 1, "{evs:?}");
    let err = evs[0].as_ref().unwrap_err();
    assert_eq!(
        (err.class, err.message.as_str()),
        (ErrorClass::Queue, "wait_timeout")
    );
    assert_eq!(srv.requests(CHAT).len(), 0);
}

#[tokio::test]
async fn render_request_has_no_secret() {
    // R1-B2 D52 (OPS-003): тело провайдеру строится тем же кодом, что и запрос, но без
    // заголовков и ключей.
    let srv = FakeServer::start(vec![
        (
            "GET /models/claude-opus-5-5",
            vec![props("probe/anthropic_model.json")],
        ),
        ("POST /messages", vec![Reply::sse(vec![anthropic_sse()])]),
    ])
    .await;
    let cfg = models(json!({
        "endpoints": [
            {"id": "an", "backend": "anthropic", "base_url": srv.base_url,
             "model": "claude-opus-5-5", "key_ref": "anthropic"}
        ]
    }));
    const KEY: &str = "sk-ant-render-secret";
    let g = started(
        cfg,
        secrets(&[("anthropic", KEY)]),
        None,
        store("render_request"),
        opts(),
    )
    .await
    .unwrap();
    let call = call_on("an", RunId::new(), "Привет");
    let body = g.render_request(&call).expect("тело запроса");
    assert!(!body.contains(KEY), "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["messages"].is_array(), "{body}");
    // То же тело уходит провайдеру.
    g.stream(call).await.unwrap().collect().await.unwrap();
    let sent = srv.requests("POST /messages");
    assert_eq!(sent.len(), 1);
    assert_eq!(String::from_utf8(sent[0].body.clone()).unwrap(), body);
    // Неизвестный эндпоинт — `None`.
    assert_eq!(g.render_request(&call_on("nope", RunId::new(), "x")), None);
}
