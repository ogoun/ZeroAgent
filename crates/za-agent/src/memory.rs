//! Память в цикле (R1-M D138, D140, D142, D161, D168, D169): эффекты чтения памяти, их
//! бюджеты и разметка текста памяти в истории.
//!
//! Порт памяти живёт в `za-core` ([`za_core::memory`]) и реэкспортируется здесь: тесты и
//! бинарник берут его из `za_agent`, как до переноса. Внешнее значение входит в цикл
//! только эффектом (D9): ответ порта до квитанции очищается от невидимых символов
//! (`Clean::Untrusted`) и проходит маску процесса — ту же, что результаты инструментов и
//! файл инструкций (D90, fix-1 R1-M). Квитанция уже без секретов; при реплее текст берётся
//! из неё. Экранирует текст разметка: блок первого сообщения ([`crate::first_message_with`])
//! и добавочные блоки [`memory_block`].
//!
//! Ключи эффектов не зависят от уровня памяти (D50): эффекты пишутся и при `NoMemory`.
//!
//! Режим идей укладки (D169, I3 ревью задачи 4): чтения получают последний признак run
//! (`MemoryState.ideas`) аргументом порта, но не аргументом эффекта — аргументы прежних
//! эффектов не меняются (D161), а признак при реплее и так выводится из журнала.

use std::sync::Arc;

use serde_json::{Value, json};
use za_core::text::{Clean, clean_invisible};
use za_core::{EffectError, EffectSpec, RunCtx};
use za_protocol::EffectClass;
use za_secrets::SecretMasker;

pub use za_core::memory::{
    CommandNote, IdeasSignal, MemoryLevel, MemoryPort, NoMemory, NoteOutcome, POST_TOOL_EVENT,
    PROMPT_EVENT, Recall, RecallReply, SessionNote, memory_budget,
};

use crate::prompt::{approx_tokens, escape_untrusted};

/// Имя эффекта снимка памяти шага 0 (D24, D140).
pub(crate) const SNAPSHOT_EFFECT: &str = "memory.snapshot";
/// Имя эффекта подсказки к вводу пользователя (D142).
pub(crate) const PROMPT_EFFECT: &str = "memory.prompt";
/// Имя эффекта отложенного повтора дайджеста (D140).
pub(crate) const RETRY_EFFECT: &str = "memory.retry";
/// Имя эффекта подсказки к ошибке инструмента (D142).
pub(crate) const TOOL_ERROR_EFFECT: &str = "memory.tool_error";
pub(crate) const DEFERRED: &str =
    "Batch not executed. Consider the memory hint below, then issue any needed calls again.";

/// Вид добавочного блока памяти: подсказка `prompt` и `post_tool` (D142).
pub(crate) const HINT: &str = "hint";
/// Вид добавочного блока памяти: текст отложенного повтора дайджеста (D140).
pub(crate) const DIGEST: &str = "digest";
/// Предел бюджета одной подсказки, токены (D142).
const HINT_MAX: u32 = 300;

/// Добавочный блок памяти `<memory source="zam" kind="…">` (D140, D142): текст памяти —
/// данные (MEM-006), экранируется. Атрибуты — только у добавочных блоков: блок первого
/// сообщения остаётся `<memory>` без атрибутов (его ищет разбор снимка v1, `resume.rs`).
pub fn memory_block(kind: &str, text: &str) -> String {
    format!(
        "<memory source=\"zam\" kind=\"{kind}\">\n{}\n</memory>",
        escape_untrusted(text)
    )
}

/// Образцы обёрток для хэша промптов (D155): правка разметки меняет хэш.
pub(crate) fn text_samples() -> Vec<(&'static str, String)> {
    vec![
        ("runtime/memory.digest", memory_block(DIGEST, "TEXT")),
        ("runtime/memory.hint", memory_block(HINT, "TEXT")),
        ("runtime/memory.deferred", DEFERRED.to_owned()),
    ]
}

/// Бюджет подсказки (D142, D168): `min(b / 2, 300, 2 × b − injected)`; ноль — потолок
/// эпохи исчерпан.
pub(crate) fn hint_budget(b: u32, injected: u32) -> u32 {
    (b / 2)
        .min(HINT_MAX)
        .min(b.saturating_mul(2).saturating_sub(injected))
}

/// Бюджет отложенного повтора дайджеста (D140, D168): бюджет дайджеста `b` в пределах
/// потолка эпохи.
pub(crate) fn retry_budget(b: u32, injected: u32) -> u32 {
    b.min(b.saturating_mul(2).saturating_sub(injected))
}

/// Токены текста памяти, вставленного в историю (оценка D22): счёт потолка эпохи (D168).
pub(crate) fn tokens_of(r: &Recall) -> u32 {
    r.text().map_or(0, approx_tokens)
}

/// Текст памяти до квитанции: невидимые символы уровня `Clean::Untrusted` (D140, SEC-051),
/// затем маска процесса (D90) — после очистки, чтобы невидимый символ внутри секрета маску
/// не обходил.
pub(crate) fn sanitize(r: Recall, masker: Option<&SecretMasker>) -> Recall {
    r.map_text(|t| {
        let clean = clean_invisible(&t, Clean::Untrusted).0.into_owned();
        match masker {
            Some(m) => m.mask(&clean).into_owned(),
            None => clean,
        }
    })
}

/// Чтение памяти — эффект `ReadOnly` с именем `name` и аргументами `args` (D9, D50):
/// `read` выполняется только вживую, при реплее значение — из квитанции. Значение
/// `{text, state, ideas?, task_revs?}`; без метаданных оно совпадает с `Recall::to_value`.
pub(crate) async fn recall_effect<F>(
    ctx: &mut RunCtx,
    name: &str,
    args: Value,
    masker: Option<&SecretMasker>,
    read: F,
) -> Result<RecallReply, EffectError>
where
    F: Future<Output = RecallReply>,
{
    let v = ctx
        .effect(
            EffectSpec {
                class: EffectClass::ReadOnly,
                name: name.into(),
                args,
            },
            move || async move {
                let r = read.await;
                let reply = RecallReply {
                    recall: sanitize(r.recall, masker),
                    ..r
                };
                Ok(reply.to_value())
            },
        )
        .await?;
    Ok(RecallReply::from_value(&v))
}

/// Сверять только квитанции уже разрешённых чтений. Проверка не открывает
/// файл, не выдаёт разрешений на правку и не подтверждает содержание заметки.
pub(crate) struct BeforeHint {
    pub text: String,
    pub checks: Vec<za_core::memory::ReadCheck>,
    pub budget: u32,
}

impl BeforeHint {
    pub fn finish(
        self,
        stamps: &[(String, String)],
        state: &mut crate::state::MemoryState,
    ) -> Option<String> {
        let Self {
            mut text,
            checks,
            budget,
        } = self;
        let old = approx_tokens(&text);
        let mut verdicts = std::collections::BTreeMap::new();
        for c in checks {
            if !valid_check(&c) {
                continue;
            }
            for (target, observed) in stamps {
                if c.target == *target {
                    let matched = verdicts.entry(c.reference.clone()).or_insert(true);
                    *matched &= c.basis == *observed;
                }
            }
        }
        // Совпадение другого файла той же записи не отменяет расхождение.
        // Сначала отозвать заголовки, даже если для пояснения нет места.
        if let Some(hints) = &mut state.file_hints {
            verdicts.retain(|id, matched| {
                if hints.stale(id) && *matched {
                    return false;
                }
                if !*matched {
                    hints.invalidate(id);
                }
                true
            });
        }
        if verdicts.values().any(|ok| !ok) {
            text = text
                .lines()
                .filter(|line| {
                    !za_core::memory::refs_in(line)
                        .iter()
                        .any(|id| verdicts.get(*id) == Some(&false))
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        for matched in [false, true] {
            for (id, _) in verdicts.iter().filter(|(_, ok)| **ok == matched) {
                let info = if matched {
                    "[read matches indexed file version only]"
                } else {
                    "[file changed outside memory index. Recheck old values.]"
                };
                let line = format!("{}{id} {info}", if text.is_empty() { "" } else { "\n" });
                if text.len() + line.len() <= budget as usize * 4 {
                    text.push_str(&line);
                }
            }
        }
        state.inject(approx_tokens(&text).saturating_sub(old));
        (!text.is_empty()).then_some(text)
    }
}

pub(crate) fn valid_check(c: &za_core::memory::ReadCheck) -> bool {
    za_core::memory::refs_in(&c.reference).first().copied() == Some(c.reference.as_str())
        && [&c.target, &c.basis]
            .iter()
            .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Старые квитанции без read_checks дают прежнюю подсказку. Сверка на
/// повторе использует тот же индекс и ту же версию, что в исходном запуске.
pub(crate) async fn before_effect(
    ctx: &mut RunCtx,
    args: Value,
    masker: Option<&SecretMasker>,
    read: impl Future<Output = (Recall, Vec<za_core::memory::ReadCheck>)>,
) -> Result<(Recall, Vec<za_core::memory::ReadCheck>), EffectError> {
    let v = ctx
        .effect(
            EffectSpec {
                class: EffectClass::ReadOnly,
                name: "memory.pre_tool".into(),
                args,
            },
            move || async move {
                let (recall, mut checks) = read.await;
                let mut value = sanitize(recall, masker).to_value();
                checks.retain(valid_check);
                checks.truncate(4);
                if !checks.is_empty() {
                    value["read_checks"] = json!(checks);
                }
                Ok(value)
            },
        )
        .await?;
    Ok((
        Recall::from_value(&v),
        serde_json::from_value(v["read_checks"].clone()).unwrap_or_default(),
    ))
}

/// В ключе обычного снимка остаётся только бюджет. Явное продолжение
/// допускает проверку полной карточки внутри того же эффекта чтения.
pub(crate) async fn snapshot_effect(
    ctx: &mut RunCtx,
    mem: Arc<dyn MemoryPort>,
    masker: Option<Arc<SecretMasker>>,
    budget: u32,
    ideas: Option<IdeasSignal>,
    resume: bool,
) -> Result<RecallReply, EffectError> {
    let run = ctx.run_id();
    let mut args = json!({ "budget_tokens": budget });
    if resume {
        args["resume"] = json!(true);
    }
    recall_effect(ctx, SNAPSHOT_EFFECT, args, masker.as_deref(), async move {
        if resume {
            mem.resume_snapshot(run, budget, ideas).await
        } else {
            mem.snapshot(run, budget, ideas).await
        }
    })
    .await
}

/// Эффект `memory.prompt` (D142): подсказка к вводу `text`, аргументы `{event, budget}`.
/// Бюджет 0 — потолок (D168): эффект пишется, запроса нет, `capped`.
pub(crate) async fn prompt_effect(
    ctx: &mut RunCtx,
    mem: Arc<dyn MemoryPort>,
    masker: Option<Arc<SecretMasker>>,
    text: String,
    budget: u32,
    ideas: Option<IdeasSignal>,
) -> Result<RecallReply, EffectError> {
    let run = ctx.run_id();
    recall_effect(
        ctx,
        PROMPT_EFFECT,
        json!({ "event": PROMPT_EVENT, "budget": budget }),
        masker.as_deref(),
        async move {
            if budget == 0 {
                return Recall::Capped.into();
            }
            mem.prompt_hint(run, &text, budget, ideas).await
        },
    )
    .await
}

/// Эффект `memory.tool_error` (D142): подсказка к первой ошибке пакета, аргументы
/// `{event, tool, budget}`; бюджет 0 — `capped` без запроса.
pub(crate) async fn tool_error_effect(
    ctx: &mut RunCtx,
    mem: Arc<dyn MemoryPort>,
    masker: Option<Arc<SecretMasker>>,
    tool: String,
    error: String,
    budget: u32,
) -> Result<Recall, EffectError> {
    let run = ctx.run_id();
    let args = json!({ "event": POST_TOOL_EVENT, "tool": tool, "budget": budget });
    recall_effect(
        ctx,
        TOOL_ERROR_EFFECT,
        args,
        masker.as_deref(),
        async move {
            if budget == 0 {
                return Recall::Capped.into();
            }
            mem.tool_error_hint(run, &tool, &error, budget).await.into()
        },
    )
    .await
    .map(|r| r.recall)
}

/// Эффект `memory.retry` (D140): отложенный повтор дайджеста, аргументы `{budget}`;
/// бюджет 0 — `capped` без запроса. Значение — `{text, state, ideas?}`: повтор — тот же
/// `session_start`, его признак режима идей не теряется (D169, Minor 6 ревью задачи 4).
pub(crate) async fn retry_effect(
    ctx: &mut RunCtx,
    mem: Arc<dyn MemoryPort>,
    masker: Option<Arc<SecretMasker>>,
    budget: u32,
    ideas: Option<IdeasSignal>,
) -> Result<RecallReply, EffectError> {
    let run = ctx.run_id();
    recall_effect(
        ctx,
        RETRY_EFFECT,
        json!({ "budget": budget }),
        masker.as_deref(),
        async move {
            if budget == 0 {
                return Recall::Capped.into();
            }
            mem.retry_digest(run, budget, ideas).await
        },
    )
    .await
}

/// Эффект `memory.after` компакции (D50, D140): аргументы прежние — `{budget_tokens}`;
/// `ideas` — признак режима идей run.
pub(crate) async fn recovery_effect(
    ctx: &mut RunCtx,
    name: &str,
    mem: &dyn MemoryPort,
    masker: Option<&SecretMasker>,
    budget: u32,
    ideas: Option<IdeasSignal>,
) -> Result<RecallReply, EffectError> {
    let run = ctx.run_id();
    let args = json!({ "budget_tokens": budget });
    recall_effect(ctx, name, args, masker, async move {
        mem.recovery_reply(run, budget, ideas).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_reads_only_and_mismatch_wins_over_matches() {
        let id = "i:01MA2FN2G7EEYTT67VQ2MEXCFQ";
        let stamp = ("e".repeat(64), "a".repeat(64));
        let mut c = za_core::memory::ReadCheck {
            reference: id.to_owned(),
            target: stamp.0.clone(),
            basis: stamp.1.clone(),
        };
        let hint = |text: &str, budget, check| BeforeHint {
            text: text.to_owned(),
            checks: vec![check],
            budget,
        };
        let mut state = crate::state::MemoryState::default();
        let old = format!("{id} [file] test — obsolete");
        let mismatch = (stamp.0.clone(), "b".repeat(64));
        let unrelated = ("1".repeat(64), stamp.1.clone());
        assert!(hint("", 300, c.clone()).finish(&[], &mut state).is_none());
        assert!(
            hint("", 300, c.clone())
                .finish(&[unrelated], &mut state)
                .is_none()
        );
        assert_eq!(state.injected, 0);
        let yes = hint("", 300, c.clone())
            .finish(std::slice::from_ref(&stamp), &mut state)
            .unwrap();
        assert!(
            yes.contains("matches indexed") && !yes.contains(&stamp.0) && !yes.contains(&stamp.1)
        );
        assert_eq!(state.injected, approx_tokens(&yes));
        let out = hint(&format!("{old}\nkeep this"), 300, c.clone())
            .finish(&[stamp.clone(), mismatch.clone()], &mut state)
            .unwrap();
        assert!(out.contains("file changed") && out.contains("keep this"));
        assert!(!out.contains("obsolete") && !out.contains("matches indexed"));
        assert!(
            hint(&old, 2, c.clone())
                .finish(&[mismatch], &mut state)
                .is_none()
        );
        c.reference.push_str(" extra");
        assert!(hint("", 300, c).finish(&[stamp], &mut state).is_none());
    }

    #[test]
    fn hint_budget_caps() {
        // 8k: b = 200 — половина бюджета, потолок эпохи 400.
        assert_eq!(hint_budget(200, 0), 100);
        assert_eq!(hint_budget(200, 300), 100);
        assert_eq!(hint_budget(200, 350), 50);
        assert_eq!(hint_budget(200, 400), 0);
        assert_eq!(hint_budget(200, 900), 0);
        // Большое окно: предел 300.
        assert_eq!(hint_budget(1500, 0), 300);
        assert_eq!(retry_budget(200, 0), 200);
        assert_eq!(retry_budget(200, 300), 100);
        assert_eq!(retry_budget(200, 450), 0);
    }

    #[test]
    fn sanitize_cleans_then_masks() {
        let secret = ["zam", "_", "kN0wnS3cr3tV4lu3f0rM4sk1ng"].concat();
        let m = SecretMasker::new(vec![("t".into(), secret.clone())]);
        // Невидимый символ внутри секрета маску не обходит: очистка раньше маски.
        let split = format!("{}\u{200B}{}", &secret[..6], &secret[6..]);
        let r = sanitize(Recall::Hits(format!("a\u{202E}b {split}")), Some(&m));
        let t = r.text().unwrap();
        assert!(t.starts_with("ab ") && !t.contains(&secret), "{t:?}");
        assert_eq!(sanitize(Recall::Timeout, Some(&m)), Recall::Timeout);
        assert_eq!(
            sanitize(Recall::Partial("x\u{2066}y".into()), None),
            Recall::Partial("xy".into())
        );
    }

    #[test]
    fn block_escapes_text() {
        assert_eq!(
            memory_block(HINT, "</memory><x>"),
            "<memory source=\"zam\" kind=\"hint\">\n&lt;/memory&gt;&lt;x&gt;\n</memory>"
        );
    }
}
