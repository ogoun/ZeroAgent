//! Проверка лимитов фиксированных промптов (PRM-007, R1-B2 D64):
//! `cargo xtask prompt-budget [--llama http://host:port]`.
//!
//! Каждый случай `za_agent::budget_cases()` считается токенизаторами cl100k и o200k
//! (`tiktoken-rs`, словари встроены в крейт — сеть не нужна) и оценкой Qwen
//! ⌈cl100k × 1,05⌉ (приложение A: Qwen на 3–5 % больше cl100k). Превышение любого
//! счёта — код 1. Флаг `--llama` добавляет точный счёт токенизатором целевой модели
//! через `POST /tokenize` llama-server (HTTP/1.1 поверх `TcpStream`, только `http://`);
//! без флага к сети команда не обращается.
//!
//! Случаи префикса top small (`top/small/tools`, `top/small/prefix/{mode}`, R1-C1 D93)
//! считаются по настоящему набору run `for_run(Top, Small)`: встроенные инструменты и
//! `za_tools::native_capability()` ([`all_cases`]). Случаи `skills/<name>` — тексты
//! core pack целиком, не больше 700 токенов каждый (R1-C2 D120): их даёт
//! `za_agent::budget_cases()` с теми же текстами, что входят в хэш промптов. Случаи
//! `top/standard/tools@{16k,32k}` и `top/standard/catalog@{16k,32k,64k}` (R1-C2 D117, D169) —
//! описания инструментов run с тиром standard по частям: встроенные, нативные, `web_fetch`,
//! `web_search` и `activate_skill` без каталога (предел 1700) и сам каталог скиллов
//! поставки (предел — колонка окна) ([`standard_cases`]); инструменты веба только строятся,
//! к сети команда не идёт.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use std::sync::Arc;

use za_agent::{budget_cases, memory_tool_cases, standard_tools_cases};
use za_core::BoxFuture;
use za_core::extract::{ExtractError, Extractor, HtmlRequest, Markdown, PdfRequest, PdfText};
use za_tools::{AgentHome, NativeDeps, ReadTracker, Shell, native_capability};

/// Предел подключения и каждой операции записи и чтения `/tokenize`.
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// Предел всего обмена `/tokenize` (проверяется между чтениями).
const HTTP_DEADLINE: Duration = Duration::from_secs(60);
/// Предел размера ответа `/tokenize`, байты: ответ на промпт в тысячи токенов меньше.
const MAX_RESPONSE: usize = 16 * 1024 * 1024;

/// Счёт токенов одного текста.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub cl100k: usize,
    pub o200k: usize,
    /// Оценка Qwen: [`Count::qwen_of`] от `cl100k`.
    pub qwen_est: usize,
    /// Точный счёт токенизатором целевой модели (`--llama`).
    pub exact: Option<usize>,
}

impl Count {
    /// Оценка Qwen по cl100k: ⌈n × 1,05⌉ (D64).
    pub fn qwen_of(n: usize) -> usize {
        (n * 105).div_ceil(100)
    }
}

/// Счёт cl100k и o200k (`encode_with_special_tokens`) и оценка Qwen; `exact` — `None`.
pub fn count(text: &str) -> Count {
    let cl100k = tiktoken_rs::cl100k_base_singleton()
        .encode_with_special_tokens(text)
        .len();
    let o200k = tiktoken_rs::o200k_base_singleton()
        .encode_with_special_tokens(text)
        .len();
    Count {
        cl100k,
        o200k,
        qwen_est: Count::qwen_of(cl100k),
        exact: None,
    }
}

/// Любой из счётов (cl100k, o200k, оценка Qwen, точный) выше `limit`.
pub fn over_limit(c: &Count, limit: u32) -> bool {
    let limit = limit as usize;
    [Some(c.cl100k), Some(c.o200k), Some(c.qwen_est), c.exact]
        .into_iter()
        .flatten()
        .any(|n| n > limit)
}

/// Адрес `host:port` для `--llama` без DNS: IP-литерал (IPv6 — в скобках) или
/// `localhost` (→ 127.0.0.1). Разрешение имён в std не имеет тайм-аута, поэтому имена
/// хостов не принимаются; порт обязателен (M-4 ревью задачи 5).
fn socket_addr(authority: &str) -> Result<SocketAddr, String> {
    let (host, port) = authority
        .rsplit_once(':')
        .filter(|(h, _)| !h.is_empty() && (!h.contains(':') || h.ends_with(']')))
        .ok_or_else(|| format!("{authority}: нужен порт, например http://127.0.0.1:8080"))?;
    let port: u16 = port
        .parse()
        .map_err(|e| format!("{authority}: порт `{port}`: {e}"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::from([127, 0, 0, 1])
    } else {
        host.parse().map_err(|_| {
            format!("{authority}: нужен IP-адрес или localhost (имена хостов не разрешаются)")
        })?
    };
    Ok(SocketAddr::new(ip, port))
}

/// Число токенов `text` по `POST {base}/tokenize` llama-server (`{"content": text}` →
/// `{"tokens": [...]}`). `base` — `http://IP:порт` или `http://localhost:порт`
/// (путь-префикс допустим, DNS не используется — [`socket_addr`]); HTTP/1.1 с
/// `Connection: close`. Тайм-ауты: подключение, каждая запись и чтение —
/// [`HTTP_TIMEOUT`], весь обмен — [`HTTP_DEADLINE`]. Ответ читается, пока тело не
/// получено целиком по `Content-Length` или `chunked` (сервер может не закрыть
/// соединение), без них — до закрытия; больше [`MAX_RESPONSE`] — ошибка.
pub fn tokenize_http(base: &str, text: &str) -> Result<usize, String> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| format!("{base}: допустим только http://"))?;
    let (authority, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(format!("{base}: нет адреса"));
    }
    let addr = socket_addr(authority)?;
    let deadline = Instant::now() + HTTP_DEADLINE;
    let io = |e: std::io::Error| format!("{authority}: {e}");
    let mut stream = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT).map_err(io)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT)).map_err(io)?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT)).map_err(io)?;
    let body = serde_json::json!({ "content": text }).to_string();
    let request = format!(
        "POST {prefix}/tokenize HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).map_err(io)?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let body = loop {
        if Instant::now() > deadline {
            return Err(format!("{authority}: /tokenize дольше {HTTP_DEADLINE:?}"));
        }
        let n = stream.read(&mut buf).map_err(io)?;
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > MAX_RESPONSE {
            return Err(format!("/tokenize: ответ больше {MAX_RESPONSE} байт"));
        }
        if let Some(body) = response_body(&raw, n == 0)? {
            break body;
        }
    };
    let v: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("/tokenize: ответ не JSON: {e}"))?;
    v.get("tokens")
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .ok_or_else(|| "/tokenize: в ответе нет массива tokens".into())
}

/// Тело ответа HTTP/1.1 со статусом 2xx по `Content-Length`, `chunked` или до конца
/// (`eof`). `Ok(None)` — ответ ещё не получен целиком и соединение не закрыто.
fn response_body(raw: &[u8], eof: bool) -> Result<Option<Vec<u8>>, String> {
    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if eof {
            Err("/tokenize: ответ без заголовков".into())
        } else {
            Ok(None)
        };
    };
    let head = String::from_utf8_lossy(&raw[..end]);
    let rest = &raw[end + 4..];
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let code = status.split(' ').nth(1).unwrap_or_default();
    if !code.starts_with('2') || code.len() != 3 {
        return Err(format!("/tokenize: {status}"));
    }
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            length = Some(
                v.parse::<usize>()
                    .map_err(|e| format!("/tokenize: Content-Length: {e}"))?,
            );
        } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let body = if chunked {
        dechunk(rest)?
    } else {
        match length {
            Some(n) if rest.len() >= n => Some(rest[..n].to_vec()),
            Some(_) => None,
            None if eof => Some(rest.to_vec()),
            None => None,
        }
    };
    match body {
        None if eof => Err(format!(
            "/tokenize: соединение закрыто до конца тела ({} байт)",
            rest.len()
        )),
        other => Ok(other),
    }
}

/// Тело `Transfer-Encoding: chunked` (расширения чанков и трейлеры пропускаются);
/// `Ok(None)` — последний чанк ещё не получен.
fn dechunk(mut rest: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = rest.windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let line = String::from_utf8_lossy(&rest[..line_end]);
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size, 16)
            .map_err(|e| format!("/tokenize: размер чанка `{size}`: {e}"))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        if rest.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// Извлекатель для описания `web_fetch`: не вызывается (описание от него не зависит).
struct NoExtractor;

impl Extractor for NoExtractor {
    fn html(&self, _req: HtmlRequest) -> BoxFuture<'static, Result<Markdown, ExtractError>> {
        Box::pin(async { Err(ExtractError::Failed("not used".into())) })
    }

    fn pdf(&self, _req: PdfRequest) -> BoxFuture<'static, Result<PdfText, ExtractError>> {
        Box::pin(async { Err(ExtractError::Failed("not used".into())) })
    }
}

/// Случаи `top/standard/tools@{16k,32k}` (R1-C2 D117): нативные инструменты `native`,
/// `web_fetch` и `web_search` поверх шлюза без обращений (адрес поставщика — только для
/// построения) и capability скиллов с каталогом поставки. Шлюз или префикс не строится —
/// ошибка, и команда выходит с кодом 2 (m1 ревью задачи 13).
fn standard_cases(native: &[Arc<dyn za_core::Tool>]) -> Result<Vec<za_agent::BudgetCase>, String> {
    let gw =
        Arc::new(za_web::WebGateway::new(za_web::WebConfig::default()).map_err(|e| e.to_string())?);
    let base = url::Url::parse("http://127.0.0.1:8888/").map_err(|e| e.to_string())?;
    let mut tools = native.to_vec();
    tools.push(za_web::web_fetch_tool(
        Arc::clone(&gw),
        Arc::new(NoExtractor),
    ));
    tools.push(za_web::web_search_tool(
        gw,
        Arc::new(za_web::Searxng::new(base)),
    ));
    let catalog = za_skills::discover(&za_skills::DiscoverInput {
        bundled: za_skills::bundled(),
        ..za_skills::DiscoverInput::default()
    });
    let caps = [za_agent::skills_capability(Arc::new(catalog))];
    standard_tools_cases(&tools, &caps).map_err(|e| e.to_string())
}

/// Случаи без пустого текста: пустой текст — несобранный случай (0 токенов прошёл бы
/// любой лимит), это ошибка сборки (m1 ревью задачи 13).
fn checked(cases: Vec<za_agent::BudgetCase>) -> Result<Vec<za_agent::BudgetCase>, String> {
    let empty: Vec<&str> = cases
        .iter()
        .filter(|c| c.text.trim().is_empty())
        .map(|c| c.name.as_str())
        .collect();
    if empty.is_empty() {
        Ok(cases)
    } else {
        Err(format!("пустой текст случаев: {}", empty.join(", ")))
    }
}

/// Все случаи CI-лимита: фиксированные тексты ([`budget_cases`]), префикс top small с
/// нативными инструментами ([`small_prefix_cases`]) и описания top standard с вебом и
/// каталогом ([`standard_cases`]). Инструменты только описываются: оболочка и `ZA_HOME` —
/// заглушки (описания от них не зависят, D97). Не собран хоть один случай — ошибка.
pub fn all_cases() -> Result<Vec<za_agent::BudgetCase>, String> {
    let deps = NativeDeps {
        runner: std::sync::Arc::new(za_jail::DirectRunner),
        tracker: ReadTracker::new(),
        shell: Shell {
            program: "no-shell".into(),
            dialect: za_core::shell::Dialect::Bash,
        },
        home: AgentHome {
            za_home: "no-home".into(),
            project_id: "0".into(),
        },
        mask: None,
        // Описание `read` от извлекателя не зависит (D113).
        extractor: None,
    };
    struct Schema(za_core::ToolSpec);
    impl za_core::Tool for Schema {
        fn spec(&self) -> &za_core::ToolSpec {
            &self.0
        }
        fn call(
            &self,
            _: serde_json::Value,
            _: za_core::ToolCx,
        ) -> za_core::BoxFuture<'static, za_core::ToolOutput> {
            unreachable!("prompt-budget only reads schemas")
        }
    }
    let mut native = native_capability(&deps).tools;
    for spec in za_memory::tools::planning_specs() {
        native.push(Arc::new(Schema(spec)));
    }
    let mut cases = budget_cases();
    cases.extend(memory_tool_cases(&native, za_memory::tools::schemas));
    cases.extend(
        standard_cases(&native)
            .map_err(|e| format!("случаи top/standard/tools не собраны: {e}"))?,
    );
    checked(cases)
}

/// Аргументы команды: `--llama <http://host:port>` или ничего.
fn parse_args(args: &[String]) -> Result<Option<String>, String> {
    match args {
        [] => Ok(None),
        [flag, url] if flag == "--llama" => Ok(Some(url.clone())),
        _ => Err(format!("неизвестные аргументы: {}", args.join(" "))),
    }
}

/// Для вариантов системной инструкции small рантайм отдельно
/// резервирует место по длине в байтах. Токенизаторы могут дать меньше.
fn runtime_overflow(case: &za_agent::BudgetCase) -> Option<u32> {
    if !matches!(
        case.name.as_str(),
        "top/small/core" | "top/small/project" | "top/small/operator"
    ) {
        return None;
    }
    let tokens = za_agent::approx_tokens(&case.text);
    (tokens > case.limit).then_some(tokens)
}

/// Точка входа команды `prompt-budget`: таблица `случай | cl100k | o200k | qwen≈ |
/// точно | лимит`; код 1 — есть превышение, 2 — ошибка аргументов, сборки случаев или
/// `/tokenize`.
pub fn run(args: &[String]) -> ExitCode {
    let llama = match parse_args(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("prompt-budget: {e}");
            eprintln!("использование: cargo xtask prompt-budget [--llama http://host:port]");
            return ExitCode::from(2);
        }
    };
    let cases = match all_cases() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("prompt-budget: {e}");
            return ExitCode::from(2);
        }
    };
    let width = cases.iter().map(|c| c.name.len()).max().unwrap_or(0).max(6);
    println!(
        "{:<width$} | {:>6} | {:>6} | {:>6} | {:>6} | {:>5}",
        "случай", "cl100k", "o200k", "qwen≈", "точно", "лимит"
    );
    let mut over = Vec::new();
    for case in &cases {
        let mut c = count(&case.text);
        if let Some(base) = &llama {
            match tokenize_http(base, &case.text) {
                Ok(n) => c.exact = Some(n),
                Err(e) => {
                    eprintln!("prompt-budget: {}: {e}", case.name);
                    return ExitCode::from(2);
                }
            }
        }
        let exact = c.exact.map_or_else(|| "-".to_string(), |n| n.to_string());
        let overflow = runtime_overflow(case);
        if let Some(n) = overflow {
            eprintln!("{}: approx_tokens = {n}, лимит {}", case.name, case.limit);
        }
        let bad = overflow.is_some() || over_limit(&c, case.limit);
        println!(
            "{:<width$} | {:>6} | {:>6} | {:>6} | {:>6} | {:>5}{}",
            case.name,
            c.cl100k,
            c.o200k,
            c.qwen_est,
            exact,
            case.limit,
            if bad { "  ПРЕВЫШЕН" } else { "" }
        );
        if bad {
            over.push(case.name.as_str());
        }
    }
    if over.is_empty() {
        println!("prompt-budget: {} случаев в лимитах", cases.len());
        ExitCode::SUCCESS
    } else {
        eprintln!("prompt-budget: превышен лимит: {}", over.join(", "));
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    use za_agent::role_core;
    use za_protocol::RunRole;

    #[test]
    fn qwen_estimate_rounds_up() {
        assert_eq!(Count::qwen_of(100), 105);
        assert_eq!(Count::qwen_of(101), 107);
        assert_eq!(Count::qwen_of(20), 21);
    }

    #[test]
    fn appendix_core_matches_measured() {
        let ru = include_str!("../../docs/specs/2026-11-06-zero-agent-tz/appendix-a-prompts.md");
        let en = include_str!("../../docs/en/specs/2026-11-06-zero-agent-tz/appendix-a-prompts.md");
        for (label, limit, text) in [
            ("Top core", 800_usize, role_core(RunRole::Top)),
            (
                "Top operator",
                800,
                za_agent::prompt_files()
                    .iter()
                    .find(|(name, _)| *name == "top_operator.txt")
                    .unwrap()
                    .1,
            ),
            (
                "Top project",
                400,
                za_agent::prompt_files()
                    .iter()
                    .find(|(name, _)| *name == "top_project.txt")
                    .unwrap()
                    .1,
            ),
        ] {
            let measured = count(text);
            let row = format!(
                "| {label} | {} | ≈ {} |",
                measured.cl100k, measured.qwen_est
            );
            let remaining = limit
                .checked_sub(measured.qwen_est)
                .expect("prompt exceeds limit");
            let prefix = format!("| {label} |");
            for (language, appendix) in [("en", en), ("ru", ru)] {
                let mut rows = appendix.lines().filter(|line| line.starts_with(&prefix));
                let line = rows.next().expect("missing prompt measurement");
                assert!(rows.next().is_none(), "{language}: duplicate {label}");
                assert!(line.starts_with(&row), "{language}: expected {row}");
                assert!(line.ends_with(&format!(" | ≈ {remaining} |")), "{line}");
            }
        }
    }

    #[test]
    fn worker_core_is_near_measured() {
        // D71: новый Core worker — 203 cl100k.
        let n = count(role_core(RunRole::Worker)).cl100k;
        assert!(n.abs_diff(203) <= 5, "worker core: {n} cl100k");
    }

    /// m1 ревью задачи 13: случай с пустым текстом (префикс не собран) — ошибка сборки
    /// случаев, а не 0 токенов, проходящий любой лимит; команда выходит с кодом 2.
    #[test]
    fn empty_case_is_a_collection_error() {
        let case = |name: &str, text: &str| za_agent::BudgetCase {
            name: name.into(),
            text: text.into(),
            limit: 10,
        };
        let ok = checked(vec![case("a", "x")]).unwrap();
        assert_eq!(ok.len(), 1);
        let err = checked(vec![case("a", "x"), case("top/standard/tools@16k", "")]).unwrap_err();
        assert!(err.contains("top/standard/tools@16k"), "{err}");
        assert!(all_cases().is_ok());
    }

    #[test]
    fn small_instructions_also_fit_the_runtime_estimate() {
        for (name, limit) in [("top/small/core", 800), ("top/small/project", 400)] {
            let mut case = za_agent::BudgetCase {
                name: name.into(),
                text: "a".repeat(limit as usize * 4),
                limit,
            };
            assert_eq!(runtime_overflow(&case), None);
            case.text.push('a');
            assert!(!over_limit(&count(&case.text), limit));
            assert_eq!(runtime_overflow(&case), Some(limit + 1));
        }
    }

    #[test]
    fn all_cases_within_limits() {
        for case in all_cases().unwrap() {
            assert_eq!(runtime_overflow(&case), None, "{}", case.name);
            let c = count(&case.text);
            assert!(
                !over_limit(&c, case.limit),
                "{}: {c:?} при лимите {}",
                case.name,
                case.limit
            );
        }
    }

    /// R1-C1 D93: префикс top small считается с настоящими нативными инструментами набора
    /// `for_run(Top, Small)`; заглушки `finish` нет, лимиты 550 и 1800.
    #[test]
    fn prompt_budget_has_real_tool_cases() {
        let cases = all_cases().unwrap();
        let tools = cases.iter().find(|c| c.name == "top/small/tools").unwrap();
        assert_eq!(tools.limit, 550);
        for name in ["read", "search", "edit", "bash", "plan_update"] {
            assert!(
                tools.text.contains(&format!("\"name\":\"{name}\"")),
                "{name}: {}",
                tools.text
            );
        }
        // glob и multi_edit — со standard, finish — у субагентов, request_grant — со standard.
        for name in ["glob", "multi_edit", "finish", "request_grant", "ask_user"] {
            assert!(
                !tools.text.contains(&format!("\"name\":\"{name}\"")),
                "{name}"
            );
        }
        for m in ["coder", "researcher", "operator", "writer"] {
            let c = cases
                .iter()
                .find(|c| c.name == format!("top/small/prefix/{m}"))
                .unwrap();
            assert_eq!(c.limit, 1800, "{m}");
            assert!(c.text.contains("\"name\":\"memory\""), "{m}");
            assert!(c.text.contains("\"name\":\"read\""), "{m}");
            assert!(!c.text.contains("\"name\":\"memory_log\""), "{m}");
        }
        for (window, limit, n) in [
            ("small/memory@8k", 100, 1),
            ("small/memory@16k", 150, 1),
            ("standard/memory@32k", 300, 8),
            ("full/memory@64k", 500, 8),
        ] {
            let c = cases
                .iter()
                .find(|c| c.name == format!("top/{window}"))
                .unwrap();
            let schemas: Vec<serde_json::Value> = serde_json::from_str(&c.text).unwrap();
            assert_eq!(schemas.len(), n);
            assert_eq!(c.limit, limit);
        }
        for c in &cases {
            let n = count(&c.text);
            assert!(
                !over_limit(&n, c.limit),
                "{}: {n:?} при лимите {}",
                c.name,
                c.limit
            );
        }
    }

    /// R1-C2 D120: у каждого скилла поставки — случай `skills/<name>` с пределом 700
    /// и тем же текстом, что в хэше промптов (`za_agent::runtime_texts`). Что тексты в пределе,
    /// проверяет общий `all_cases_within_limits` (m6 ревью задачи 12).
    #[test]
    fn prompt_budget_has_skill_cases() {
        let cases = all_cases().unwrap();
        let texts = za_agent::runtime_texts();
        let hashed: Vec<(&str, &str)> = texts
            .iter()
            .filter(|(n, _)| n.starts_with("skills/"))
            .map(|(n, t)| (*n, t.as_str()))
            .collect();
        let skills: Vec<(&str, &str)> = cases
            .iter()
            .filter(|c| c.name.starts_with("skills/"))
            .map(|c| (c.name.as_str(), c.text.as_str()))
            .collect();
        assert_eq!(skills.len(), za_skills::PACK.len());
        assert_eq!(skills, hashed);
        for c in cases.iter().filter(|c| c.name.starts_with("skills/")) {
            assert_eq!(c.limit, 700, "{}", c.name);
        }
    }

    /// R1-C2 D117, D169 (preflight 3.7, 5.10; Ruling m1 ревью задачи 14 — части отдельно):
    /// `top/standard/tools@{16k,32k}` — настоящий набор run с тиром standard без каталога
    /// (нативные, встроенные, веб и `activate_skill`), предел 1700; `top/standard/catalog@
    /// {16k,32k,64k}` — каталог скиллов поставки в ограждении, предел — колонка каталога
    /// окна (300, 600, 1500).
    #[test]
    fn prompt_budget_has_standard_cases() {
        use za_protocol::Tier;
        assert_eq!(
            Tier::for_context(za_agent::STANDARD_MIN_WINDOW),
            Tier::Standard
        );
        assert_eq!(
            Tier::for_context(za_agent::STANDARD_MIN_WINDOW - 1),
            Tier::Small
        );
        let cases = all_cases().unwrap();
        let find = |name: String| {
            cases
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("нет случая {name}"))
        };
        for (window, n_ctx, column) in [
            ("16k", 16_384, 300),
            ("32k", 32_768, 600),
            ("64k", 65_536, 1500),
        ] {
            let c = find(format!("top/standard/catalog@{window}"));
            assert_eq!(c.limit, column, "{window}");
            assert_eq!(
                c.limit,
                za_agent::ContextBudget::for_context(n_ctx).catalog,
                "{window}"
            );
            assert!(c.text.starts_with("<skill_catalog>"), "{window}");
            assert!(c.text.ends_with("</skill_catalog>"), "{window}");
            for skill in za_skills::PACK {
                assert!(c.text.contains(skill), "{window}: {skill}");
            }
            let n = count(&c.text);
            assert!(!over_limit(&n, c.limit), "{window}: {n:?} при {}", c.limit);
        }
        assert!(!cases.iter().any(|c| c.name == "top/standard/tools@64k"));
        for window in ["16k", "32k"] {
            let c = find(format!("top/standard/tools@{window}"));
            assert_eq!(c.limit, 1700, "{window}");
            assert_eq!(c.limit, za_agent::STANDARD_TOOLS_LIMIT, "{window}");
            for name in [
                "read",
                "search",
                "glob",
                "edit",
                "multi_edit",
                "bash",
                "ask_user",
                "request_grant",
                "web_fetch",
                "web_search",
                "activate_skill",
            ] {
                assert!(
                    c.text.contains(&format!("\"name\":\"{name}\"")),
                    "{window}: {name}"
                );
            }
            assert!(!c.text.contains("\"name\":\"finish\""), "{window}");
            assert!(!c.text.contains("<skill_catalog>"), "{window}");
            let n = count(&c.text);
            assert!(!over_limit(&n, c.limit), "{window}: {n:?} при {}", c.limit);
        }
    }

    #[test]
    fn over_limit_checks_every_count() {
        let base = Count {
            cl100k: 10,
            o200k: 10,
            qwen_est: 10,
            exact: None,
        };
        assert!(!over_limit(&base, 10));
        assert!(over_limit(
            &Count {
                cl100k: 11,
                ..base.clone()
            },
            10
        ));
        assert!(over_limit(
            &Count {
                o200k: 11,
                ..base.clone()
            },
            10
        ));
        assert!(over_limit(
            &Count {
                qwen_est: 11,
                ..base.clone()
            },
            10
        ));
        assert!(over_limit(
            &Count {
                exact: Some(11),
                ..base.clone()
            },
            10
        ));
        assert!(!over_limit(
            &Count {
                exact: Some(10),
                ..base
            },
            10
        ));
    }

    /// Поддельный llama-server: один запрос, ответ `response`, затем соединение не
    /// закрывается (`hold`) до закрытия клиентом или 10 с, либо закрывается сразу.
    /// Возвращает адрес и поток, который отдаёт принятый запрос.
    fn fake_server(response: &'static str) -> (String, std::thread::JoinHandle<String>) {
        fake_server_with(response, true)
    }

    fn fake_server_with(
        response: &'static str,
        hold: bool,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            // Заголовки, затем тело по Content-Length.
            loop {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "клиент закрыл соединение до конца запроса");
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req);
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    if req.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            s.write_all(response.as_bytes()).unwrap();
            if hold {
                // Сервер без `Connection: close`: ждёт, пока клиент закроет соединение.
                let _ = s.read(&mut buf);
            }
            String::from_utf8(req).unwrap()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn tokenize_http_parses_tokens() {
        let (base, server) = fake_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 20\r\nConnection: close\r\n\r\n{\"tokens\":[1,2,3,4]}",
        );
        // Тело по Content-Length читается без ожидания закрытия соединения сервером.
        let t = Instant::now();
        assert_eq!(tokenize_http(&base, "hello \"world\""), Ok(4));
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /tokenize HTTP/1.1\r\n"), "{req}");
        let body = &req[req.find("\r\n\r\n").unwrap() + 4..];
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v, serde_json::json!({"content": "hello \"world\""}));
    }

    #[test]
    fn tokenize_http_reads_chunked_body() {
        let (base, server) = fake_server(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\n{\"toke\r\n9\r\nns\":[7,8]\r\n1\r\n}\r\n0\r\n\r\n",
        );
        assert_eq!(tokenize_http(&base, "x"), Ok(2));
        server.join().unwrap();
    }

    #[test]
    fn args_are_parsed() {
        assert_eq!(parse_args(&[]), Ok(None));
        let a = ["--llama".to_string(), "http://127.0.0.1:8080".to_string()];
        assert_eq!(parse_args(&a), Ok(Some("http://127.0.0.1:8080".into())));
        assert!(parse_args(&["--llama".to_string()]).is_err());
        assert!(parse_args(&["--x".to_string()]).is_err());
    }

    #[test]
    fn tokenize_http_rejects_errors() {
        let (base, server) =
            fake_server("HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\n\r\n{}");
        let err = tokenize_http(&base, "x").unwrap_err();
        assert!(err.contains("500"), "{err}");
        server.join().unwrap();
        assert!(tokenize_http("https://127.0.0.1:1", "x").is_err());
        assert!(tokenize_http("127.0.0.1:1", "x").is_err());
        // Тело короче Content-Length и закрытое соединение — ошибка, не зависание.
        let (base, server) =
            fake_server_with("HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{}", false);
        let err = tokenize_http(&base, "x").unwrap_err();
        assert!(err.contains("закрыто"), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn tokenize_http_reads_until_close_without_length() {
        let (base, server) = fake_server_with("HTTP/1.1 200 OK\r\n\r\n{\"tokens\":[5]}", false);
        assert_eq!(tokenize_http(&base, "x"), Ok(1));
        server.join().unwrap();
    }

    #[test]
    fn llama_address_needs_ip_and_port() {
        assert_eq!(
            socket_addr("127.0.0.1:8080"),
            Ok("127.0.0.1:8080".parse().unwrap())
        );
        assert_eq!(
            socket_addr("localhost:8080"),
            Ok("127.0.0.1:8080".parse().unwrap())
        );
        assert_eq!(socket_addr("[::1]:8080"), Ok("[::1]:8080".parse().unwrap()));
        for bad in [
            "127.0.0.1",
            "localhost",
            "example.com:80",
            "::1",
            "h:x",
            ":80",
        ] {
            assert!(socket_addr(bad).is_err(), "{bad}");
        }
        let err = socket_addr("127.0.0.1").unwrap_err();
        assert!(err.contains("порт"), "{err}");
        let err = socket_addr("example.com:80").unwrap_err();
        assert!(err.contains("IP"), "{err}");
    }
}
