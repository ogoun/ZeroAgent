//! Команды `models`, `models probe` и `ask`; запуск `Gateway` для команд и `doctor`.
//!
//! Модель вызывается только через [`Gateway`] (RES-001). `Gateway::start` не ждёт зондов,
//! поэтому команды, которым нужно состояние эндпоинта, ждут их не дольше
//! [`PROBE_WAIT`] и печатают состояние с причиной: `probing` (зонд не уложился),
//! `inactive` (нет ключа, ключ отвергнут, нет модели), `unreachable`, `open`, `disabled`.
//!
//! Ключи (R1-M D143): `ask` и `models probe` раскрывают из Vault памяти только ключ выбранной
//! модели, `ask` ждёт заблокированный или недоступный Vault (Ctrl+C — отмена, код 130),
//! `models probe` — нет; `models` ключи не раскрывает.
//!
//! Коды выхода: `0` — успех; `1` — ошибка, в том числе ошибка модели, неготовая модель
//! (`ask`, `models probe`) и ошибка конфигурации; `130` — ожидание Vault отменено (`ask`). Список `models` — успех при любом
//! состоянии эндпоинтов. `ask` журнал не пишет: это проверочная команда. Вывод `ask`:
//! на терминале — текст по мере стрима, при повторе (D20) — пометка в stderr и ответ
//! заново с новой строки; вне терминала — только итог последней попытки.

mod chat_search;
use crate::interactive::{copy, message};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use za_llm::config::{ConfigError, ModelsConfig};
use za_llm::profile::{EndpointState, ProbedEndpoint, ProfileStore};
use za_llm::{
    ChatRequest, DEFAULT_PROBE_DEADLINE, EndpointId, EndpointView, Gateway, GatewayOptions,
    Message, ModelCall, ModelPort, Part, ReasoningMode, RequestMeta, Role, SelectError, Selection,
    StreamEvent, WaitState,
};
use za_protocol::{Priority, RunId, Tier};
use za_res::{Admission, MonitorConfig, ResourceMonitor};

use crate::config::{AgentConfig, AppConfigError, load_config};
use crate::memory::{KeyPlan, WaitError, command_memory, reveal_once, wait_for_keys};
use crate::run::{EXIT_INTERRUPTED, ctrl_c};
use crate::secret::StoreSecrets;

/// Сколько команды ждут первых зондов: предел одного зонда и запас.
pub const PROBE_WAIT: Duration = DEFAULT_PROBE_DEADLINE.saturating_add(Duration::from_secs(5));
/// Каталог профилей моделей и фактов эндпоинтов в `ZA_HOME` (D13).
pub const MODELS_DIR: &str = "models";
/// Период опроса состояния эндпоинта, пока идёт зонд.
const POLL: Duration = Duration::from_millis(50);

/// Ошибка команды. Текст без ключей: ошибки конфигурации — по белому списку
/// (`ConfigParseError`, `ConfigError`), ошибки модели — после `redact` в `za-llm`.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("подписка ChatGPT: {0}")]
    Subscription(&'static str),
    #[error(transparent)]
    Config(#[from] AppConfigError),
    #[error("{file}: {0}", file = crate::config::CONFIG_FILE)]
    Models(#[from] ConfigError),
    #[error(transparent)]
    Select(#[from] SelectError),
    #[error("{what} {}: {source}", path.display())]
    Io {
        what: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "модели не настроены: раздел [models] в {} или переменная LLAMA_URL",
        crate::config::CONFIG_FILE
    )]
    NoModels,
    #[error("вывод JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Запущенный `Gateway` и, если нужен допуск по ресурсам, монитор (живёт вместе с ним).
pub struct Started {
    pub gateway: Gateway,
    /// Общий допуск позволяет фоновому исполнителю не занимать задание до готовности узла.
    pub(crate) admission: Option<Admission>,
    pub monitor: Option<ResourceMonitor>,
    /// Секреты команды: из них же ключи `Gateway` и маска (D90, D160).
    pub secrets: Arc<StoreSecrets>,
}

/// Запускает `Gateway` по конфигурации. `with_resources` — монитор ресурсов узла и
/// допуск заявок (D10): для `ask` и `resources`. Нет `[models]` — пустой список
/// эндпоинтов. Ключи — `secrets` команды (R1-M D143, D160): раскрытые из Vault до запуска
/// ([`StoreSecrets::for_command`]) или без раскрытия ([`StoreSecrets::unrevealed`]); эндпоинт
/// без ключа — `Inactive` с причиной источника.
pub async fn start_gateway(
    home: &Path,
    cfg: &AgentConfig,
    with_resources: bool,
    secrets: Arc<StoreSecrets>,
) -> Result<Started, CommandError> {
    start_gateway_with_options(
        home,
        cfg,
        with_resources,
        secrets,
        GatewayOptions::default(),
    )
    .await
}

pub(crate) async fn start_gateway_with_options(
    home: &Path,
    cfg: &AgentConfig,
    with_resources: bool,
    secrets: Arc<StoreSecrets>,
    options: GatewayOptions,
) -> Result<Started, CommandError> {
    let dir = home.join(MODELS_DIR);
    let store = ProfileStore::open(&dir).map_err(|source| CommandError::Io {
        what: "каталог профилей моделей",
        path: dir,
        source,
    })?;
    let (monitor, admission) = if with_resources {
        let mc =
            MonitorConfig::from_resources(&cfg.resources, home.to_path_buf(), Vec::new(), None);
        let (monitor, rx) = ResourceMonitor::start(mc);
        let admission = Admission::new(rx, cfg.resources.clone(), home.to_path_buf());
        (Some(monitor), Some(admission))
    } else {
        (None, None)
    };
    let gateway = Gateway::start(
        cfg.models.clone().unwrap_or_default(),
        Arc::clone(&secrets) as Arc<dyn za_llm::SecretSource>,
        admission.clone(),
        store,
        options,
    )
    .await?;
    Ok(Started {
        gateway,
        admission,
        monitor,
        secrets,
    })
}

/// Эндпоинт по id из списка `Gateway`.
pub fn view_of(g: &Gateway, id: &EndpointId) -> Option<EndpointView> {
    g.endpoints().into_iter().find(|v| &v.id == id)
}

/// Ждёт конца первого зонда эндпоинта не дольше `limit`; итог — его состояние.
pub async fn wait_endpoint(g: &Gateway, id: &EndpointId, limit: Duration) -> Option<EndpointView> {
    let until = tokio::time::Instant::now() + limit;
    loop {
        let v = view_of(g, id)?;
        if v.state != "probing" || tokio::time::Instant::now() >= until {
            return Some(v);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Состояние эндпоинта одной строкой: `ready`, `inactive: <причина>`, `probing: …`.
/// `waited` — сколько команда ждала зонда; `None` — не ждала (`resources`), и у
/// `probing` нет срока.
pub fn state_text(v: &EndpointView, waited: Option<Duration>) -> String {
    match (v.state.as_str(), &v.reason) {
        ("probing", _) => match waited {
            Some(w) => message!(
                "probing: no result after {} s",
                "probing: зонд не завершён за {} с",
                w.as_secs()
            ),
            None => copy("probing: in progress", "probing: зонд идёт").to_owned(),
        },
        ("open", _) => copy(
            "open: circuit breaker tripped after repeated failures (MDL-016)",
            "open: предохранитель открыт после серии отказов (MDL-016)",
        )
        .to_owned(),
        (s, Some(r)) => format!("{s}: {r}"),
        (s, None) => s.to_owned(),
    }
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "-".to_owned(), |x| x.to_string())
}

fn backend_name(v: &EndpointView) -> String {
    serde_json::to_value(v.backend)
        .ok()
        .and_then(|x| x.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn pool_name(v: &EndpointView) -> String {
    serde_json::to_value(v.pool)
        .ok()
        .and_then(|x| x.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Таблица эндпоинтов для человека; `waited` — как у [`state_text`].
pub fn render_endpoints(
    views: &[EndpointView],
    warnings: &[String],
    waited: Option<Duration>,
) -> String {
    let mut out = String::new();
    if views.is_empty() {
        if crate::ui::dialog::russian() {
            out.push_str(&format!("{}\n", CommandError::NoModels));
        } else {
            out.push_str(&format!(
                "No models configured. Use [models] in {} or set LLAMA_URL.\n",
                crate::config::CONFIG_FILE
            ));
        }
    }
    for v in views {
        out.push_str(&message!(
            "{:<16} {:<17} {:<5} context {:<7} slots {:<3} model {}\n    {}\n",
            "{:<16} {:<17} {:<5} контекст {:<7} слотов {:<3} модель {}\n    {}\n",
            v.id.0,
            backend_name(v),
            pool_name(v),
            opt(v.context_tokens),
            opt(v.slots),
            opt(v.model.as_deref()),
            state_text(v, waited),
        ));
    }
    for w in warnings {
        out.push_str(&message!("warning: {w}\n", "предупреждение: {w}\n"));
    }
    out
}

/// Конфигурация с непустым `[models]`.
fn models_of(cfg: &AgentConfig) -> Option<&ModelsConfig> {
    cfg.models.as_ref().filter(|m| !m.endpoints.is_empty())
}

/// `bfg models [--json]`: эндпоинты с состоянием после первых зондов.
pub async fn cmd_models(home: &Path, json: bool) -> Result<ExitCode, CommandError> {
    let cfg = load_config(home)?;
    let (views, warnings) = if models_of(&cfg).is_some() {
        // `models` ключи не раскрывает (D143): эндпоинты с `key_ref` — `inactive` с причиной.
        let token = crate::config::memory_token_from_env();
        let secrets = Arc::new(StoreSecrets::unrevealed(&cfg, token.as_ref()));
        let s = start_gateway(home, &cfg, false, secrets).await?;
        s.gateway.wait_probed(PROBE_WAIT).await;
        let view = s.gateway.view();
        (view.endpoints, view.warnings)
    } else {
        (Vec::new(), Vec::new())
    };
    if json {
        let v = json!({"endpoints": views, "warnings": warnings});
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        print!("{}", render_endpoints(&views, &warnings, Some(PROBE_WAIT)));
    }
    Ok(ExitCode::SUCCESS)
}

/// `bfg models probe <id>`: повторный зонд; профиль связки и факты эндпоинта
/// сохраняет `Gateway` в `ZA_HOME/models` (D13). Код 0 — эндпоинт готов. Ключ этого
/// эндпоинта раскрывается из Vault памяти без сессии и без ожидания (D143): Vault
/// заблокирован — `inactive` «ждёт Vault памяти».
pub async fn cmd_probe(home: &Path, id: &str, json: bool) -> Result<ExitCode, CommandError> {
    let (id, state, defaults) = probe_profile(home, id).await?;
    if json {
        let mut data = probe_json(&id, &state);
        if let Some(plan) = defaults {
            data["run_defaults"] = serde_json::to_value(plan)?;
        }
        println!("{}", serde_json::to_string_pretty(&data)?);
    } else {
        print!("{}", render_probe(&id, &state));
        if let Some(plan) = defaults {
            println!("{}", plan.render());
        }
    }
    Ok(match state {
        EndpointState::Ready(_) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

// A UI retry probes only the selected profile. No task, prompt or provider diagnostic is returned.
pub(crate) async fn probe_ready(home: &Path, id: &str) -> bool {
    matches!(
        probe_profile(home, id).await,
        Ok((_, EndpointState::Ready(_), _))
    )
}

async fn probe_profile(
    home: &Path,
    id: &str,
) -> Result<(EndpointId, EndpointState, Option<RunDefaults>), CommandError> {
    let cfg = load_config(home)?;
    let models = models_of(&cfg).ok_or(CommandError::NoModels)?;
    let id = EndpointId(id.to_owned());
    if models.endpoint(&id).is_none() {
        return Err(SelectError::Unknown(id).into());
    }
    let plan = KeyPlan::for_endpoint(Some(models), &id);
    let (mem, cell) = command_memory(home, &cfg, None).await;
    let ring = reveal_once(&mem, &plan, None).await;
    let secrets =
        Arc::new(StoreSecrets::for_model(home, plan.subscription.as_ref(), &ring, &cell).await?);
    let s = start_gateway(home, &cfg, true, secrets).await?;
    let state = s.gateway.initial_probe(&id).await;
    let defaults = match &state {
        EndpointState::Ready(p) => Some(RunDefaults::new(
            p.facts.context_tokens,
            cfg.context.tier,
            s.gateway.endpoint_reasoning(&id),
        )),
        _ => None,
    };
    Ok((id, state, defaults))
}

/// Новый run без --tier. Коннектор переводит режим в возможности модели позднее.
#[derive(serde::Serialize)]
struct RunDefaults {
    tier: Tier,
    source: &'static str,
    requested: ReasoningMode,
    planned: ReasoningMode,
    max_output_tokens: u32,
}

impl RunDefaults {
    fn new(n_ctx: u32, tier: Option<Tier>, setting: Option<ReasoningMode>) -> Self {
        let tier = tier.unwrap_or_else(|| Tier::for_context(n_ctx));
        let source = if setting.is_some() {
            "endpoint"
        } else {
            "tier"
        };
        let requested = setting.unwrap_or_else(|| za_agent::reasoning_for(tier));
        let plan = za_agent::output_plan(&za_agent::ContextBudget::for_context(n_ctx), &requested);
        Self {
            tier,
            source,
            planned: plan.reasoning.unwrap_or_else(|| requested.clone()),
            requested,
            max_output_tokens: plan.max_output_tokens,
        }
    }

    fn render(&self) -> String {
        let mode = |value: &ReasoningMode| match value {
            ReasoningMode::Off => "выключено".to_owned(),
            ReasoningMode::Default => "по умолчанию".to_owned(),
            ReasoningMode::Effort(e) => e.as_str().to_owned(),
            ReasoningMode::Budget(n) => format!("{n} токенов"),
        };
        let origin = if self.source == "endpoint" {
            "настройка модели"
        } else {
            "профиль"
        };
        let mut reasoning = mode(&self.requested);
        if self.planned != self.requested {
            reasoning.push_str(&format!(", с учётом окна {}", mode(&self.planned)));
        }
        format!(
            "  bfg run           {}, рассуждение {} ({}), лимит ответа {} токенов",
            self.tier.as_str(),
            reasoning,
            origin,
            self.max_output_tokens
        )
    }
}

fn probe_json(id: &EndpointId, state: &EndpointState) -> serde_json::Value {
    match state {
        EndpointState::Ready(p) => json!({
            "id": id, "state": "ready", "profile": p.profile, "facts": p.facts,
        }),
        EndpointState::Inactive { reason } => {
            json!({"id": id, "state": "inactive", "reason": reason})
        }
        EndpointState::Unreachable { reason } => {
            json!({"id": id, "state": "unreachable", "reason": reason})
        }
    }
}

fn render_probe(id: &EndpointId, state: &EndpointState) -> String {
    match state {
        EndpointState::Ready(p) => render_profile(id, p),
        EndpointState::Inactive { reason } => format!("{id}: inactive: {reason}\n"),
        EndpointState::Unreachable { reason } => format!("{id}: unreachable: {reason}\n"),
    }
}

fn render_profile(id: &EndpointId, p: &ProbedEndpoint) -> String {
    let b = &p.profile.bundle;
    let f = &p.facts;
    let c = &p.profile.caps;
    let mut out = format!("{id}: ready, связка {}\n", f.bundle_key);
    out.push_str(&format!("  модель            {}\n", b.model));
    out.push_str(&format!(
        "  квант             {}\n",
        opt(b.quant.as_deref())
    ));
    out.push_str(&format!(
        "  рантайм           {} {}\n",
        serde_json::to_value(b.runtime)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        opt(b.runtime_version.as_deref())
    ));
    out.push_str(&format!(
        "  контекст          {} (источник {:?}, рантайм {})\n",
        f.context_tokens,
        f.context_source,
        opt(f.runtime_context)
    ));
    out.push_str(&format!("  слотов            {}\n", opt(f.slots)));
    out.push_str(&format!("  сохранение слотов {}\n", opt(f.slot_save)));
    out.push_str(&format!(
        "  reasoning_roundtrip {}, parallel_tools {}, tool_choice_required {}\n",
        c.reasoning_roundtrip, c.parallel_tools, c.tool_choice_required
    ));
    for n in p.profile.notes.iter().chain(&f.notes) {
        out.push_str(&format!("  заметка: {n}\n"));
    }
    out
}

/// Аргументы `ask`.
#[derive(Debug, Clone)]
pub struct AskArgs {
    /// Эндпоинт; `None` — `models.default` (только локальный, D24).
    pub model: Option<String>,
    pub priority: Priority,
    pub text: String,
}

/// `bfg ask`: текст ответа — в stdout по мере стрима, `usage` и итог — в stderr.
/// Облачный эндпоинт без ключа — `inactive` без сетевого запроса (MDL-021). Ключ выбранной
/// модели — из Vault памяти без сессии (D143); Vault заблокирован или недоступен — `ask`
/// ждёт (Ctrl+C — код 130).
pub async fn cmd_ask(home: &Path, args: AskArgs) -> Result<ExitCode, CommandError> {
    let cfg = load_config(home)?;
    ask_with(home, &cfg, args, None, None).await
}

/// Общий разговор не открывает каталог проекта, его журнал и инструменты.
/// В памяти вкладки остаются только текстовые пары текущего подключения.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Chat(std::collections::VecDeque<(String, String)>);

impl Chat {
    pub(crate) fn has_history(&self) -> bool {
        !self.0.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    fn append(&mut self, user: String, reply: String) {
        self.0.push_back((user, reply));
        while self.0.len() > 8
            || self.0.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>() > 16384
        {
            self.0.pop_front();
        }
    }

    pub(crate) async fn ask(
        &mut self,
        home: &Path,
        cfg: &AgentConfig,
        model: Option<String>,
        text: String,
        attachment: Option<&za_agent::TextAttachment>,
    ) -> Result<ExitCode, CommandError> {
        let args = AskArgs {
            model,
            priority: Priority::Interactive,
            text,
        };
        tokio::select! {
            result=ask_with(home,cfg,args,Some(self),attachment)=>result,
            ()=ctrl_c()=>Ok(ExitCode::from(EXIT_INTERRUPTED))
        }
    }
}

pub(crate) fn image_input_status(vision: Option<bool>, english: bool) -> &'static str {
    match (vision, english) {
        (Some(true), true) => "image input enabled",
        (Some(false), true) => "image input disabled. Check --mmproj",
        (None, true) => "image support unknown",
        (Some(true), false) => "приём изображений включён",
        (Some(false), false) => "приём изображений отключён. Проверьте --mmproj",
        (None, false) => "поддержка изображений неизвестна",
    }
}

/// Reject an upload as a whole. A path can also occur in a non-visual
/// request (rename, list, etc.), so keep metadata operations available.
pub(crate) fn check_images(
    cfg: &AgentConfig,
    gateway: &Gateway,
    id: &EndpointId,
    file: Option<&za_agent::TextAttachment>,
    project_task: Option<&str>,
) -> bool {
    let upload = file.is_some_and(|f| !f.images().is_empty());
    let local = cfg.local_images(id);
    let message = if upload && !local {
        crate::interactive::copy(
            "Image attachments require a local vision model. Select one and attach the image again.",
            "Для вложений с изображениями нужна локальная модель с поддержкой изображений. Выберите её и прикрепите файл заново.",
        )
    } else if local
        && (upload || project_task.is_some_and(za_agent::mentions_image))
        && gateway.vision(id) == Some(false)
    {
        crate::interactive::copy(
            "This llama.cpp server has image input disabled. Select a vision model or start llama.cpp with its matching --mmproj. Image files can only be read as metadata here.",
            "На этом сервере llama.cpp отключён приём изображений. Выберите модель с поддержкой изображений или запустите llama.cpp с подходящим для неё --mmproj. Сейчас доступны только метаданные изображений.",
        )
    } else {
        return true;
    };
    crate::ui::dialog::note(format_args!("{message}"));
    !upload
}

async fn ask_with(
    home: &Path,
    cfg: &AgentConfig,
    args: AskArgs,
    mut chat: Option<&mut Chat>,
    attachment: Option<&za_agent::TextAttachment>,
) -> Result<ExitCode, CommandError> {
    let models = models_of(cfg).ok_or(CommandError::NoModels)?;
    let choice = args.model.clone().map(EndpointId);
    let plan = KeyPlan::for_selection(Some(models), choice.as_ref(), None);
    let (mem, cell) = command_memory(home, cfg, None).await;
    let ring = match wait_for_keys(&mem, &plan, None, &za_memory::TokioClock, ctrl_c()).await {
        Ok(r) => r,
        Err(WaitError::Cancelled) => {
            eprintln!("bfg: ожидание Vault памяти отменено");
            return Ok(ExitCode::from(EXIT_INTERRUPTED));
        }
    };
    let secrets =
        Arc::new(StoreSecrets::for_model(home, plan.subscription.as_ref(), &ring, &cell).await?);
    let s = start_gateway(home, cfg, true, secrets).await?;
    // Ответ печатается через маску секретов (D90, ревью задачи 10, m7): дельты — по
    // отдельности, итог вне терминала — целиком. Маска — после раскрытия ключей (D160).
    let masker = s.secrets.masker();
    let g = &s.gateway;
    let id = g.select(&Selection {
        run_choice: choice,
        ..Selection::default()
    })?;
    let Some(view) = wait_endpoint(g, &id, PROBE_WAIT).await else {
        return Err(SelectError::Unknown(id).into());
    };
    if !matches!(view.state.as_str(), "ready" | "open") {
        crate::ui::dialog::model_unavailable(format_args!(
            "bfg: модель {id} не готова: {}",
            state_text(&view, Some(PROBE_WAIT))
        ));
        return Ok(ExitCode::FAILURE);
    }
    if !check_images(cfg, g, &id, attachment, None) {
        return Ok(ExitCode::FAILURE);
    }
    let mut messages = Vec::new();
    let part = |role, text: String| Message {
        role,
        parts: vec![Part::Text(text)],
    };
    if let Some(history) = chat.as_deref() {
        for (user, reply) in &history.0 {
            messages.push(part(Role::User, user.clone()));
            messages.push(part(Role::Assistant, reply.clone()));
        }
    }
    let text = if chat.is_some() {
        masker.mask(&args.text).into_owned()
    } else {
        args.text
    };
    let mut images = std::collections::BTreeMap::new();
    let mut prompt = text.clone();
    if let Some(file) = attachment {
        let (block, _, _) = file.prepare(Some(&masker));
        prompt.push_str("\n\n");
        prompt.push_str(&block);
        let pictures = file.images();
        if !pictures.is_empty() {
            images.insert(messages.len(), pictures);
        }
    }
    messages.push(part(Role::User, prompt));
    let run = RunId::new();
    let mut search = chat
        .as_ref()
        .and_then(|_| chat_search::Search::open(home, cfg, run));
    let call = ModelCall {
        endpoint: id.clone(),
        meta: RequestMeta {
            run_id: run,
            priority: args.priority,
            session: None,
            max_wait: None,
        },
        request: ChatRequest {
            system: chat.as_ref().map_or_else(String::new, |_| {
                crate::ui::components::general_chat_context(search.is_some())
            }),
            tools: search
                .iter()
                .map(|s| za_web::search::general_chat_schema(s.tool.as_ref()))
                .collect(),
            images,
            messages,
            ..ChatRequest::default()
        },
    };
    let mut continuation = search.take().map(|web| (web, call.clone()));
    let mut stream = match g.stream(call).await {
        Ok(st) => st,
        Err(e) => {
            eprintln!("bfg: ошибка модели: {:?}: {}", e.class, e.message);
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut out = std::io::stdout();
    // На терминале текст идёт по мере стрима; при повторе (D20) — пометка и ответ
    // заново с новой строки. Вне терминала (конвейер, файл) stdout получает только
    // итог последней попытки — текст из `Finished`, без обрывков.
    let live = chat.is_none() && out.is_terminal();
    let mut last_wait: Option<WaitState> = None;
    while let Some(ev) = stream.next().await {
        match ev {
            Ok(StreamEvent::TextDelta(t)) if live => {
                let _ = out.write_all(masker.mask(&t).as_bytes());
                let _ = out.flush();
            }
            Ok(StreamEvent::Queued(q)) => {
                let shown = matches!(
                    q.state,
                    WaitState::WaitingResource { .. } | WaitState::Cooldown { .. }
                );
                if shown && last_wait.as_ref() != Some(&q.state) {
                    eprintln!("bfg: в очереди, позиция {}: {:?}", q.position, q.state);
                }
                last_wait = Some(q.state);
            }
            Ok(StreamEvent::Restart { attempt, reason }) => {
                if live {
                    let _ = out.write_all(b"\n");
                    let _ = out.flush();
                }
                eprintln!("bfg: повтор, попытка {attempt}: {reason}; ответ печатается заново");
            }
            Ok(StreamEvent::Finished {
                message,
                finish,
                usage,
            }) => {
                if chat.is_some() && message.parts.iter().any(|p| matches!(p, Part::ToolCall(_))) {
                    let Some((web, mut call)) = continuation.take() else {
                        eprintln!(
                            "bfg: {}",
                            copy(
                                "Unexpected tool call in general chat.",
                                "Неожиданный вызов инструмента в общем разговоре."
                            )
                        );
                        return Ok(ExitCode::FAILURE);
                    };
                    drop(stream);
                    let results = web.results(run, &message, &masker).await;
                    call.request.messages.extend([message, results]);
                    call.request.tools.clear();
                    call.request.tool_choice = za_llm::ToolChoice::None;
                    stream = match g.stream(call).await {
                        Ok(st) => st,
                        Err(e) => {
                            eprintln!("bfg: ошибка модели: {:?}: {}", e.class, e.message);
                            return Ok(ExitCode::FAILURE);
                        }
                    };
                    continue;
                }
                if !live {
                    let reply: String = message
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            Part::Text(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect();
                    let reply = masker.mask(&reply);
                    if let Some(history) = chat.take() {
                        let reply: String = reply
                            .chars()
                            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                            .collect();
                        if !crate::ui::dialog::output("delta", format_args!("{reply}")) {
                            let _ = writeln!(out, "{reply}");
                        }
                        if let Some(file) = attachment
                            && let [image] = file.images().as_slice()
                            && image.number_disagrees(&reply)
                        {
                            crate::ui::dialog::number_warning();
                        }
                        history.append(text, reply);
                        return Ok(ExitCode::SUCCESS);
                    }
                    let _ = out.write_all(reply.as_bytes());
                    let _ = out.flush();
                }
                eprintln!(
                    "\nfinish: {}\nusage: {}",
                    serde_json::to_string(&finish)?,
                    serde_json::to_string(&usage)?
                );
                return Ok(ExitCode::SUCCESS);
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("\nbfg: ошибка модели: {:?}: {}", e.class, e.message);
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    eprintln!("\nbfg: ошибка модели: стрим кончился без итога");
    Ok(ExitCode::FAILURE)
}
