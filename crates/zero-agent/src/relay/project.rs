//! Удалённая сторона передаёт только псевдоним. Все пути, доверие и права проверяет цель.
use super::{Command, Duration, Endpoint, Failure, Path, Peer, Settings, delay_ms};
use crate::{run, trust};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::PathBuf;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use uuid::Uuid;
use za_peer::{Channel, Incoming, PeerTransport, Stream, Tunnel, valid_name};
use za_protocol::{RunId, Seq, audit_action};
use za_store::{AuditNew, ProjectStore, StopAction, StopRequest};
pub(crate) mod browser;
mod inbox;
mod resources;
pub(crate) mod task;
mod terminal;
mod transfer;
mod upload;
pub(crate) use inbox::observe_stop;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Verb {
    View,
    Chat,
    #[serde(rename = "files.read")]
    Read,
    #[serde(rename = "files.write")]
    Write,
    Run,
    Terminal,
    Control,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Share {
    pub path: PathBuf,
    #[serde(default)]
    hidden: bool,
    verbs: Option<Vec<Verb>>,
    worker_model: Option<String>,
    resource_label: Option<String>,
}
impl Share {
    fn allows(&self, verb: Verb) -> bool {
        !self.hidden
            && self
                .verbs
                .as_ref()
                .is_none_or(|verbs| verbs.contains(&verb))
    }
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Pause,
    Cancel,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Resources {
        project: String,
        mode: task::TaskMode,
    },
    Projects,
    Terminal {
        project: String,
        cwd: String,
        line: String,
    },
    Task {
        project: String,
        job: task::Job,
        tainted: bool,
    },
    TaskStatus {
        project: String,
        command_id: Uuid,
        mode: task::TaskMode,
        beat: u64,
    },
    Push {
        project: String,
        offer: Box<upload::Offer>,
    },
    Fetch {
        project: String,
        file: String,
        offset: u64,
    },
    Guard {
        project: String,
        run: RunId,
        generation: u64,
        lease: Uuid,
        beat: u64,
    },
    Visible {
        project: String,
    },
    Events {
        project: String,
        after: u64,
    },
    Control {
        project: String,
        run: RunId,
        generation: u64,
        action: Action,
        command_id: Uuid,
    },
}
impl Request {
    // Retry reads only when the journal owner went away
    // before replying. An explicit Denied from the owner is always final.
    fn retry_on_handoff(&self) -> bool {
        matches!(
            self,
            Self::TaskStatus { .. } | Self::Fetch { .. } | Self::Resources { .. }
        )
    }

    fn channel(&self) -> Channel {
        match self {
            Self::Projects | Self::Visible { .. } => Channel::Rpc,
            Self::Resources { .. } => Channel::Resources,
            Self::Task { .. } | Self::TaskStatus { .. } => Channel::Tasks,
            Self::Events { .. } => Channel::Events,
            Self::Fetch { .. } | Self::Push { .. } => Channel::Files,
            Self::Terminal { .. } => Channel::Terminal,
            Self::Control { .. } | Self::Guard { .. } => Channel::Control,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    seq: u64,
    run: RunId,
    kind: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Resources {
        offer: resources::Offer,
    },
    Upload {
        binding: String,
        received: u64,
        complete: bool,
    },
    Terminal {
        cwd: String,
        text: String,
    },
    Task {
        receipt: task::Receipt,
    },
    FileAccess {
        binding: String,
    },
    Chunk {
        offset: u64,
        total: u64,
        size: u32,
        digest: String,
        whole: Option<String>,
    },
    Guarded {
        lease: Uuid,
        beat: u64,
    },
    Projects {
        names: Vec<String>,
    },
    Events {
        headers: Vec<Header>,
    },
    Accepted {
        command_id: Uuid,
        request: StopRequest,
    },
    Denied,
}

const PAGE: usize = 64;
const FRAME: usize = 32768;
const DEADLINE: Duration = Duration::from_secs(12);

async fn read<T: DeserializeOwned>(stream: &mut Stream) -> Result<T, Failure> {
    let n = stream.read_u32().await.map_err(|_| Failure::Connection)? as usize;
    if !(1..=FRAME).contains(&n) {
        return Err(Failure::Protocol);
    }
    let mut bytes = vec![0; n];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(|_| Failure::Connection)?;
    serde_json::from_slice(&bytes).map_err(|_| Failure::Protocol)
}

async fn write<T: Serialize>(stream: &mut Stream, body: &T) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(body).map_err(|_| Failure::Protocol)?;
    if bytes.len() > FRAME {
        return Err(Failure::Protocol);
    }
    stream
        .write_u32(bytes.len() as u32)
        .await
        .map_err(|_| Failure::Connection)?;
    stream
        .write_all(&bytes)
        .await
        .map_err(|_| Failure::Connection)?;
    stream.flush().await.map_err(|_| Failure::Connection)
}

fn settings(home: &Path) -> Result<Settings, Failure> {
    Settings::parse(
        &std::fs::read_to_string(home.join("relay.toml")).map_err(|_| Failure::Refused)?,
    )
}

async fn local(home: &Path, source: &str, request: Request) -> Result<Reply, Failure> {
    if matches!(request, Request::Projects) {
        let cfg = settings(home)?;
        let mut names = Vec::new();
        for (name, share) in &cfg.projects {
            if share.allows(Verb::View)
                && matches!(
                    dispatch(
                        home,
                        source,
                        Request::Visible {
                            project: name.clone()
                        },
                        None
                    )
                    .await,
                    Ok(Reply::Projects { .. })
                )
            {
                names.push(name.clone());
            }
        }
        return Ok(Reply::Projects { names });
    }
    // At startup and shutdown journal.lock can outlive the owner's mailbox.
    if request.retry_on_handoff() {
        for _ in 0..10 {
            match dispatch(home, source, request.clone(), None).await {
                Err(Failure::Busy) => tokio::time::sleep(Duration::from_millis(100)).await,
                result => return result,
            }
        }
    }
    dispatch(home, source, request, None).await
}

async fn dispatch(
    home: &Path,
    source: &str,
    request: Request,
    owner: Option<&ProjectStore>,
) -> Result<Reply, Failure> {
    let cfg = settings(home)?;
    let (project, verb, operation) = match &request {
        Request::Projects => return Err(Failure::Refused),
        Request::Visible { project } => (project, Verb::View, "list"),
        Request::Resources { project, mode } => (project, mode.verb(), "resources"),
        Request::Events { project, .. } => (project, Verb::View, "events"),
        Request::Control { project, .. } => (project, Verb::Control, "control"),
        Request::Guard { project, .. } => (project, Verb::Control, "guard"),
        Request::Fetch { project, .. } => (project, Verb::Read, "files.read"),
        Request::Push { project, .. } => (project, Verb::Write, "files.write"),
        Request::Terminal { project, .. } => (project, Verb::Terminal, "terminal"),
        Request::Task { project, job, .. } => (project, job.mode.verb(), "task"),
        Request::TaskStatus { project, mode, .. } => (project, mode.verb(), "task.status"),
    };
    let share = cfg
        .projects
        .get(project)
        .filter(|s| !s.hidden)
        .ok_or(Failure::Refused)?;
    let path = run::canonical_project(&share.path).map_err(|_| Failure::Refused)?;
    let dir = run::existing_journal(home, &path).map_err(|_| Failure::Refused)?;
    let store = match owner {
        Some(owner) if owner.journal_directory() == dir => owner.clone(),
        Some(_) => return Err(Failure::Refused),
        None => {
            let folder = dir.clone();
            match tokio::task::spawn_blocking(move || ProjectStore::open(&folder))
                .await
                .map_err(|_| Failure::Refused)?
            {
                Ok(store) => store,
                Err(za_store::StoreError::Locked) => {
                    if matches!(request, Request::Push { .. }) {
                        return Err(Failure::Refused);
                    }
                    let polling = request.retry_on_handoff();
                    return inbox::forward(&dir, source, request).await.map_err(|e| {
                        if polling && e == Failure::Refused {
                            Failure::Busy
                        } else {
                            e
                        }
                    });
                }
                Err(_) => return Err(Failure::Refused),
            }
        }
    };
    let check = trust::trust_check(&store, &path)
        .await
        .map_err(|_| Failure::Refused)?;
    if !check.trusted {
        return Err(Failure::Refused);
    }
    let allowed = share.allows(verb)
        && match &request {
            Request::Push { .. } => owner.is_none(),
            Request::Terminal { line, .. } => terminal::permitted(share, line),
            Request::Resources { mode, .. } => resources::permitted(share, *mode),
            Request::Task { .. } | Request::TaskStatus { .. } => {
                share.worker_model.is_some() && (verb != Verb::Run || share.allows(Verb::Read))
            }
            _ => true,
        };
    store
        .append_audit(AuditNew {
            action: audit_action::PEER_ACCESS.into(),
            target: project.clone(),
            actor: "peer".into(),
            payload: serde_json::json!({"peer":source,"operation":operation,"allowed":allowed}),
        })
        .await
        .map_err(|_| Failure::Refused)?;
    if !allowed {
        return Err(Failure::Refused);
    }
    match request {
        Request::Resources { .. } => resources::inspect(home, share, owner.is_some()).await,
        Request::Terminal { cwd, line, .. } => {
            terminal::execute(home, &path, &store, cwd, line).await
        }
        Request::Task {
            job,
            project,
            tainted,
        } => {
            if !tainted {
                return Err(Failure::Refused);
            }
            let target = task::Target {
                home,
                source,
                project: &project,
                share,
                path: &path,
                store: &store,
                trust: check.set.hash(),
            };
            target.submit(job, owner.is_some()).await
        }
        Request::TaskStatus {
            command_id,
            mode,
            project,
            ..
        } => task::progress(&store, source, &project, command_id, mode).await,
        Request::Visible { .. } => Ok(Reply::Projects { names: vec![] }),
        Request::Push { project, offer } => {
            upload::receive(home, &path, &store, source, &project, *offer).await
        }
        Request::Fetch { .. } => Ok(Reply::FileAccess {
            binding: transfer::binding(&path),
        }),
        Request::Guard {
            run,
            generation,
            lease,
            beat,
            ..
        } => {
            if owner.is_none()
                || lease.get_version_num() != 7
                || !store
                    .get_run(run)
                    .await
                    .map_err(|_| Failure::Refused)?
                    .is_some_and(|r| {
                        r.generation == generation && r.status == za_protocol::RunStatus::Running
                    })
            {
                return Err(Failure::Refused);
            }
            Ok(Reply::Guarded { lease, beat })
        }
        Request::Events { after, .. } if after <= i64::MAX as u64 => {
            let events = store
                .read_after(Seq(after), PAGE)
                .await
                .map_err(|_| Failure::Refused)?;
            let headers = events
                .into_iter()
                .map(|event| Header {
                    seq: event.seq.0,
                    run: event.run_id,
                    kind: event.kind.as_str().to_string(),
                })
                .collect();
            Ok(Reply::Events { headers })
        }
        Request::Control {
            run,
            generation,
            action,
            command_id,
            ..
        } => {
            let action = match action {
                Action::Pause => StopAction::Pause,
                Action::Cancel => StopAction::Cancel,
            };
            let request = store
                .request_peer_stop(source, command_id, run, generation, action)
                .await
                .map_err(|_| Failure::Refused)?;
            Ok(Reply::Accepted {
                command_id,
                request,
            })
        }
        _ => Err(Failure::Refused),
    }
}

async fn answer(home: &Path, mut input: Incoming) -> Result<(), Failure> {
    let mut request: Request = read(&mut input.stream).await?;
    if let Request::Push { offer, .. } = &mut request
        && input.channel == Channel::Files
    {
        offer.read_body(&mut input.stream).await?;
    }
    if let Request::Fetch {
        project,
        file,
        offset,
    } = &request
        && input.channel == Channel::Files
    {
        let query = Request::Fetch {
            project: project.clone(),
            file: file.clone(),
            offset: *offset,
        };
        if let Ok(Reply::FileAccess { binding }) = local(home, &input.peer, query).await
            && let Ok((header, bytes)) =
                transfer::load(home, project, file, *offset, &binding).await
        {
            write(&mut input.stream, &header).await?;
            input
                .stream
                .write_all(&bytes)
                .await
                .map_err(|_| Failure::Connection)?;
            return input
                .stream
                .shutdown()
                .await
                .map_err(|_| Failure::Connection);
        }
        write(&mut input.stream, &Reply::Denied).await?;
        return input
            .stream
            .shutdown()
            .await
            .map_err(|_| Failure::Connection);
    }
    let reply = if input.channel != request.channel() {
        Reply::Denied
    } else {
        local(home, &input.peer, request)
            .await
            .unwrap_or(Reply::Denied)
    };
    write(&mut input.stream, &reply).await?;
    input
        .stream
        .shutdown()
        .await
        .map_err(|_| Failure::Connection)
}

pub(super) async fn serve(peer: Peer, home: &Path) -> Result<(), Failure> {
    let mut tunnel = peer.multiplex().await?;
    let mut active = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _=active.join_next(),if !active.is_empty()=>{}
            incoming=tunnel.accept()=>{
                let item=incoming?;
                if active.len()>=24 && item.channel!=Channel::Control {continue;}
                let home=home.to_owned();
                active.spawn(async move{let _=timeout(DEADLINE,answer(&home,item)).await;});
            }
        }
    }
}

async fn ask(tunnel: &Tunnel, target: &str, request: Request) -> Result<Reply, Failure> {
    timeout(DEADLINE, async {
        let mut stream = tunnel.sender().open(target, request.channel()).await?;
        write(&mut stream, &request).await?;
        match read(&mut stream).await? {
            Reply::Denied => Err(Failure::Refused),
            reply => Ok(reply),
        }
    })
    .await
    .map_err(|_| Failure::Connection)?
}

async fn query(
    cmd: &Command,
    home: &Path,
    cfg: &Settings,
    endpoint: &Endpoint,
    cursor: &mut u64,
) -> Result<(), Failure> {
    let tunnel = cfg
        .open(home, endpoint, &cfg.name)
        .await?
        .multiplex()
        .await?;
    match cmd {
        Command::Resources {
            peer,
            project,
            chat,
        } => {
            let mode = if *chat {
                task::TaskMode::Chat
            } else {
                task::TaskMode::Read
            };
            let info = resources::query(&tunnel, peer, project, mode).await?;
            println!(
                "{}",
                serde_json::to_string(&info).map_err(|_| Failure::Protocol)?
            );
        }
        Command::Task {
            peer,
            project,
            goal,
            done_when,
            budget,
            command_id,
        } => {
            let job = task::Job {
                command_id: command_id.unwrap_or_else(Uuid::now_v7),
                mode: task::TaskMode::Read,
                goal: goal.clone(),
                done_when: done_when.clone(),
                budget: *budget,
            };
            task::client(&tunnel, peer, project, job).await?;
        }
        Command::Fetch {
            peer,
            project,
            file,
            output,
        } => transfer::fetch(&tunnel, home, peer, project, file, output).await?,
        Command::Push {
            peer,
            project,
            file,
            output,
            command_id,
        } => {
            upload::push(
                &tunnel,
                home,
                peer,
                project,
                file,
                output,
                command_id.unwrap_or_else(Uuid::now_v7),
            )
            .await?;
        }
        Command::Projects { peer } => {
            let Reply::Projects { names } = ask(&tunnel, peer, Request::Projects).await? else {
                return Err(Failure::Protocol);
            };
            if names.len() > 64 || !names.iter().all(|n| valid_name(n)) {
                return Err(Failure::Protocol);
            }
            for name in names {
                println!("{name}");
            }
        }
        Command::Guard {
            peer,
            project,
            run,
            generation,
        } => {
            let lease = Uuid::now_v7();
            for beat in 0u64.. {
                let query = Request::Guard {
                    project: project.clone(),
                    run: RunId(*run),
                    generation: *generation,
                    lease,
                    beat,
                };
                if !matches!(ask(&tunnel,peer,query).await?,Reply::Guarded{lease:id,beat:n} if id==lease && n==beat)
                {
                    return Err(Failure::Protocol);
                }
                if beat == 0 {
                    println!("guard {run}");
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
        Command::Control {
            peer,
            project,
            run,
            generation,
            action,
            command_id,
        } => {
            let id = command_id.unwrap_or_else(Uuid::now_v7);
            eprintln!("command_id={id}");
            let request = Request::Control {
                project: project.clone(),
                run: RunId(*run),
                generation: *generation,
                action: *action,
                command_id: id,
            };
            let response = ask(&tunnel, peer, request).await?;
            if !matches!(&response,Reply::Accepted{command_id,..} if *command_id==id) {
                return Err(Failure::Protocol);
            }
            println!(
                "{}",
                serde_json::to_string(&response).map_err(|_| Failure::Protocol)?
            );
        }
        Command::Events {
            peer,
            project,
            follow,
            ..
        } => loop {
            let request = Request::Events {
                project: project.clone(),
                after: *cursor,
            };
            let Reply::Events { headers } = ask(&tunnel, peer, request).await? else {
                return Err(Failure::Protocol);
            };
            if headers.len() > PAGE {
                return Err(Failure::Protocol);
            }
            let full = headers.len() == PAGE;
            for h in headers {
                if h.seq <= *cursor || h.seq > i64::MAX as u64 {
                    return Err(Failure::Protocol);
                }
                println!(
                    "{}",
                    serde_json::to_string(&h).map_err(|_| Failure::Protocol)?
                );
                *cursor = h.seq;
            }
            if !full {
                if !follow {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        },
        _ => return Err(Failure::Protocol),
    }
    Ok(())
}

pub(super) async fn client(
    cmd: &Command,
    home: &Path,
    cfg: &Settings,
    endpoint: &Endpoint,
) -> Result<(), Failure> {
    let mut cursor = match cmd {
        Command::Events { after, .. } => *after,
        _ => 0,
    };
    let mut attempt = 0u32;
    loop {
        let start = std::time::Instant::now();
        match query(cmd, home, cfg, endpoint, &mut cursor).await {
            Err(Failure::Connection | Failure::Offline | Failure::Busy | Failure::Duplicate)
                if matches!(cmd, Command::Events { follow: true, .. }) =>
            {
                if start.elapsed() > Duration::from_secs(30) {
                    attempt = 0;
                }
                let delay = delay_ms(attempt, getrandom::u32().map_err(|_| Failure::Connection)?);
                eprintln!("bfg relay: связь прервана, повтор с seq={cursor} через {delay} мс");
                tokio::time::sleep(Duration::from_millis(delay)).await;
                attempt = attempt.saturating_add(1);
            }
            result => return result,
        }
    }
}
