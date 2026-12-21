//! Числовая сводка для UI. Содержимое блоков, их хэши и адрес модели остаются локальными.
use super::{InspectError, ProjectStore, RunId, Serialize, Verified, verified};
use za_protocol::EventKind;

#[derive(Serialize)]
struct Block {
    name: &'static str,
    bytes: usize,
    tokens: u32,
    delta: Option<i64>,
    changed: Option<bool>,
}

#[derive(Serialize)]
struct Forecast {
    window: u32,
    reserve: u32,
    prune: u32,
    compact: u32,
    results: usize,
    bytes: usize,
}

/// Запрос главного исполнителя и сравнение с предыдущим ходом.
#[derive(Serialize)]
pub struct ContextOverview {
    turn: u32,
    previous: Option<u32>,
    bytes: usize,
    blocks: Vec<Block>,
    estimate: u32,
    input: Option<u64>,
    cached: Option<u64>,
    n_ctx: u32,
    next_turn: u32,
    forecast: Option<Forecast>,
}

fn summary(current: Verified, previous: Option<Verified>) -> ContextOverview {
    let now = current.inspection;
    let before = previous.as_ref().map(|p| &p.inspection);
    let blocks = now
        .blocks
        .iter()
        .map(|b| {
            let old = before.and_then(|p| p.blocks.iter().find(|item| item.name == b.name));
            Block {
                name: b.name,
                bytes: b.bytes,
                tokens: b.tokens,
                delta: old.map(|o| b.bytes as i64 - o.bytes as i64),
                changed: old.and_then(|o| Some(o.hash.as_ref()? != b.hash.as_ref()?)),
            }
        })
        .collect();
    let window = current.window;
    let at = |share: f32| (f64::from(share) * f64::from(window)).ceil() as u32;
    let forecast = current.config.map(|cfg| Forecast {
        window,
        reserve: now.request.max_output_tokens.unwrap_or_default(),
        prune: at(cfg.prune_at),
        compact: at(cfg.compact_at),
        results: current.candidates.0,
        bytes: current.candidates.1,
    });
    ContextOverview {
        turn: now.turn,
        previous: before.map(|p| p.turn),
        bytes: current.bytes,
        blocks,
        estimate: now.estimate,
        input: now.input.filter(|&n| n > 0),
        cached: current.cached,
        n_ctx: now.n_ctx,
        next_turn: now.next_turn,
        forecast,
    }
}

/// Два отдельных хода из последних 64 событий запроса, расхода или смены окна.
/// Сравниваем только подтверждённые запросы. Не выдаём неполную выборку за пустую.
pub async fn context_overview(
    store: &ProjectStore,
    root: RunId,
) -> Result<Option<ContextOverview>, InspectError> {
    const LIMIT: usize = 64;
    let events = store.context_events(root, LIMIT).await?;
    let Some(current) = verified(store, root, None, &events).await? else {
        return if events.len() == LIMIT {
            Err(InspectError::Bad(
                "в последних событиях нет обычного запроса".into(),
            ))
        } else {
            Ok(None)
        };
    };
    let previous = events
        .iter()
        .filter(|e| e.kind == EventKind::ModelRequest && !super::is_compact(e))
        .filter_map(super::turn_of)
        .filter(|&t| t < current.inspection.turn)
        .max();
    let before = match previous {
        Some(turn) => verified(store, root, Some(turn), &events).await?,
        None => None,
    };
    Ok(Some(summary(current, before)))
}
