//! Контекст модели (R1-B2): бюджеты окна, лимит вывода хода, раздел `[context]`,
//! счётчик токенов, защита от тихой обрезки, вводы пользователя (CTX-008…016,
//! D40–D43, D65, D66).
//!
//! [`ContextBudget`] — строка таблицы 2.3 части 02 по `n_ctx` (D40). [`output_plan`] —
//! лимит вывода хода с бюджетом мышления: рассуждение у llama.cpp входит в
//! `max_tokens`, поэтому лимит не меньше бюджета мышления и запаса на ответ. Этот же
//! лимит — «резерв» в порогах удаления старых результатов и компакции (одна мера
//! `оценка + резерв`, D43, D45, D46).
//!
//! [`ContextMeter`] считает токены запроса (D41): база — `usage.input + usage.output`
//! последнего успешного хода, дельта — сообщения после базы, точно через
//! `ModelPort::count_tokens` или оценкой байты / 4 вверх. Оценку на границе шага
//! получает эффект `context` драйвера (D42), поэтому реплей принимает те же решения.
//!
//! [`spill`] выгружает большой вывод инструмента в файл (D44), [`prune`] удаляет старые
//! результаты инструментов из истории (D45), [`compact`] сжимает историю пилой: сводка,
//! хвост и рецитация (D46–D50).

mod compact;
mod prune;
mod spill;

pub(crate) use compact::{
    CLIPPED, MEMORY_BEFORE_EFFECT, NO_USER_MESSAGES, RECITATION, RECITE_IN_TAIL, recite_task,
    rubric_tokens, text_samples as compact_text_samples,
};
pub use compact::{COMPACT_RUBRIC, CompactInput, Compacted, compact, summary_block};
pub use prune::prune;
pub(crate) use prune::{prune_boundary, prune_candidates};
pub(crate) use spill::{
    DIGEST_POINTER as SPILL_DIGEST_POINTER, NOT_SAVED as SPILL_NOT_SAVED, OMITTED as SPILL_OMITTED,
    SEARCH as SPILL_SEARCH, cut as spill_cut, digest_view, spill_path, write_spill,
};
pub use spill::{SPILL_DIR, SpillCfg, SpillResult, spill, spill_limit_bytes, spill_name};

use serde::{Deserialize, Serialize};
use za_llm::{
    ChatRequest, EndpointId, Message, ModelPort, Part, PromptBlocks, ReasoningMode, Usage,
    render_tools,
};
use za_protocol::{BlobHash, Tier, canonical_json};

use crate::memory::memory_budget;
use crate::prompt::approx_tokens;

// ---- Бюджеты окна (D40) ----

/// Бюджеты окна модели, токены: строка таблицы 2.3 части 02 (D40).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    pub n_ctx: u32,
    /// Промпт (блоки 2–5 с `AGENTS.md`).
    pub prompt: u32,
    /// Описания инструментов; `None` — «по запросу» (64k+).
    pub tools: Option<u32>,
    /// Описания инструментов ZeroAIMemory, отдельно от нативных инструментов (D166).
    pub memory_tools: u32,
    /// Снимок памяти: [`memory_budget`].
    pub memory: u32,
    pub output_reserve: u32,
    pub compaction_reserve: u32,
    /// Каталог скиллов в описании `activate_skill` (R1-C2 D117): своя колонка, а не
    /// остаток слота Tools — нативные, встроенные и веб занимают слот 16k уже без каталога.
    /// Значения по умолчанию нет (m2 ревью задачи 13): колонка зависит от окна, и запись
    /// без поля — ошибка разбора, а не 1500 на любом окне. Бюджет не хранится — он
    /// строится [`ContextBudget::for_context`] по `n_ctx`.
    pub catalog: u32,
}

/// Потолок каталога скиллов на окне 64k+, токены (D117).
pub const CATALOG_LIMIT: u32 = 1500;

impl ContextBudget {
    /// Строка таблицы 2.3 по `n_ctx` (D40): меньше 16384 — 8k; меньше 32768 — 16k;
    /// меньше 65536 — 32k; иначе 64k+. `memory` — [`memory_budget`] (не дубль). Каталог
    /// скиллов (D117): 16k — 300, 32k — 600, 64k+ — [`CATALOG_LIMIT`]; у окна 8k (там
    /// тир small, `activate_skill` и каталога нет — он виден только при `--tier
    /// standard`) — как у 16k.
    ///
    /// Примечание к строкам 8k и 16k (R1-C2 D169): слот Tools 550 и 800 рассчитан на набор
    /// tier small, и рантайм читает его только у small (`small_instructions`). Набор
    /// standard на окне 16k бывает только по `--tier`: его пределы CI — по частям
    /// (`standard_tools_cases`): описания без каталога не больше 1700 на 16k и 32k
    /// (`STANDARD_TOOLS_LIMIT`; слот окна 32k, 1500, по осторожной оценке уже превышен),
    /// каталог — не больше колонки окна; резерв вывода хода standard на 16k — 5120 (D40),
    /// рабочая часть окна ≈ 9,7k.
    pub fn for_context(n_ctx: u32) -> ContextBudget {
        let (prompt, tools, output_reserve, compaction_reserve, catalog) = if n_ctx < 16_384 {
            (800, Some(550), 1000, 1000, 300)
        } else if n_ctx < 32_768 {
            (900, Some(800), 2000, 1500, 300)
        } else if n_ctx < 65_536 {
            (2000, Some(1500), 4000, 3000, 600)
        } else {
            (3000, None, 8000, 6000, CATALOG_LIMIT)
        };
        ContextBudget {
            n_ctx,
            prompt,
            tools,
            memory: memory_budget(n_ctx),
            memory_tools: match n_ctx {
                ..16_384 => 100,
                16_384..32_768 => 150,
                32_768..65_536 => 300,
                _ => 500,
            },
            output_reserve,
            compaction_reserve,
            catalog,
        }
    }
}

/// Запас на ответ сверх бюджета мышления (D40): как `ANSWER_RESERVE` коннектора
/// Anthropic.
pub const ANSWER_RESERVE: u32 = 1024;
/// Бюджет мышления `ReasoningMode::Default` (D40): уровень `High`.
const DEFAULT_THINKING: u32 = 16_384;
/// Нижняя граница потолка мышления (D40).
const MIN_THINKING_CAP: u32 = 1024;

/// Бюджет мышления режима (D40): `Off` — 0, `Effort(e)` — `e.budget_tokens()`,
/// `Budget(n)` — n, `Default` — 16384.
pub fn thinking_budget(r: &ReasoningMode) -> u32 {
    match r {
        ReasoningMode::Off => 0,
        ReasoningMode::Effort(e) => e.budget_tokens(),
        ReasoningMode::Budget(n) => *n,
        ReasoningMode::Default => DEFAULT_THINKING,
    }
}

/// Лимит вывода хода (D40).
#[derive(Clone, Debug, PartialEq)]
pub struct OutputPlan {
    pub max_output_tokens: u32,
    /// `Some(Budget(cap))` — бюджет мышления режима run выше потолка, ход идёт с ним;
    /// `None` — режим run как есть.
    pub reasoning: Option<ReasoningMode>,
}

/// Лимит вывода хода (D40): `think = thinking_budget(r)`, потолок
/// `cap = max(1024, n_ctx / 4)`; `think > cap` — ход с `Budget(cap)`;
/// `max_output_tokens = output_reserve` при `think == 0`, иначе
/// `max(output_reserve, think + ANSWER_RESERVE)`.
pub fn output_plan(b: &ContextBudget, r: &ReasoningMode) -> OutputPlan {
    let mut think = thinking_budget(r);
    let cap = MIN_THINKING_CAP.max(b.n_ctx / 4);
    let mut reasoning = None;
    if think > cap {
        think = cap;
        reasoning = Some(ReasoningMode::Budget(cap));
    }
    let max_output_tokens = if think == 0 {
        b.output_reserve
    } else {
        b.output_reserve.max(think.saturating_add(ANSWER_RESERVE))
    };
    OutputPlan {
        max_output_tokens,
        reasoning,
    }
}

// ---- Раздел [context] (D65) ----

/// Раздел `[context]` конфигурации (D65); замораживается на run в `RunSetup.context`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextConfig {
    /// Тир run; `None` — по `n_ctx`. Флаг `--tier` важнее.
    pub tier: Option<Tier>,
    /// Порог компакции, доля окна (0,70–0,80).
    pub compact_at: f32,
    /// Порог удаления старых результатов, доля окна (больше 0 и меньше `compact_at`).
    pub prune_at: f32,
    /// Лимит выгрузки вывода инструмента, доля окна (0,15–0,20).
    pub spill_share: f32,
    /// Предпросмотр числовых CSV в ответах на ask_user с чтением по диапазону.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub table_replies: bool,
    /// Предпросмотр явно выделенного блока текста в ответе на ask_user.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub text_replies: bool,
    /// Предпросмотр непрерывного журнала с метками времени и уровнем события.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub log_replies: bool,
    /// Давние длинные результаты read доступны по строкам в текущем разговоре.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_history: bool,
    /// Предпросмотр давних ответов в восстановленной истории разговора.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dialogue_history: bool,
    /// Сокращать справку инструментов с поиском по исходным описаниям.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tool_search: bool,
}

impl Default for ContextConfig {
    fn default() -> Self {
        ContextConfig {
            tier: None,
            compact_at: 0.75,
            prune_at: 0.65,
            spill_share: 0.15,
            table_replies: false,
            text_replies: false,
            log_replies: false,
            read_history: false,
            dialogue_history: false,
            tool_search: false,
        }
    }
}

/// Значение `[context]` вне допустимого диапазона.
#[derive(Debug, thiserror::Error)]
#[error("context.{field}: {value} вне диапазона {range}")]
pub struct ContextConfigError {
    pub field: &'static str,
    pub value: String,
    pub range: &'static str,
}

impl ContextConfig {
    pub fn previews_replies(&self) -> bool {
        self.table_replies
            || self.text_replies
            || self.log_replies
            || self.read_history
            || self.dialogue_history
    }

    /// Диапазоны D65: `compact_at` 0,70–0,80, `spill_share` 0,15–0,20, `prune_at`
    /// больше 0 и меньше `compact_at`. NaN — вне любого диапазона.
    pub fn validate(&self) -> Result<(), ContextConfigError> {
        let err = |field, value: f32, range| ContextConfigError {
            field,
            value: value.to_string(),
            range,
        };
        if !(0.70..=0.80).contains(&self.compact_at) {
            return Err(err("compact_at", self.compact_at, "0.70–0.80"));
        }
        if !(0.15..=0.20).contains(&self.spill_share) {
            return Err(err("spill_share", self.spill_share, "0.15–0.20"));
        }
        if !(self.prune_at > 0.0 && self.prune_at < self.compact_at) {
            return Err(err(
                "prune_at",
                self.prune_at,
                "больше 0 и меньше compact_at",
            ));
        }
        Ok(())
    }
}

// ---- Счётчик (D41) ----

/// Оценка токенов запроса: `exact` — все части посчитаны токенизатором модели.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    pub tokens: u32,
    pub exact: bool,
    /// Доля рассуждений модели в `tokens`: рассуждение базы и частей `Reasoning`
    /// посчитанных сообщений (байты / 4). Шаблоны llama.cpp выбрасывают прошлое
    /// рассуждение, поэтому `tokens − reasoning` — нижняя оценка для D43. У квитанций
    /// задачи 1 поля нет — 0.
    #[serde(default)]
    pub reasoning: u32,
}

impl Estimate {
    /// Нижняя оценка запроса (D43): без рассуждений прошлых ходов.
    pub fn floor(&self) -> u32 {
        self.tokens.saturating_sub(self.reasoning)
    }
}

/// Токенов шаблона чата на сообщение (D41): приближение, `/apply-template` не
/// используется.
pub(crate) const TEMPLATE_TOKENS: u64 = 4;
/// Оценка запроса, выше которой проверяется тихая обрезка (D43).
const TRUNCATION_MIN_ESTIMATE: u32 = 1024;

/// Счётчик контекста run (D41, D43); входит в снимок (D66).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextMeter {
    /// Сообщений истории, покрытых базой.
    pub base_len: usize,
    /// `usage.input + usage.output` последнего успешного хода; `None` — базы нет.
    pub base_tokens: Option<u64>,
    /// Рассуждение в базе: `usage.reasoning`, а без него — байты / 4 частей
    /// `Reasoning` ответа хода (D43: нижняя оценка).
    pub base_reasoning: u64,
    /// Оценка последнего запроса хода (для D43).
    pub last_estimate: Option<u32>,
    /// Нижняя оценка последнего запроса хода — без рассуждений ([`Estimate::floor`]);
    /// с ней сравнивает детектор обрезки (D43). `None` — снимок задачи 1: берётся
    /// `last_estimate`.
    pub last_floor: Option<u32>,
    /// D43: компакция на ближайшей границе; ход последней компакции по подозрению на обрезку.
    pub compact_pending: bool,
    pub truncation_turn: Option<u32>,
    /// D70.
    pub suppressed: bool,
    /// Для старых снимков остаётся false, чтобы воспроизвести границу
    /// шага тем же способом, которым считался записанный эффект context.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_previews: bool,
    /// Keep human answers available for compaction. Old snapshots replay the
    /// original pruning policy, including its recorded context effects.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_answers: bool,
}

impl ContextMeter {
    /// База после успешного хода: `input + output` и длина истории после фиксации хода.
    /// `usage.input == 0` (провайдер не сообщил расход) — базы нет.
    pub fn after_turn(&mut self, history_len: usize, usage: &Usage) {
        self.after_reply(history_len, usage, None);
    }

    /// [`ContextMeter::after_turn`] с ответом хода: рассуждение базы — `usage.reasoning`
    /// (не больше `output`), а если провайдер его не сообщил — байты / 4 частей
    /// `Reasoning` ответа.
    pub fn after_reply(&mut self, history_len: usize, usage: &Usage, reply: Option<&Message>) {
        if usage.input == 0 {
            self.reset();
            return;
        }
        self.base_len = history_len;
        self.base_tokens = Some(usage.input.saturating_add(usage.output));
        self.base_reasoning = if usage.reasoning > 0 {
            usage.reasoning.min(usage.output)
        } else {
            reply.map_or(0, reasoning_tokens)
        };
    }

    /// После переписывания истории (удаление, компакция): базы нет.
    pub fn reset(&mut self) {
        self.base_len = 0;
        self.base_tokens = None;
        self.base_reasoning = 0;
    }

    /// Оценка запроса (D41): с базой — база плюс сообщения после неё; без базы —
    /// system, `render_tools` и все сообщения. Сообщение — текст [`message_text`] и 4
    /// токена шаблона. Счёт — `model.count_tokens`; первый отказ счётчика переводит
    /// остаток на оценку байты / 4 вверх (`exact = false`), без новых запросов.
    pub async fn estimate(
        &self,
        req: &ChatRequest,
        model: &dyn ModelPort,
        ep: &EndpointId,
    ) -> Estimate {
        let mut c = Counter {
            model,
            ep,
            live: true,
            exact: true,
        };
        let base = self
            .base_tokens
            .filter(|_| self.base_len <= req.messages.len());
        let mut reasoning = 0u64;
        let (mut total, msgs) = match base {
            Some(b) => {
                reasoning = self.base_reasoning.min(b);
                (b, &req.messages[self.base_len..])
            }
            None => {
                let tools = render_tools(&PromptBlocks {
                    tools: req.tools.clone(),
                    ..PromptBlocks::default()
                });
                let head = c.count(&req.system).await + c.count(&tools).await;
                (head, &req.messages[..])
            }
        };
        for m in msgs {
            total = total
                .saturating_add(c.count(&message_text(m)).await)
                .saturating_add(TEMPLATE_TOKENS);
            reasoning = reasoning.saturating_add(reasoning_tokens(m));
        }
        let tokens = u32::try_from(total).unwrap_or(u32::MAX);
        Estimate {
            tokens,
            exact: c.exact,
            reasoning: u32::try_from(reasoning).unwrap_or(u32::MAX).min(tokens),
        }
    }
}

/// Счёт текстов одной оценки.
struct Counter<'a> {
    model: &'a dyn ModelPort,
    ep: &'a EndpointId,
    /// Счётчик модели ещё не отказал в этой оценке.
    live: bool,
    exact: bool,
}

impl Counter<'_> {
    async fn count(&mut self, text: &str) -> u64 {
        if text.is_empty() {
            return 0;
        }
        if self.live {
            match self.model.count_tokens(self.ep, text).await {
                Some(n) => return u64::from(n),
                None => {
                    self.live = false;
                    self.exact = false;
                }
            }
        }
        u64::from(approx_tokens(text))
    }
}

/// Текст сообщения для счёта (D41): тексты частей (и рассуждения), `content`
/// результатов, имя и канонический JSON аргументов вызовов — через `\n`.
pub(crate) fn message_text(m: &Message) -> String {
    let mut parts = Vec::with_capacity(m.parts.len());
    for p in &m.parts {
        match p {
            Part::Text(t) => parts.push(t.clone()),
            Part::Reasoning { text, .. } => parts.push(text.clone()),
            Part::ToolCall(c) => {
                parts.push(c.name.clone());
                parts.push(canonical_json(&c.arguments));
            }
            Part::ToolResult { content, .. } => parts.push(content.clone()),
        }
    }
    parts.join("\n")
}

/// Рассуждение сообщения: байты / 4 вверх частей `Reasoning`.
fn reasoning_tokens(m: &Message) -> u64 {
    m.parts
        .iter()
        .map(|p| match p {
            Part::Reasoning { text, .. } => u64::from(approx_tokens(text)),
            _ => 0,
        })
        .sum()
}

/// D43: подозрение на тихую обрезку — оценка запроса больше 1024 и расход меньше
/// половины оценки; `input == 0` (расход неизвестен) — `false`.
pub fn truncation_suspected(estimate: u32, input: u64) -> bool {
    input > 0 && estimate > TRUNCATION_MIN_ESTIMATE && input.saturating_mul(2) < u64::from(estimate)
}

// ---- Вводы пользователя (D66) ----

/// D66: ввод пользователя (вход и `correct`) в порядке поступления.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserInput {
    /// Блоб текста после `escape_untrusted`, без обёртки `control`.
    pub text: BlobHash,
    pub correct: bool,
    /// Индекс сообщения в текущей истории; `None` — вне истории (после компакции).
    pub at: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_llm::ToolCall;

    #[test]
    fn message_text_joins_parts() {
        let m = Message {
            role: za_llm::Role::Assistant,
            parts: vec![
                Part::Text("t".into()),
                Part::ToolCall(ToolCall {
                    id: "c".into(),
                    name: "read".into(),
                    arguments: serde_json::json!({"b": 1, "a": 2}),
                    raw_arguments: None,
                }),
                Part::ToolResult {
                    call_id: "c".into(),
                    content: "r".into(),
                    is_error: false,
                },
            ],
        };
        assert_eq!(message_text(&m), "t\nread\n{\"a\":2,\"b\":1}\nr");
    }

    #[test]
    fn budget_tokens_cap_applies_to_explicit_budget() {
        let b = ContextBudget::for_context(8192);
        assert_eq!(
            output_plan(&b, &ReasoningMode::Budget(5000)),
            OutputPlan {
                max_output_tokens: 3072,
                reasoning: Some(ReasoningMode::Budget(2048))
            }
        );
        assert_eq!(thinking_budget(&ReasoningMode::Default), 16_384);
    }

    #[test]
    fn nan_is_out_of_range() {
        let c = ContextConfig {
            prune_at: f32::NAN,
            ..ContextConfig::default()
        };
        assert_eq!(c.validate().unwrap_err().field, "prune_at");
    }
}
