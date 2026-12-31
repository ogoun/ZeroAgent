//! Credentials belong to this UI, never to project files, CLI history or event replay.
mod knowledge;
mod related;
pub(super) use related::file_references;
mod wiki;

use super::{Code, Shared, check};
use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use za_memory::{MemoryConfig, Token, TokenState, ZamClient};

use super::profile::MEMORY;
use crate::memory::sync::publish::Destination;
const SAVE_ERROR: &str =
    "Не удалось обновить сохранённое подключение. Проверьте доступ к ZA_HOME и другие окна bfg.";
const NEW_TOKEN: &str =
    "Для другого адреса введите отдельный токен. Прежний токен на него не отправляется.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    url: String,
    token: String,
    // Missing in the first version of encrypted profiles. Empty means automatic.
    #[serde(default)]
    machine: Option<String>,
}

struct Selection {
    cfg: Option<MemoryConfig>,
    value: Option<String>,
    disk: Option<Vec<u8>>,
    broken: bool,
    changed: bool,
}

impl Selection {
    // A login and its complete address form one unit. Forget is also an
    // explicit selection and must not silently restore a config or env login.
    fn follows_config(&self) -> bool {
        !self.changed && !self.broken && self.value.is_none() && self.disk.is_none()
    }
}

pub(super) struct Profile {
    home: PathBuf,
    current: Mutex<Selection>,
    pub(super) probe: tokio::sync::Mutex<()>,
}

fn address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() > 1024
        || raw.contains('\\')
        || raw.to_ascii_lowercase().contains("zam_")
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = za_memory::config::base_url(raw).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

fn valid(value: &str) -> bool {
    (8..=4096).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_graphic())
}

#[cfg(windows)]
use super::profile::protect;

#[cfg(not(windows))]
fn protect(_: &[u8], _: bool) -> Result<Vec<u8>, ()> {
    Err(())
}

fn decode(bytes: &[u8]) -> Option<Login> {
    let entry: Login = serde_json::from_slice(&protect(bytes, false).ok()?).ok()?;
    (valid(&entry.token) && address(&entry.url)? == entry.url).then_some(entry)
}

impl Profile {
    pub(super) fn open(home: &Path) -> Self {
        let mut cfg = crate::config::load_config(home).ok().and_then(|c| c.memory);
        let mut value = std::env::var(za_memory::TOKEN_ENV)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|v| !v.is_empty() && cfg.is_some());
        let disk = MEMORY.read(home);
        let mut broken = disk.is_err();
        let disk = disk.unwrap_or_default();
        if let Some(bytes) = &disk {
            if let Some(login) = decode(bytes) {
                cfg = Some(config(cfg.as_ref(), &login));
                value = Some(login.token);
            } else {
                broken = true;
            }
        }
        if broken {
            cfg = None;
            value = None;
        }
        Self {
            home: home.to_owned(),
            current: Mutex::new(Selection {
                cfg,
                value,
                disk,
                broken,
                changed: false,
            }),
            probe: tokio::sync::Mutex::new(()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Selection> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn apply(&self, home: &Path, cfg: &mut Option<MemoryConfig>) {
        if self.home == home {
            let mut state = self.state();
            if state.follows_config() {
                state.cfg.clone_from(cfg);
            } else {
                cfg.clone_from(&state.cfg);
            }
        }
    }

    pub(super) fn token(&self) -> Option<Token> {
        let state = self.state();
        Token::new(state.value.clone()?)
            .for_server(&state.cfg.as_ref()?.url)
            .ok()
    }

    pub(super) fn for_sync(&self, base: &str) -> Option<String> {
        let state = self.state();
        if address(&state.cfg.as_ref()?.url)? != base {
            return None;
        }
        state.value.clone()
    }

    pub(super) fn origin(&self) -> (&'static str, bool, bool) {
        let s = self.state();
        let source = if s.broken {
            "Профиль недоступен"
        } else if s.disk.is_some() {
            "Профиль Windows"
        } else if s.changed {
            "Это окно"
        } else if s.cfg.is_some() {
            "config.toml"
        } else {
            "По умолчанию"
        };
        (
            source,
            s.cfg.as_ref().is_some_and(|c| c.enabled),
            s.value.is_some(),
        )
    }

    fn info(&self) -> Value {
        if self.state().follows_config() {
            let mut current = crate::config::load_config(&self.home)
                .ok()
                .and_then(|c| c.memory);
            self.apply(&self.home, &mut current);
        }
        let state = self.state();
        let url = state.cfg.as_ref().and_then(|c| address(&c.url));
        let machine = state
            .cfg
            .as_ref()
            .and_then(|c| c.machine.as_deref())
            .filter(|m| {
                !m.to_ascii_lowercase().contains("zam_")
                    && !state.value.as_ref().is_some_and(|token| m.contains(token))
            });
        json!({"url":url,"machine":machine,"configured":url.is_some() && state.value.is_some(),
               "enabled":state.cfg.as_ref().is_some_and(|c| c.enabled),
               "canRemember":cfg!(windows),"remember":state.disk.is_some(),"broken":state.broken})
    }

    fn commit(&self, login: Option<Login>, disk: Option<Vec<u8>>) -> (Response, bool) {
        let mut state = self.state();
        if MEMORY
            .replace(&self.home, state.disk.as_deref(), disk.as_deref())
            .is_err()
        {
            return (error(SAVE_ERROR), false);
        }
        state.cfg = login.as_ref().map(|l| config(state.cfg.as_ref(), l));
        state.value = login.map(|l| l.token);
        state.disk = disk;
        state.broken = false;
        state.changed = true;
        (reply(json!({"ok":true})), true)
    }
}

fn config(previous: Option<&MemoryConfig>, login: &Login) -> MemoryConfig {
    let mut cfg = MemoryConfig::new(&login.url);
    cfg.machine = match &login.machine {
        Some(m) if m.is_empty() => None,
        Some(m) => Some(m.clone()),
        None => previous.and_then(|c| c.machine.clone()),
    };
    cfg
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Access {
    #[default]
    Off,
    Project,
    Hints,
    Read,
    Full,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    id: u64,
    action: String,
    history: Option<String>,
    #[serde(default)]
    access: Access,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    run: Option<za_protocol::RunId>,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    remember: bool,
}

fn reply(data: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        data.to_string(),
    )
        .into_response()
}

fn error(message: &'static str) -> Response {
    reply(json!({"error":message}))
}

async fn verify(
    cfg: &MemoryConfig,
    value: &str,
    project: Option<&str>,
) -> Result<(ZamClient, za_memory::discovery::TokenInfo), &'static str> {
    let c = ZamClient::new(cfg, Some(Token::new(value.to_owned())))
        .map_err(|_| "Проверьте адрес сервера и формат токена.")?;
    if za_memory::discovery::discover_for_start(&c)
        .await
        .info
        .is_none()
    {
        return Err("ZeroAIMemory не отвечает. Проверьте адрес и доступность сервера.");
    }
    match za_memory::discovery::token_info(&c, project).await {
        Ok(info) => Ok((c, info)),
        Err(TokenState::Rejected) => {
            Err("Сервер отклонил токен. Проверьте его и повторите попытку.")
        }
        Err(TokenState::RateLimited(_)) => Err("Слишком много запросов. Повторите проверку позже."),
        _ => Err("Не удалось проверить токен. Подключение не изменилось."),
    }
}

// Return the same assignment as the memory UI for review and copying only.
async fn migration(profile: &Profile, solution: uuid::Uuid, lang: &str) -> Option<String> {
    let cfg = profile.state().cfg.clone().filter(|c| c.enabled)?;
    let token = profile.token()?;
    let client = ZamClient::new(&cfg, Some(token.clone())).ok()?;
    let path = format!(
        "/api/v1/agent-setup?agent=agents&solution={solution}&migrate=true&lang={lang}&mcp=false&hooks=false"
    );
    let data = client
        .get_json(
            &path,
            &za_memory::Ctx::default(),
            za_memory::transport::STATUS_LIMIT,
        )
        .await
        .ok()?;
    let id = data.pointer("/solution/agent_solution_id")?.as_str()?;
    let text = data["migration_prompt"].as_str()?;
    let mask = za_memory::process_mask(Some(&token)).current();
    if uuid::Uuid::parse_str(id).ok()? != solution
        || text.trim().is_empty()
        || text.len() > 96 * 1024
        || mask.mask(text) != text
    {
        return None;
    }
    Some(text.to_owned())
}

// Inspect only the trusted local binding. A different saved server may be
// active now, so do not imply that it has confirmed this solution.
async fn current_solution(profile: &Profile, project: &Path) -> Option<(uuid::Uuid, String)> {
    let set = super::settings::trusted_files(&profile.home, project, None)
        .await
        .ok()??;
    trusted_solution(profile, project, &set)
}

pub(super) fn trusted_solution(
    profile: &Profile,
    project: &Path,
    set: &crate::trust::TrustSet,
) -> Option<(uuid::Uuid, String)> {
    let src = crate::trust::read_trusted(project, set, crate::memory::SOLUTION_FILE).ok()??;
    let data: toml::Table = toml::from_str(&src).ok()?;
    let id = data.get("agent_solution_id")?.as_str()?;
    let name = data
        .get("name")
        .and_then(toml::Value::as_str)
        .unwrap_or("Без названия");
    let token = profile.token();
    let mask = za_memory::process_mask(token.as_ref()).current();
    let item = json!({"agent_solution_id":id,"name":name});
    crate::memory::solution_item(&item, &mask)
}

async fn solutions(profile: &Profile, project: &Path) -> Response {
    let path = project.join(crate::memory::SOLUTION_FILE);
    if !matches!(fs::symlink_metadata(path), Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
        if let Some(binding) = current_solution(profile, project).await {
            return reply(json!({"binding":binding}));
        }
        return error(
            "Не удалось проверить существующую привязку. Проверьте доверие к папке и файл .zeroaimemory/solution.toml. Файл останется без изменений.",
        );
    }
    let cfg = profile.state().cfg.clone().filter(|c| c.enabled);
    let (Some(cfg), Some(token)) = (cfg, profile.token()) else {
        return error("Сначала укажите адрес и токен в разделе «Подключить».");
    };
    let Ok(client) = ZamClient::new(&cfg, Some(token.clone())) else {
        return error("Проверьте адрес и токен в разделе «Подключить».");
    };
    let Ok(Value::Array(rows)) = client
        .get_json(
            "/api/v1/solutions",
            &za_memory::Ctx::default(),
            za_memory::transport::STATUS_LIMIT,
        )
        .await
    else {
        return error("Не удалось получить список решений. Проверьте подключение и права токена.");
    };
    let mask = za_memory::process_mask(Some(&token)).current();
    let mut list = rows
        .iter()
        .filter_map(|row| crate::memory::solution_item(row, &mask))
        .collect::<Vec<_>>();
    list.sort_unstable_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    reply(json!({"solutions":list}))
}

// Outbox errors are stored as class names. Never forward a raw database field
// as diagnostic text, even for an older or externally modified journal.
fn delivery_reason(kind: Option<&str>) -> &'static str {
    match kind {
        None => "",
        Some("offline") => "Сервер недоступен",
        Some("timeout" | "request_timeout") => "Истекло время ожидания",
        Some("interrupted") => "Запрос прерван",
        Some("auth") => "Сервер не принял токен",
        Some("forbidden") => "Недостаточно прав",
        Some("not_found") => "Запись не найдена на сервере",
        Some("rate_limited") => "Слишком много запросов",
        Some("busy") => "Сервер занят",
        Some("conflict" | "precondition_required") => "Конфликт версий",
        Some("too_large") => "Запись слишком велика",
        Some("session_required") => "Требуется активный сеанс",
        Some("vault_locked") => "Vault заблокирован",
        Some("not_zam" | "protocol") => "Проверьте адрес и версию сервера",
        Some("unprocessable" | "bad_request") => "Сервер отклонил данные",
        Some("server") => "Ошибка сервера",
        _ => "Причина неизвестна",
    }
}

async fn queue(
    home: &Path,
    project: &Path,
    after: i64,
    active: Option<za_store::ProjectStore>,
) -> Result<Response, crate::run::RunError> {
    const SIZE: usize = 25;
    let Some(db) = (match active {
        Some(db) => Some(db),
        None => crate::memory::queue_reader(home, project).await?,
    }) else {
        return Ok(reply(json!({"rows":[],"pending":0,"failed":0})));
    };
    let stats = db.outbox_stats().await?;
    let mut page = db.outbox_page(after, SIZE as u32 + 1).await?;
    let next = (page.len() > SIZE).then(|| page[SIZE - 1].id.to_string());
    page.truncate(SIZE);
    let rows = page
        .into_iter()
        .map(|r| {
            let date = if r.created.len() == 19
                && r.created
                    .bytes()
                    .zip(b"0000-00-00 00:00:00")
                    .all(|(a, &b)| {
                        if b == b'0' {
                            a.is_ascii_digit()
                        } else {
                            a == b
                        }
                    }) {
                format!("{} UTC", r.created)
            } else {
                "Дата неизвестна".to_owned()
            };
            json!([
                r.id.to_string(),
                date,
                r.state == "failed",
                r.attempts,
                delivery_reason(r.error.as_deref())
            ])
        })
        .collect::<Vec<_>>();
    Ok(reply(
        json!({"rows":rows,"next":next,"pending":stats.pending,"failed":stats.failed,"overdue":stats.overdue,"high_volume":stats.high_volume()}),
    ))
}

async fn verified_session(
    profile: &Profile,
    project: &Path,
    run: Option<za_protocol::RunId>,
) -> Option<String> {
    profile.info();
    crate::inspect::memory_session(&profile.home, project, run)
        .await
        .ok()
        .filter(|link| {
            let state = profile.state();
            let base = state
                .cfg
                .as_ref()
                .filter(|c| c.enabled)
                .and_then(|c| address(&c.url));
            base.is_some_and(|url| link.starts_with(&format!("{url}/#/sessions/")))
                && !state.value.as_ref().is_some_and(|v| link.contains(v))
        })
}

async fn activity(
    profile: &Profile,
    project: &Path,
    selected: Option<za_protocol::RunId>,
    after: Option<&str>,
) -> Result<Response, Code> {
    let home = &profile.home;
    let (run, before) = if let Some(cursor) = after {
        let (run, seq) = cursor.split_once(':').ok_or(Code::BAD_REQUEST)?;
        let id = uuid::Uuid::parse_str(run).map_err(|_| Code::BAD_REQUEST)?;
        let before = seq
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0 && *n <= i64::MAX as u64)
            .ok_or(Code::BAD_REQUEST)?;
        let run = za_protocol::RunId(id);
        if selected.is_some_and(|expected| expected != run) {
            return Err(Code::BAD_REQUEST);
        }
        (Some(run), Some(before))
    } else {
        (selected, None)
    };
    let page = match crate::inspect::memory_page(home, project, run, before).await {
        Ok(Some(page)) => page,
        Ok(None) => return Ok(reply(json!({"rows":[]}))),
        Err(_) => return Ok(error("Не удалось прочитать историю памяти.")),
    };
    let rows = page
        .items
        .iter()
        .rev()
        .map(|row| crate::inspect::describe_memory(page.root, row))
        .collect::<Vec<_>>();
    let next = page.before.map(|seq| format!("{}:{seq}", page.root));
    // Same local proof as /memory session. Never use an address from an event.
    let session = verified_session(profile, project, Some(page.root)).await;
    Ok(reply(
        json!({"run":page.root.to_string(),"rows":rows,"next":next,"session":session}),
    ))
}

pub(super) async fn report(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    save_review(app, headers, input, Destination::Report).await
}

pub(super) async fn agent_import(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    save_review(app, headers, input, Destination::AgentNote).await
}

async fn save_review(
    app: Shared,
    headers: HeaderMap,
    input: String,
    destination: Destination,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let review: crate::memory::sync::publish::Review =
        serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let s = &app.session;
    let profile = &s.memory;
    let _guard = profile.probe.try_lock().map_err(|_| Code::CONFLICT)?;
    let path = s.with_ready(review.id, |p| (p.to_owned(), false))?;
    let current = || {
        s.current_memory_mode() == crate::memory::MemoryMode::Full
            && s.with_ready(review.id, |p| (p == path, false)) == Ok(true)
    };
    if !review.confirm || !current() {
        return Err(Code::CONFLICT);
    }
    let upload = review.save(&profile.home, &path, current, destination, None);
    super::dialog::with_memory_profile(s, upload)
        .await
        .map(reply)
        .map_err(|_| Code::UNPROCESSABLE_ENTITY)
}

pub(super) async fn settings(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    app.session.set_language(&headers);
    let Form {
        id,
        action,
        history,
        access,
        after,
        run,
        area,
        url,
        token,
        machine,
        remember,
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let s = &app.session;
    let profile = &s.memory;
    if history.as_ref().is_some_and(|pin| {
        action != "registry" || pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit())
    }) || (area.is_some() && action != "wiki")
        || (run.is_some() && action != "activity")
    {
        return Err(Code::BAD_REQUEST);
    }
    let visible = || s.visible_project(id).map(|(_, p)| p).ok_or(Code::CONFLICT);
    if action == "session" && after.is_none() {
        let path = visible()?;
        // Never substitute an earlier task if this run has no confirmed session.
        let link = super::dialog::with_memory_profile(
            s,
            verified_session(profile, &path, s.viewed_run(id)),
        )
        .await;
        visible()?;
        return Ok(reply(json!({"link":link})));
    }
    if action == "activity" {
        let path = visible()?;
        let report = activity(
            profile,
            &path,
            run.or_else(|| s.viewed_run(id)),
            after.as_deref(),
        );
        let ru = headers.get("x-zeroagent-lang").is_some_and(|v| v == "ru");
        let result =
            super::dialog::in_language(ru, super::dialog::with_memory_profile(s, report)).await?;
        visible()?;
        return Ok(result);
    }
    if action == "queue" {
        let after = after
            .as_deref()
            .unwrap_or("0")
            .parse::<i64>()
            .ok()
            .filter(|v| *v >= 0)
            .ok_or(Code::BAD_REQUEST)?;
        let path = visible()?;
        let response = queue(&profile.home, &path, after, s.view_store(id))
            .await
            .unwrap_or_else(|_| error("Не удалось прочитать очередь проекта."));
        visible()?;
        return Ok(response);
    }
    if after.is_some() {
        return Err(Code::BAD_REQUEST);
    }
    let _guard = profile.probe.try_lock().map_err(|_| Code::CONFLICT)?;
    match action.as_str() {
        "registry" => {
            use crate::memory::{MemoryMode, registry};
            let (home, project) = s.visible_project(id).ok_or(Code::CONFLICT)?;
            if !matches!(s.current_memory_mode(), MemoryMode::Read | MemoryMode::Full) {
                return Ok(error(
                    "Подключите память и разрешите чтение в этом проекте.",
                ));
            }
            let reader = s.view_store(id);
            let query =
                registry::project_list(&home, &project, history.as_deref(), reader.as_ref());
            let rows = super::dialog::with_memory_profile(s, query)
                .await
                .map(|mut data| {
                    let run = s.can_edit(id);
                    data["run"] = json!(run);
                    data["publish"] = json!(run && s.current_memory_mode() == MemoryMode::Full);
                    data
                });
            let token = profile.token();
            let mask = za_memory::process_mask(token.as_ref()).current();
            let result = match rows {
                Ok(data)
                    if data["rows"].as_array().is_some_and(|list| {
                        list.iter().all(|row| {
                            row["description"]
                                .as_str()
                                .is_some_and(|v| mask.mask(v) == v)
                        })
                    }) =>
                {
                    reply(data)
                }
                _ => error(
                    "Не удалось проверить реестр. Проверьте доверие, привязку проекта и доступ к Knowledge.",
                ),
            };
            visible()?;
            return Ok(result);
        }
        "knowledge" | "utilities" => {
            let current = || s.catalog(id).is_some_and(|(_, _, general)| general);
            if !current() {
                return Err(Code::CONFLICT);
            }
            if !matches!(
                s.current_memory_mode(),
                crate::memory::MemoryMode::Read | crate::memory::MemoryMode::Full
            ) {
                return Ok(error(
                    "Вернитесь в проект и разрешите чтение памяти. Затем откройте общий разговор.",
                ));
            }
            let result = knowledge::list(profile, action == "utilities").await;
            if !current() {
                return Err(Code::CONFLICT);
            }
            return Ok(result);
        }
        "info" => {
            let mode = s.current_memory_mode();
            return s.with_ready(id, |_| {
                let mut info = profile.info();
                info["access"] = json!(match mode {
                    crate::memory::MemoryMode::Full => "full",
                    crate::memory::MemoryMode::Hints => "hints",
                    crate::memory::MemoryMode::Read | crate::memory::MemoryMode::Off => "read",
                });
                (reply(info), false)
            });
        }
        "forget" => return change(&app, id, None, None, Access::Off).await,
        "wiki" => {
            use crate::memory::MemoryMode;
            let path = visible()?;
            if !matches!(s.current_memory_mode(), MemoryMode::Read | MemoryMode::Full) {
                return Ok(error(
                    "Выберите «Только чтение» или «Полный доступ» в настройках памяти.",
                ));
            }
            let response = match wiki::read(
                profile,
                &path,
                area.as_deref(),
                s.view_store(id).as_ref(),
            )
            .await
            {
                Ok(data) => reply(data),
                Err(message) => error(message),
            };
            visible()?;
            return Ok(response);
        }
        "solutions" => {
            let path = s.current_project(id).ok_or(Code::CONFLICT)?.1;
            let response = solutions(profile, &path).await;
            visible()?;
            return Ok(response);
        }
        "project" | "migration" => {
            if action == "migration" {
                s.current_project(id).ok_or(Code::CONFLICT)?;
            }
            let path = visible()?;
            let set =
                super::settings::trusted_files(&profile.home, &path, s.view_store(id).as_ref())
                    .await
                    .ok()
                    .flatten();
            let binding = set
                .as_ref()
                .and_then(|set| trusted_solution(profile, &path, set));
            let response = if action == "migration" {
                let Some((solution, _)) = binding else {
                    return Err(Code::CONFLICT);
                };
                if s.current_memory_mode() != crate::memory::MemoryMode::Full {
                    return Err(Code::CONFLICT);
                }
                let lang = if headers.get("x-zeroagent-lang").is_some_and(|v| v == "ru") {
                    "ru"
                } else {
                    "en"
                };
                match migration(profile, solution, lang).await {
                    Some(prompt) => reply(json!({"prompt":prompt})),
                    None => reply(json!({"available":false})),
                }
            } else {
                let mut info = profile.info();
                info["binding"] = json!(binding);
                info["mapEligible"] = json!(
                    binding.is_some()
                        && s.current_memory_mode() == crate::memory::MemoryMode::Full
                        && crate::memory::sync::root_check(&path).is_ok()
                );
                info["file"] = json!(
                    path.join(crate::memory::SOLUTION_FILE)
                        .symlink_metadata()
                        .is_ok()
                );
                info["trusted"] = json!(set.is_some());
                info["mode"] = json!(match s.current_memory_mode() {
                    crate::memory::MemoryMode::Off => "off",
                    crate::memory::MemoryMode::Hints => "hints",
                    crate::memory::MemoryMode::Read => "read",
                    crate::memory::MemoryMode::Full => "full",
                });
                reply(info)
            };
            visible()?;
            return Ok(response);
        }
        "test" | "save" => s.with_ready(id, |_| ((), false))?,
        _ => return Err(Code::BAD_REQUEST),
    }
    let Some(url) = address(&url) else {
        return Ok(error(
            "Нужен адрес HTTP или HTTPS без логина, пароля, параметров и фрагмента.",
        ));
    };
    let token = token.trim();
    let value = if token.is_empty() {
        let Some(old) = profile.for_sync(&url) else {
            return Ok(error(NEW_TOKEN));
        };
        old
    } else {
        token.to_owned()
    };
    if !valid(&value) {
        return Ok(error(
            "Проверьте токен. Пробелы и переносы строк не допускаются.",
        ));
    }
    let machine = machine.map(|m| m.trim().to_owned());
    if let Some(m) = machine.as_deref().filter(|s| !s.is_empty())
        && (za_memory::config::check_attrib(m).is_err()
            || m.to_ascii_lowercase().contains("zam_")
            || m.contains(&value)
            || profile
                .state()
                .value
                .as_ref()
                .is_some_and(|v| m.contains(v)))
    {
        return Ok(error(
            "Имя компьютера должно содержать до 128 печатных символов. Не вставляйте в него токен.",
        ));
    }
    let login = Login {
        url,
        token: value,
        machine,
    };
    let cfg = config(profile.state().cfg.as_ref(), &login);
    let check_project = matches!(access, Access::Read | Access::Hints | Access::Full);
    let testing = action == "test";
    let project = if testing || check_project {
        let path = visible()?;
        current_solution(profile, &path).await.map(|(guid, _)| guid)
    } else {
        None
    };
    let guid = project.map(|id| id.to_string());
    let (client, info) = match verify(&cfg, &login.token, guid.as_deref()).await {
        Ok(pair) => pair,
        Err(message) => return Ok(error(message)),
    };
    let ru = headers.get("x-zeroagent-lang").is_some_and(|v| v == "ru");
    // Never reveal a local project ID to a candidate server during Test.
    // On Connect, probe only an ID already disclosed by the server itself.
    // The usual trust and effective permission checks still run after consent.
    let mut failure = None;
    if !testing && info.listed == Some(true) {
        use crate::memory::UiAccess;
        let detail = za_memory::discovery::check_solution(&client, guid.as_deref()).await;
        let checked = super::dialog::with_language(ru, || {
            crate::memory::ui_access(info.reconcile(detail), project)
        });
        failure = match checked {
            UiAccess::Blocked(reason, _) => Some(reason),
            UiAccess::ReadOnly if matches!(access, Access::Full) => Some(if ru {
                "Запись недоступна. Выберите «Только чтение» или используйте токен с правом записи."
            } else {
                "Write access is unavailable. Select read-only access or use a token with write permission."
            }),
            _ => None,
        };
    }
    let missing = info.listed == Some(false);
    if testing || missing || failure.is_some() {
        let mut detail = if ru {
            "Сервер доступен, токен принят."
        } else {
            "Server reachable, token accepted."
        }
        .to_owned();
        if let Some(name) = info.account.filter(|name| {
            !name.contains(&login.token)
                && !profile
                    .state()
                    .value
                    .as_ref()
                    .is_some_and(|v| name.contains(v))
        }) {
            detail.push_str(if ru {
                " Аккаунт · "
            } else {
                " Account · "
            });
            detail.push_str(&name);
            detail.push('.');
        }
        if let Some(listed) = info.listed {
            detail.push_str(match (ru, listed) {
                (true, true) => " Текущий проект есть в списке токена.",
                (true, false) => {
                    " Текущего проекта нет в списке токена. Проверьте аккаунт и доступ."
                }
                (false, true) => " This token lists the current project.",
                (false, false) => {
                    " This token does not list the current project. Check the account and access."
                }
            });
        }
        if let Some(reason) = failure {
            detail.push(' ');
            detail.push_str(reason);
        }
        if !testing {
            detail.push_str(if ru {
                " Подключение не изменилось. Для работы без привязки выберите «Только подключить сервер»."
            } else {
                " Connection unchanged. To connect without project access, select the server-only option."
            });
            return s.with_ready(id, |_| (reply(json!({"error":detail})), false));
        }
        if !missing {
            detail.push_str(if ru {
                " Для применения нажмите «Подключить»."
            } else {
                " Click Connect to apply."
            });
        }
        return s.with_ready(id, |_| {
            (
                reply(json!({"ok":true,"detail":detail,"missing":missing})),
                false,
            )
        });
    }
    let disk = if remember {
        let sealed = serde_json::to_vec(&login)
            .ok()
            .and_then(|bytes| protect(&bytes, true).ok());
        if sealed.is_none() {
            return Ok(error(
                "Защищённое хранение недоступно. Снимите отметку, чтобы подключить до выхода.",
            ));
        }
        sealed
    } else {
        None
    };
    change(&app, id, Some(login), disk, access).await
}

// The caller holds the profile lock. A successful replacement also drops
// the outgoing link that authenticated with the old Vault.
async fn change(
    app: &Shared,
    id: u64,
    login: Option<Login>,
    disk: Option<Vec<u8>>,
    access: Access,
) -> Result<Response, Code> {
    let mut changed = false;
    let command = match access {
        Access::Off => "/memory setup",
        Access::Project => "/memory setup project",
        Access::Hints => "/memory setup hints",
        Access::Read => "/memory setup read",
        Access::Full => "/memory setup full",
    };
    let result = app.session.with_update(id, command, |_| {
        let outcome = app.session.memory.commit(login, disk);
        changed = outcome.1;
        outcome
    });
    if changed {
        app.network.reset().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_bound_to_the_complete_server_address() {
        let url = address(" https://EXAMPLE.org:443/memory/ ").unwrap();
        assert_eq!(url, "https://example.org/memory");
        let same = MemoryConfig::new("https://example.org/memory/");
        let token = Token::new(super::super::token().unwrap())
            .for_server(&url)
            .unwrap();
        assert!(ZamClient::new(&same, Some(token.clone())).is_ok());
        for other in [
            "http://example.org/memory",
            "https://example.org/memory2",
            "https://example.org:8443/memory",
            "https://example.net/memory",
        ] {
            assert!(ZamClient::new(&MemoryConfig::new(other), Some(token.clone())).is_err());
        }
        for invalid in [
            "file:///tmp",
            "https://name@example.org",
            "https://example.org/?q=1",
            "http://example.org/#x",
            "http://bad address",
            "http://example.org\\path",
        ] {
            assert!(address(invalid).is_none());
        }
    }

    #[test]
    fn config_edits_follow_an_unconnected_window_but_cannot_move_a_token_or_undo_forget() {
        let home = std::env::temp_dir().join(super::super::token().unwrap());
        let profile = Profile::open(&home);
        let first = "https://first.example.org";
        let other = "https://other.example.org";
        let mut from_file = Some(MemoryConfig::new(first));
        profile.apply(&home, &mut from_file);
        assert_eq!(profile.state().cfg.as_ref().unwrap().url, first);
        profile.state().value = Some(super::super::token().unwrap());
        from_file = Some(MemoryConfig::new(other));
        profile.apply(&home, &mut from_file);
        assert_eq!(from_file.unwrap().url, first);
        assert!(profile.for_sync(other).is_none());
        assert!(profile.for_sync(first).is_some());
        assert!(profile.commit(None, None).1);
        from_file = Some(MemoryConfig::new(other));
        profile.apply(&home, &mut from_file);
        assert!(from_file.is_none());
        assert!(profile.info()["url"].is_null());
    }

    #[test]
    fn stale_window_cannot_replace_or_delete_another_windows_saved_connection() {
        let home = std::env::temp_dir().join(super::super::token().unwrap());
        MEMORY.replace(&home, None, Some(b"first")).unwrap();
        assert!(MEMORY.replace(&home, None, Some(b"lost update")).is_err());
        MEMORY
            .replace(&home, Some(b"first"), Some(b"second"))
            .unwrap();
        assert!(MEMORY.replace(&home, Some(b"first"), None).is_err());
        let profile = Profile::open(&home);
        assert_eq!(profile.info()["broken"], true);
        assert!(profile.token().is_none());
        assert_eq!(MEMORY.read(&home).unwrap().unwrap(), b"second");
        MEMORY.replace(&home, Some(b"second"), None).unwrap();
        fs::remove_file(home.join("ui-memory.lock")).unwrap();
        fs::remove_dir(home).unwrap();
    }
}
