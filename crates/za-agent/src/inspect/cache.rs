//! NFR-06. Разделяем расход сжатия, запросов после сброса и обычных ходов.
//! Неполные данные не годятся для проверки порога по доле кэша.
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use za_protocol::{Actor, Event, EventKind, SCHEMA_V};

use super::is_compact;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CachePhase {
    pub requests: u64,
    pub measured: u64,
    pub input: u64,
    pub cached: u64,
    /// Доля по токенам только при полном учёте запросов группы.
    pub share: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CacheByPhase {
    pub initial: CachePhase,
    pub steady: CachePhase,
    pub compact: CachePhase,
    /// Исключает только саму суммаризацию. Включает первый вызов после сброса.
    pub non_compact_share: Option<f64>,
    /// Условный максимум при повторном использовании только предыдущего KV.
    /// В начале и после сброса допускаем полностью прогретый кэш.
    pub single_slot_ceiling: Option<f64>,
    /// Самый большой ввод без попадания в кэш, кроме суммаризации.
    pub peak_fresh: Option<CachePeak>,
    pub unmatched_usage: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CachePeak {
    pub turn: u64,
    pub initial: bool,
    pub input: u64,
    pub fresh: u64,
    /// Сравнение с предыдущим запросом без сжатия, в том числе после сброса.
    pub diff: Option<PrefixDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrefixDiff {
    pub prefix_changed: bool,
    pub previous_messages: usize,
    pub current_messages: usize,
    pub shared: usize,
}

fn diff(before: &Value, after: &Value) -> Option<PrefixDiff> {
    let a = before["messages"].as_array()?;
    let b = after["messages"].as_array()?;
    for field in [&before["prefix"], &after["prefix"]]
        .into_iter()
        .chain(a)
        .chain(b)
    {
        let s = field.as_str()?;
        if s.len() != 64
            || !s
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return None;
        }
    }
    Some(PrefixDiff {
        prefix_changed: before["prefix"] != after["prefix"],
        previous_messages: a.len(),
        current_messages: b.len(),
        shared: a.iter().zip(b).take_while(|(x, y)| x == y).count(),
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Initial,
    Steady,
    Compact,
}

impl CacheByPhase {
    fn group(&mut self, phase: Phase) -> &mut CachePhase {
        match phase {
            Phase::Initial => &mut self.initial,
            Phase::Steady => &mut self.steady,
            Phase::Compact => &mut self.compact,
        }
    }
}

fn label<'a>(p: &'a Value, field: &str) -> Option<&'a str> {
    p.get(field)?.as_str().filter(|s| !s.is_empty())
}

#[derive(Default)]
struct SingleSlot {
    capacity: Option<u64>,
    fresh: u64,
    comparisons: u64,
}

impl SingleSlot {
    fn record(
        mut self,
        phase: Phase,
        input: u64,
        cached: u64,
        output: Option<u64>,
    ) -> Option<Self> {
        if phase == Phase::Compact {
            self.capacity = None;
            return Some(self);
        }
        if phase == Phase::Steady
            && let Some(max) = self.capacity
        {
            if cached > max {
                return None;
            }
            self.comparisons += 1;
            self.fresh = self.fresh.checked_add(input.saturating_sub(max))?;
        }
        self.capacity = Some(input.checked_add(output?)?);
        Some(self)
    }

    fn ceiling(&self, total: u64) -> Option<f64> {
        (self.comparisons > 0 && total > 0).then(|| (total - self.fresh) as f64 / total as f64)
    }
}

pub(super) fn breakdown(events: &[Event]) -> CacheByPhase {
    let mut result = CacheByPhase::default();
    let mut previous = None;
    let mut previous_request = None;
    let mut peak: Option<(usize, CachePeak)> = None;
    let mut pending = BTreeMap::new();
    let mut slot = Some(SingleSlot::default());
    for (order, e) in events.iter().enumerate() {
        match e.kind {
            EventKind::ContextPruned | EventKind::ContextCompacted => {
                previous = None;
                continue;
            }
            EventKind::ModelRequest | EventKind::ModelUsage => {}
            _ => continue,
        }
        let p = &e.payload;
        let endpoint = label(p, "endpoint");
        let key = label(p, "effect_key");
        let turn = p.get("turn").and_then(Value::as_u64);
        let clean = !e.tainted && e.schema_v == SCHEMA_V;
        match e.kind {
            EventKind::ModelRequest => {
                if !pending.is_empty() {
                    slot = None;
                }
                let phase = if is_compact(e) {
                    Phase::Compact
                } else {
                    let first = previous.is_none() || previous != endpoint;
                    previous = endpoint;
                    if first { Phase::Initial } else { Phase::Steady }
                };
                result.group(phase).requests += 1;
                // Повторная отправка с тем же ключом не закрывает первый запрос.
                if clean
                    && e.actor == Actor::Runtime
                    && let (Some(k), Some(t), Some(name)) = (key, turn, endpoint)
                {
                    pending.insert(k, (phase, t, name, order, previous_request, p));
                    if phase != Phase::Compact {
                        previous_request = Some(p);
                    }
                }
            }
            EventKind::ModelUsage => {
                let Some((phase, t, name, order, before, request)) =
                    key.and_then(|k| pending.remove(k))
                else {
                    result.unmatched_usage += 1;
                    continue;
                };
                if !clean
                    || e.actor != Actor::Model
                    || turn != Some(t)
                    || endpoint != Some(name)
                    || is_compact(e) != (phase == Phase::Compact)
                {
                    result.unmatched_usage += 1;
                    continue;
                }
                let u = &p["usage"];
                if let (Some(input), Some(cached)) = (u["input"].as_u64(), u["cached"].as_u64())
                    && input > 0
                    && cached <= input
                {
                    let group = result.group(phase);
                    if let (Some(total), Some(hits)) = (
                        group.input.checked_add(input),
                        group.cached.checked_add(cached),
                    ) {
                        group.measured += 1;
                        group.input = total;
                        group.cached = hits;
                        slot =
                            slot.and_then(|s| s.record(phase, input, cached, u["output"].as_u64()));
                        let fresh = input - cached;
                        if phase != Phase::Compact
                            && fresh > 0
                            && peak.as_ref().is_none_or(|(index, best)| {
                                fresh > best.fresh || (fresh == best.fresh && order < *index)
                            })
                        {
                            peak = Some((
                                order,
                                CachePeak {
                                    turn: t,
                                    initial: phase == Phase::Initial,
                                    input,
                                    fresh,
                                    diff: before.and_then(|p| diff(p, request)),
                                },
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if result.unmatched_usage == 0 {
        for group in [&mut result.initial, &mut result.steady, &mut result.compact] {
            if group.input > 0 && group.measured == group.requests {
                group.share = Some(group.cached as f64 / group.input as f64);
            }
        }
        let a = &result.initial;
        let b = &result.steady;
        if a.requests == a.measured
            && b.requests == b.measured
            && let Some(n) = a.input.checked_add(b.input)
            && n > 0
        {
            result.non_compact_share = Some((a.cached + b.cached) as f64 / n as f64);
            if result.compact.measured == result.compact.requests {
                result.single_slot_ceiling = slot.and_then(|s| s.ceiling(n));
            }
            result.peak_fresh = peak.map(|(_, item)| item);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn optimistic_slot_uses_output_and_grants_full_hits_on_restarts() {
        let slot = SingleSlot::default()
            .record(Phase::Initial, 100, 10, Some(20))
            .unwrap();
        assert_eq!(slot.ceiling(100), None);
        let slot = slot
            .record(Phase::Steady, 200, 120, Some(0))
            .unwrap()
            .record(Phase::Compact, 800, 0, None)
            .unwrap()
            .record(Phase::Steady, 400, 0, Some(0))
            .unwrap()
            .record(Phase::Initial, 500, 0, Some(0))
            .unwrap();
        assert_eq!(slot.ceiling(1200), Some(1120.0 / 1200.0));
        assert!(slot.record(Phase::Steady, 800, 501, Some(0)).is_none());
        assert!(
            SingleSlot::default()
                .record(Phase::Initial, 1, 0, None)
                .is_none()
        );
        assert!(
            SingleSlot::default()
                .record(Phase::Initial, u64::MAX, 0, Some(1))
                .is_none()
        );
    }

    #[test]
    fn compare_only_the_common_leading_messages_and_valid_digests() {
        let (a, b, c) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        let first = json!({"prefix":a,"messages":[b,c,b]});
        let mut next = json!({"prefix":a,"messages":[b,a,b,c]});
        assert_eq!(
            diff(&first, &next),
            Some(PrefixDiff {
                prefix_changed: false,
                previous_messages: 3,
                current_messages: 4,
                shared: 1
            })
        );
        next["prefix"] = json!(b);
        assert!(diff(&first, &next).unwrap().prefix_changed);
        next["messages"][3] = json!("x".repeat(64));
        assert!(diff(&first, &next).is_none());
        assert!(diff(&Value::Null, &first).is_none());
    }
}
