//! Шлюз [`WebGateway`] (D107): HTTP-клиент, редиректы, лимиты, `robots.txt`, журнал
//! обращений.
//!
//! **Клиент** — единственное место построения `reqwest::Client` в продукте вне `za-llm`
//! (D129, `cargo xtask policy`): без прокси (`no_proxy()` — иначе `HTTP_PROXY` и прокси
//! системы разрешали бы имена мимо фильтра), без cookie (функции `cookies` нет), без
//! `Accept-Encoding` (функций сжатия нет), `User-Agent: zero-agent/<версия>`, резолвер —
//! [`FilteredResolver`] (D108), `connect_timeout` из конфигурации, TLS — rustls с
//! webpki-roots.
//!
//! **Вызов** [`WebGateway::get`]: разбор и проверка URL, порт из `WebConfig::ports`, замок
//! хоста (запросы к одному хосту идут по одному: `robots.txt` запрашивается один раз,
//! интервал хоста соблюдается), `robots.txt`, лимитер, запрос, тело до `max_bytes` (у PDF с
//! кодом 2xx — до 32 МиБ, D113).
//! Редиректы исполняет сам шлюз, а не `reqwest` (`Policy::none`): каждый переход — своя
//! запись журнала, своя проверка URL и порта, `robots.txt` и место в лимитере. До 5
//! переходов на тот же хост (`http` → `https` можно, обратно — нет); иначе
//! `FetchError::Redirect` — следующий вызов модели снова пройдёт политику.
//!
//! **Дедлайн** соблюдается на каждом шаге (`timeout_at`): при истечении шлюз сам
//! возвращает `Timeout` вместе с записями, собранными до этого, и записью прерванного
//! запроса (`reason = "timeout"`).
//!
//! **Поставщик поиска** (D126) — единственное исключение фильтра адресов: второй клиент
//! с теми же свойствами (без прокси, cookie и сжатия, `Policy::none`) и резолвером
//! [`ProviderResolver`], который разрешает только хост `[web.search] url` глобальной
//! конфигурации (в любые адреса, в том числе частные) и отказывает любому другому имени.
//! Заголовки клиента поставщика — [`provider_headers`] (`Accept: application/json`,
//! `Accept-Encoding: identity`, `Accept-Language: en`; M2 ревью задачи 9).
//! Им пользуется только [`WebGateway::get_provider`]: сверка происхождения (схема,
//! нормализованный хост, порт) с настроенным, любой 3xx — ошибка без перехода (в том
//! числе без `Location` и с `Location`, который не разбирается), `robots.txt` не
//! запрашивается, лимитер общий, ответ до 1 МиБ, не дольше 20 с.
//! [`WebGateway::get`] (`web_fetch`) на тот же адрес идёт через полный фильтр и получает
//! отказ `local or private address`: исключение привязано к методу, а не к адресу.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONTENT_ENCODING, CONTENT_TYPE, HeaderMap,
    HeaderValue, LOCATION,
};
use reqwest::{Client, redirect};
use tokio::time::{Instant, timeout_at};
use url::Url;
use za_core::NetRequest;
use za_core::extract::PDF_MAX_BYTES;
use za_core::net::normalize_host;
use za_protocol::net_outcome;

use crate::addr::{FilteredResolver, ResolveFail, SystemResolver, check_url};
use crate::convert::{non_identity_coding, pdf_declared, starts_with_pdf};
use crate::limit::RateLimiter;
use crate::robots::{ROBOTS_MAX_BYTES, Rules};
use crate::{Body, FetchError, Fetched, WebConfig, WebError};

/// Предел переходов по редиректам на тот же хост.
const MAX_REDIRECTS: usize = 5;
/// Срок кэша `robots.txt` на источник.
const ROBOTS_TTL: Duration = Duration::from_secs(24 * 3600);
/// Токен агента в `robots.txt` и `User-Agent`.
const AGENT: &str = "zero-agent";
/// Сколько записей держать в кэшах источников и замков хостов без чистки.
const KEPT: usize = 1024;
/// Отказ `get_provider` и резолвера поставщика (D126).
const NOT_PROVIDER: &str = "not the configured search provider";
/// Предел ответа поставщика поиска, байт (D111, D126).
pub const PROVIDER_MAX_BYTES: u64 = 1024 * 1024;
/// Предел времени запроса к поставщику поиска (D111, D126).
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(20);
/// Предел тела PDF у страницы `web_fetch` (D113): [`PDF_MAX_BYTES`] и ещё байт — тело больше
/// предела приходит обрезанным (`Body::truncated`), и `web_fetch` отказывает без разбора.
const PDF_BODY_LIMIT: usize = PDF_MAX_BYTES + 1;

/// Заголовки каждого запроса клиента поставщика (M2 ревью задачи 9): ответ — JSON, без
/// сжатия (D107: распаковки нет), тексты ошибок SearXNG (`unresponsive_engines`) — на
/// английском. Клиент страниц (`web_fetch`) их не шлёт.
///
/// С `server.limiter` SearXNG никакие заголовки не помогают: `ip_limit` пропускает не больше
/// 4 запросов `format=json` в час с адреса (`API_MAX`, `API_WINDOW`), а проверки
/// botdetection ещё требуют `text/html` в `Accept` и `gzip` или `deflate` в
/// `Accept-Encoding` (m1 повторного ревью fix-9s). Ответ такого экземпляра — 429. Два пути
/// для своего экземпляра — выключить `server.limiter` или внести адрес агента в
/// `botdetection.ip_lists.pass_ip`: ADR 0006, README и `doctor`.
fn provider_headers() -> HeaderMap {
    [
        (ACCEPT, "application/json"),
        (ACCEPT_ENCODING, "identity"),
        (ACCEPT_LANGUAGE, "en"),
    ]
    .into_iter()
    .map(|(n, v)| (n, HeaderValue::from_static(v)))
    .collect()
}

/// Only an operator-selected loopback port. No caller-supplied URL, headers or message body.
/// This transport is not available as a model tool.
pub struct MetricsCollector {
    client: Client,
    url: String,
    snapshot: crate::otlp::Snapshot,
}

impl MetricsCollector {
    pub fn new(port: std::num::NonZeroU16, instance: u128) -> std::io::Result<Self> {
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| std::io::Error::other("не удалось подготовить локальный экспорт OTLP"))?;
        Ok(Self {
            client,
            url: format!("http://127.0.0.1:{port}/v1/metrics"),
            snapshot: crate::otlp::Snapshot::new(instance),
        })
    }

    pub async fn publish(&self, samples: &[crate::MetricSample]) -> bool {
        let Ok(mut response) = self
            .client
            .post(&self.url)
            .json(&self.snapshot.payload(samples))
            .send()
            .await
        else {
            return false;
        };
        if response.status() != reqwest::StatusCode::OK {
            return false;
        }
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if bytes.len() + chunk.len() <= 8192 => {
                    bytes.extend_from_slice(&chunk)
                }
                Ok(None) => break,
                _ => return false,
            }
        }

        crate::otlp::acknowledged(&bytes)
    }
}

/// Сетевой шлюз: один объект на процесс, в `Arc` (D107). `Send + Sync`.
pub struct WebGateway {
    pub(crate) native_slots: [tokio::sync::Mutex<Option<Instant>>; 6],
    pub(crate) search_dir: Option<PathBuf>,
    pub(crate) project_index: Option<PathBuf>,
    cfg: WebConfig,
    client: Client,
    /// Резолвер клиента — для тестовых подмен; без признака его держит только клиент.
    #[cfg(feature = "test-hooks")]
    resolver: Arc<FilteredResolver>,
    /// Экземпляр поставщика поиска (D126); `None` — `[web.search] url` не задан.
    provider: Option<Provider>,
    limiter: RateLimiter,
    /// `robots.txt` по источнику (`scheme://host:port`): время получения и правила агента,
    /// разобранные один раз (M4 ревью задачи 6: запрос не разбирает текст заново).
    robots: Mutex<HashMap<String, (Instant, Arc<Rules>)>>,
    /// Замки хостов (нормализованный хост).
    hosts: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// Ответ одного запроса.
struct Resp {
    retry_after: Option<Duration>,
    indexable: bool,
    status: u16,
    /// Абсолютный адрес из `Location` у 301, 302, 303, 307, 308.
    location: Option<Url>,
    content_type: Option<String>,
    bytes: Vec<u8>,
    truncated: bool,
}

/// Экземпляр поставщика поиска (D126): происхождение `[web.search] url` и свой клиент.
struct Provider {
    origin: Origin,
    client: Client,
    /// Резолвер клиента поставщика — для тестовой подмены имён.
    #[cfg(feature = "test-hooks")]
    resolver: Arc<ProviderResolver>,
}

/// Происхождение адреса: схема (`http`, `https`), хост после `normalize_host` (D124), порт
/// (явный или по схеме).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

impl Origin {
    fn of(url: &Url) -> Option<Self> {
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        Some(Self {
            scheme: url.scheme().to_string(),
            host: normalize_host(url.host_str()?)?,
            port: url.port_or_known_default()?,
        })
    }
}

/// Исход получения `robots.txt`.
enum Robots {
    /// Правила агента; пустые — разрешено всё (4xx, редирект на другой хост).
    Rules(Arc<Rules>),
    /// 5xx или сбой: всё запрещено (`blocked by robots.txt: unavailable`).
    Unavailable,
}

impl WebGateway {
    /// Paths under the user's protected profile, never supplied by a tool call.
    pub fn with_search_storage(mut self, profile: PathBuf, index: Option<PathBuf>) -> Self {
        self.search_dir = Some(profile);
        self.project_index = index;
        self
    }

    /// Шлюз с настройками `cfg`; `requests_per_minute` — не меньше 1.
    pub fn new(cfg: WebConfig) -> Result<Self, WebError> {
        if cfg.requests_per_minute == 0 {
            return Err(WebError::Config(
                "requests_per_minute must be at least 1".into(),
            ));
        }
        let resolver = Arc::new(FilteredResolver::new());
        let client = build_client(&cfg, resolver.clone(), HeaderMap::new())?;
        let provider = match &cfg.search_endpoint {
            Some(ep) => Some(Provider::new(ep, &cfg)?),
            None => None,
        };
        Ok(Self {
            limiter: RateLimiter::new(cfg.requests_per_minute, cfg.host_interval),
            search_dir: None,
            native_slots: Default::default(),
            project_index: None,
            cfg,
            client,
            #[cfg(feature = "test-hooks")]
            resolver,
            provider,
            robots: Mutex::default(),
            hosts: Mutex::default(),
        })
    }

    /// Тест (D128): имена списка разрешаются в заданный адрес, фильтр его пропускает;
    /// прочие имена — через внутренний резолвер под фильтром. У клиента поставщика список
    /// заменяет только поиск адреса настроенного имени: другим именам его резолвер
    /// отказывает и при подмене (D126).
    #[cfg(feature = "test-hooks")]
    pub fn with_test_resolve(self, map: Vec<(String, SocketAddr)>) -> Self {
        if let Some(p) = &self.provider {
            p.resolver.set_test_names(map.clone());
        }
        self.resolver.set_test_names(map);
        self
    }

    /// Тест (D128): внутренний резолвер, фильтр — поверх него (смешанный ответ).
    #[cfg(feature = "test-hooks")]
    pub fn with_inner_resolver(self, r: Arc<dyn reqwest::dns::Resolve>) -> Self {
        self.resolver.set_inner(r);
        self
    }

    /// `GET url` до дедлайна вызова. Ошибки — в `Fetched::result`, журнал — всегда.
    pub async fn get(&self, url: &Url, deadline: Instant) -> Fetched {
        let mut log = Vec::new();
        let result = self.fetch(url, deadline, &mut log, RequestMode::Page).await;
        Fetched {
            result,
            requests: log,
        }
    }

    /// Общий фильтр публичных адресов и robots.txt. У поискового запроса
    /// дополнительно запрещены переходы и ограничен размер выдачи.
    pub(crate) async fn public_search(&self, url: &Url, deadline: Instant) -> Fetched {
        let mut requests = Vec::new();
        let deadline = deadline.min(Instant::now() + PROVIDER_TIMEOUT);
        let result = self
            .fetch(url, deadline, &mut requests, RequestMode::PublicSearch)
            .await;
        Fetched { result, requests }
    }

    /// Only this endpoint accepts a public POST. No URLs, headers, arbitrary
    /// payloads, scrape options or credentials from the model.
    pub(crate) async fn firecrawl(&self, query: &str, count: u32, deadline: Instant) -> Fetched {
        let mut requests = Vec::new();
        let url = Url::parse(FIRECRAWL).expect("fixed URL");
        let result = self
            .fetch(
                &url,
                deadline,
                &mut requests,
                RequestMode::Firecrawl { query, count },
            )
            .await;
        Fetched { result, requests }
    }

    /// Только настроенный экземпляр SearXNG, для которого разрешено исключение D126.
    pub fn search_endpoint(&self) -> Option<&Url> {
        self.cfg.search_endpoint.as_ref()
    }

    /// `GET url` к экземпляру поставщика поиска (D126) до дедлайна вызова, но не дольше
    /// [`PROVIDER_TIMEOUT`]. Происхождение `url` (схема, нормализованный хост, порт) должно
    /// совпасть с `[web.search] url`, иначе отказ `blocked: not the configured search
    /// provider` до соединения; порт вне `[web] ports` допустим (экземпляр обычно слушает
    /// 8888). Запрос — клиентом поставщика: любой адрес настроенного хоста, в том числе
    /// частный; редирект (любой 3xx) — ошибка `search provider redirected; not followed`;
    /// `robots.txt` не запрашивается; лимитер общий; тело до [`PROVIDER_MAX_BYTES`].
    /// Журнал — запись на запрос или отказ, как у [`WebGateway::get`].
    pub async fn get_provider(&self, url: &Url, deadline: Instant) -> Fetched {
        let mut log = Vec::new();
        let result = self.provide(url, deadline, true, &mut log).await;
        Fetched {
            result,
            requests: log,
        }
    }

    /// Тест (D128): запрос клиентом поставщика без сверки происхождения — проверка второго
    /// слоя D126, резолвера поставщика: другое имя он не разрешает.
    #[cfg(feature = "test-hooks")]
    pub async fn provider_client_get_for_tests(&self, url: &Url, deadline: Instant) -> Fetched {
        let mut log = Vec::new();
        let result = self.provide(url, deadline, false, &mut log).await;
        Fetched {
            result,
            requests: log,
        }
    }

    async fn provide(
        &self,
        start: &Url,
        deadline: Instant,
        check_origin: bool,
        log: &mut Vec<NetRequest>,
    ) -> Result<Body, FetchError> {
        let refuse = |e: FetchError, log: &mut Vec<NetRequest>| {
            log.push(refused(&shown(start), &e));
            Err(e)
        };
        let blocked = || FetchError::Blocked(NOT_PROVIDER.into());
        let (Some(p), Some(origin)) = (&self.provider, Origin::of(start)) else {
            return refuse(blocked(), log);
        };
        if check_origin && origin != p.origin {
            return refuse(blocked(), log);
        }
        if !start.username().is_empty() || start.password().is_some() {
            return refuse(FetchError::Credentials, log);
        }
        // Запрос — на нормализованный хост, без фрагмента (как у `check_url`).
        let Some(url) = with_host(start, &origin.host) else {
            return refuse(FetchError::InvalidUrl("invalid host".into()), log);
        };
        let deadline = deadline.min(Instant::now() + PROVIDER_TIMEOUT);
        let mut rec = record(url.as_str());
        let r = self
            .request(
                &p.client,
                &url,
                PROVIDER_MAX_BYTES,
                RequestMode::Get,
                deadline,
                &mut rec,
            )
            .await;
        // Любой 3xx — переход не исполняется (M3 ревью задачи 9): и без `Location`, и с
        // `Location`, который не разбирается (у `exchange` это ошибка сети).
        let r = match rec.status {
            Some(300..=399) => Err(FetchError::ProviderRedirect),
            _ => r,
        };
        finish(&mut rec, &r, &url);
        log.push(rec);
        let resp = r?;
        Ok(Body {
            retry_after: resp.retry_after,
            indexable: false,
            final_url: url,
            status: resp.status,
            content_type: resp.content_type,
            bytes: resp.bytes,
            truncated: resp.truncated,
        })
    }

    async fn fetch(
        &self,
        start: &Url,
        deadline: Instant,
        log: &mut Vec<NetRequest>,
        mode: RequestMode<'_>,
    ) -> Result<Body, FetchError> {
        let search = !matches!(mode, RequestMode::Page);
        let mut url = self
            .admit(start)
            .inspect_err(|e| log.push(refused(&shown(start), e)))?;
        let slot = self.host_slot(url.host_str().unwrap_or_default());
        let Ok(_turn) = timeout_at(deadline, slot.lock()).await else {
            log.push(timed_out(url.as_str()));
            return Err(FetchError::Timeout);
        };
        for hop in 0..=MAX_REDIRECTS {
            if self.cfg.robots {
                self.robots_check(&url, deadline, log).await?;
            }
            let mut rec = record(url.as_str());
            let r = self
                .request(
                    &self.client,
                    &url,
                    if search {
                        self.cfg.max_bytes.min(PROVIDER_MAX_BYTES)
                    } else {
                        self.cfg.max_bytes
                    },
                    mode,
                    deadline,
                    &mut rec,
                )
                .await;
            let r = if search && matches!(rec.status, Some(300..=399)) {
                Err(FetchError::ProviderRedirect)
            } else {
                r
            };
            finish(&mut rec, &r, &url);
            log.push(rec);
            let resp = r?;
            let Some(target) = resp.location else {
                return Ok(Body {
                    retry_after: resp.retry_after,
                    indexable: resp.indexable,
                    final_url: url,
                    status: resp.status,
                    content_type: resp.content_type,
                    bytes: resp.bytes,
                    truncated: resp.truncated,
                });
            };
            if !same_host(&url, &target) {
                // Адрес для модели — без userinfo и фрагмента (M2 ревью задачи 6).
                return Err(FetchError::Redirect(shown(&target)));
            }
            if hop == MAX_REDIRECTS {
                break;
            }
            url = self
                .admit(&target)
                .inspect_err(|e| log.push(refused(&shown(&target), e)))?;
        }
        Err(FetchError::Network("too many redirects".into()))
    }

    /// Проверки URL ([`check_url`]) и порт из `WebConfig::ports`.
    fn admit(&self, url: &Url) -> Result<Url, FetchError> {
        let u = check_url(url)?;
        let port = u.port_or_known_default().unwrap_or(0);
        if !self.cfg.ports.contains(&port) {
            return Err(FetchError::Blocked(format!("port {port} is not allowed")));
        }
        Ok(u)
    }

    /// `robots.txt` источника `url` разрешает путь; иначе отказ с записью страницы.
    async fn robots_check(
        &self,
        url: &Url,
        deadline: Instant,
        log: &mut Vec<NetRequest>,
    ) -> Result<(), FetchError> {
        let origin = url.origin().ascii_serialization();
        let rules = match self.cached_robots(&origin) {
            Some(r) => r,
            None => match self.fetch_robots(url, deadline, log).await {
                Ok(Robots::Rules(r)) => {
                    self.cache_robots(origin, r.clone());
                    r
                }
                Ok(Robots::Unavailable) => {
                    let e = FetchError::Robots("unavailable");
                    log.push(refused(url.as_str(), &e));
                    return Err(e);
                }
                Err(e) => {
                    log.push(match e {
                        FetchError::Timeout => timed_out(url.as_str()),
                        _ => refused(url.as_str(), &e),
                    });
                    return Err(e);
                }
            },
        };
        let mut path = url.path().to_string();
        if let Some(q) = url.query() {
            path = format!("{path}?{q}");
        }
        if rules.allows(&path) {
            return Ok(());
        }
        let e = FetchError::Robots("disallowed");
        log.push(refused(url.as_str(), &e));
        Err(e)
    }

    /// Получить `robots.txt` (RFC 9309, 2.3.1): 2xx — текст до 500 КиБ; 4xx — всё
    /// разрешено; 5xx и сбой — `Unavailable`. Редирект на тот же хост исполняется (до
    /// пяти); на другой хост, цель, отвергнутая фильтром (запись `blocked`), или дальше
    /// пяти — как 4xx (RFC 9309, 2.3.1.2: «недоступен»). `Err` — только `Timeout` и отказ
    /// фильтра при запросе (`Blocked`): тогда и страница не идёт.
    async fn fetch_robots(
        &self,
        page: &Url,
        deadline: Instant,
        log: &mut Vec<NetRequest>,
    ) -> Result<Robots, FetchError> {
        let mut url = page.clone();
        url.set_path("/robots.txt");
        url.set_query(None);
        for _ in 0..=MAX_REDIRECTS {
            let mut rec = record(url.as_str());
            let r = self
                .request(
                    &self.client,
                    &url,
                    ROBOTS_MAX_BYTES as u64,
                    RequestMode::Get,
                    deadline,
                    &mut rec,
                )
                .await;
            finish(&mut rec, &r, &url);
            log.push(rec);
            let resp = match r {
                Ok(resp) => resp,
                Err(e @ (FetchError::Timeout | FetchError::Blocked(_))) => return Err(e),
                Err(_) => return Ok(Robots::Unavailable),
            };
            if let Some(target) = resp.location {
                // Другой хост не исполняется: соединения с ним нет (как у страницы).
                if !same_host(&url, &target) {
                    break;
                }
                // Отказ фильтра — запись, как у редиректа страницы (D112, M3 ревью задачи 6).
                match self.admit(&target) {
                    Ok(t) => {
                        url = t;
                        continue;
                    }
                    Err(e) => {
                        log.push(refused(&shown(&target), &e));
                        break;
                    }
                }
            }
            return Ok(match resp.status {
                200..=299 => {
                    let text = robots_text(&resp.bytes, resp.truncated);
                    Robots::Rules(Arc::new(Rules::parse(&text, AGENT)))
                }
                400..=499 => Robots::Rules(Arc::default()),
                _ => Robots::Unavailable,
            });
        }
        Ok(Robots::Rules(Arc::default()))
    }

    /// Один `GET` клиентом `client` (страниц или поставщика): место в общем лимитере,
    /// запрос, заголовки, тело до `limit` (у PDF при `pdf` и коде 2xx — до
    /// [`PDF_BODY_LIMIT`]). Запись `rec` заполняется по ходу; дедлайн — на каждом шаге.
    async fn request(
        &self,
        client: &Client,
        url: &Url,
        limit: u64,
        mode: RequestMode<'_>,
        deadline: Instant,
        rec: &mut NetRequest,
    ) -> Result<Resp, FetchError> {
        self.limiter
            .acquire(url.host_str().unwrap_or_default(), deadline)
            .await?;
        let t0 = Instant::now();
        let r = exchange(client, url, limit, mode, deadline, rec).await;
        rec.ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
        r
    }

    fn host_slot(&self, host: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= KEPT && !m.contains_key(host) {
            m.retain(|_, s| Arc::strong_count(s) > 1);
        }
        m.entry(host.to_string()).or_default().clone()
    }

    fn cached_robots(&self, origin: &str) -> Option<Arc<Rules>> {
        let m = self.robots.lock().unwrap_or_else(|e| e.into_inner());
        m.get(origin)
            .filter(|(at, _)| at.elapsed() < ROBOTS_TTL)
            .map(|(_, t)| t.clone())
    }

    fn cache_robots(&self, origin: String, rules: Arc<Rules>) {
        let mut m = self.robots.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= KEPT {
            m.retain(|_, (at, _)| at.elapsed() < ROBOTS_TTL);
            if m.len() >= KEPT {
                m.clear();
            }
        }
        m.insert(origin, (Instant::now(), rules));
    }
}

impl Provider {
    /// Экземпляр `[web.search] url`: только `http`, `https` с хостом, без учётных данных.
    fn new(ep: &Url, cfg: &WebConfig) -> Result<Self, WebError> {
        let bad = |why: &str| WebError::Config(format!("[web.search] url: {why}"));
        let origin = Origin::of(ep)
            .ok_or_else(|| bad("only http and https URLs with a host are allowed"))?;
        if !ep.username().is_empty() || ep.password().is_some() {
            return Err(bad("credentials in URL are not allowed"));
        }
        let resolver = Arc::new(ProviderResolver::new(origin.host.clone()));
        Ok(Self {
            client: build_client(cfg, resolver.clone(), provider_headers())?,
            origin,
            #[cfg(feature = "test-hooks")]
            resolver,
        })
    }
}

/// HTTP-клиент шлюза с резолвером `resolver` и заголовками `headers` каждого запроса — одни
/// свойства у клиента страниц и клиента поставщика (D107, D126): без прокси
/// (`no_proxy()`), редиректы исполняет не `reqwest` (`Policy::none`), без `Referer`, без
/// cookie и сжатия (функций нет, D129).
fn build_client<R: Resolve + 'static>(
    cfg: &WebConfig,
    resolver: Arc<R>,
    headers: HeaderMap,
) -> Result<Client, WebError> {
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .connect_timeout(cfg.connect_timeout)
        .user_agent(concat!("zero-agent/", env!("CARGO_PKG_VERSION")))
        .default_headers(headers)
        .dns_resolver(resolver)
        .build()
        .map_err(|e| WebError::Client(e.to_string()))
}

/// Резолвер клиента поставщика поиска (D126): разрешает только хост `[web.search] url`
/// (после `normalize_host`) — системным резолвером, в любые адреса, в том числе частные
/// (экземпляр обычно на `127.0.0.1` или в локальной сети); любое другое имя — отказ
/// `not the configured search provider`, до обращения к DNS. IP-литерал из конфигурации
/// резолвер не видит: `reqwest` подключается к нему как есть.
struct ProviderResolver {
    host: String,
    /// Тестовая подмена (D128): имя → заданный адрес; другим именам отказ остаётся.
    #[cfg(feature = "test-hooks")]
    names: std::sync::RwLock<Vec<(String, SocketAddr)>>,
}

impl ProviderResolver {
    fn new(host: String) -> Self {
        Self {
            host,
            #[cfg(feature = "test-hooks")]
            names: std::sync::RwLock::default(),
        }
    }

    #[cfg(feature = "test-hooks")]
    fn set_test_names(&self, names: Vec<(String, SocketAddr)>) {
        let names = names
            .into_iter()
            .filter_map(|(n, a)| Some((normalize_host(&n)?, a)))
            .collect();
        *self.names.write().unwrap_or_else(|e| e.into_inner()) = names;
    }
}

impl Resolve for ProviderResolver {
    fn resolve(&self, name: Name) -> Resolving {
        if normalize_host(name.as_str()).as_deref() != Some(self.host.as_str()) {
            return Box::pin(async { Err(ResolveFail::Blocked(NOT_PROVIDER).into()) });
        }
        #[cfg(feature = "test-hooks")]
        {
            let names = self.names.read().unwrap_or_else(|e| e.into_inner());
            if let Some(a) = names.iter().find(|(n, _)| *n == self.host).map(|(_, a)| *a) {
                return Box::pin(
                    async move { Ok(Box::new(std::iter::once(a)) as reqwest::dns::Addrs) },
                );
            }
        }
        let lookup = SystemResolver.resolve(name);
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = lookup.await.map_err(|_| ResolveFail::NotFound)?.collect();
            if addrs.is_empty() {
                return Err(ResolveFail::NotFound.into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Адрес `url` с хостом `host` (нормализованным) и без фрагмента.
fn with_host(url: &Url, host: &str) -> Option<Url> {
    let mut out = url.clone();
    out.set_fragment(None);
    match host.parse::<IpAddr>() {
        Ok(ip) => out.set_ip_host(ip).ok()?,
        Err(_) => out.set_host(Some(host)).ok()?,
    }
    Some(out)
}

#[derive(Clone, Copy)]
enum RequestMode<'a> {
    Page,
    Get,
    PublicSearch,
    Firecrawl { query: &'a str, count: u32 },
}

pub(crate) const FIRECRAWL: &str = "https://api.firecrawl.dev/v2/search";

fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    let delay = if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        Duration::from_secs(value.parse().ok()?)
    } else {
        httpdate::parse_http_date(value)
            .ok()?
            .duration_since(now)
            .ok()?
    };
    Some(delay.min(Duration::from_secs(86400)))
}

fn may_index(headers: &HeaderMap) -> bool {
    !headers.contains_key("set-cookie")
        && !headers.contains_key("www-authenticate")
        && !headers.contains_key("x-robots-tag")
        && headers.get_all("cache-control").iter().all(|v| {
            v.to_str().is_ok_and(|s| {
                !s.split(',').any(|part| {
                    matches!(
                        part.split('=')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase()
                            .as_str(),
                        "private" | "no-store" | "no-cache"
                    )
                })
            })
        })
}

/// Один обмен: запрос, заголовки, тело до `limit` (см. `WebGateway::request`).
///
/// При `RequestMode::Page` (страница `web_fetch`, D113) и коде 2xx предел PDF — [`PDF_BODY_LIMIT`] вместо
/// `limit`: обрезанный на `max_bytes` PDF не разобрать (таблица `xref` в конце файла). PDF — по
/// заголовку `application/pdf`, а без заголовка типа — по сигнатуре в начале тела; её
/// проверка — один раз, на границе `limit` (D109: других эвристик нет).
async fn exchange(
    client: &Client,
    url: &Url,
    limit: u64,
    mode: RequestMode<'_>,
    deadline: Instant,
    rec: &mut NetRequest,
) -> Result<Resp, FetchError> {
    let pdf = matches!(mode, RequestMode::Page);
    let req = match mode {
        RequestMode::Firecrawl { query, count } => {
            if url.as_str() != FIRECRAWL {
                return Err(FetchError::Blocked("unexpected search URL".into()));
            }
            rec.method = "POST".into();
            client
                .post(url.clone())
                .json(&serde_json::json!({"query":query,"limit":count}))
        }
        _ => client.get(url.clone()),
    };
    let mut resp = timeout_at(deadline, req.send())
        .await
        .map_err(|_| FetchError::Timeout)?
        .map_err(|e| send_error(&e))?;
    let status = resp.status().as_u16();
    rec.status = Some(status);
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| retry_after(v.to_str().ok()?, SystemTime::now()));
    let indexable = pdf && may_index(resp.headers());
    if matches!(status, 301 | 302 | 303 | 307 | 308)
        && let Some(loc) = resp.headers().get(LOCATION)
    {
        let bad = || FetchError::Network("invalid redirect location".into());
        let target = url
            .join(loc.to_str().map_err(|_| bad())?)
            .map_err(|_| bad())?;
        // В журнал — без userinfo и фрагмента (M2 ревью задачи 6); цель с userinfo
        // дальше отвергнет фильтр.
        rec.final_url = Some(shown(&target));
        return Ok(Resp {
            retry_after,
            indexable: false,
            status,
            location: Some(target),
            content_type: None,
            bytes: Vec::new(),
            truncated: false,
        });
    }
    // Error bodies never become search hits. Keep status and Retry-After even
    // for a compressed quota page or a server that never finishes the body.
    if matches!(
        mode,
        RequestMode::PublicSearch | RequestMode::Firecrawl { .. }
    ) && matches!(status, 202 | 403 | 429 | 503)
    {
        return Ok(Resp {
            status,
            retry_after,
            indexable: false,
            location: None,
            content_type: None,
            bytes: vec![],
            truncated: false,
        });
    }
    if let Some(enc) = content_encoding(resp.headers()) {
        return Err(FetchError::Encoding(enc));
    }
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let length = resp.content_length();
    let (mut bytes, mut truncated) = (Vec::new(), false);
    let declared = pdf_declared(content_type.as_deref());
    // PDF с кодом не 2xx не разбирается (`fetch::prepare`): тело — до `limit` (m9 ревью
    // задачи 10).
    let pdf = pdf && (200..300).contains(&status);
    let mut limit = match declared {
        Some(true) if pdf => PDF_BODY_LIMIT,
        _ => usize::try_from(limit).unwrap_or(usize::MAX),
    };
    // Без заголовка типа PDF узнаётся по сигнатуре — только у страницы и один раз.
    let mut may_sniff = pdf && declared.is_none();
    loop {
        let chunk = timeout_at(deadline, resp.chunk())
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(|e| FetchError::Network(body_error(&e)))?;
        let Some(chunk) = chunk else { break };
        if may_sniff && bytes.len() + chunk.len() >= limit {
            may_sniff = false;
            if starts_with_pdf(&bytes, &chunk) {
                limit = limit.max(PDF_BODY_LIMIT);
            }
        }
        let room = limit - bytes.len();
        if chunk.len() > room {
            bytes.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
        rec.bytes = bytes.len() as u64;
        // Ровно в предел: обрезано, если сервер не обещал ровно столько.
        if bytes.len() == limit {
            truncated = length != Some(limit as u64);
            break;
        }
    }
    rec.bytes = bytes.len() as u64;
    Ok(Resp {
        retry_after,
        indexable,
        status,
        location: None,
        content_type,
        bytes,
        truncated,
    })
}

/// Текст `robots.txt`: UTF-8 с заменой; обрезанный — до последней целой строки.
fn robots_text(bytes: &[u8], truncated: bool) -> std::borrow::Cow<'_, str> {
    let bytes = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(i) if truncated => &bytes[..=i],
        _ if truncated => &[],
        _ => bytes,
    };
    String::from_utf8_lossy(bytes)
}

/// Переход допустим: тот же нормализованный хост, `http` → `http`/`https`,
/// `https` → только `https`.
fn same_host(from: &Url, to: &Url) -> bool {
    let host = |u: &Url| u.host_str().and_then(normalize_host);
    host(from).is_some()
        && host(from) == host(to)
        && matches!(
            (from.scheme(), to.scheme()),
            ("http", "http" | "https") | ("https", "https")
        )
}

/// Адрес для журнала: без userinfo и фрагмента.
fn shown(url: &Url) -> String {
    let mut u = url.clone();
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_fragment(None);
    u.to_string()
}

fn record(url: &str) -> NetRequest {
    NetRequest {
        method: "GET".into(),
        url: url.into(),
        outcome: net_outcome::OK.into(),
        ..NetRequest::default()
    }
}

/// Отказ до соединения.
fn refused(url: &str, e: &FetchError) -> NetRequest {
    NetRequest {
        outcome: net_outcome::BLOCKED.into(),
        reason: Some(e.reason()),
        ..record(url)
    }
}

/// Запрос не начат: дедлайн истёк в ожидании.
fn timed_out(url: &str) -> NetRequest {
    NetRequest {
        outcome: net_outcome::ERROR.into(),
        reason: Some(FetchError::Timeout.reason()),
        ..record(url)
    }
}

/// Исход записи по результату запроса. В лог отладки — только хост и исход: строка
/// запроса может нести секрет, маскирует её только запись журнала (D112, M5 ревью задачи 6).
fn finish(rec: &mut NetRequest, r: &Result<Resp, FetchError>, url: &Url) {
    if let Err(e) = r {
        rec.outcome = match e {
            FetchError::Blocked(_) => net_outcome::BLOCKED,
            _ => net_outcome::ERROR,
        }
        .into();
        rec.reason = Some(e.reason());
    }
    tracing::debug!(
        host = url.host_str().unwrap_or_default(),
        status = ?rec.status,
        bytes = rec.bytes,
        outcome = %rec.outcome,
        reason = ?rec.reason,
        "web request"
    );
}

/// Первое кодирование `Content-Encoding`, кроме `identity`, по всем строкам заголовка — то же
/// правило, что у `convert` (D107, D109).
fn content_encoding(h: &HeaderMap) -> Option<String> {
    h.get_all(CONTENT_ENCODING)
        .iter()
        .find_map(|v| non_identity_coding(&String::from_utf8_lossy(v.as_bytes())))
}

/// Ошибка отправки: отказ фильтра — `Blocked`, прочее — `Network` с английским текстом
/// (сообщения ОС бывают локализованы — по ним берётся только вид ошибки).
fn send_error(e: &reqwest::Error) -> FetchError {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(s) = src {
        if let Some(f) = s.downcast_ref::<ResolveFail>() {
            return match f {
                ResolveFail::Blocked(r) => FetchError::Blocked((*r).into()),
                ResolveFail::NotFound => FetchError::Network(f.to_string()),
            };
        }
        if let Some(io) = s.downcast_ref::<std::io::Error>() {
            return FetchError::Network(io_text(io));
        }
        src = s.source();
    }
    FetchError::Network(
        if e.is_timeout() {
            "connection timed out"
        } else if e.is_connect() {
            "connection failed"
        } else {
            "request failed"
        }
        .into(),
    )
}

/// Ошибка чтения тела.
fn body_error(e: &reqwest::Error) -> String {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>() {
            return format!("error reading response body: {}", io_text(io));
        }
        src = s.source();
    }
    "error reading response body".into()
}

fn io_text(io: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    let t = match io.kind() {
        K::ConnectionRefused => "connection refused",
        K::ConnectionReset => "connection reset",
        K::ConnectionAborted => "connection aborted",
        K::TimedOut => "connection timed out",
        K::HostUnreachable => "host unreachable",
        K::NetworkUnreachable => "network unreachable",
        K::AddrNotAvailable => "address not available",
        K::UnexpectedEof => "connection closed",
        // Ошибка библиотеки (TLS и подобные) — её текст английский.
        _ if io.raw_os_error().is_none() => {
            return io
                .to_string()
                .chars()
                .filter(|c| c.is_ascii() && !c.is_ascii_control())
                .take(200)
                .collect();
        }
        _ => "connection failed",
    };
    t.into()
}

pub const MAX_RELEASE_BYTES: usize = 540 * 1024 * 1024;

fn release_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

/// Return stable-release metadata or a signed pair. Never accept remote URLs from a caller.
/// GitHub issues a temporary download URL. Validate every hop before the filtered lookup.
pub async fn release_bytes(version: Option<[u32; 3]>) -> Result<Vec<u8>, &'static str> {
    let (url, limit, seconds) = if let Some([a, b, c]) = version {
        (
            format!(
                "https://github.com/ogoun/ZeroAgent/releases/download/v{a}.{b}.{c}/ZeroAgent-{a}.{b}.{c}-update.gz"
            ),
            MAX_RELEASE_BYTES,
            600,
        )
    } else {
        (
            "https://api.github.com/repos/ogoun/ZeroAgent/releases/latest".to_owned(),
            512 * 1024,
            15,
        )
    };
    let mut url = Url::parse(&url).map_err(|_| "invalid")?;
    let client = build_client(
        &WebConfig::default(),
        Arc::new(FilteredResolver::new()),
        HeaderMap::new(),
    )
    .map_err(|_| "network")?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    for hop in 0..=3 {
        let mut res = client
            .get(url.clone())
            .timeout(deadline.saturating_duration_since(Instant::now()))
            .send()
            .await
            .map_err(|_| "network")?;
        if res.status().is_redirection() && hop < 3 && version.is_some() {
            let location = res
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("network")?;
            url = url.join(location).map_err(|_| "invalid")?;
            if !release_host(&url) {
                return Err("invalid");
            }
            continue;
        }
        if res.status() != reqwest::StatusCode::OK
            || res.content_length().is_some_and(|n| n > limit as u64)
        {
            return Err("network");
        }
        let mut bytes = Vec::new();
        while let Some(b) = res.chunk().await.map_err(|_| "network")? {
            if b.len() > limit - bytes.len() {
                return Err("invalid");
            }
            bytes.extend_from_slice(&b)
        }
        return Ok(bytes);
    }
    Err("network")
}

/// Only the local UI can attest to the new cycle. The marker is never sent as a credential.
pub async fn wait_for_ui(port: u16, cycle: &str) -> std::io::Result<()> {
    let client = build_client(
        &WebConfig::default(),
        Arc::new(SystemResolver),
        HeaderMap::new(),
    )
    .map_err(|_| std::io::Error::other("UI client"))?;
    let url = format!("http://127.0.0.1:{port}/");
    loop {
        if let Ok(r) = client
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            && r.status().is_success()
            && r.headers().get("x-bfg-cycle").is_some_and(|h| h == cycle)
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;
    #[test]
    fn only_release_redirects() {
        for u in [
            "http://github.com",
            "https://github.com.evil.test",
            "https://x@github.com",
            "https://localhost/",
            "https://github.com:123/",
        ] {
            assert!(!release_host(&Url::parse(u).unwrap()))
        }
        assert!(release_host(
            &Url::parse("https://release-assets.githubusercontent.com/a?b").unwrap()
        ));
    }
}

#[cfg(test)]
mod search_header_tests {
    use super::*;

    #[test]
    fn retry_after_handles_http_dates_and_limits_untrusted_times() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1760000000);
        let date = httpdate::fmt_http_date(now + Duration::from_secs(125));
        assert_eq!(retry_after(&date, now), Some(Duration::from_secs(125)));
        assert_eq!(retry_after(" 98 ", now), Some(Duration::from_secs(98)));
        assert_eq!(
            retry_after("999999999999", now),
            Some(Duration::from_secs(86400))
        );
        assert_eq!(retry_after("2.5", now), None);
        assert_eq!(retry_after("-3", now), None);
        assert_eq!(retry_after(&date, now + Duration::from_secs(126)), None);
    }

    #[test]
    fn private_and_non_cacheable_responses_are_excluded() {
        let mut h = HeaderMap::new();
        assert!(may_index(&h));
        h.append("cache-control", HeaderValue::from_static("public"));
        assert!(may_index(&h));
        for v in ["No-Store", "public, no-cache", "Private=\"field\""] {
            let mut other = h.clone();
            other.append("cache-control", HeaderValue::from_static(v));
            assert!(!may_index(&other));
        }
        h.insert("set-cookie", HeaderValue::from_static("demo"));
        assert!(!may_index(&h));
    }
}
