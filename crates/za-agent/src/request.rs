//! Сборка запроса к модели по порядку блоков раздела 2.1 части 02.
//!
//! Блоки 1–5 (описания инструментов, Core с инструкциями capability, адаптер семейства,
//! overlay режима, `AGENTS.md`) замораживаются на run в [`FrozenPrefix`] (CTX-003,
//! CTX-005): префикс запроса (tools и system) байт в байт одинаков на всех ходах, а
//! история только дополняется. Поэтому кэш KV llama.cpp переиспользует весь прежний
//! диалог; у облачных провайдеров кэшируется то, что отмечает коннектор (у Anthropic
//! сейчас — system и tools; точки кэша на истории нет, а короткий префикс может не
//! дотянуть до минимальной кэшируемой длины). Окружение, память и задача — только первое
//! сообщение (блок 6, D24). Опционально модель получает краткое представление
//! числовых CSV или блока данных с доступом к строкам через read_table.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use za_core::{Capability, InstructionsTarget};
use za_llm::{
    ChatRequest, EndpointId, PromptBlocks, ReasoningMode, Sampling, ToolChoice, ToolSchema,
    prefix_hash, render_system, render_tools,
};
use za_protocol::{Priority, RunMode, RunRole, Tier, canonical_json};

use crate::context::{ContextBudget, ContextConfig};
use crate::conversation::Conversation;
use crate::prompt::{
    ENV_LIMIT, EnvInfo, PROMPT_VERSION, TOP_PROJECT, TOP_PROJECT_LIMIT, WorkMode, agents_md_budget,
    approx_tokens, env_in_role_limit, escape_untrusted, fit_agents_md, mode_overlay,
    prompt_texts_hash, render_env, role_core, role_limit, upper_tokens,
};

/// Параметры run, от которых зависит запрос. `tier` и `n_ctx` вычисляет `start_run`
/// (D37); `tier` замораживается вместе с префиксом (D6), `context` — на run (D65).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunSetup {
    pub role: RunRole,
    pub tier: Tier,
    pub work_mode: Option<WorkMode>,
    pub run_mode: RunMode,
    /// Bind task-mode permissions to the original run and Operator scope.
    /// Legacy snapshots granted local access only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_node_scope: Option<(za_protocol::RunId, String)>,
    pub endpoint: EndpointId,
    pub n_ctx: u32,
    pub reasoning: ReasoningMode,
    pub priority: Priority,
    pub max_wait: Option<Duration>,
    pub project_id: String,
    pub project_dir: PathBuf,
    /// Раздел `[context]`, замороженный на run (R1-B2 D65); у снимка R1-B1 — по умолчанию.
    #[serde(default)]
    pub context: ContextConfig,
}

/// Node runs may also carry the selected project memory capability.
/// A local or third-party tool would violate the isolated controller scope.
pub fn operator_tools<'a>(names: impl IntoIterator<Item = &'a str>, memory: bool) -> bool {
    let mut operator = false;
    let (mut bridge, mut files) = (false, false);
    for name in names {
        match name {
            "project_file" if !bridge => bridge = true,
            "read" | "glob" | "search" | "edit" | "multi_edit" => files = true,
            "operator_task" if !operator => operator = true,
            "plan_update" | "report_progress" | "zeroagent" => {}
            crate::ASK_USER_TOOL if memory => {}
            "memory"
            | "memory_search"
            | "memory_read"
            | "memory_tree"
            | "memory_code"
            | "memory_log"
            | "memory_write"
            | "memory_update_entry"
            | "memory_cache_put"
                if memory => {}
            _ => return false,
        }
    }
    operator && (!files || bridge)
}

impl RunSetup {
    // The operator overlay alone can also be selected for local work. Only
    // the isolated node registry has no local workspace or file tools.
    pub(crate) fn operator_only(&self, tools: &[ToolSchema]) -> bool {
        self.role == RunRole::Top
            && self.work_mode == Some(WorkMode::Operator)
            && operator_tools(tools.iter().map(|t| t.name.as_str()), true)
    }

    pub(crate) fn show_local_grants(&self, frozen: &FrozenPrefix) -> bool {
        self.role == RunRole::Top && !self.operator_only(&frozen.tools)
    }
}

/// BLAKE3 hex каждого блока префикса: `tools` — от [`render_tools`], остальные — от
/// текста блока (OPS-003: какой блок изменился).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockHashes {
    pub tools: String,
    pub core: String,
    pub adapter: String,
    pub overlay: String,
    pub agents_md: String,
}

/// Длина каждого блока system в байтах UTF-8, как он стоит в `system` (после замены
/// CRLF на LF; блок из одних пробельных символов в `system` не входит — 0). Нужна
/// инспектору (R1-B2 D52): `system` нельзя разрезать по `\n\n`, Core сам их содержит.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockSizes {
    pub core: usize,
    pub adapter: usize,
    pub overlay: usize,
    pub agents_md: usize,
}

impl BlockSizes {
    fn of(blocks: &PromptBlocks) -> BlockSizes {
        let len = |b: &str| {
            if b.trim().is_empty() {
                0
            } else {
                b.replace("\r\n", "\n").len()
            }
        };
        BlockSizes {
            core: len(&blocks.core),
            adapter: len(&blocks.adapter),
            overlay: len(&blocks.overlay),
            agents_md: len(&blocks.agents_md),
        }
    }
}

/// Неизменяемая на run часть (блоки 1–5, CTX-003, CTX-005).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrozenPrefix {
    pub system: String,
    /// Описания инструментов, отсортированные по имени.
    pub tools: Vec<ToolSchema>,
    /// Full help for tool_search. Not rendered in the prefix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_docs: Vec<ToolSchema>,
    /// Positions and hashes of older masked answers imported at run start.
    /// Never rendered as part of the system prompt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) prior_answers: Vec<crate::tables::PriorAnswer>,
    pub prefix_hash: String,
    pub blocks: BlockHashes,
    pub prompt_version: String,
    pub texts_hash: String,
    /// Размеры блоков system (R1-B2 D52); `None` — префикс run R1-B1. В `prefix_hash` не
    /// входит: хэш считается от самих блоков.
    #[serde(default)]
    pub sizes: Option<BlockSizes>,
}

fn hex(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex().to_string()
}

impl FrozenPrefix {
    /// Only the list of names is dynamic. Keep tool capabilities, system
    /// instructions and all other schemas from the saved model request.
    pub(crate) fn refresh_operator_names(&mut self, current: &ToolSchema) -> bool {
        let path = "/properties/node/description";
        let Some(names) = current.parameters.pointer(path) else {
            return false;
        };
        let mut changed = false;
        for schema in self.tools.iter_mut().chain(&mut self.tool_docs) {
            if schema.name == "operator_task"
                && let Some(old) = schema.parameters.pointer_mut(path)
                && old != names
            {
                old.clone_from(names);
                changed = true;
            }
        }
        if changed {
            let blocks = PromptBlocks {
                tools: self.tools.clone(),
                core: self.system.clone(),
                ..Default::default()
            };
            self.blocks.tools = hex(&render_tools(&blocks));
            self.prefix_hash = prefix_hash(&blocks);
        }
        changed
    }
}

/// Потолок инструкций capability, токены верхней оценки (байты): «правила инструментов
/// ≤ 600, правила памяти ≤ 200» распределения Full (часть 02, §4); на младших тирах —
/// тот же потолок, остаток лимита роли обычно меньше.
pub const CAPABILITY_LIMIT: u32 = 800;

/// Разделитель блоков и инструкций в system (`render_system`), байты.
const SEP: u32 = 2;

/// Ошибка сборки префикса.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PrefixError {
    /// Два инструмента с одним именем: порядок в префиксе был бы неоднозначен, а
    /// провайдер отверг бы запрос.
    #[error("инструмент `{0}` передан дважды")]
    DuplicateTool(String),
}

/// Входит ли overlay режима в [`role_limit`]: у top small нет — Core входит в 800 по
/// приложению A, overlay — собственный слот 500 (PRM-008, «500 на слот»); у top
/// standard и full — да (часть 02, §4: блоки 2–5 вместе с `<env>`), у субагентов — да.
fn overlay_in_role_limit(role: RunRole, tier: Tier) -> bool {
    !(role == RunRole::Top && tier == Tier::Small)
}

/// Инструкции capability с местом `target` и непустым текстом.
fn instructions_of(
    caps: &[Capability],
    target: InstructionsTarget,
) -> impl Iterator<Item = (&Capability, &str)> {
    caps.iter()
        .filter(move |c| c.instructions_target == target)
        .filter_map(|c| c.instructions.as_deref().map(|i| (c, i)))
        .filter(|(_, i)| !i.trim().is_empty())
}

/// Инструкции capability (блок 2 после Core, D21) в пределах `budget` байт.
///
/// Инструкции — переменный текст: считаются верхней оценкой (байты, `upper_tokens`) с
/// разделителем. Берутся по порядку `caps` целиком; не помещающаяся отбрасывается с
/// `warn`, следующие ещё пробуются, — результат детерминирован. У top small инструкции
/// не входят в system вовсе: они дописываются к описанию инструмента capability
/// ([`small_instructions`], R1-C1 D93). Инструкции `FirstTool` (каталог скиллов) в system
/// не идут никогда ([`first_tool_instructions`], R1-C2 D117). Возвращает текст блока 2 и
/// занятые байты.
fn core_block(setup: &RunSetup, base: &str, caps: &[Capability], budget: u32) -> (String, u32) {
    let mut core = base.to_owned();
    let mut used = 0u32;
    let instructions =
        instructions_of(caps, InstructionsTarget::System).map(|(c, i)| (c.name.as_str(), i));
    for (name, text) in instructions {
        if setup.role == RunRole::Top && setup.tier == Tier::Small {
            // R1-C1 D93: на top small — в описании инструмента ([`small_instructions`]).
            continue;
        }
        let cost = SEP.saturating_add(upper_tokens(text));
        if used.saturating_add(cost) > budget {
            tracing::warn!(
                capability = name,
                bytes = text.len(),
                budget,
                used,
                "инструкции capability не помещаются в лимит промпта роли и опущены"
            );
            continue;
        }
        used += cost;
        core.push_str("\n\n");
        core.push_str(text);
    }
    (core, used)
}

/// Инструкции capability на top small (R1-C1 D93, Carry 1): дописываются к описанию
/// первого по имени инструмента этой capability из набора run (`tools` уже отсортированы
/// по имени) через пустую строку, а не в system. Инструмента capability в наборе нет —
/// инструкции опущены. Если оценка [`approx_tokens`] описаний (`render_tools`) с ними
/// выходит за слот Tools окна ([`ContextBudget::for_context`]`(n_ctx).tools`; у окна
/// 64k+ слота нет — без проверки), инструкции опускаются с `warn`. Capability берутся по
/// порядку, каждая проверяется поверх уже принятых: результат детерминирован. Инструкции
/// `FirstTool` здесь не участвуют ([`first_tool_instructions`]): их инструмент на small
/// обычно не выдаётся, и это не повод для `warn` в каждом run (R1-C2 D117).
fn small_instructions(setup: &RunSetup, tools: &mut [ToolSchema], caps: &[Capability]) {
    let slot = ContextBudget::for_context(setup.n_ctx).tools;
    for (c, text) in instructions_of(caps, InstructionsTarget::System) {
        let Some(i) = first_tool_of(tools, c) else {
            tracing::warn!(
                capability = %c.name,
                "инструкции capability на top small опущены: её инструментов нет в наборе run"
            );
            continue;
        };
        let before = tools[i].description.clone();
        tools[i].description = format!("{before}\n\n{text}");
        if let Some(slot) = slot {
            let used = approx_tokens(&render_tools(&PromptBlocks {
                tools: tools.to_vec(),
                ..PromptBlocks::default()
            }));
            if used > slot {
                tracing::warn!(
                    capability = %c.name,
                    used,
                    slot,
                    "инструкции capability не помещаются в слот описаний инструментов и опущены"
                );
                tools[i].description = before;
            }
        }
    }
}

/// Индекс первого по имени инструмента capability `c` в наборе run (`tools` отсортированы).
fn first_tool_of(tools: &[ToolSchema], c: &Capability) -> Option<usize> {
    let names: Vec<&str> = c
        .tools
        .iter()
        .map(|t| t.spec().schema.name.as_str())
        .collect();
    tools.iter().position(|t| names.contains(&t.name.as_str()))
}

/// Инструкции `FirstTool` (R1-C2 D117) на любом тире: каталог скиллов дописывается к
/// описанию первого по имени инструмента capability (`activate_skill`) через пустую
/// строку — в ограждении `<skill_catalog>` и в своей колонке окна
/// [`ContextBudget::catalog`] ([`crate::skills::fit_catalog`]: полный вид, имена через
/// запятую, обрезка с конца). Инструмента в наборе нет (tier small, роль без него) —
/// инструкции молча опускаются: так задумано, `warn` в каждом run не нужен.
fn first_tool_instructions(setup: &RunSetup, tools: &mut [ToolSchema], caps: &[Capability]) {
    let budget = ContextBudget::for_context(setup.n_ctx).catalog;
    for (c, text) in instructions_of(caps, InstructionsTarget::FirstTool) {
        let Some(i) = first_tool_of(tools, c) else {
            tracing::debug!(capability = %c.name, "инструмента capability нет в наборе run: каталог не нужен");
            continue;
        };
        let catalog = crate::skills::fit_catalog(text, budget);
        let before = &tools[i].description;
        tools[i].description = format!("{before}\n\n{catalog}");
    }
}

/// Замораживает префикс run.
///
/// Core роли + инструкции capability (блок 2), адаптер `""` (PRM-009), overlay режима
/// (блок 4), `AGENTS.md` (блок 5) после [`escape_untrusted`] и обрезки по D22; tools
/// отсортированы по имени, повтор имени — [`PrefixError::DuplicateTool`]; инструкции
/// `FirstTool` (каталог скиллов) — в описании инструмента capability (D117).
///
/// Лимит роли ([`role_limit`], решение контроллера: блоки 2–5 вместе с резервом
/// [`ENV_LIMIT`] у top standard и full и с overlay, кроме top small) делится по
/// приоритету части 02, §4: сначала фиксированные тексты приложения A (Core, overlay —
/// оценка [`approx_tokens`], точный счёт — CI, PRM-007), затем инструкции capability (не
/// больше [`CAPABILITY_LIMIT`]), затем `AGENTS.md` ([`agents_md_budget`]). Переменный
/// текст (инструкции, `AGENTS.md`) считается верхней оценкой — байтами, поэтому итог
/// при любом вводе не выходит за лимит, если в него укладываются фиксированные тексты.
/// Worker и orchestrator `AGENTS.md` не получают (N-07).
pub fn freeze(
    setup: &RunSetup,
    tools: &[ToolSchema],
    caps: &[Capability],
    agents_md: Option<&str>,
) -> Result<FrozenPrefix, PrefixError> {
    let mut tools = tools.to_vec();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(w) = tools.windows(2).find(|w| w[0].name == w[1].name) {
        return Err(PrefixError::DuplicateTool(w[0].name.clone()));
    }
    let (role, tier) = (setup.role, setup.tier);
    let limit = role_limit(role, tier);
    // Полный Core почти исчерпывает 800 токенов. При наличии правил
    // доверенного проекта оставляем им место, не меняя остальные префиксы.
    let (base, core_reserve) = if setup.operator_only(&tools) {
        (crate::prompt::TOP_OPERATOR, 0)
    } else if role == RunRole::Top
        && tier == Tier::Small
        && agents_md.is_some_and(|s| !s.trim_end().is_empty())
    {
        (TOP_PROJECT, TOP_PROJECT_LIMIT)
    } else {
        (role_core(role), 0)
    };
    let overlay = setup
        .work_mode
        .map(mode_overlay)
        .unwrap_or_default()
        .to_string();
    // Фиксированные блоки, входящие в лимит, с разделителями между ними.
    let fixed = approx_tokens(&render_system(&PromptBlocks {
        core: base.to_owned(),
        overlay: if overlay_in_role_limit(role, tier) {
            overlay.clone()
        } else {
            String::new()
        },
        ..PromptBlocks::default()
    }));
    let fixed = fixed.max(core_reserve);
    let reserve = if env_in_role_limit(role, tier) {
        ENV_LIMIT
    } else {
        0
    };
    if fixed.saturating_add(reserve) > limit {
        // Фиксированные тексты проверяет CI-счётчик (PRM-007); оценка байты / 4 их
        // завышает, поэтому здесь только `debug`.
        tracing::debug!(fixed, limit, "оценка фиксированных блоков выше лимита роли");
    }
    first_tool_instructions(setup, &mut tools, caps);
    let tool_docs = if setup.context.tool_search
        && role == RunRole::Top
        && tier != Tier::Small
        && setup.n_ctx >= 32768
    {
        crate::tool_search::prepare(&mut tools)
    } else {
        if setup.context.tool_search {
            tools.retain(|t| t.name != crate::TOOL_SEARCH);
        }
        Vec::new()
    };
    if role == RunRole::Top && tier == Tier::Small {
        small_instructions(setup, &mut tools, caps);
    }
    let caps_budget = limit
        .saturating_sub(fixed)
        .saturating_sub(reserve)
        .min(CAPABILITY_LIMIT);
    let (core, caps_used) = core_block(setup, base, caps, caps_budget);
    let mut blocks = PromptBlocks {
        tools,
        core,
        adapter: String::new(),
        overlay,
        agents_md: String::new(),
    };
    if let Some(text) = agents_md {
        if role != RunRole::Top {
            tracing::debug!("AGENTS.md не передаётся субагенту (N-07)");
        } else {
            // Разделитель перед блоком 5 — тоже в счёт.
            let taken = fixed.saturating_add(caps_used).saturating_add(SEP);
            let budget = agents_md_budget(role, tier, taken);
            if let Some(fitted) = fit_agents_md(text, budget) {
                blocks.agents_md = fitted;
            }
        }
    }
    let system = render_system(&blocks);
    let block_hashes = BlockHashes {
        tools: hex(&render_tools(&blocks)),
        core: hex(&blocks.core),
        adapter: hex(&blocks.adapter),
        overlay: hex(&blocks.overlay),
        agents_md: hex(&blocks.agents_md),
    };
    Ok(FrozenPrefix {
        system,
        tool_docs,
        prior_answers: Vec::new(),
        sizes: Some(BlockSizes::of(&blocks)),
        prefix_hash: prefix_hash(&blocks),
        tools: blocks.tools,
        blocks: block_hashes,
        prompt_version: PROMPT_VERSION.to_string(),
        texts_hash: prompt_texts_hash(),
    })
}

/// [`freeze`] по инструментам run (R1-C1 D94): описания — из `Tool::spec`, хэш текстов —
/// [`crate::prompt_texts_hash_for`] с текстами инструментов (`Tool::texts`).
pub fn freeze_for(
    setup: &RunSetup,
    tools: &[std::sync::Arc<dyn za_core::Tool>],
    caps: &[Capability],
    agents_md: Option<&str>,
) -> Result<FrozenPrefix, PrefixError> {
    let schemas: Vec<ToolSchema> = tools.iter().map(|t| t.spec().schema.clone()).collect();
    let mut f = freeze(setup, &schemas, caps, agents_md)?;
    f.texts_hash = crate::prompt::prompt_texts_hash_for(tools);
    Ok(f)
}

/// Блок 6 (D24): `<env>`, затем `<memory>…</memory>` при непустом тексте памяти (не из
/// одних пробельных символов), затем задача.
///
/// Текст памяти — дайджест шага 0 и подсказка к задаче в одном бюджете (R1-M D140), уже
/// очищенные и замаскированные эффектами памяти; данные (MEM-006), экранируются
/// [`escape_untrusted`]. Тег — `<memory>` без атрибутов: его ищет разбор первого сообщения
/// снимка v1 (`resume`); атрибуты `source`, `kind` — только у добавочных блоков
/// ([`crate::memory_block`]). `task` —
/// текст задачи top или готовый блок `<task>` субагента (уже экранирован
/// `render_task`) и вставляется как есть.
pub fn first_message(env: &EnvInfo, memory: Option<&str>, task: &str) -> String {
    first_message_with(env, None, memory, task)
}

/// Блок `<grants>` (R1-C1 D78): `text` — [`crate::grants_text`] (пути уже экранированы).
pub fn grants_block(text: &str) -> String {
    format!("<grants>\n{text}\n</grants>")
}

/// [`first_message`] с блоком `<grants>` после `<env>` (D78, у top): `grants` — текст
/// [`crate::grants_text`] без тегов. Worker и orchestrator получают гранты в слоте
/// `<grants>` своего `<task>` (`render_task`), поэтому им `None`.
pub fn first_message_with(
    env: &EnvInfo,
    grants: Option<&str>,
    memory: Option<&str>,
    task: &str,
) -> String {
    let mut out = render_env(env);
    if let Some(g) = grants {
        out.push_str("\n\n");
        out.push_str(&grants_block(g));
    }
    out.push_str("\n\n");
    out.push_str(&task_with_memory(memory, task));
    out
}

/// Текущие подсказки относятся только к последней реплике пользователя.
pub(crate) fn task_with_memory(memory: Option<&str>, task: &str) -> String {
    let mut out = String::new();
    if let Some(m) = memory.filter(|m| !m.trim().is_empty()) {
        out.push_str("<memory>\n");
        out.push_str(&escape_untrusted(m));
        out.push_str("\n</memory>\n\n");
    }
    out.push_str(task);
    out
}

/// Параметры одного хода.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnOptions {
    pub tool_choice: ToolChoice,
    pub sampling: Sampling,
    pub max_output_tokens: Option<u32>,
    /// `None` — `setup.reasoning`.
    pub reasoning: Option<ReasoningMode>,
}

/// Запрос хода с замороженным префиксом. Проекция таблиц меняет только копию
/// истории для модели, если инструмент попал в замороженный набор.
/// `cache_key = Some(project_id)` (MDL-022).
pub fn build_request(
    frozen: &FrozenPrefix,
    setup: &RunSetup,
    conv: &Conversation,
    opts: &TurnOptions,
) -> ChatRequest {
    ChatRequest {
        images: Default::default(),
        system: frozen.system.clone(),
        tools: frozen.tools.clone(),
        messages: if setup.context.previews_replies()
            && frozen
                .tools
                .iter()
                .any(|t| t.name == crate::READ_TABLE_TOOL)
        {
            let mut view = crate::tables::project(conv.messages(), &setup.context);
            if setup.context.dialogue_history
                && matches!(opts.tool_choice, ToolChoice::Auto | ToolChoice::Required)
            {
                crate::tables::preview_answers(&mut view, &frozen.prior_answers);
            }
            view
        } else {
            conv.messages().to_vec()
        },
        tool_choice: opts.tool_choice.clone(),
        max_output_tokens: opts.max_output_tokens,
        sampling: opts.sampling.clone(),
        reasoning: opts
            .reasoning
            .clone()
            .unwrap_or_else(|| setup.reasoning.clone()),
        cache_key: Some(setup.project_id.clone()),
    }
}

/// Метка формата хэша запроса; смена формата не совпадёт со старыми квитанциями.
const REQUEST_FORMAT_TAG: &[u8] = b"za-request-v1\0";

/// BLAKE3 hex запроса (D7): метка `za-request-v1\0`, затем канонический JSON
/// `ChatRequest` (`canonical_json`, как у блобов истории и `render_tools`).
///
/// Хэш входит в аргументы эффекта модели и сверяется при реплее, поэтому зависит
/// только от канонического JSON, а не от отладочного вида. Все поля `ChatRequest`
/// сериализуемы (строковые ключи, без своих `Serialize` с ошибкой), так что ошибка
/// `serde_json` на практике не возникает; если возникнет — она возвращается, а не
/// подменяется другим представлением.
pub fn request_hash(req: &ChatRequest) -> Result<String, serde_json::Error> {
    request_signature(req).map(|(hash, _)| hash)
}

/// Длина относится к тем же каноническим байтам запроса, что входят в хэш.
pub(crate) fn request_signature(req: &ChatRequest) -> Result<(String, usize), serde_json::Error> {
    let canon = canonical_json(&serde_json::to_value(req)?);
    let mut h = blake3::Hasher::new();
    h.update(REQUEST_FORMAT_TAG);
    h.update(canon.as_bytes());
    Ok((h.finalize().to_hex().to_string(), canon.len()))
}
