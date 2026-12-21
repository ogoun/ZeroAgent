//! CTX-006. Размер в байтах остаётся верхней границей. Если текст плотнее
//! оценки 4 байта на токен, проверяем видимую часть вместе с указателем.
use super::{Cut, SpillJob};
use crate::context::{
    SPILL_NOT_SAVED, SPILL_SEARCH, digest_view, spill_cut, spill_path, write_spill,
};
use crate::prompt::escape_untrusted;
use tokio::task::{JoinError, spawn_blocking};
use tokio::time::{Duration, Instant, timeout_at};

struct Meter<'a> {
    job: &'a SpillJob,
    deadline: Instant,
}

impl Meter<'_> {
    async fn count(&self, text: &str) -> Option<usize> {
        // У байтовых токенизаторов короткая строка в любом случае помещается.
        if text.len() <= self.job.tokens {
            return Some(text.len());
        }
        let (model, endpoint) = self.job.counter.as_ref()?;
        if text.len() > 256 * 1024 || Instant::now() >= self.deadline {
            return None;
        }
        timeout_at(self.deadline, model.count_tokens(endpoint, text))
            .await
            .ok()
            .flatten()
            .map(|n| n as usize)
    }

    fn smaller(&self, bytes: usize, tokens: usize) -> usize {
        // Резерв на указатель и иную плотность головы и хвоста.
        let room = self.job.tokens.saturating_sub(96);
        bytes.saturating_mul(room) / tokens.max(1)
    }
}

pub(super) async fn fit(
    raw: String,
    digest: Option<String>,
    cut: Cut,
) -> Result<String, JoinError> {
    let Some(mut limit) = cut.limit() else {
        return Ok(raw);
    };
    let (raw, escaped, digest) = spawn_blocking(move || {
        let escaped = escape_untrusted(&raw);
        (raw, escaped, digest.as_deref().map(escape_untrusted))
    })
    .await?;
    let meter = match &cut {
        Cut::Spill(job) => Some(Meter {
            job,
            deadline: Instant::now() + Duration::from_millis(500),
        }),
        _ => None,
    };
    let mut over = false;
    if escaped.len() <= limit {
        let Some(m) = &meter else { return Ok(raw) };
        let Some(count) = m.count(&escaped).await else {
            return Ok(raw);
        };
        if count <= m.job.tokens {
            return Ok(raw);
        }
        over = true;
        limit = m
            .smaller(escaped.len(), count)
            .min(escaped.len().saturating_sub(1));
    }

    // Вне лимита в байтах токенизатор получает только готовое представление.
    // Данные уже очищены и замаскированы. Повтор из журнала сюда не заходит.
    let mut pointer = SPILL_NOT_SAVED.to_owned();
    if let Some(m) = &meter {
        let dir = m.job.project_dir.clone();
        let name = m.job.name.clone();
        match spawn_blocking(move || write_spill(&dir, &name, raw.as_bytes())).await? {
            Ok(()) => pointer = format!("{SPILL_SEARCH}{}", spill_path(&m.job.name)),
            Err(e) => {
                tracing::error!(name = %m.job.name, error = %e, "вывод инструмента не выгружен в файл")
            }
        }
    }
    let view = |limit| match &digest {
        Some(d) => digest_view(d, &pointer, limit),
        None => spill_cut(&escaped, limit, &pointer).content,
    };
    let mut text = view(limit);
    let Some(m) = &meter else { return Ok(text) };
    for _ in 0..2 {
        let Some(count) = m.count(&text).await else {
            break;
        };
        if count <= m.job.tokens {
            return Ok(text);
        }
        over = true;
        limit = m.smaller(text.len(), count).min(limit.saturating_sub(1));
        text = view(limit);
    }
    if over && text.len() > m.job.tokens {
        // Если счётчик пропал после подтверждённого превышения, оставляем
        // консервативный лимит с запасом на строку omitted и путь.
        let overhead = pointer.len() + 64;
        text = view(limit.min(m.job.tokens.saturating_sub(overhead)));
    }
    Ok(text)
}
