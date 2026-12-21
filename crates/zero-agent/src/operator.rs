//! Trusted operator management. No credentials in CLI arguments, project
//! journals, model requests or the agent's interactive output.
mod operations;
use crate::ui::profile::{CONTROLLER, NODE, ProfileFile};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{IsTerminal, Read, Write},
    net::SocketAddr,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};
use za_operator::{Controller, Error, Operator};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Error>;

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
    },
    /// Подключиться с сохранённым на узле ключом.
    Run {
        #[arg(long)]
        once: bool,
        /// Разрешить отчёт о слушающих TCP-портах этой машины.
        #[arg(long)]
        allow_listeners: bool,
        /// Разрешить установку обновлений безопасности Windows с уже принятой лицензией.
        #[arg(long)]
        allow_security_updates: bool,
    },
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

fn controller(home: &Path) -> Result<Profile<Controller>> {
    Profile::open(home, CONTROLLER, || Err(Error::Storage))
}

pub(crate) fn invite(home: &Path, name: &str) -> Result<Zeroizing<String>> {
    issue(home, name).map(|p| p.0)
}

pub(crate) fn issue(home: &Path, name: &str) -> Result<(Zeroizing<String>, String)> {
    let mut profile = Profile::open(home, CONTROLLER, Controller::new)?;
    let ticket = profile.data.invite(name, now()?)?;
    let binding = profile
        .data
        .status()
        .into_iter()
        .find(|r| r.name == name)
        .ok_or(Error::Invitation)?
        .binding;
    profile.save(home)?;
    Ok((ticket, binding))
}

pub(crate) fn installed(home: &Path, name: &str, binding: &str) -> bool {
    controller(home).is_ok_and(|p| p.data.installed(name, binding))
}

pub(crate) fn revoke(home: &Path, name: &str) -> Result<()> {
    let mut profile = controller(home)?;
    profile.data.revoke(name)?;
    profile.save(home)
}

pub(crate) mod tool;

pub(crate) fn warnings(
    home: &Path,
) -> Result<std::collections::BTreeMap<String, Vec<&'static str>>> {
    let mut alerts = std::collections::BTreeMap::new();
    if CONTROLLER.exists(home) {
        let profile = controller(home)?;
        for node in profile.data.status() {
            if node.last_seen.is_some()
                && let Some(state) = profile.data.overview(&node.name)
            {
                let warnings = state.warnings();
                if !warnings.is_empty() {
                    alerts.insert(node.name, warnings);
                }
            }
        }
    }
    Ok(alerts)
}

pub(crate) fn project_nodes(
    home: &Path,
    project: &str,
    trust: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    if CONTROLLER.read(home).map_err(|_| Error::Storage)?.is_none() {
        return Ok(vec![]);
    }
    let profile = controller(home)?;
    profile
        .data
        .status()
        .into_iter()
        .map(|node| {
            let mut v = serde_json::to_value(&node).map_err(|_| Error::Storage)?;
            v["assigned"] = profile.data.assigned(&node.name, project).into();
            v["trusted"] = trust.is_some().into();
            v["enabled"] = trust
                .and_then(|t| profile.data.authorization(&node.name, project, t))
                .is_some()
                .into();
            Ok(v)
        })
        .collect()
}

pub(crate) fn list(home: &Path) -> Result<Vec<za_operator::Status>> {
    if CONTROLLER.read(home).map_err(|_| Error::Storage)?.is_none() {
        return Ok(vec![]);
    }
    Ok(controller(home)?.data.status())
}

pub(crate) fn change(
    home: &Path,
    name: &str,
    binding: &str,
    update: impl FnOnce(&mut Controller) -> Result<()>,
) -> Result<()> {
    let mut profile = controller(home)?;
    profile.data.check_binding(name, binding)?;
    update(&mut profile.data)?;
    profile.save(home)
}

pub(crate) fn overview(home: &Path, name: &str, binding: &str) -> Result<serde_json::Value> {
    let profile = controller(home)?;
    profile.data.check_binding(name, binding)?;
    let state = profile.data.overview(name).ok_or(Error::Job)?;
    serde_json::to_value(state).map_err(|_| Error::Storage)
}

async fn session(home: &Path, socket: TcpStream) -> Result<()> {
    // No locks across network I/O. Re-read inside the commit path so an
    // invitation revoked during TLS cannot register a new node.
    let request = controller(home)?.data.receive(socket, now()?).await?;
    let mut profile = controller(home)?;
    let reply = profile.data.authorize(request, now()?)?;
    profile.save(home)?;
    reply.send().await
}

pub(crate) async fn serve(home: &Path, listener: TcpListener) -> Result<()> {
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            result=listener.accept(), if sessions.len()<16 => {
                let (socket,_) = result.map_err(|_|Error::Offline)?;
                let dir=home.to_owned();
                sessions.spawn(async move {session(&dir,socket).await});
            }
            _=sessions.join_next(), if !sessions.is_empty()=>{}
        }
    }
}

fn read_code() -> Result<Zeroizing<String>> {
    let input = std::io::stdin();
    if input.is_terminal() {
        return Err(Error::Invitation);
    }
    let mut data = Zeroizing::new(String::new());
    input
        .lock()
        .take(12291)
        .read_to_string(&mut data)
        .map_err(|_| Error::Invitation)?;
    if data.len() > 12290 {
        return Err(Error::Invitation);
    }
    Ok(data)
}

fn exclusive(home: &Path) -> Result<std::fs::File> {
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

async fn contact(home: &Path, listeners: bool, updates: bool) -> Result<()> {
    let _guard = exclusive(home)?;
    let mut profile: Profile<Operator> = Profile::open(home, NODE, || Err(Error::Storage))?;
    let job = profile.data.contact(now()?).await?;
    profile.save(home)?;
    if let Some(job) = job {
        let report = if now()? >= job.deadline {
            za_operator::Report::Expired
        } else {
            operations::execute(job.kind, listeners, updates).await
        };
        profile.data.complete(job, report)?;
        profile.save(home)?;
        profile.data.deliver().await?;
        profile.save(home)?;
    }
    Ok(())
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
        Command::Join { agent } => {
            let code = read_code()?;
            let mut profile = Profile::open(home, NODE, || {
                Operator::from_invite(agent, code.trim_end(), now()?)
            })?;
            if profile.original.is_some() {
                return Err(Error::Name);
            }
            drop(code);
            profile.save(home)?;
            contact(home, false, false).await?;
            println!("Узел {} подключён", profile.data.name());
        }
        Command::Run {
            once,
            allow_listeners,
            allow_security_updates,
        } => {
            if once {
                return contact(home, allow_listeners, allow_security_updates).await;
            }
            let mut retry = 5;
            loop {
                tokio::select! {
                    result=contact(home,allow_listeners,allow_security_updates)=>match result {
                        Ok(())=>retry=15,
                        Err(Error::Offline | Error::Timeout)=>retry=(retry*2).min(120),
                        Err(other)=>return Err(other),
                    },
                    _=tokio::signal::ctrl_c()=>break,
                }
                tokio::select! {
                    _=tokio::time::sleep(Duration::from_secs(retry))=>(),
                    _=tokio::signal::ctrl_c()=>break,
                }
            }
        }
        Command::Forget { name } => {
            let _guard = exclusive(home)?;
            let profile: Profile<Operator> = Profile::open(home, NODE, || Err(Error::Storage))?;
            if profile.data.name() != name {
                return Err(Error::Name);
            }
            NODE.replace(home, profile.original.as_ref().map(|b| b.as_slice()), None)
                .map_err(|_| Error::Storage)?;
        }
    }
    Ok(())
}
