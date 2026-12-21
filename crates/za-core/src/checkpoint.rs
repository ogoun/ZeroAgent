//! Контракт чекпоинта рабочей копии (R1-C1 D89, TOOL-009): перед каждым исполняемым
//! вызовом вида `Edit` или `Exec` пакет вызовов просит [`Checkpointer`] сохранить
//! состояние. Реализация (git plumbing или копия файлов) — в `za-tools`; здесь только
//! типы, общие для `za-agent` и `za-tools` (D99).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use za_protocol::{EffectKey, RunId};

use crate::BoxFuture;
use crate::tool::ToolKind;

/// Запрос чекпоинта перед вызовом.
#[derive(Debug, Clone)]
pub struct CheckpointRequest {
    /// Канонический корень проекта.
    pub project_dir: PathBuf,
    pub run: RunId,
    /// Ключ эффекта вызова: от него имя чекпоинта (`EffectKey::file_stem`).
    pub effect_key: EffectKey,
    /// Вид вызова: `Edit` или `Exec`.
    pub kind: ToolKind,
    /// Затронутые пути (канонические); у `Exec` может быть пусто.
    pub paths: Vec<PathBuf>,
    /// Проект доверен (D83): в недоверенном git не вызывается.
    pub trusted: bool,
}

/// Сделанный (или пропущенный) чекпоинт: payload события `checkpoint.created`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// `"<run>/<step>-<seq>"`; повтор с тем же ключом эффекта возвращает тот же чекпоинт.
    pub id: String,
    /// Вид (`za_protocol::checkpoint_kind`): `git`, `files`, `skipped`.
    pub kind: String,
    /// Ссылка git (`refs/zero-agent/checkpoints/…`) у вида `git`.
    pub git_ref: Option<String>,
    /// Коммит у вида `git`.
    pub commit: Option<String>,
    /// Причина у вида `skipped`.
    pub reason: Option<String>,
    /// Затронутые вызовом файлы (от корня проекта через `/`), не вошедшие в чекпоинт как
    /// секреты (R1-C2 D103): по имени или по содержимому. Пусто — поле не пишется.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_skipped: Vec<String>,
}

/// Поддерживаемые операции SEC-039. Имена файлов нужны для сверки с индексом.
/// Их нельзя подставлять в команду измерения.
#[derive(Debug, Clone)]
pub enum GitOperation {
    Clean {
        dirs: bool,
        ignored: bool,
    },
    ResetHead,
    Restore,
    /// Относительный каталог с завершающим "/" для сравнения с именами в индексе.
    RestoreUnder(String),
    RestoreFiles(Vec<String>),
}

/// Результат проверки перед сбросом локальных изменений или очисткой.
pub struct GitImpact {
    pub paths: Vec<String>,
    pub fingerprint: String,
    pub staged: usize,
}

/// Локальные вершины при сравнении с отслеживаемой веткой. Не разрешение на push.
pub struct GitDivergence {
    pub tracking_tip: String,
    pub source_tip: String,
    pub missing_commits: u64,
}

/// Делает чекпоинт. Сбой — не ошибка, а `Checkpoint` вида `skipped` с причиной: вызов
/// всё равно исполняется (D89).
pub trait Checkpointer: Send + Sync {
    /// Validate a worker's candidate against the checkpoint for this effect
    /// and return the BLAKE3 digest of the bytes that passed validation.
    /// No permission to write the live project is conveyed by a successful check.
    fn check_worker_edit(
        &self,
        _request: CheckpointRequest,
        _args: serde_json::Value,
        _basis: String,
    ) -> BoxFuture<'static, Result<String, &'static str>> {
        Box::pin(async { Err("worker worktree is unavailable") })
    }

    /// Только локальный граф коммитов. Никаких обращений к remote.
    fn tracking_divergence(
        &self,
        _trusted: bool,
        _remote: String,
        _source: String,
        _branch: String,
    ) -> BoxFuture<'static, Option<GitDivergence>> {
        Box::pin(async { None })
    }

    /// Предпросмотр отдельно от создания чекпоинта. Без поддержки операция запрещена.
    fn preview_git(
        &self,
        _trusted: bool,
        _operation: GitOperation,
    ) -> BoxFuture<'static, Option<GitImpact>> {
        Box::pin(async { None })
    }

    fn create(&self, req: CheckpointRequest) -> BoxFuture<'static, Checkpoint>;
}
