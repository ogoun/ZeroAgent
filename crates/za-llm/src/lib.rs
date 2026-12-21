//! Крейт za-llm: работа с моделью.
//!
//! Без функций — чистые части: канонический формат сообщений (`types`), возможности
//! провайдера (`caps`), таксономия ошибок (`error`), трейт `ModelPort` и стрим (`port`),
//! детерминированная `ScriptedModel` для тестов (`scripted`), стабильный префикс
//! промпта (`prefix`), нормализация вызовов инструментов (`normalize`). Функция
//! `http` добавляет транспорт, SSE и секреты (`http`), конфигурацию эндпоинтов
//! (`config`), зонды (`probe`) и профили моделей (`profile`), коннекторы
//! (`wire`, внутренние, D38), `gateway` — повторы и предохранитель (`resilience`),
//! общая очередь к моделям (`queue`), слоты llama.cpp (`slots`) и `Gateway`
//! (включена по умолчанию).

pub mod caps;
#[cfg(feature = "http")]
pub mod config;
pub mod error;
#[cfg(feature = "gateway")]
pub mod gateway;
#[cfg(feature = "http")]
pub mod http;
pub mod normalize;
pub mod port;
pub mod prefix;
#[cfg(feature = "http")]
pub mod probe;
#[cfg(feature = "http")]
pub mod profile;
#[cfg(feature = "gateway")]
pub mod queue;
#[cfg(feature = "gateway")]
pub mod resilience;
pub mod scripted;
#[cfg(feature = "gateway")]
pub mod slots;
pub mod types;
pub mod vision;
#[cfg(feature = "http")]
pub(crate) mod wire;

/// Коннекторы для интеграционных тестов крейта (D38). Не API: рабочий код пользуется
/// моделью только через `Gateway`.
#[cfg(feature = "http")]
#[doc(hidden)]
pub mod __test {
    pub use crate::wire::*;
}

pub use caps::{
    BackendKind, CachedTokensField, ContextSource, PoolKind, ProviderCapabilities, ReasoningField,
    TextFormat, ThinkingSupport, TokenCountSource, ToolFormat, ToolIdFormat, Wire, default_caps,
};
pub use error::{ErrorClass, ModelError};
// Явный список (D38): новый `pub` в `gateway` не расширяет поверхность крейта сам.
#[cfg(feature = "gateway")]
pub use gateway::{
    DEFAULT_LOCAL_PARALLEL, DEFAULT_PROBE_DEADLINE, DEFAULT_REPROBE_MAX, DEFAULT_REPROBE_MIN,
    EndpointView, Gateway, GatewayOptions, ResourcesView, SelectError, Selection, TOKENIZE_TIMEOUT,
};
#[cfg(feature = "env-secrets")]
pub use http::EnvSecrets;
#[cfg(feature = "http")]
pub use http::{Secret, SecretSource};
pub use port::{AbortOnDrop, BoxFuture, ModelCall, ModelPort, ModelStream, RequestMeta};
pub use prefix::{PromptBlocks, ToolSchema, prefix_hash, render_system, render_tools};
#[cfg(feature = "http")]
pub use probe::{LlamaProbe, ProbeError, probe_endpoint, probe_llama, probe_transport};
pub use scripted::ScriptedModel;
pub use types::{
    ChatRequest, CostSource, Effort, EndpointId, FinishReason, Message, ModelResponse, Part,
    QueueStatus, ReasoningMode, ReplayBlob, ResourceKindName, Role, Sampling, StreamEvent,
    ToolCall, ToolChoice, Usage, WaitState,
};
