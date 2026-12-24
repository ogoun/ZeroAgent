//! HTTP-слой коннекторов (функция `http`): транспорт с таймаутами D26, разбор SSE,
//! классификация ошибок по статусу, заголовки лимитов, секреты.

mod limits;
#[cfg(feature = "gateway")]
mod operator;
#[cfg(feature = "gateway")]
pub use operator::operator_batch;
#[cfg(feature = "gateway")]
pub(crate) use operator::{prepare_operator_history, prepare_operator_results};
mod privacy;
mod secret;
mod sse;
mod transport;

pub use limits::{
    MAX_PROVIDER_PAUSE, ProviderLimits, classify_status, parse_rate_limits, parse_retry_after,
};
pub use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
#[cfg(feature = "env-secrets")]
pub use secret::EnvSecrets;
pub use secret::{
    CodexRefresh, CodexSession, Secret, SecretSource, missing_key_reason, redact, secret_env_name,
};
pub use sse::{SseEvent, SseParser};
pub use transport::{HttpTransport, SseResponse, Timeouts};
