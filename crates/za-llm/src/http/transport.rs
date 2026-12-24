//! HTTP-транспорт коннекторов: таймауты (D26), прокси, SSE, ошибки по классам.
//!
//! Тело читается через `Response::chunk()` без функции `stream` reqwest (D2).
//! Таймаут до первого байта ограничивает ожидание заголовков ответа, idle-таймаут —
//! паузу перед каждым чанком тела. Drop [`SseResponse`] закрывает соединение.

use std::collections::VecDeque;
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use super::limits::classify_status;
use super::secret::{Secret, SecretSource, redact};
use super::sse::{SseEvent, SseParser};
use crate::config::EndpointConfig;
use crate::error::{ErrorClass, ModelError};

/// Сколько тела ответа с ошибкой читается для сообщения.
const ERROR_BODY_LIMIT: usize = 64 * 1024;
/// Предел паузы между чанками тела ответа с ошибкой: класс уже известен по статусу.
const ERROR_BODY_IDLE: Duration = Duration::from_secs(10);
/// Предел тела JSON-ответа (`/models`, `/props` и т. п.).
const JSON_BODY_LIMIT: usize = 32 * 1024 * 1024;

/// Таймауты запроса.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Установка соединения (TCP и TLS).
    pub connect: Duration,
    /// От отправки запроса до заголовков ответа.
    pub first_byte: Duration,
    /// Пауза между чанками тела.
    pub idle: Duration,
}

impl Timeouts {
    /// Локальный эндпоинт (D26): 2 с, 300 с, 90 с.
    pub fn local() -> Self {
        Self::secs(2, 300, 90)
    }

    /// Облачный эндпоинт (D26): 10 с, 120 с, 90 с.
    pub fn cloud() -> Self {
        Self::secs(10, 120, 90)
    }

    /// Зонды локальных серверов: 2 с, 5 с, 5 с (как `probe_llama` R0).
    pub fn probe_local() -> Self {
        Self::secs(2, 5, 5)
    }

    /// Зонды облака: 10 с, 10 с, 10 с.
    pub fn probe_cloud() -> Self {
        Self::secs(10, 10, 10)
    }

    const fn secs(connect: u64, first_byte: u64, idle: u64) -> Self {
        Self {
            connect: Duration::from_secs(connect),
            first_byte: Duration::from_secs(first_byte),
            idle: Duration::from_secs(idle),
        }
    }
}

/// HTTP-клиент коннекторов. Клонирование дешёвое: `reqwest::Client` разделяет пул
/// соединений через `Arc`.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    /// Ошибка сборки клиента (инициализация TLS) не паникует, а возвращается
    /// каждым запросом как `Transport`.
    client: Result<reqwest::Client, String>,
    local: bool,
    protect: bool,
    timeouts: Timeouts,
    zam: Option<ZamRoute>,
}

#[derive(Debug, Clone)]
struct ZamRoute {
    subscription: Option<(Secret, Secret)>,
    refresh: Option<std::sync::Arc<dyn super::CodexRefresh>>,
    base: String,
    path: &'static str,
    port: u16,
    key: Secret,
}

impl HttpTransport {
    /// Локальный эндпоинт: прокси из окружения не используются (D26).
    pub fn local(t: Timeouts) -> Self {
        Self::build(t, true)
    }

    /// Облачный эндпоинт: прокси из окружения (`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`).
    pub fn cloud(t: Timeouts) -> Self {
        Self::build(t, false)
    }

    fn build(t: Timeouts, local: bool) -> Self {
        let mut b = reqwest::Client::builder()
            .connect_timeout(t.connect)
            // Перенаправление API — ошибка конфигурации: POST по 3xx не повторяется,
            // ответ классифицируется как есть.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("zero-agent/", env!("CARGO_PKG_VERSION")));
        if local {
            b = b.no_proxy();
        }
        let client = b.build().map_err(|e| {
            let m = error_chain(&e);
            tracing::error!(error = %m, "HTTP-клиент не собран");
            m
        });
        Self {
            client,
            local,
            protect: !local,
            timeouts: t,
            zam: None,
        }
    }

    // A loopback mediator or a local quota pool cannot downgrade a cloud model.
    pub(crate) fn for_endpoint(mut self, ep: &EndpointConfig) -> Self {
        self.protect |= ep.pool() == crate::caps::PoolKind::Cloud
            || !ep.host_is_local()
            || ep.zam_proxy.is_some();
        self
    }

    fn json_request<B: serde::Serialize + ?Sized>(
        &self,
        target: &str,
        body: &B,
        redact: &[&Secret],
    ) -> Result<reqwest::RequestBuilder, ModelError> {
        let req = self.client(redact)?.post(target);
        if self.protect || self.zam.is_some() {
            let bytes = super::privacy::checked_body(body, redact)?;
            Ok(req.header(CONTENT_TYPE, "application/json").body(bytes))
        } else {
            Ok(req.json(body))
        }
    }

    /// Шлюз и зонд используют одну и ту же политику. При ошибке маршрута
    /// запрещён повтор напрямую. В URL профиля ключ установки не попадает.
    pub(crate) fn routed(
        &self,
        ep: &EndpointConfig,
        source: &dyn SecretSource,
    ) -> Result<Self, ModelError> {
        if ep.backend == crate::caps::BackendKind::CodexSubscription {
            let invalid = || {
                ModelError::new(
                    ErrorClass::Auth,
                    "подписка не подключена для этой команды. Для проверки используйте bfg models probe, для входа bfg models login",
                )
            };
            ep.validate().map_err(|_| invalid())?;
            let session = source.subscription(&ep.id).ok_or_else(invalid)?;
            if session.port == 0
                || session.key.expose().len() != 32
                || !session.key.expose().bytes().all(|b| b.is_ascii_hexdigit())
                || session.access.expose().is_empty()
                || session.account.expose().is_empty()
            {
                return Err(invalid());
            }
            let mut routed = Self::local(self.timeouts);
            routed.zam = Some(ZamRoute {
                base: crate::config::CODEX_BASE.to_owned(),
                path: "codex/backend-api/codex",
                port: session.port,
                key: session.key,
                subscription: Some((session.access, session.account)),
                refresh: source.subscription_refresh(&ep.id),
            });
            return Ok(routed);
        }
        let Some(z) = &ep.zam_proxy else {
            return Ok(self.clone().for_endpoint(ep));
        };
        let invalid =
            || ModelError::new(ErrorClass::Auth, "неверный маршрут или ключ посредника ZAM");
        let path = ep.zam_path().ok_or_else(invalid)?;
        if ep.validate().is_err() {
            return Err(invalid());
        }
        let key = source.get(&z.key_ref).ok_or_else(invalid)?;
        if key.expose().len() != 32 || !key.expose().bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        // Локальный транспорт игнорирует системный HTTP_PROXY, таймаут остаётся облачным.
        let mut routed = if self.local {
            self.clone()
        } else {
            Self::local(self.timeouts)
        };
        routed.zam = Some(ZamRoute {
            subscription: None,
            refresh: None,
            base: ep.effective_base_url(),
            path,
            port: z.port,
            key,
        });
        Ok(routed)
    }

    fn target<'a>(
        &'a self,
        url: &'a str,
        secrets: &[&'a Secret],
    ) -> Result<(std::borrow::Cow<'a, str>, Vec<&'a Secret>), ModelError> {
        let mut mask = secrets.to_vec();
        let Some(z) = &self.zam else {
            return Ok((url.into(), mask));
        };
        let tail = url
            .strip_prefix(&z.base)
            .filter(|s| s.starts_with('/'))
            .ok_or_else(|| ModelError::new(ErrorClass::Auth, "несовпадение маршрута ZAM"))?;
        if let Some((access, account)) = &z.subscription {
            if tail != "/responses" && tail != crate::config::CODEX_MODELS {
                return Err(ModelError::new(
                    ErrorClass::Auth,
                    "неизвестный маршрут подписки",
                ));
            }
            mask.extend([access, account]);
        }
        mask.push(&z.key);
        Ok((
            format!(
                "http://127.0.0.1:{}/k/{}/{}{}",
                z.port,
                z.key.expose(),
                z.path,
                tail
            )
            .into(),
            mask,
        ))
    }

    pub fn timeouts(&self) -> Timeouts {
        self.timeouts
    }

    /// `POST` с телом JSON и ответом `text/event-stream`. Статус ≠ 2xx — `Err` по
    /// [`classify_status`] с телом, очищенным от ключей `redact`. Ответ 200 с
    /// `application/json` вместо стрима — `Malformed`.
    /// Тело — любое `Serialize`: обычно `Value`, у Anthropic — готовый текст
    /// (`RawValue`), чтобы части тела ушли без пересериализации.
    pub async fn post_sse<B: serde::Serialize + ?Sized>(
        &self,
        url: &str,
        mut headers: HeaderMap,
        body: &B,
        redact: &[&Secret],
    ) -> Result<SseResponse, ModelError> {
        if !headers.contains_key(ACCEPT) {
            headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        }
        let (target, mask) = self.target(url, redact)?;
        let redact = mask.as_slice();
        let mut resp = self
            .request(headers, redact, |mask| {
                self.json_request(target.as_ref(), body, mask)
            })
            .await?;
        let is_json = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.trim_start().starts_with("application/json"));
        if is_json {
            // 200 с JSON вместо стрима (прокси, сервер проигнорировал `stream`).
            // При ротации доступа текущий токен мог смениться во время стрима.
            if self.zam.as_ref().is_some_and(|z| z.subscription.is_some()) {
                return Err(ModelError::new(
                    ErrorClass::Malformed,
                    "ожидался text/event-stream, получен application/json",
                ));
            }
            let body = self.error_body(&mut resp, redact).await;
            return Err(ModelError::new(
                ErrorClass::Malformed,
                format!("ожидался text/event-stream, получен application/json: {body}"),
            ));
        }
        Ok(SseResponse {
            headers: resp.headers().clone(),
            resp,
            parser: SseParser::new(),
            pending: VecDeque::new(),
            idle: self.timeouts.idle,
            ended: false,
            unterminated: None,
        })
    }

    /// `GET` с ответом JSON.
    pub async fn get_json(
        &self,
        url: &str,
        headers: HeaderMap,
        redact: &[&Secret],
    ) -> Result<Value, ModelError> {
        let (target, mask) = self.target(url, redact)?;
        let redact = mask.as_slice();
        let resp = self
            .request(headers, redact, |mask| {
                Ok(self.client(mask)?.get(target.as_ref()))
            })
            .await?;
        self.read_json(resp, redact).await.map(|(v, _)| v)
    }

    /// `POST` с телом JSON и ответом JSON; вместе с телом — заголовки ответа (лимиты).
    pub async fn post_json(
        &self,
        url: &str,
        headers: HeaderMap,
        body: &Value,
        redact: &[&Secret],
    ) -> Result<(Value, HeaderMap), ModelError> {
        let (target, mask) = self.target(url, redact)?;
        let redact = mask.as_slice();
        let resp = self
            .request(headers, redact, |mask| {
                self.json_request(target.as_ref(), body, mask)
            })
            .await?;
        self.read_json(resp, redact).await
    }

    fn client(&self, secrets: &[&Secret]) -> Result<&reqwest::Client, ModelError> {
        self.client.as_ref().map_err(|m| {
            ModelError::new(
                ErrorClass::Transport,
                format!("HTTP-клиент не собран: {}", redact(m, secrets)),
            )
        })
    }

    /// Повтор разрешён только до начала стрима после явного отказа в доступе.
    /// Повторно проверяем тело и маскируем оба токена на том же маршруте ZAM.
    async fn request(
        &self,
        mut headers: HeaderMap,
        secrets: &[&Secret],
        build: impl Fn(&[&Secret]) -> Result<reqwest::RequestBuilder, ModelError>,
    ) -> Result<reqwest::Response, ModelError> {
        let Some(ZamRoute {
            subscription: Some((initial, account)),
            refresh,
            ..
        }) = &self.zam
        else {
            let resp = self.send(build(secrets)?, headers, secrets).await?;
            return self.check_status(resp, secrets).await;
        };
        let current = refresh.as_ref().map(|r| r.current());
        let access = current.as_ref().unwrap_or(initial);
        let mut mask = secrets.to_vec();
        mask.extend(current.as_ref());
        headers.insert("chatgpt-account-id", account.header_value("")?);
        headers.insert("originator", HeaderValue::from_static("zero_agent"));
        headers.insert(
            reqwest::header::AUTHORIZATION,
            access.header_value("Bearer ")?,
        );
        let mut resp = self.send(build(&mask)?, headers.clone(), &mask).await?;
        if resp.status() != reqwest::StatusCode::UNAUTHORIZED {
            return self.check_status(resp, &mask).await;
        }
        let body = self.error_body(&mut resp, &mask).await;
        let login = || {
            classify_status(
                401,
                &HeaderMap::new(),
                "ChatGPT session expired. Sign in again with bfg models login.",
            )
        };
        if !token_expired(&body) {
            return Err(classify_status(401, resp.headers(), &body));
        }
        drop(resp);
        let next = refresh
            .as_ref()
            .ok_or_else(login)?
            .refresh(access)
            .await
            .filter(|s| !s.expose().is_empty() && s.expose() != access.expose())
            .ok_or_else(login)?;
        mask.push(&next);
        headers.insert(
            reqwest::header::AUTHORIZATION,
            next.header_value("Bearer ")?,
        );
        let resp = self.send(build(&mask)?, headers, &mask).await?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(login());
        }
        self.check_status(resp, &mask).await
    }

    /// Отправка с таймаутом до заголовков ответа.
    async fn send(
        &self,
        req: reqwest::RequestBuilder,
        mut headers: HeaderMap,
        secrets: &[&Secret],
    ) -> Result<reqwest::Response, ModelError> {
        mark_sensitive(&mut headers, secrets);
        let fut = req.headers(headers).send();
        match tokio::time::timeout(self.timeouts.first_byte, fut).await {
            Err(_) => Err(ModelError::new(
                ErrorClass::Timeout,
                format!(
                    "нет ответа за {} мс до первого байта",
                    self.timeouts.first_byte.as_millis()
                ),
            )),
            Ok(Err(e)) => Err(from_reqwest(&e, false, secrets)),
            Ok(Ok(r)) => Ok(r),
        }
    }

    /// Статус ≠ 2xx — ошибка с телом (до 64 КиБ), очищенным от ключей.
    async fn check_status(
        &self,
        mut resp: reqwest::Response,
        secrets: &[&Secret],
    ) -> Result<reqwest::Response, ModelError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let headers = resp.headers().clone();
        let text = self.error_body(&mut resp, secrets).await;
        let err = classify_status(status.as_u16(), &headers, &text);
        tracing::debug!(status = status.as_u16(), class = ?err.class, "ответ HTTP с ошибкой");
        Err(err)
    }

    /// Тело ответа для сообщения об ошибке: до 64 КиБ, пауза между чанками не дольше
    /// 10 с, очищено от ключей и обрезано до 2 КиБ. Сбой чтения не мешает: класс
    /// ошибки уже известен, причина пишется в `debug`.
    async fn error_body(&self, resp: &mut reqwest::Response, secrets: &[&Secret]) -> String {
        let idle = self.timeouts.idle.min(ERROR_BODY_IDLE);
        let body = match read_body(resp, idle, ERROR_BODY_LIMIT, true, secrets).await {
            Ok(b) => b,
            Err(e) => {
                tracing::debug!(error = %e, "тело ответа с ошибкой не дочитано");
                Vec::new()
            }
        };
        redact(&String::from_utf8_lossy(&body), secrets)
    }

    async fn read_json(
        &self,
        resp: reqwest::Response,
        secrets: &[&Secret],
    ) -> Result<(Value, HeaderMap), ModelError> {
        let mut resp = resp;
        let headers = resp.headers().clone();
        let body = read_body(
            &mut resp,
            self.timeouts.idle,
            JSON_BODY_LIMIT,
            false,
            secrets,
        )
        .await?;
        let v = serde_json::from_slice(&body)
            .map_err(|e| ModelError::new(ErrorClass::Malformed, format!("тело не JSON: {e}")))?;
        Ok((v, headers))
    }
}

fn token_expired(body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    ["/error/code", "/detail/code", "/code"]
        .iter()
        .any(|key| value.pointer(key).and_then(Value::as_str) == Some("token_expired"))
}

/// Ответ `text/event-stream`. Drop закрывает соединение.
pub struct SseResponse {
    /// Заголовки ответа (лимиты провайдера — [`super::parse_rate_limits`]).
    pub headers: HeaderMap,
    resp: reqwest::Response,
    parser: SseParser,
    pending: VecDeque<SseEvent>,
    idle: Duration,
    /// Поток кончился или дал ошибку: дальше только `Ok(None)`.
    ended: bool,
    /// Событие из строки без конца строки, на которой кончилось тело.
    unterminated: Option<SseEvent>,
}

impl SseResponse {
    /// Следующее событие; `Ok(None)` — поток закрыт сервером штатно. Пауза перед
    /// каждым чанком не дольше idle-таймаута (`Timeout`); обрыв тела, в том числе
    /// штатный конец посреди строки, — `StreamCut`; невалидный UTF-8 или слишком длинная строка — `Malformed`. После ошибки
    /// следующие вызовы дают `Ok(None)`.
    pub async fn next_event(&mut self) -> Result<Option<SseEvent>, ModelError> {
        loop {
            if let Some(ev) = self.pending.pop_front() {
                return Ok(Some(ev));
            }
            if let Some(m) = self.parser.malformed() {
                let err = ModelError::new(ErrorClass::Malformed, m.to_owned());
                self.end();
                return Err(err);
            }
            if self.ended {
                return Ok(None);
            }
            match tokio::time::timeout(self.idle, self.resp.chunk()).await {
                Err(_) => {
                    self.end();
                    return Err(ModelError::new(
                        ErrorClass::Timeout,
                        format!("нет данных стрима {} мс", self.idle.as_millis()),
                    ));
                }
                Ok(Err(e)) => {
                    self.end();
                    // Ключей в ответе нет, поэтому URL (в нём может быть ключ в query)
                    // убирается из текста целиком.
                    return Err(from_reqwest(&e.without_url(), true, &[]));
                }
                Ok(Ok(Some(bytes))) => {
                    let evs = self.parser.push(&bytes);
                    self.pending.extend(evs);
                }
                Ok(Ok(None)) if self.parser.has_partial_line() => {
                    // Соединение закрылось посреди строки (ответ без chunked и без
                    // `Content-Length`): обрезанная строка — обрыв, а не событие.
                    // Коннектор может забрать её через `take_unterminated`: строка
                    // `data: [DONE]` без перевода строки — штатный конец потока.
                    let partial = self.parser.finish();
                    self.end();
                    self.unterminated = partial;
                    return Err(ModelError::new(
                        ErrorClass::StreamCut,
                        "стрим закрыт посреди строки SSE",
                    ));
                }
                Ok(Ok(None)) => {
                    self.ended = true;
                    self.pending.extend(self.parser.finish());
                }
            }
        }
    }

    /// Событие из последней строки без конца строки, если тело кончилось на ней
    /// (после `StreamCut` от [`Self::next_event`]). Была ли это законченная строка
    /// (`data: [DONE]`, финальный чанк провайдера) или обрезок, решает коннектор.
    pub fn take_unterminated(&mut self) -> Option<SseEvent> {
        self.unterminated.take()
    }

    /// Конец потока после ошибки: разборщик больше не опрашивается.
    fn end(&mut self) {
        self.ended = true;
        self.pending.clear();
        self.parser = SseParser::new();
    }
}

/// Читает тело до `limit` байт с idle-таймаутом на чанк. `truncate_ok` — превышение
/// предела не ошибка (тело ошибки обрезается), иначе `Malformed`.
async fn read_body(
    resp: &mut reqwest::Response,
    idle: Duration,
    limit: usize,
    truncate_ok: bool,
    secrets: &[&Secret],
) -> Result<Vec<u8>, ModelError> {
    let mut out = Vec::new();
    loop {
        match tokio::time::timeout(idle, resp.chunk()).await {
            Err(_) => {
                return Err(ModelError::new(
                    ErrorClass::Timeout,
                    format!("нет данных тела {} мс", idle.as_millis()),
                ));
            }
            Ok(Err(e)) => return Err(from_reqwest(&e, true, secrets)),
            Ok(Ok(None)) => return Ok(out),
            Ok(Ok(Some(b))) => {
                out.extend_from_slice(&b);
                if out.len() > limit {
                    if truncate_ok {
                        out.truncate(limit);
                        return Ok(out);
                    }
                    return Err(ModelError::new(
                        ErrorClass::Malformed,
                        format!("тело ответа больше {limit} байт"),
                    ));
                }
            }
        }
    }
}

/// Заголовки, содержащие ключ, помечаются `sensitive` (не печатаются в `Debug`).
fn mark_sensitive(headers: &mut HeaderMap, secrets: &[&Secret]) {
    for v in headers.values_mut() {
        let bytes = v.as_bytes();
        if secrets.iter().any(|s| {
            let k = s.expose().as_bytes();
            !k.is_empty() && bytes.windows(k.len()).any(|w| w == k)
        }) {
            v.set_sensitive(true);
        }
    }
}

/// Ошибка reqwest → класс. `in_body` — ошибка при чтении тела: обрыв стрима.
fn from_reqwest(e: &reqwest::Error, in_body: bool, secrets: &[&Secret]) -> ModelError {
    let class = reqwest_class(
        e.is_connect(),
        e.is_timeout(),
        e.is_builder(),
        in_body,
        is_tls_error(e),
    );
    let text = redact(&error_chain(e), secrets);
    if class == ErrorClass::Auth {
        return ModelError::new(class, format!("TLS: {text}"));
    }
    ModelError::new(class, text)
}

/// Класс ошибки reqwest по её признакам.
///
/// Ошибка TLS при установке соединения (`is_connect`: сертификат, рукопожатие,
/// `https://` на порт без TLS — рукопожатие идёт в коннекторе) ожиданием не лечится:
/// это ошибка конфигурации или безопасности. Класс `Auth` (подлинность сервера не
/// подтверждена): без повторов, зонд даёт `Inactive`, предохранитель выключает
/// эндпоинт до сброса пользователем вместо циклов «открыт — проба» (D22). Ошибка TLS
/// на уже установленном соединении (alert балансировщика, сбой расшифровки, в том
/// числе на соединении из пула) — разовый сбой: `Transport` при отправке, `StreamCut`
/// при чтении тела, оба повторяются.
/// Прочий сбой соединения, в том числе таймаут connect (на Windows закрытый порт
/// отвечает только по таймауту), — `Transport`: сервер недоступен.
fn reqwest_class(
    connect: bool,
    timeout: bool,
    builder: bool,
    in_body: bool,
    tls: bool,
) -> ErrorClass {
    if connect && tls {
        ErrorClass::Auth
    } else if connect {
        ErrorClass::Transport
    } else if timeout {
        ErrorClass::Timeout
    } else if builder {
        ErrorClass::BadRequest
    } else if in_body {
        ErrorClass::StreamCut
    } else {
        ErrorClass::Transport
    }
}

/// В цепочке причин есть `rustls::Error`. tokio-rustls отдаёт его внутри `io::Error`,
/// а hyper-rustls заворачивает ещё раз в `io::Error`; `io::Error::source` пропускает
/// вложенную ошибку, поэтому спуск через `io::Error` идёт по `get_ref`.
fn is_tls_error(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur = Some(e);
    while let Some(c) = cur {
        if c.is::<rustls::Error>() {
            return true;
        }
        cur = match c
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref())
        {
            Some(inner) => Some(inner as &(dyn std::error::Error + 'static)),
            None => c.source(),
        };
    }
    false
}

/// Текст ошибки вместе с цепочкой причин: `Display` reqwest без них неинформативен.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(c) = src {
        s.push_str(": ");
        s.push_str(&c.to_string());
        src = c.source();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Обёртка с причиной, как ошибки hyper-util и reqwest.
    #[derive(Debug)]
    struct Wrap(Box<dyn std::error::Error + Send + Sync>);
    impl std::fmt::Display for Wrap {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("client error (Connect)")
        }
    }
    impl std::error::Error for Wrap {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&*self.0)
        }
    }

    #[test]
    fn tls_is_auth_only_while_connecting() {
        // (connect, timeout, builder, in_body, tls)
        assert_eq!(
            reqwest_class(true, false, false, false, true),
            ErrorClass::Auth
        );
        // TLS на установленном соединении: при отправке и при чтении тела — повторяемо.
        let send = reqwest_class(false, false, false, false, true);
        let body = reqwest_class(false, false, false, true, true);
        assert_eq!(send, ErrorClass::Transport);
        assert_eq!(body, ErrorClass::StreamCut);
        assert!(send.retryable() && body.retryable());
        // Без TLS — прежние классы.
        assert_eq!(
            reqwest_class(true, false, false, false, false),
            ErrorClass::Transport
        );
        assert_eq!(
            reqwest_class(false, true, false, true, false),
            ErrorClass::Timeout
        );
        assert_eq!(
            reqwest_class(false, false, true, false, false),
            ErrorClass::BadRequest
        );
        assert_eq!(
            reqwest_class(false, false, false, true, false),
            ErrorClass::StreamCut
        );
    }

    #[test]
    fn tls_error_found_in_cause_chain() {
        let cert = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let io = std::io::Error::new(std::io::ErrorKind::InvalidData, cert);
        // Как у hyper-rustls: `io::Error` внутри `io::Error`.
        let io = std::io::Error::other(io);
        assert!(is_tls_error(&Wrap(Box::new(Wrap(Box::new(io))))));
        let alert = rustls::Error::AlertReceived(rustls::AlertDescription::HandshakeFailure);
        assert!(is_tls_error(&Wrap(Box::new(alert))));

        let refused = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        assert!(!is_tls_error(&Wrap(Box::new(refused))));
        let plain = std::io::Error::other("timed out");
        assert!(!is_tls_error(&plain));
    }
}
