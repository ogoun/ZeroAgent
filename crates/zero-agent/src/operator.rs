//! Trusted operator management. No credentials in CLI arguments, project
//! journals, model requests or the agent's interactive output.
mod autostart;
mod console;
pub(crate) mod direct;
pub(crate) mod directory;
pub(crate) mod fleet;
pub(crate) mod listener;
mod maintenance;
mod operations;
mod probe;
mod recipes;
mod registry;
mod runner;
mod service;
pub(crate) mod update;
pub(crate) mod workspace;
use crate::ui::profile::{CONTROLLER, NODE, ProfileFile};
use registry::Registry;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::Arc;
use std::{
    io::{IsTerminal, Read, Write},
    net::SocketAddr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};
use za_operator::{Controller, Error, Operator};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;

// Last contact IP is a hint, never a remote identity or an authorization.
// Compare locally, without including addresses in model input or the journal.
pub(crate) fn relay_candidates(
    home: &Path,
    project: &str,
    trust: &str,
    binding: &crate::dialogue::Binding,
) -> Result<Vec<(std::net::IpAddr, String)>> {
    use crate::dialogue::Binding;
    let db = Registry::open(home, false)?;
    let hub = match binding {
        Binding::Direct(_) => db.enrolled()?,
        Binding::Group(_) => db.project(project)?,
    };
    Ok(hub
        .status()
        .into_iter()
        .filter_map(|s| {
            let allowed = match binding {
                Binding::Direct(key) => s.binding == *key,
                Binding::Group(group) => group.matches_node(
                    &s.name,
                    &s.binding,
                    hub.authorization(&s.name, project, trust)?,
                ),
            };
            allowed.then_some((hub.last_ip(&s.name)?.to_canonical(), s.name))
        })
        .collect())
}

#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Выпустить одноразовое приглашение на 10 минут. Передавайте вывод только узлу.
    Invite { name: String },
    /// Вывести имена узлов и состояние регистрации.
    List,
    /// Отозвать приглашение или ключ узла.
    Revoke { name: String },
    /// Слушать соединения Операторов до Ctrl+C.
    Serve {
        #[arg(long)]
        listen: SocketAddr,
    },
    /// На узле получить однострочное приглашение из канала stdin и подключиться к агенту.
    Join {
        #[arg(long)]
        agent: SocketAddr,
        /// Запустить Оператор после регистрации с правами текущей учётной записи.
        #[arg(long)]
        start: bool,
        /// Зарегистрировать запуск при загрузке узла и сразу запустить Оператор.
        #[arg(long, conflicts_with = "start")]
        autostart: bool,
        #[arg(long, hide = true, requires = "autostart")]
        replace: bool,
    },
    /// Настроить или проверить запуск Оператора при загрузке узла.
    Autostart { action: autostart::Action },
    /// Управлять получением подписанных обновлений Оператора от агента.
    Updates { action: autostart::Action },
    /// Остановить Оператор текущего пользователя после завершения задания.
    Stop,
    /// Подключиться с сохранённым на узле ключом.
    Run {
        /// Запустить Оператор в фоне с правами текущей учётной записи и вывести номер процесса.
        #[cfg(windows)]
        #[arg(long, conflicts_with_all = ["once", "allow_listeners", "allow_security_updates", "recipes", "read_only"])]
        background: bool,
        #[arg(long)]
        once: bool,
        /// Только наблюдение, без изменения пакетов и запуска сценариев.
        #[arg(long, conflicts_with_all = ["allow_security_updates","recipes"])]
        read_only: bool,
        /// Только проверка портов и служб (режим совместимости).
        #[arg(long)]
        allow_listeners: bool,
        /// Разрешить обновления безопасности Windows, Debian или Ubuntu.
        #[arg(long)]
        allow_security_updates: bool,
        /// Абсолютный путь к локальному TOML с разрешёнными командами этого узла.
        #[arg(long)]
        recipes: Option<std::path::PathBuf>,
    },
    /// Проверить имена и синтаксис локальных сценариев без запуска или подключения.
    CheckRecipes { path: std::path::PathBuf },
    /// Удалить локальный профиль узла. На агенте дополнительно отзовите ключ.
    Forget { name: String },
}

pub(crate) fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| Error::Storage)
}

fn protect(data: &[u8], save: bool) -> Result<Zeroizing<Vec<u8>>> {
    #[cfg(windows)]
    {
        crate::ui::profile::protect(data, save)
            .map(Zeroizing::new)
            .map_err(|_| Error::Storage)
    }
    #[cfg(unix)]
    {
        let _ = save;
        Ok(Zeroizing::new(data.to_vec()))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (data, save);
        Err(Error::Storage)
    }
}

struct Profile<T> {
    file: ProfileFile,
    original: Option<Zeroizing<Vec<u8>>>,
    data: T,
}

impl<T: Serialize + DeserializeOwned> Profile<T> {
    fn open(home: &Path, file: ProfileFile, create: impl FnOnce() -> Result<T>) -> Result<Self> {
        let original = file
            .read(home)
            .map_err(|_| Error::Storage)?
            .map(Zeroizing::new);
        let data = match &original {
            Some(data) => {
                serde_json::from_slice(&protect(data, false)?).map_err(|_| Error::Storage)?
            }
            None => create()?,
        };
        Ok(Self {
            file,
            original,
            data,
        })
    }
    fn save(&mut self, home: &Path) -> Result<()> {
        let raw = Zeroizing::new(serde_json::to_vec(&self.data).map_err(|_| Error::Storage)?);
        let bytes = protect(&raw, true)?;
        self.file
            .replace(
                home,
                self.original.as_ref().map(|b| b.as_slice()),
                Some(&bytes),
            )
            .map_err(|_| Error::Storage)?;
        self.original = Some(bytes);
        Ok(())
    }
}

pub(crate) fn invite(home: &Path, name: &str) -> Result<Zeroizing<String>> {
    issue(home, name).map(|p| p.0)
}

pub(crate) fn issue(home: &Path, name: &str) -> Result<(Zeroizing<String>, String)> {
    Registry::open(home, true)?.issue(name, now()?)
}

pub(crate) fn setup_ticket(
    home: &Path,
    name: &str,
    route: Option<za_operator::RelayRoute>,
) -> Result<(Zeroizing<String>, String, bool)> {
    let mut registry = Registry::open(home, true)?;
    let now = now()?;
    if let Ok(hub) = registry.node(name)
        && let Some(s) = hub.node_status(name)
        && s.expires.is_none()
    {
        let ticket = registry.change(name, |hub| hub.issue_repair(name, &s.binding, route, now))?;
        return Ok((ticket, s.binding, true));
    }
    let (ticket, binding) = registry.issue_via(name, now, route)?;
    Ok((ticket, binding, false))
}

pub(crate) fn setup_seen(home: &Path, name: &str, binding: &str, repair: bool) -> Option<u64> {
    if !repair {
        return installed_seen(home, name, binding);
    }
    let hub = Registry::open(home, false).ok()?.node(name).ok()?;
    hub.check_binding(name, binding).ok()?;
    hub.node_status(name)?.last_seen
}

pub(crate) fn ssh_key(
    home: &Path,
    address: SocketAddr,
    fingerprint: &str,
    confirm: bool,
) -> Result<bool> {
    Registry::open(home, true)?.ssh_key(address, fingerprint, confirm)
}

pub(crate) fn installed_seen(home: &Path, name: &str, binding: &str) -> Option<u64> {
    let hub = Registry::open(home, false)
        .and_then(|db| db.node(name))
        .ok()?;
    if !hub.installed(name, binding) {
        return None;
    }
    hub.status().pop()?.last_seen
}

pub(crate) fn revoke(home: &Path, name: &str) -> Result<()> {
    Registry::open(home, false)?.change(name, |hub| hub.revoke(name))
}

pub(crate) mod tool;

pub(crate) fn warnings(
    home: &Path,
) -> Result<std::collections::BTreeMap<String, Vec<&'static str>>> {
    if !CONTROLLER.exists(home) {
        return Ok(Default::default());
    }
    let mut hub = Registry::open(home, false)?.alerts()?;
    Ok(hub
        .take_records()
        .into_iter()
        // The persisted flag is a search index. Older builds also set it
        // for successful one-off checks, including on nodes now offline.
        .filter_map(|(name, node)| {
            let warnings = node.warnings();
            (!warnings.is_empty()).then_some((name, warnings))
        })
        .collect())
}

#[cfg(test)]
fn project_nodes(
    home: &Path,
    project: &str,
    trust: Option<&str>,
    query: &str,
    offset: usize,
) -> Result<serde_json::Value> {
    directory::page(
        home,
        project,
        trust,
        query,
        offset,
        &directory::View::default(),
    )
}

pub(crate) fn list(home: &Path) -> Result<Vec<za_operator::Status>> {
    if !CONTROLLER.exists(home) {
        return Ok(vec![]);
    }
    Registry::open(home, false)?.list()
}

/// Reuse the registration predicate. Do not expose names, tags or even the
/// number of nodes outside the current project to the model.
pub(crate) fn project_access(home: &Path, project: &str, trust: &str) -> Result<&'static str> {
    if !CONTROLLER.exists(home) {
        return Ok("no_enrolled_nodes");
    }
    let db = Registry::open(home, false)?;
    let hub = db.project(project)?;
    Ok(if !fleet::members(&hub, project, trust).is_empty() {
        "assigned"
    } else if hub.status().iter().any(|s| s.last_seen.is_some()) {
        "trust_changed"
    } else if db.has_enrolled()? {
        "not_assigned"
    } else {
        "no_enrolled_nodes"
    })
}

pub(crate) fn change(
    home: &Path,
    name: &str,
    binding: &str,
    update: impl FnOnce(&mut Controller) -> Result<()>,
) -> Result<()> {
    Registry::open(home, false)?.change(name, |hub| {
        hub.check_binding(name, binding)?;
        update(hub)
    })
}

pub(crate) fn overview(home: &Path, name: &str, binding: &str) -> Result<serde_json::Value> {
    let hub = Registry::open(home, false)?.node(name)?;
    hub.check_binding(name, binding)?;
    let state = hub.overview(name).ok_or(Error::Job)?;
    let mut body = serde_json::to_value(&state).map_err(|_| Error::Storage)?;
    body["reboot"] = serde_json::json!(state.reboot);
    body["details"] = serde_json::json!(hub.details(name));
    Ok(body)
}

// This bounds concurrent open sockets, independently of the size of the registry.
const IN_FLIGHT: usize = 128;
type Contact = (
    za_operator::Request,
    oneshot::Sender<Result<za_operator::Response>>,
);

pub(crate) struct Host {
    home: std::path::PathBuf,
    listener: za_operator::Listener,
    sender: mpsc::Sender<Contact>,
    _writer: JoinSet<()>,
}

impl Host {
    pub(crate) fn open(home: &Path) -> Result<Self> {
        let mut registry = Registry::open(home, false)?;
        let listener = registry.listener(home)?;
        let (sender, mut inbox) = mpsc::channel::<Contact>(IN_FLIGHT);
        let mut writer = JoinSet::new();
        writer.spawn(async move {
            loop {
                let mut batch = Vec::new();
                if inbox.recv_many(&mut batch, IN_FLIGHT).await == 0 {
                    break;
                }
                // The worker never holds the database lock over network I/O.
                let task = tokio::task::spawn_blocking(move || {
                    let (requests, senders): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
                    if let Ok(responses) = registry.commit_contacts(requests) {
                        for (sender, response) in senders.into_iter().zip(responses) {
                            let _ = sender.send(response);
                        }
                    }
                    registry
                });
                let Ok(db) = task.await else { break };
                registry = db;
            }
        });
        Ok(Self {
            home: home.to_owned(),
            listener,
            sender,
            _writer: writer,
        })
    }

    async fn session(self: Arc<Self>, socket: TcpStream) -> Result<()> {
        self.respond(self.listener.receive(socket).await?).await
    }

    pub(crate) async fn relay(&self, stream: tokio::io::DuplexStream) -> Result<()> {
        self.respond(self.listener.relayed(stream).await?).await
    }
    async fn respond(&self, request: za_operator::Request) -> Result<()> {
        let (reply, received) = oneshot::channel();
        self.sender
            .send((request, reply))
            .await
            .map_err(|_| Error::Storage)?;
        received
            .await
            .map_err(|_| Error::Storage)??
            .send_from(&self.home)
            .await
    }
}

pub(crate) async fn serve(home: &Path, listener: TcpListener) -> Result<()> {
    let mut sessions = JoinSet::new();
    let mut host = None;
    loop {
        tokio::select! {
            result=listener.accept(), if sessions.len()<IN_FLIGHT => {
                let (socket,_) = result.map_err(|_|Error::Offline)?;
                // The listener may start before the very first invitation.
                if host.is_none() {
                    host=Host::open(home).ok().map(Arc::new);
                }
                if let Some(server)=&host {
                    sessions.spawn(server.clone().session(socket));
                }
            }
            _=sessions.join_next(), if !sessions.is_empty()=>{}
        }
    }
}

fn read_code() -> Result<Zeroizing<String>> {
    use za_operator::install::BootIssue;
    let input = std::io::stdin();
    if input.is_terminal() {
        return Err(BootIssue::InvitationInput.into());
    }
    let mut data = Zeroizing::new(String::new());
    input
        .lock()
        .take(12291)
        .read_to_string(&mut data)
        .map_err(|_| BootIssue::InvitationInput)?;
    if data.trim().is_empty() {
        return Err(BootIssue::InvitationInput.into());
    }
    if data.len() > 12290 {
        return Err(Error::Invitation);
    }
    Ok(data)
}

fn exclusive(home: &Path) -> Result<std::fs::File> {
    // Boot enrollment takes the execution lock before saving the first profile.
    std::fs::create_dir_all(home).map_err(|_| Error::Storage)?;
    let path = home.join("operator-execution.lock");
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(Error::Storage);
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| Error::Storage)?;
    file.try_lock().map_err(|_| Error::Job)?;
    Ok(file)
}

async fn contact(
    home: &Path,
    listeners: bool,
    updates: bool,
    packages: bool,
    path: Option<&Path>,
    mode: update::Mode,
    console: Option<za_operator::ConsoleMode>,
) -> Result<(bool, bool)> {
    let _guard = exclusive(home)?;
    let mut profile: Profile<Operator> = Profile::open(home, NODE, || Err(Error::Storage))?;
    // Recovery must not depend on DNS, the controller, recipes or a fresh grant.
    if let Some((job, cmd)) = profile.data.recovery()? {
        let report = if cmd.awaits_restart() {
            maintenance::resume(&mut profile, home, job, &cmd).await?
        } else {
            maintenance::recover(&cmd, "interrupted").await
        };
        profile.data.complete(job, report)?;
        profile.save(home)?;
    }
    let recipes = recipes::Recipes::load(path)?;
    let mut inventory = recipes.inventory(listeners, updates);
    inventory.packages &= packages;
    inventory.self_update = mode != update::Mode::Off;
    inventory.update_failed = mode == update::Mode::Failed;
    inventory.console = console;
    inventory.maintenance = console == Some(za_operator::ConsoleMode::Confirm);
    let job = profile.data.check_in(now()?, inventory).await?;
    profile.save(home)?;
    if let Some(job) = job {
        let report = if now()? >= job.deadline {
            za_operator::Report::Expired
        } else {
            match job.kind {
                za_operator::Kind::Command(id) => match profile.data.take_command() {
                    Some(cmd)
                        if cmd.id() == id
                            && (console == Some(za_operator::ConsoleMode::Confirm)
                                || (console == Some(za_operator::ConsoleMode::Read)
                                    && cmd.observation().is_some())) =>
                    {
                        if let Some(za_operator::Transfer::Download { source }) = cmd.stage {
                            let root = home.to_owned();
                            if let Some(file) = tokio::task::spawn_blocking(move || {
                                workspace::read_download(&root, &source)
                            })
                            .await
                            .ok()
                            .flatten()
                            {
                                profile.data.send_download(job, &file).await?;
                                profile.save(home)?;
                                return Ok((false, true));
                            }
                            za_operator::Report::Command(za_operator::ConsoleResult {
                                code:1, stdout:String::new(), truncated:false,
                                stderr:"Download failed. Check source is a readable, stable, regular local file, not a link or private Operator path, up to 8 MiB.".into(),
                            })
                        } else if cmd.maintenance.is_some() {
                            maintenance::run(&mut profile, home, job, cmd).await?
                        } else {
                            console::execute(cmd).await
                        }
                    }
                    _ => za_operator::Report::Denied,
                },
                za_operator::Kind::PackageUpdates | za_operator::Kind::PackageCheck
                    if !packages =>
                {
                    za_operator::Report::Denied
                }
                za_operator::Kind::Recipe(id) => recipes::Recipes::load(path)?.execute(id).await,
                kind => operations::execute(kind, listeners, updates).await,
            }
        };
        profile.data.complete(job, report)?;
        profile.save(home)?;
        profile.data.deliver().await?;
        profile.save(home)?;
    }
    Ok((
        job.is_none() && profile.data.update_available(),
        job.is_some(),
    ))
}

pub async fn command(home: &Path, action: Command) -> Result<()> {
    match action {
        Command::Invite { name } => {
            let code = invite(home, &name)?;
            writeln!(std::io::stdout().lock(), "{}", code.as_str()).map_err(|_| Error::Storage)?;
        }
        Command::List => {
            let t = now()?;
            for node in list(home)? {
                let state = match (node.expires, node.last_seen) {
                    (Some(until), _) if until <= t => "приглашение истекло".into(),
                    (Some(_), _) => "ожидает подключения".into(),
                    (None, Some(at)) => format!("последний ответ {} с назад", t.saturating_sub(at)),
                    _ => "ожидает первого ответа".into(),
                };
                println!("{}  {state}", node.name);
            }
        }
        Command::Revoke { name } => revoke(home, &name)?,
        Command::Serve { listen } => {
            let listener = TcpListener::bind(listen)
                .await
                .map_err(|_| Error::Offline)?;
            println!(
                "Оператор слушает порт {}",
                listener.local_addr().map_err(|_| Error::Offline)?.port()
            );
            tokio::select! {
                result=serve(home,listener)=>result?,
                _=tokio::signal::ctrl_c()=>()
            }
        }
        Command::Stop => runner::stop(home).await?,
        Command::Join {
            agent,
            start,
            autostart,
            replace,
        } => {
            if replace {
                autostart::replace(home, agent).await?
            } else {
                autostart::join(home, agent, start, autostart).await?
            }
        }
        Command::Autostart { action } => autostart::manage(home, action).await?,
        Command::Updates { action } => update::manage(home, action)?,
        Command::CheckRecipes { path } => {
            let recipes = recipes::Recipes::load(Some(&path))?;
            recipes.check().await?;
            for name in recipes.inventory(false, false).recipes.keys() {
                println!("{name}  OK");
            }
        }
        Command::Run {
            #[cfg(windows)]
            background,
            once,
            read_only,
            allow_listeners,
            allow_security_updates,
            recipes,
        } => {
            #[cfg(windows)]
            if background {
                if !NODE.exists(home) {
                    return Err(Error::Storage);
                }
                let pid = za_jail::DirectRunner::operator_without_handles()
                    .map_err(|_| Error::Storage)?;
                println!("{pid}");
                return Ok(());
            }
            // Legacy explicit flags keep their narrow meaning. Plain startup
            // advertises supported actions with this account's actual rights.
            let automatic = !allow_listeners && !allow_security_updates;
            let console =
                (automatic && recipes.is_none() && cfg!(any(windows, target_os = "linux")))
                    .then_some(if read_only {
                        za_operator::ConsoleMode::Read
                    } else {
                        za_operator::ConsoleMode::Confirm
                    });
            let allow_listeners = automatic || allow_listeners;
            let allow_security_updates = !read_only
                && (automatic || allow_security_updates)
                && operations::administrator().await;
            if once {
                return contact(
                    home,
                    allow_listeners,
                    allow_security_updates,
                    automatic,
                    recipes.as_deref(),
                    update::Mode::Off,
                    console,
                )
                .await
                .map(|_| ());
            }
            runner::run(
                home,
                allow_listeners,
                allow_security_updates,
                automatic,
                recipes.as_deref(),
                automatic && !read_only && recipes.is_none(),
                console,
            )
            .await?;
        }
        Command::Forget { name } => {
            let _guard = exclusive(home)?;
            let profile: Profile<Operator> = Profile::open(home, NODE, || Err(Error::Storage))?;
            if profile.data.recovery()?.is_some() {
                return Err(Error::Busy);
            }
            if profile.data.name() != name {
                return Err(Error::Name);
            }
            autostart::disable(home).await?;
            NODE.replace(home, profile.original.as_ref().map(|b| b.as_slice()), None)
                .map_err(|_| Error::Storage)?;
        }
    }
    Ok(())
}
