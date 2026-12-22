//! Повтор A,A,A (D54), цикл ABAB и дрейф ABCABC (D55), застой (D56).
//!
//! Окна считаются по номерам ходов модели. Застой считает ходы, после которых драйвер
//! зовёт [`RepeatState::on_results`] (ходы с вызовами).
//!
//! Повтор — по ходам: одинаковые вызовы одного хода получают одну реакцию
//! (параллельный пакет из двух одинаковых чтений — не повтор). Появлением вызова
//! считается только вызов с настоящим результатом: исполненный или перехваченный
//! самим детектором (повтор, отказ). Вызов, оборванный вводом или паузой, отклонённый
//! гейтом или пользователем, не исполненный после `finish`, — не появление (Ruling I-1
//! ревью задачи 6).
//!
//! Окно повтора сбрасывает исполненный вызов, меняющий состояние (класс эффекта не
//! `ReadOnly` и не `Pure`), — успешный или с ошибкой: состояние могло измениться и
//! частично. Сброс действует на последующие вызовы того же пакета (они исполняются,
//! решение о повторе для них не принимается) и на следующие ходы (Ruling I-2, I-3).
//! Ввод пользователя тоже сбрасывает окно ([`RepeatState::on_user_input`]); ответ на
//! `ask_user` драйвер передаёт как вызов, меняющий состояние (Ruling N-2).
//! Отдельно запоминается только отпечаток последней успешной правки. Немедленный
//! дубль отклоняется до запроса согласия. Новое чтение позволяет править снова.
//! Для MCP два одинаковых одиночных вызова с одинаковыми успешными ответами
//! считаются началом цикла. Результат внешнего действия никогда не переиспользуем.
//!
//! «Новый факт» — хэш содержимого исполненного результата, которого нет среди
//! результатов последних [`SEEN_WINDOW`] ходов. Цикл ABAB — повтор пары ходов, вторая
//! половина которого не дала новых фактов (в первой половине факты новые по
//! определению: это первый раз).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use za_core::ToolKind;
use za_protocol::{BlobHash, EffectClass, detector};

use super::{CYCLE_NUDGE, REPEAT_NUDGE, REPEAT_REJECT, Reaction, call_fingerprint};

/// Окно повтора A,A,A, ходы (D54).
const REPEAT_WINDOW: u32 = 10;
/// Окно новизны хэшей содержимого, ходы: не меньше окна застоя и цикла.
const SEEN_WINDOW: u32 = 10;
/// Повторное срабатывание цикла в пределах стольких ходов после первого — `blocked` (D55).
const CYCLE_SPAN: u32 = 6;
/// Ходов подряд без прогресса до `blocked` (D56).
const STALL_TURNS: u32 = 8;
/// Длина окна отпечатков ходов цикла: `X,Y,Z,X,Y,Z`.
const CYCLE_WINDOW: usize = 6;

/// Состояние повтора, цикла и застоя.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RepeatState {
    /// Окно повтора: отпечатки вызовов ходов (множество на ход), по возрастанию хода.
    calls: Vec<TurnCalls>,
    /// Прошлый результат по отпечатку вызова — для повторного показа (D54).
    results: BTreeMap<String, Prev>,
    /// Вызовы хода между `on_calls` и `on_results`: `call_id` → вызов.
    pending: BTreeMap<String, Pending>,
    /// Цепочка одинаковых правок без промежуточного исполнения или ввода.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_edit: Option<EditStreak>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_mcp: Option<McpStreak>,
    /// Отпечаток хода из `on_calls` (D55: `on_results` берёт его отсюда).
    current: Option<Current>,
    /// Окно цикла: последние отпечатки ходов (не больше [`CYCLE_WINDOW`]).
    turns: Vec<TurnMark>,
    /// Ход первого срабатывания цикла (nudge), пока не истёк [`CYCLE_SPAN`].
    cycle_at: Option<u32>,
    /// Хэши содержимого результатов последних ходов (окно новизны).
    seen: Vec<SeenTurn>,
    /// Ходов подряд без прогресса (D56).
    stall: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct EditStreak {
    turn: u32,
    fingerprint: String,
    count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct McpStreak {
    turn: u32,
    fingerprint: String,
    result: BlobHash,
    count: u32,
}

impl McpStreak {
    fn follows(&self, turn: u32, fingerprint: &str) -> bool {
        self.turn.checked_add(1) == Some(turn) && self.fingerprint == fingerprint
    }

    fn advance(
        previous: Option<Self>,
        turn: u32,
        pending: &BTreeMap<String, Pending>,
        results: &[(String, ToolKind, bool, BlobHash)],
    ) -> Option<Self> {
        let [(id, kind, is_error, result)] = results else {
            return None;
        };
        let call = pending.get(id).filter(|p| p.single_mcp)?;
        let last = previous.filter(|s| s.follows(turn, &call.fingerprint));
        if call.intercepted {
            let last = last.filter(|s| s.count == 2)?;
            return Some(Self {
                turn,
                count: 3,
                ..last
            });
        }
        if *is_error || *kind != ToolKind::Exec {
            return None;
        }
        Some(Self {
            turn,
            fingerprint: call.fingerprint.clone(),
            result: result.clone(),
            count: if last.is_some_and(|s| s.result == *result) {
                2
            } else {
                1
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TurnCalls {
    turn: u32,
    /// Отсортированные отпечатки вызовов хода без повторов.
    calls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Prev {
    call_id: String,
    result: BlobHash,
    /// Прошлый результат — ошибка: повтор показывается тоже ошибкой (Ruling m-1).
    #[serde(default)]
    is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Pending {
    fingerprint: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    single_mcp: bool,
    /// Вызов меняет состояние (класс эффекта не `ReadOnly` и не `Pure`).
    mutating: bool,
    /// Детектор перехватил вызов (повтор или отказ): он не исполняется.
    intercepted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Current {
    turn: u32,
    fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TurnMark {
    fingerprint: String,
    /// Ход дал новый факт.
    fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SeenTurn {
    turn: u32,
    hashes: Vec<BlobHash>,
}

/// Ход `t` ещё в окне длины `window`, считая от хода `now` включительно.
fn in_window(t: u32, now: u32, window: u32) -> bool {
    t < now && now - t < window
}

/// Вызов этого класса меняет состояние: его исполнение сбрасывает окно повтора.
fn mutating(class: EffectClass) -> bool {
    !matches!(class, EffectClass::ReadOnly | EffectClass::Pure)
}

impl RepeatState {
    pub(super) fn on_calls(
        &mut self,
        turn: u32,
        calls: &[(String, String, Value, EffectClass)],
    ) -> Vec<Reaction> {
        // Повторный вход в тот же ход (реплей в том же процессе) не считается дважды.
        self.calls
            .retain(|c| in_window(c.turn, turn, REPEAT_WINDOW));
        let calls_in_window = &self.calls;
        self.results
            .retain(|fp, _| calls_in_window.iter().any(|c| c.calls.contains(fp)));

        let mut nudge = false;
        // После вызова, меняющего состояние, решения о повторе нет: исход мутации до
        // исполнения неизвестен, последующие вызовы пакета исполняются (Ruling I-2).
        let mut after_mutation = false;
        let mut set = Vec::with_capacity(calls.len());
        let mut reactions = Vec::with_capacity(calls.len() + 1);
        self.pending.clear();
        for (id, name, args, class) in calls {
            let fp = call_fingerprint(name, args);
            let single_mcp = calls.len() == 1 && name.starts_with("mcp_") && mutating(*class);
            let reaction = if after_mutation {
                Reaction::None
            } else if single_mcp
                && let Some(s) = &self.last_mcp
                && s.follows(turn, &fp)
                && s.count >= 2
            {
                if s.count == 2 {
                    Reaction::Reject(
                        "Two identical MCP calls returned the same result. This attempt was not executed. Check the state, change the arguments, or finish.".into(),
                    )
                } else {
                    Reaction::Block(detector::REPEAT)
                }
            } else {
                let duplicate = self.last_edit.as_ref().filter(|e| {
                    matches!(name.as_str(), "edit" | "multi_edit")
                        && e.turn.checked_add(1) == Some(turn)
                        && e.fingerprint == fp
                });
                let seen = duplicate.map_or_else(
                    || self.calls.iter().filter(|c| c.calls.contains(&fp)).count(),
                    |e| e.count as usize,
                );
                match seen + 1 {
                    1 => Reaction::None,
                    2 if duplicate.is_some() => Reaction::Reject(
                        "The identical edit already succeeded. It was not repeated. Finish the task or read the file before editing again.".into(),
                    ),
                    2 => match self.results.get(&fp) {
                        Some(p) => Reaction::ReusePrevious {
                            call_id: p.call_id.clone(),
                            result: p.result.clone(),
                            is_error: p.is_error,
                        },
                        // Прошлого результата нет: отказ того же текста, что у третьего.
                        None => Reaction::Reject(REPEAT_REJECT.to_owned()),
                    },
                    3 => Reaction::Reject(REPEAT_REJECT.to_owned()),
                    4 => {
                        nudge = true;
                        Reaction::Reject(REPEAT_REJECT.to_owned())
                    }
                    _ => Reaction::Block(detector::REPEAT),
                }
            };
            after_mutation |= mutating(*class);
            self.pending.insert(
                id.clone(),
                Pending {
                    fingerprint: fp.clone(),
                    single_mcp,
                    mutating: mutating(*class),
                    intercepted: reaction != Reaction::None,
                },
            );
            set.push(fp);
            reactions.push(reaction);
        }
        if nudge {
            reactions.push(Reaction::Nudge(REPEAT_NUDGE.to_owned()));
        }
        set.sort();
        set.dedup();
        self.current = (!set.is_empty()).then(|| Current {
            turn,
            fingerprint: set.join(","),
        });
        reactions
    }

    /// Ввод пользователя: состояние мира могло измениться — окно повтора и прошлые
    /// результаты сбрасываются (Ruling I-3).
    pub(super) fn on_user_input(&mut self) {
        self.last_edit = None;
        self.last_mcp = None;
        self.calls.clear();
        self.results.clear();
    }

    pub(super) fn on_results(
        &mut self,
        turn: u32,
        results: &[(String, ToolKind, bool, BlobHash)],
        answered: bool,
    ) -> Reaction {
        let current = self.current.take().filter(|c| c.turn == turn);
        let pending = std::mem::take(&mut self.pending);
        let previous = self.last_edit.take();
        self.last_mcp = McpStreak::advance(self.last_mcp.take(), turn, &pending, results);

        // Окно повтора — по результатам в порядке исполнения.
        let mut turn_calls: Vec<String> = Vec::new();
        // Исполненные результаты: факты хода (повтор и отказ детектора — не факты).
        let mut executed: Vec<&(String, ToolKind, bool, BlobHash)> = Vec::new();
        for r in results {
            let (id, kind, is_error, hash) = r;
            let Some(p) = pending.get(id) else {
                continue;
            };
            if p.intercepted {
                if let Some(e) = &previous
                    && e.fingerprint == p.fingerprint
                    && e.turn.checked_add(1) == Some(turn)
                {
                    if executed.is_empty() {
                        self.last_edit = Some(EditStreak {
                            turn,
                            fingerprint: p.fingerprint.clone(),
                            count: e.count.saturating_add(1),
                        });
                    }
                    continue;
                }
                turn_calls.push(p.fingerprint.clone());
                continue;
            }
            executed.push(r);
            self.last_edit =
                (p.mutating && *kind == ToolKind::Edit && !is_error).then(|| EditStreak {
                    turn,
                    fingerprint: p.fingerprint.clone(),
                    count: 1,
                });
            if p.mutating {
                self.calls.clear();
                self.results.clear();
                turn_calls.clear();
                continue;
            }
            turn_calls.push(p.fingerprint.clone());
            self.results.insert(
                p.fingerprint.clone(),
                Prev {
                    call_id: id.clone(),
                    result: hash.clone(),
                    is_error: *is_error,
                },
            );
        }
        turn_calls.sort();
        turn_calls.dedup();
        if !turn_calls.is_empty() {
            self.calls.push(TurnCalls {
                turn,
                calls: turn_calls,
            });
        }

        // Новые факты: хэш, которого нет в окне новизны.
        self.seen.retain(|s| in_window(s.turn, turn, SEEN_WINDOW));
        let fresh = executed
            .iter()
            .any(|(_, _, _, h)| !self.seen.iter().any(|s| s.hashes.contains(h)));
        let mut hashes: Vec<BlobHash> = executed.iter().map(|(_, _, _, h)| h.clone()).collect();
        hashes.sort_by(|a, b| a.0.cmp(&b.0));
        hashes.dedup();
        self.seen.push(SeenTurn { turn, hashes });

        // Застой (D56): прогресс — новый факт, успешный `Edit` или `Exec`, ответ
        // пользователя на `ask_user`, ответ top.
        // Исполненный `Control` (`ask_user` отвечен) — тоже прогресс: ход пользователя
        // (Ruling N-1 ревью задачи 6).
        let changed = executed.iter().any(|(_, kind, err, _)| match kind {
            ToolKind::Edit | ToolKind::Exec | ToolKind::Remote => !err,
            ToolKind::Control => true,
            ToolKind::Read => false,
        });
        if fresh || changed || answered {
            self.stall = 0;
        } else {
            self.stall += 1;
        }

        // Цикл (D55).
        let mut cycle = None;
        if let Some(c) = current {
            self.turns.push(TurnMark {
                fingerprint: c.fingerprint,
                fresh,
            });
            let extra = self.turns.len().saturating_sub(CYCLE_WINDOW);
            self.turns.drain(..extra);
            if self.cycle_at.is_some_and(|t| turn - t > CYCLE_SPAN) {
                self.cycle_at = None;
            }
            if is_cycle(&self.turns) {
                cycle = Some(if self.cycle_at.is_some() {
                    Reaction::Block(detector::CYCLE)
                } else {
                    // Без очистки скользящее окно сработало бы на следующем ходу (`Y,X,Y,X`).
                    self.cycle_at = Some(turn);
                    self.turns.clear();
                    Reaction::Nudge(CYCLE_NUDGE.to_owned())
                });
            }
        }

        match cycle {
            Some(r @ Reaction::Block(_)) => r,
            _ if self.stall >= STALL_TURNS => Reaction::Block(detector::STALL),
            Some(r) => r,
            None => Reaction::None,
        }
    }
}

/// `X,Y,X,Y` (X ≠ Y) или `X,Y,Z,X,Y,Z` (попарно разные) в конце окна, и повторная
/// половина не дала новых фактов.
fn is_cycle(t: &[TurnMark]) -> bool {
    fn fp(m: &TurnMark) -> &str {
        &m.fingerprint
    }
    let n = t.len();
    if n >= 4 {
        let w = &t[n - 4..];
        if fp(&w[0]) == fp(&w[2])
            && fp(&w[1]) == fp(&w[3])
            && fp(&w[0]) != fp(&w[1])
            && w[2..].iter().all(|m| !m.fresh)
        {
            return true;
        }
    }
    if n >= 6 {
        let w = &t[n - 6..];
        let distinct = fp(&w[0]) != fp(&w[1]) && fp(&w[1]) != fp(&w[2]) && fp(&w[0]) != fp(&w[2]);
        if distinct && (0..3).all(|i| fp(&w[i]) == fp(&w[i + 3])) && w[3..].iter().all(|m| !m.fresh)
        {
            return true;
        }
    }
    false
}
