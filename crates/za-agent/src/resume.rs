//! Продолжение run (CORE-006, CORE-110, D4–D6, D26, D30).
//!
//! [`resume_run`] читает вход resume до запуска графа — статус run, незавершённые
//! эффекты, последний снимок, начат ли следующий шаг (исключение D30, пункт 4), —
//! восстанавливает [`LoopState`] из снимка и запускает общий граф цикла
//! (`run_graph`): с узла `model` (снимок посреди шага — реплей шага по квитанциям) или с
//! узла `boundary` (новая граница шагом `step + 1`). [`state_block`] — текст `<state>`
//! управляющего сообщения `resume` (A.6) для модели, по-английски (D23).
//!
//! Снимок версии 1 (R1-B1) читается (R1-B2 D66): со снимка `boundary` run продолжается,
//! а `task`, `env_text` и `user_inputs` восстанавливаются разбором истории. Со снимка
//! версии 1 посреди шага (сбой, пауза на одобрении или `ask_user`) шаг доигрывается с
//! параметрами хода R1-B1 (`LoopState::legacy_step`): `request_hash` и ключи эффектов
//! совпадают с журналом (`effect_seq` из снимка, эффект `context` — только на границе).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use za_core::{Journal, Recovery, RunCtx, recover};
use za_llm::EndpointId;
use za_protocol::{
    Actor, Budget, EffectClass, EffectKey, EventKind, NewEvent, RunId, RunMode, RunStatus, Seq,
    canonical_json, pause_reason,
};
use za_store::{INTERRUPT_RESOLVED, ProjectStore, StoreError};

use crate::context::MEMORY_BEFORE_EFFECT;
use crate::context::UserInput;
use crate::control::{ControlRx, InputMode, submit_input};
use crate::conversation::{Conversation, LoadError};
use crate::driver::{
    BOUNDARY, CONTEXT_EFFECT, DEFAULT_N_CTX, LoopDeps, LoopError, LoopOutcome, MODEL, STATE_EFFECT,
    fail, n_ctx_changed, n_ctx_unknown, run_graph, run_registry, run_tools_of,
};
use crate::policy::{Grant, PolicySnapshot};
use crate::prompt::escape_untrusted;
use crate::state::{AtBoundary, LoopState, MemoryState, Next, PendingExit, SNAPSHOT_V, Snapshot};
use crate::turn::{COMPACT_EFFECT, MODEL_EFFECT};
use za_llm::{Message, Part, Role};

/// Изменения run при resume (CORE-110).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResumeChange {
    /// Только явная команда владельца задачи. Реплей сбоя и автоматический
    /// возврат после ответа на вопрос не создают новую команду.
    pub explicit: bool,
    /// Новый эндпоинт: только со снимка `Boundary`, следующий шаг которого не начат (D6,
    /// D161), иначе `ChangeMidStep`.
    pub endpoint: Option<EndpointId>,
    /// Новый бюджет (выход из `blocked_on_budget`, D19).
    pub budget: Option<Budget>,
    /// Ввод пользователя: `turn.input` (`queue`) до первой границы.
    pub input: Option<String>,
    pub run_mode: Option<RunMode>,
    /// Audited interactive approval or live task mode selection. Also apply it
    /// to pending calls when replaying the step. Never overwrite prior decisions.
    pub auto_after_approval: bool,
    /// Новый снимок политики (R1-C1 D92): со снимка `Model` — с ближайшей границы.
    pub policy: Option<PolicySnapshot>,
    /// Доверие к проекту (D83): `Some(true)` снимает `untrusted_project`; с границы.
    pub trusted: Option<bool>,
    /// Новые гранты (`run --grant` при resume, D78): с границы.
    pub grants_add: Vec<Grant>,
    /// Раскрытия ключей Vault памяти до продолжения (R1-M D143): payload событий
    /// `secret.revealed {name, scope, item, cached}` — первые события продолжения, без
    /// значений.
    pub secrets_revealed: Vec<Value>,
}

/// Длина аргументов вызова в блоке `<state>`, символы.
const STATE_ARGS_CHARS: usize = 120;
/// Страница чтения журнала для блока `<state>`.
const STATE_PAGE: usize = 512;
/// Версия снимка R1-B1 (D66): читается.
const SNAPSHOT_V1: u32 = 1;
/// Версия снимка R1-B2 (R1-C1 D92): читается, поля R1-C1 — по умолчанию.
const SNAPSHOT_V2: u32 = 2;
/// Версия снимка R1-C1 (R1-C2 D130): читается, экспозиция и скиллы — по умолчанию.
const SNAPSHOT_V3: u32 = 3;
/// Версия снимка R1-C2 (R1-M D140): читается, состояние памяти — по умолчанию, шаги кода
/// R1-C2 — без эффектов памяти R1-M (D161).
const SNAPSHOT_V4: u32 = 4;
/// Начало управляющего сообщения рантайма: не ввод пользователя (D66).
pub(crate) const RUNTIME_CONTROL: &str = "<control from=\"runtime\"";
/// Начало поправки пользователя (A.6, `prompts/control.txt`).
const USER_CORRECT: &str = "<control from=\"user\" action=\"correct\"";
/// Конец управляющего сообщения.
const CONTROL_END: &str = "\n</control>";

/// После перезапуска явная команда управления выполняется до загрузки
/// конфигурации модели. Внешние сессии учитывает вызывающий через очередь.
pub async fn recover_local_stop(
    journal: &Journal,
    run: RunId,
) -> Result<Option<LoopOutcome>, LoopError> {
    let store = journal.store();
    let saved = store
        .get_run(run)
        .await?
        .ok_or(StoreError::UnknownRun(run))?;
    recover_stop(journal, &saved, None).await
}

async fn recover_stop(
    j: &Journal,
    saved: &za_store::Run,
    deps: Option<&LoopDeps>,
) -> Result<Option<LoopOutcome>, LoopError> {
    if saved.role != za_protocol::RunRole::Top || saved.parent_id.is_some() {
        return Ok(None);
    }
    let run = saved.id;
    let store = j.store();
    let Some(request) = store.pending_stop(run).await? else {
        return Ok(None);
    };
    let (target, terminal, reason, outcome) = match request.action {
        za_store::StopAction::Resume | za_store::StopAction::Correct => {
            return Err(LoopError::NotResumable(saved.status));
        }
        za_store::StopAction::Cancel => (
            RunStatus::Cancelling,
            RunStatus::Cancelled,
            None,
            LoopOutcome::Cancelled,
        ),
        za_store::StopAction::Pause => (
            RunStatus::Pausing,
            RunStatus::Paused,
            Some(pause_reason::COMMAND),
            LoopOutcome::Paused {
                reason: pause_reason::COMMAND.into(),
                interrupt: None,
            },
        ),
    };
    let mut generation = saved.generation;
    if saved.status != target {
        generation = j.set_status(run, target, generation, reason).await?;
    }
    for worker in crate::reviewer::ids(run) {
        if let Some(deps) = deps {
            crate::reviewer::retire(deps, run, worker).await?;
        } else if crate::reviewer::stop_worker(store, run, worker)
            .await?
            .is_some()
        {
            store
                .mailbox(run, str::to_owned)
                .retire_worker(worker, None)
                .await?;
        }
    }
    crate::driver::stop_applied(j, run, request.action).await?;
    j.set_status(run, terminal, generation, reason).await?;
    if terminal == RunStatus::Cancelled
        && let Some(deps) = deps
    {
        deps.model.finish_run(run);
    }
    Ok(Some(outcome))
}

/// CORE-006, CORE-110. Статусы: Running (сбой процесса) — реплей; Pausing — сначала Paused(command), затем как Paused;
/// Cancelling — Cancelled и finish_run без шагов; Paused, BlockedOnBudget — → Running; прочие — NotResumable.
pub async fn resume_run(
    deps: &LoopDeps,
    run: RunId,
    change: ResumeChange,
    ctl: ControlRx,
) -> Result<LoopOutcome, LoopError> {
    let j = &deps.journal;
    let store = j.store().clone();
    let limited = store
        .latest_event(run, za_protocol::EventKind::TeamPlanned)
        .await?
        .map(|_| crate::reviewer::team_deps(deps))
        .transpose()?;
    let deps = limited.as_ref().unwrap_or(deps);
    // Флаг паузы канала не снимается: `ControlRx` одноразовый (его забирает цикл), и
    // пауза на канале, переданном сюда, — новая команда пользователя (решение
    // контроллера, I2 ревью задачи 15). Её применит первая граница.

    // (1) Статус run.
    let r = store
        .get_run(run)
        .await?
        .ok_or(StoreError::UnknownRun(run))?;
    let mut generation = r.generation;
    let mut status = r.status;
    if r.parent_id
        .is_some_and(|p| crate::reviewer::ids(p).contains(&run))
    {
        return Err(LoopError::NotResumable(status));
    }
    // Сбой после фиксации команды, но до обработки сигнала. Сначала
    // восстанавливаем управляющий переход, до модели и любых эффектов.
    if let Some(outcome) = recover_stop(j, &r, Some(deps)).await? {
        return Ok(outcome);
    }
    if r.role == za_protocol::RunRole::Top && !status.is_terminal() {
        for worker in crate::reviewer::ids(run) {
            crate::reviewer::retire(deps, run, worker).await?;
        }
    }
    match status {
        RunStatus::Running | RunStatus::Paused | RunStatus::BlockedOnBudget => {}
        RunStatus::Pausing => {
            // D26: процесс упал в `pausing` — пауза доводится до `paused`.
            generation = j
                .set_status(
                    run,
                    RunStatus::Paused,
                    generation,
                    Some(pause_reason::COMMAND),
                )
                .await?;
            status = RunStatus::Paused;
        }
        RunStatus::Cancelling => {
            // D26: процесс упал в `cancelling` — отмена доводится, шагов нет.
            j.set_status(run, RunStatus::Cancelled, generation, None)
                .await?;
            deps.model.finish_run(run);
            tracing::info!(run = %run, "resume: отмена доведена до cancelled");
            return Ok(LoopOutcome::Cancelled);
        }
        other => return Err(LoopError::NotResumable(other)),
    }

    // (2) Незавершённые NonIdempotent-эффекты: нужно решение человека.
    if let Recovery::NeedsDecision { interrupt_ids } = recover(&store, run).await? {
        if status == RunStatus::Running {
            j.set_status(
                run,
                RunStatus::Paused,
                generation,
                Some(pause_reason::NEEDS_DECISION),
            )
            .await?;
        }
        return Ok(LoopOutcome::Paused {
            reason: pause_reason::NEEDS_DECISION.into(),
            interrupt: interrupt_ids.into_iter().next(),
        });
    }

    // (3) Последний снимок.
    let Some((seq, v)) = store.latest_snapshot(run).await? else {
        let e = LoopError::Snapshot("нет снимка".into());
        return Err(fail_broken(deps, run, status, generation, e).await);
    };
    let ver = v.get("v").and_then(Value::as_u64);
    if ![
        SNAPSHOT_V,
        SNAPSHOT_V4,
        SNAPSHOT_V3,
        SNAPSHOT_V2,
        SNAPSHOT_V1,
    ]
    .iter()
    .any(|v| ver == Some(u64::from(*v)))
    {
        let shown = ver.map_or_else(|| "?".to_owned(), |n| n.to_string());
        return Err(LoopError::Snapshot(format!("версия снимка {shown}")));
    }
    // Снимок своей версии, который не разбирается, — нарушенный инвариант (решение
    // контроллера, M2 ревью задачи 15): `failed` с причиной `snapshot`.
    let snap: Snapshot = match serde_json::from_value(v) {
        Ok(s) => s,
        Err(e) => {
            let e = LoopError::Snapshot(format!("снимок не разбирается: {e}"));
            return Err(fail_broken(deps, run, status, generation, e).await);
        }
    };

    // (4) D5: процесс упал между снимком чистой паузы и её статусом.
    if status == RunStatus::Running
        && let Some(e) = &snap.exit
        && !store.step_has_effects(run, snap.step + 1).await?
    {
        return Ok(match e {
            PendingExit::Paused { reason } => {
                j.set_status(run, RunStatus::Paused, generation, Some(reason))
                    .await?;
                LoopOutcome::Paused {
                    reason: reason.clone(),
                    interrupt: None,
                }
            }
            PendingExit::BlockedOnBudget { budget } => {
                j.set_status(run, RunStatus::BlockedOnBudget, generation, None)
                    .await?;
                LoopOutcome::BlockedOnBudget { kind: *budget }
            }
        });
    }

    // (5), (6) Состояние из снимка и изменения resume.
    let next = snap.next;
    if next == Next::Model && change.endpoint.is_some() {
        return Err(LoopError::ChangeMidStep);
    }
    // Шаг после снимка `Boundary` уже начат (в журнале есть его эффекты): они реплеятся, а
    // аргументы, зависящие от окна, разошлись бы с журналом — пороги (m-new1) и `budget`
    // эффектов памяти R1-M (I2 ревью задачи 3, D161). Как у шага посреди хода (D6).
    if next == Next::Boundary
        && change.endpoint.is_some()
        && store.step_has_effects(run, snap.step + 1).await?
    {
        return Err(LoopError::ChangeMidStep);
    }
    // Тот же шаг начат без блока `<state>` на обычном месте (Ruling I1): блок — в конце
    // границы.
    let late = match next {
        Next::Boundary => state_late(&store, run, snap.step + 1).await?,
        Next::Model => None,
    };
    // D161: шаги кода прежней версии (снимок ниже v5) — без эффектов памяти R1-M.
    let legacy = match legacy_of(&store, run, seq, &snap).await {
        Ok(l) => l,
        Err(e @ LoopError::Snapshot(_)) => {
            return Err(fail_broken(deps, run, status, generation, e).await);
        }
        Err(e) => return Err(e),
    };
    let mut st = match restore(deps, run, seq, snap, legacy.map(|l| l.until), ctl).await {
        Ok(st) => st,
        Err(e @ LoopError::Snapshot(_)) => {
            return Err(fail_broken(deps, run, status, generation, e).await);
        }
        Err(e) => return Err(e),
    };
    // R1-M D143: раскрытия ключей Vault этого продолжения — первые его события (значений нет).
    for p in change.secrets_revealed {
        st.last_seq = j
            .append(NewEvent {
                run_id: run,
                parent_seq: None,
                actor: Actor::Runtime,
                kind: EventKind::SecretRevealed,
                payload: p,
                tainted: false,
            })
            .await?;
    }
    // Вычисленное значение — в журнал до первого нового эффекта (уточнение D161): журнал
    // дальше дописывает код R1-M, повторный resume того же снимка берёт записанное.
    if let Some(l) = legacy
        && !l.recorded
    {
        st.last_seq = legacy_recorded(j, run, seq, l).await?;
    }
    // D19: простой между процессами и время в паузе — не активное время.
    st.counters.last_boundary_ms = None;
    let previous_mode = st.setup.run_mode;
    if change.auto_after_approval
        && let Some(target) = change.run_mode.filter(|m| m.is_task_mode())
        && st.setup.run_mode.is_task_mode()
        && st.trusted
        && change.policy.is_none()
        && change.trusted.is_none()
    {
        st.setup.run_mode = target;
    }
    let at = match next {
        Next::Model => {
            // Шаг дорабатывается с прежними бюджетом и режимом (D6).
            st.at_boundary = AtBoundary {
                // Ordinary approval replies also resume the driver. Keep
                // their tool result last, without unrelated contact notes.
                refresh_contacts: change.explicit,
                watching_contacts: None,
                interrupted_command: None,
                budget: change.budget,
                run_mode: change.run_mode,
                mode_before_approval: None,
                resume_note: false,
                state_late: None,
                policy: change.policy,
                trusted: change.trusted,
                grants_add: change.grants_add,
            };
            MODEL
        }
        Next::Boundary => {
            if let Some(ep) = change.endpoint {
                if deps.model.capabilities(&ep).is_none() {
                    return Err(LoopError::UnknownEndpoint(ep));
                }
                // D6: префикс и тир заморожены, окно — по новому эндпоинту; окно
                // неизвестно — 8192 и `context.alert` (R1-B2 D43).
                let known = deps.model.context_tokens(&ep);
                let (from, to) = (st.setup.n_ctx, known.unwrap_or(DEFAULT_N_CTX));
                st.setup.n_ctx = to;
                if known.is_none() {
                    st.last_seq = n_ctx_unknown(j, run, &ep, DEFAULT_N_CTX).await?;
                }
                // Окно сменилось: решения о разгрузке — по новому окну, меньшее окно даёт
                // компакцию на первой границе (D6, R1-B2 D43).
                if from != to {
                    st.last_seq = n_ctx_changed(j, run, &ep, from, to).await?;
                    // Подавление D70 посчитано для прежнего окна.
                    st.meter.suppressed = false;
                }
                // База счётчика посчитана токенизатором прежней модели (D41).
                st.meter.reset();
                // Сохраняем тир префикса, но не переносим бюджет другой модели.
                st.setup.reasoning = deps
                    .model
                    .endpoint_reasoning(&ep)
                    .unwrap_or_else(|| crate::prompt::reasoning_for(st.setup.tier));
                st.setup.endpoint = ep;
            }
            if let Some(b) = change.budget {
                st.budget = b;
            }
            if let Some(m) = change.run_mode {
                st.setup.run_mode = m;
            }
            let added = st.apply_policy_change(change.policy, change.trusted, change.grants_add);
            crate::driver::grants_added(j, run, &added).await?;
            st.at_boundary.resume_note = true;
            st.at_boundary.refresh_contacts = change.explicit;
            st.at_boundary.state_late = late;
            BOUNDARY
        }
    };
    if change.auto_after_approval && previous_mode != st.setup.run_mode {
        st.at_boundary.mode_before_approval = Some(previous_mode);
    }
    if let Some(text) = &change.input {
        submit_input(&store, run, text, InputMode::Queue).await?;
    }
    st.generation = if status == RunStatus::Running {
        generation
    } else if change.explicit {
        j.resume_top(run, generation).await?
    } else {
        j.set_status(run, RunStatus::Running, generation, None)
            .await?
    };
    tracing::info!(run = %run, step = st.ctx.step(), ?next, "resume run");
    if next == Next::Boundary && st.turn == 0 && r.role == za_protocol::RunRole::Top {
        crate::reviewer::work::recover(deps, &st).await?;
    }
    run_graph(deps, &mut st, at).await
}

/// Шаг `step`, начатый до resume без блока `<state>` на его обычном месте (Ruling I1):
/// после `boundary` (ключ `{step}:0`) у шага есть эффекты, а `state` среди них до первой
/// оценки `context` нет — первая попытка шага шла без блока (или с поздним блоком). Тогда
/// блок встаёт в конец границы, его ключ — после записанных эффектов.
///
/// Обычное место блока — после эффектов ввода (`skill.load`, `memory.prompt` R1-M), до
/// `context`: поэтому смотрится не ключ `{step}:1`, а весь записанный префикс шага (R1-M:
/// у ввода с подсказкой `{step}:1` — `memory.prompt`). Чтение журнала до цикла, как
/// `step_has_effects` в (4).
async fn state_late(
    store: &ProjectStore,
    run: RunId,
    step: u64,
) -> Result<Option<u64>, StoreError> {
    let mut seq = 1;
    let mut started = false;
    while let Some(row) = store
        .effect(run, &EffectKey::derive(run, step, seq))
        .await?
    {
        if row.name == STATE_EFFECT {
            return Ok(None);
        }
        if row.name == CONTEXT_EFFECT {
            return Ok(Some(step));
        }
        started = true;
        seq += 1;
    }
    Ok(started.then_some(step))
}

/// Признак шагов прежней версии у снимка ниже v5 (D161): последний такой шаг и записан ли
/// он уже в журнал событием `memory.legacy`.
#[derive(Clone, Copy, Debug)]
struct Legacy {
    /// Снимок, по которому значение вычислено.
    v: u32,
    until: u64,
    recorded: bool,
}

/// D161 (уточнение 2026-11-17): у снимка v5 признак — в самом снимке (`None`). У снимка ниже
/// v5 значение вычисляется **один раз**, при первом resume снимка, и пишется в журнал
/// событием ([`legacy_recorded`]); повторный resume того же снимка (снимка v5 ещё нет) берёт
/// первое такое событие после `seq` снимка, а не пересчитывает: журнал после первого resume
/// дописывает код R1-M, и пересчёт отнёс бы его шаги к шагам прежней версии (I1 ревью
/// задачи 3). Событие без `until` — нарушенный инвариант (`LoopError::Snapshot`).
async fn legacy_of(
    store: &ProjectStore,
    run: RunId,
    seq: Seq,
    snap: &Snapshot,
) -> Result<Option<Legacy>, LoopError> {
    if snap.v >= SNAPSHOT_V {
        return Ok(None);
    }
    let (until, recorded) = match recorded_legacy(store, run, seq).await? {
        Some(until) => (until, true),
        None => (legacy_until(store, run, snap).await?, false),
    };
    tracing::info!(run = %run, v = snap.v, legacy_until = until, recorded,
        "снимок прежней версии: шаги до legacy_until — без эффектов памяти R1-M");
    Ok(Some(Legacy {
        v: snap.v,
        until,
        recorded,
    }))
}

/// Последний шаг, начатый кодом со снимком ниже v5 (D161): шаг снимка и шаги после него, у
/// которых в журнале уже есть эффекты — у снимка `Model` шага `s` граница шага `s + 1`
/// могла быть записана до сбоя, у снимка `Boundary` — тоже. Эффекты памяти R1-M в этих
/// шагах сдвинули бы ключи записанных эффектов. Шаг после снимка без эффектов целиком
/// проходит код R1-M. Верно только до первого нового эффекта: вызывает его [`legacy_of`],
/// когда значение ещё не записано.
async fn legacy_until(
    store: &ProjectStore,
    run: RunId,
    snap: &Snapshot,
) -> Result<u64, StoreError> {
    let mut until = snap.step;
    while store.step_has_effects(run, until + 1).await? {
        until += 1;
    }
    Ok(until)
}

/// `until` первого события `memory.legacy` снимка `seq` после него; `None` — события нет
/// (первый resume снимка или журнал R1-C2).
async fn recorded_legacy(
    store: &ProjectStore,
    run: RunId,
    seq: Seq,
) -> Result<Option<u64>, LoopError> {
    let mut cursor = seq;
    loop {
        let page = store.read_run(run, cursor, STATE_PAGE).await?;
        let n = page.len();
        for e in page {
            cursor = e.seq;
            if e.kind == EventKind::MemoryLegacy && e.payload["snapshot_seq"] == seq.0 {
                return match e.payload["until"].as_u64() {
                    Some(until) => Ok(Some(until)),
                    None => Err(LoopError::Snapshot(format!(
                        "событие memory.legacy без until: seq {}",
                        e.seq.0
                    ))),
                };
            }
        }
        if n < STATE_PAGE {
            return Ok(None);
        }
    }
}

/// Событие `memory.legacy {until, snapshot_seq, snapshot_v}` (D161): значение, вычисленное
/// первым resume снимка `seq`, — до первого нового эффекта.
async fn legacy_recorded(j: &Journal, run: RunId, seq: Seq, l: Legacy) -> Result<Seq, StoreError> {
    j.append(NewEvent {
        run_id: run,
        parent_seq: None,
        actor: Actor::Runtime,
        kind: EventKind::MemoryLegacy,
        payload: json!({ "until": l.until, "snapshot_seq": seq.0, "snapshot_v": l.v }),
        tainted: false,
    })
    .await
}

/// Снимка нет или он испорчен: `failed` с причиной `snapshot` (D4, D11). Из `paused` и
/// `blocked_on_budget` перехода в `failed` нет (часть 01, 4.3): run сначала переводится
/// в `running` — resume начат и не удался.
async fn fail_broken(
    deps: &LoopDeps,
    run: RunId,
    status: RunStatus,
    mut generation: u64,
    e: LoopError,
) -> LoopError {
    if !status.can_transition(RunStatus::Failed) && status.can_transition(RunStatus::Running) {
        match deps
            .journal
            .set_status(run, RunStatus::Running, generation, None)
            .await
        {
            Ok(g) => generation = g,
            Err(se) => {
                tracing::error!(run = %run, error = %e, status_error = %se,
                    "снимок run испорчен, статус failed не записан");
                return e;
            }
        }
    }
    fail(deps, run, generation, e).await
}

/// [`LoopState`] из снимка на `seq`; `legacy` — `legacy_until` снимка ниже v5
/// ([`legacy_of`]).
async fn restore(
    deps: &LoopDeps,
    run: RunId,
    seq: Seq,
    snap: Snapshot,
    legacy: Option<u64>,
    ctl: ControlRx,
) -> Result<LoopState, LoopError> {
    let store = deps.journal.store().clone();
    // Испорченная история снимка (нет блоба, блоб не разбирается, нарушен инвариант) —
    // `LoopError::Snapshot`: вызывающий переводит run в `failed`. Прочие ошибки журнала
    // (ввод-вывод) статус не меняют: resume можно повторить.
    let conv = Conversation::load(&store, &snap.messages)
        .await
        .map_err(|e| match e {
            LoadError::Store(e @ StoreError::Corrupt(_)) => {
                LoopError::Snapshot(format!("история снимка: {e}"))
            }
            LoadError::Store(e) => LoopError::Store(e),
            LoadError::History(e) => LoopError::Snapshot(format!("история снимка: {e}")),
        })?;
    let registry = run_registry(deps)?;
    let (_, classes) = run_tools_of(&registry, snap.setup.role, snap.setup.tier);
    let (task, env_text, user_inputs) = if snap.v == SNAPSHOT_V1 {
        // D66: в снимке R1-B1 полей нет — разбор истории.
        let (env_text, task) = conv
            .messages()
            .first()
            .map(|m| split_first_message(&text_of(m)))
            .unwrap_or_default();
        (task, env_text, inputs_of(&store, conv.messages()).await?)
    } else {
        (snap.task, snap.env_text, snap.user_inputs)
    };
    // D161: снимок ниже v5 — шаги кода прежней версии доигрываются без эффектов памяти
    // R1-M; у снимка v5 признак — из снимка (повторный сбой его не теряет).
    let memory = match legacy {
        Some(until) => MemoryState {
            legacy_until: Some(until),
            ..snap.memory
        },
        None => snap.memory,
    };
    Ok(LoopState {
        images: Default::default(),
        run,
        ctx: RunCtx::resume_at(store, run, snap.step, snap.effect_seq),
        conv,
        refs: snap.messages,
        tools: snap.frozen.tools.clone(),
        frozen: snap.frozen,
        frozen_ref: snap.frozen_ref,
        setup: snap.setup,
        budget: snap.budget,
        counters: snap.counters,
        turn: snap.turn,
        inbox_after: snap.inbox_after,
        last_seq: seq,
        generation: 0,
        classes,
        reviewed: None,
        sig: ctl.sig,
        answer: None,
        finish: None,
        exit: None,
        stop_cause: None,
        stopping: None,
        at_boundary: AtBoundary::default(),
        meter: snap.meter,
        // D66: шаг R1-B1 посреди хода доигрывается с параметрами хода R1-B1.
        legacy_step: snap.v == SNAPSHOT_V1 && snap.next == Next::Model,
        turn_attempt: 0,
        task,
        env_text,
        user_inputs,
        epoch: snap.epoch,
        last_next_step: snap.last_next_step,
        policy: snap.policy,
        operator_scope: snap.operator_scope,
        trusted: snap.trusted,
        trust_refused: snap.trust_refused,
        grants: snap.grants,
        taint: snap.taint,
        // D91: голова аудита этого продолжения (бинарник сверил прежнюю), иначе прежняя.
        audit_head: deps.audit_head.clone().or(snap.audit_head),
        // D106: снимок до R1-C2 — без флагов; `untrusted` следует меткам (`exposure_now`).
        exposure: snap.exposure,
        skills: snap.skills,
        memory,
        detectors: {
            // D62: кэш сервера за время паузы или на новом эндпоинте не тот, что был.
            let mut d = snap.detectors;
            d.reset_cache();
            d
        },
    })
}

/// Текст частей сообщения.
fn text_of(m: &Message) -> String {
    m.parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Первое сообщение R1-B1 (`first_message`): `<env>…</env>`, необязательный
/// `<memory>…</memory>`, затем задача — `(env_text, task)`. Снимок памяти экранирован,
/// поэтому `\n</memory>` в нём не встречается. Нет `<env>` — всё сообщение задача.
fn split_first_message(text: &str) -> (String, String) {
    const ENV_END: &str = "</env>";
    if !text.starts_with("<env>") {
        return (String::new(), text.to_owned());
    }
    let Some(end) = text.find(ENV_END).map(|i| i + ENV_END.len()) else {
        return (String::new(), text.to_owned());
    };
    let env = text[..end].to_owned();
    let mut rest = text[end..].strip_prefix("\n\n").unwrap_or(&text[end..]);
    // Блок `<grants>` top (R1-C1 D78): пути в нём экранированы, `\n</grants>` не встречается.
    if let Some(g) = rest.strip_prefix("<grants>\n")
        && let Some(i) = g.find("\n</grants>")
    {
        let after = &g[i + "\n</grants>".len()..];
        rest = after.strip_prefix("\n\n").unwrap_or(after);
    }
    if let Some(m) = rest.strip_prefix("<memory>\n")
        && let Some(i) = m.find("\n</memory>")
    {
        let after = &m[i + "\n</memory>".len()..];
        rest = after.strip_prefix("\n\n").unwrap_or(after);
    }
    (env, rest.to_owned())
}

/// D66: вводы пользователя из истории снимка R1-B1 — сообщения `Role::User` с индексом
/// больше 0, кроме управляющих сообщений рантайма; у поправки снимается обёртка
/// `<control from="user" action="correct">`. Текст ввода в истории уже экранирован.
async fn inputs_of(store: &ProjectStore, msgs: &[Message]) -> Result<Vec<UserInput>, LoopError> {
    let mut out = Vec::new();
    for (i, m) in msgs.iter().enumerate().skip(1) {
        if m.role != Role::User {
            continue;
        }
        let text = text_of(m);
        if text.starts_with(RUNTIME_CONTROL) {
            continue;
        }
        let (body, correct) = match text.strip_prefix(USER_CORRECT) {
            Some(rest) => {
                // Открывающий тег до конца строки, затем `note`, затем `\n</control>`.
                let note = rest.split_once('\n').map_or("", |(_, n)| n);
                (note.strip_suffix(CONTROL_END).unwrap_or(note), true)
            }
            None => (text.as_str(), false),
        };
        let hash = store.put_blob(body.as_bytes()).await?;
        out.push(UserInput {
            text: hash,
            correct,
            at: Some(i),
        });
    }
    Ok(out)
}

/// Исходы `turn.finished`, после которых ход повторяется в том же шаге (D69).
const RETRIED_OUTCOMES: [&str; 2] = ["overflow", "degenerate"];

/// Ключ события `turn.finished`: `(turn, turn_attempt)`. Реплей шага после паузы
/// посреди него пишет событие повторно (at-least-once); потребители считают ключи, а не
/// события, и берут последнее событие ключа (финальное ревью R1-B2, I1). У событий
/// R1-B1 поля `turn_attempt` нет — попытка 0.
pub(crate) fn turn_finished_key(p: &Value) -> (u64, u64) {
    let get = |k: &str| p.get(k).and_then(Value::as_u64).unwrap_or(0);
    (get("turn"), get("turn_attempt"))
}

/// Текст <state>: шаги, последняя причина паузы, решённые неизвестные исходы, мутирующие вызовы
/// (имя и аргументы до 120 символов) — эффект ReadOnly "state".
///
/// Шаги — число ключей `turn.finished` ([`turn_finished_key`]) с конечным исходом
/// последнего события ключа (без `overflow` и `degenerate`, R1-B2 D69); пауза — причина последнего перехода в `paused` (`blocked_on_budget` — так и
/// пишется); мутирующие вызовы — намерения классов `Idempotent` и `NonIdempotent`, кроме
/// вызовов модели (ход, сводка компакции) и хука памяти, с квитанцией-успехом без `is_error`.
/// Имена и аргументы экранируются [`escape_untrusted`]. У Оператора и оболочки
/// даже проверка статуса может регистрироваться как NonIdempotent. Намерения
/// считаем отдельно. Сокращение команд до 120 символов может раскрыть часть
/// секрета или вернуть уже скрытый аргумент в запрос при возобновлении.
pub async fn state_block(store: &ProjectStore, run: RunId) -> Result<String, StoreError> {
    // Ключ хода → исход последнего события ключа конечный.
    let mut turns: BTreeMap<(u64, u64), bool> = BTreeMap::new();
    let mut last_pause = String::from("none");
    let mut changes = Vec::new();
    let mut operator_intents = 0_u64;
    let mut shell_intents = 0_u64;
    let mut cursor = Seq(0);
    let through = store.last_event_seq(run).await?;
    while cursor < through {
        let page = store
            .resume_events(run, cursor, through, STATE_PAGE)
            .await?;
        let n = page.len();
        for e in page {
            cursor = e.seq;
            match e.kind {
                // Исходы `overflow` и `degenerate` — не конец хода: ход повторяется в
                // том же шаге (D69).
                EventKind::TurnFinished => {
                    let outcome = e.payload["outcome"].as_str().unwrap_or("");
                    turns.insert(
                        turn_finished_key(&e.payload),
                        !RETRIED_OUTCOMES.contains(&outcome),
                    );
                }
                EventKind::RunStatus => {
                    let to = serde_json::from_value::<RunStatus>(e.payload["to"].clone()).ok();
                    match to {
                        Some(RunStatus::Paused) => {
                            last_pause = e.payload["reason"].as_str().unwrap_or("-").to_owned();
                        }
                        Some(RunStatus::BlockedOnBudget) => {
                            last_pause = "blocked_on_budget".into();
                        }
                        _ => {}
                    }
                }
                EventKind::EffectIntent if e.payload["name"] == "operator_task" => {
                    operator_intents += 1;
                }
                EventKind::EffectIntent if e.payload["name"] == "bash" => {
                    shell_intents += 1;
                }
                EventKind::EffectIntent => {
                    if let Some(c) = change_of(store, run, &e.payload).await? {
                        changes.push(c);
                    }
                }
                _ => {}
            }
        }
        if n < STATE_PAGE {
            break;
        }
    }
    let unknown: Vec<String> = store
        .interrupts(run)
        .await?
        .into_iter()
        .filter(|i| i.kind == za_core::UNKNOWN_OUTCOME && i.status == INTERRUPT_RESOLVED)
        .filter_map(|i| {
            let key = i.payload.as_ref()?.get("effect_key")?.as_str()?.to_owned();
            let d = i.response.as_ref()?.get("decision")?.as_str()?.to_owned();
            Some(escape_untrusted(&format!("{key} → {d}")))
        })
        .collect();
    let steps = turns.values().filter(|&&done| done).count();
    let mut summary = if operator_intents == 0 {
        format!("changes made: {}", list(&changes))
    } else {
        format!(
            "other changes made: {}\noperator_task intents: {operator_intents}. These include reads and do not prove execution. Check prior receipts and use report or read-only checks to verify unknown outcomes before any further changes. Do not replay jobs.",
            list(&changes),
        )
    };
    if shell_intents > 0 {
        summary.push_str(&format!(
            "\nbash intents: {shell_intents}. Commands may be read-only or incomplete. Check prior receipts. Never repeat an action to reconstruct hidden details. Verify unknown outcomes with read-only checks.",
        ));
    }
    let restored = if store.fork_source(run).await?.is_some() {
        "Continued from a cancelled task. Counts below cover only the new run. Prior tool results remain in the conversation. Check current state and job receipts before any changes. Do not repeat completed actions or retry jobs with unknown outcomes.\n"
    } else {
        ""
    };
    Ok(format!(
        "<state>\n{restored}steps done: {steps}; last pause: {}\nunknown outcomes: {}\n{summary}\n</state>",
        escape_untrusted(&last_pause),
        list(&unknown),
    ))
}

/// Пункты через "; " или "none".
fn list(items: &[String]) -> String {
    if items.is_empty() {
        "none".into()
    } else {
        items.join("; ")
    }
}

/// Мутирующий вызов из payload `effect.intent {key, class, name, args}`: `name(args…)`.
async fn change_of(
    store: &ProjectStore,
    run: RunId,
    p: &Value,
) -> Result<Option<String>, StoreError> {
    let class = serde_json::from_value::<EffectClass>(p["class"].clone()).ok();
    let name = p["name"].as_str().unwrap_or_default();
    // Вызовы модели (ход и сводка компакции) и хук памяти — не изменения проекта.
    if !matches!(
        class,
        Some(EffectClass::Idempotent | EffectClass::NonIdempotent)
    ) || [MODEL_EFFECT, COMPACT_EFFECT, MEMORY_BEFORE_EFFECT].contains(&name)
    {
        return Ok(None);
    }
    let Some(key) = p["key"].as_str() else {
        return Ok(None);
    };
    let Some(row) = store.effect(run, &EffectKey(key.to_owned())).await? else {
        return Ok(None);
    };
    // Квитанция-успех: конверт `{"outcome": "ok", "value": …}`; результат-ошибка
    // инструмента (`is_error`) изменением не считается.
    let ok = row.result.as_ref().is_some_and(|r| {
        r["outcome"] == "ok" && r["value"].get("is_error").and_then(Value::as_bool) != Some(true)
    });
    if !ok {
        return Ok(None);
    }
    let args = canonical_json(&p["args"]);
    let mut short: String = args.chars().take(STATE_ARGS_CHARS).collect();
    if args.chars().count() > STATE_ARGS_CHARS {
        short.push('…');
    }
    Ok(Some(escape_untrusted(&format!("{name}({short})"))))
}
