//! Explicit owner action. Private session handoff uses only the child's stdin.
//! No invitation, cookie, message or credential in argv, the environment or an update file.
use super::settings::response as json;
use super::{
    Auth, Code, Credential, HeaderMap, Response, Shared, State, devices, dialog,
    distribution as dist, terminal,
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    sync::{OwnedRwLockWriteGuard, RwLock, mpsc},
};
use za_operator::release::Version;

#[derive(Default)]
struct Offer {
    cached: Option<Instant>,
    available: Option<Version>,
    ready: Option<dist::Candidate>,
}
pub(super) struct Updates {
    offer: tokio::sync::Mutex<Offer>,
    install: Option<dist::Install>,
    pub gate: Arc<RwLock<()>>,
    next: mpsc::Sender<Launch>,
    pub cycle: String,
    draft: Mutex<Option<String>>,
    pub started: std::sync::atomic::AtomicBool,
}
impl Updates {
    pub fn new(next: mpsc::Sender<Launch>, cycle: String, draft: Option<String>) -> Self {
        Self {
            offer: Default::default(),
            gate: Default::default(),
            next,
            cycle,
            draft: Mutex::new(draft),
            started: Default::default(),
            install: if std::env::var_os("ZA_NO_UPDATE_CHECK").is_none() {
                dist::Install::current().ok()
            } else {
                None
            },
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    Check,
    Prepare {
        version: String,
    },
    Restart {
        version: String,
        id: u64,
        draft: String,
    },
    Restore,
}
fn response(offer: &Offer, error: Option<&str>) -> Response {
    json(
        serde_json::json!({"version":offer.available.map(dist::label),"ready":offer.ready.is_some(),"error":error}),
    )
}
pub(super) async fn handle(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    app.auth
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .owner
        .authenticate(&headers, Credential::Tab)?;
    let op: Action = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let updates = &app.updates;
    if matches!(op, Action::Restore) {
        return Ok(json(serde_json::json!(
            updates
                .draft
                .lock()
                .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                .take()
        )));
    }
    let Some(install) = &updates.install else {
        return Ok(json(serde_json::json!({})));
    };
    let mut offer = updates.offer.try_lock().map_err(|_| Code::CONFLICT)?;
    if matches!(op, Action::Check) {
        if offer.ready.is_none()
            && offer
                .cached
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3600))
        {
            match dist::check().await {
                Ok(v) => {
                    offer.available = v;
                    offer.cached = Some(Instant::now());
                }
                Err(e) => return Ok(response(&offer, Some(e))),
            }
        }
        return Ok(response(&offer, None));
    }
    let v = offer.available.ok_or(Code::CONFLICT)?;
    let label = dist::label(v);
    match op {
        Action::Prepare { version } if version == label => {
            if offer.ready.is_none() {
                match install.prepare(v).await {
                    Ok(candidate) => offer.ready = Some(candidate),
                    Err(e) => return Ok(response(&offer, Some(e))),
                }
            }
            Ok(response(&offer, None))
        }
        Action::Restart { version, id, draft } if version == label => {
            let gate = updates
                .gate
                .clone()
                .try_write_owned()
                .map_err(|_| Code::CONFLICT)?;
            // Take the same barrier as scheduler ticks and HTTP mutations.
            // No cancellation, synthetic answers, or automatic task retries.
            let _schedule = match &app.session.scheduler {
                Some(s) => Some(s.reserve_idle().ok_or(Code::CONFLICT)?),
                None => None,
            };
            if !terminal::idle() {
                return Ok(response(&offer, Some("terminal")));
            }
            let Some(restart) = app.session.restart(id) else {
                return Err(Code::CONFLICT);
            };
            let port = app
                .host
                .parse::<std::net::SocketAddr>()
                .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                .port();
            let saved = {
                let mut auth = app.auth.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
                auth.owner.authenticate(&headers, Credential::Tab)?;
                Snapshot {
                    port,
                    owner: Ticket::copy(&auth.owner),
                    phone: auth
                        .phone
                        .as_ref()
                        .filter(|a| a.launch.is_none())
                        .map(Ticket::copy),
                    restart,
                    draft,
                    cycle: super::token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
                    listening: app.operators.listening(),
                }
            };
            let permit = updates.next.try_reserve().map_err(|_| Code::CONFLICT)?;
            let candidate = offer.ready.take().ok_or(Code::CONFLICT)?;
            // Once activation starts there are no await points. A tab closing
            // cannot strand an installed executable without the restart signal.
            match candidate.activate() {
                Err(e) => Ok(response(&offer, Some(e))),
                Ok(switch) => {
                    if let Some(s) = &app.session.scheduler {
                        s.stop()
                    }
                    let cycle = saved.cycle.clone();
                    permit.send(Launch {
                        switch,
                        saved,
                        _gate: gate,
                    });
                    Ok(json(serde_json::json!({"cycle":cycle})))
                }
            }
        }
        _ => Err(Code::CONFLICT),
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Ticket {
    cookie: String,
    proof: String,
    instance: String,
    reopen: String,
}
impl Ticket {
    fn copy(a: &Auth) -> Self {
        Self {
            cookie: a.cookie.clone(),
            proof: a.proof.clone(),
            instance: a.instance.clone(),
            reopen: a.reopen.clone(),
        }
    }
    fn restore(self, port: u16) -> io::Result<Auth> {
        let mut a = Auth::new(port)?;
        a.launch = None;
        a.cookie = self.cookie;
        a.proof = self.proof;
        a.instance = self.instance;
        a.reopen = self.reopen;
        Ok(a)
    }
}
#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub port: u16,
    owner: Ticket,
    phone: Option<Ticket>,
    pub restart: dialog::Restart,
    pub cycle: String,
    pub draft: String,
    pub listening: bool,
}
impl Snapshot {
    pub fn read() -> io::Result<Self> {
        serde_json::from_reader(io::stdin().lock()).map_err(io::Error::other)
    }
    pub fn devices(&self) -> io::Result<devices::Devices> {
        Ok(devices::Devices {
            owner: self.owner.clone().restore(self.port)?,
            phone: self
                .phone
                .clone()
                .map(|t| t.restore(self.port))
                .transpose()?,
        })
    }
}
pub(super) struct Launch {
    switch: dist::Switch,
    saved: Snapshot,
    _gate: OwnedRwLockWriteGuard<()>,
}
impl Launch {
    async fn start(&self, original: bool) -> io::Result<()> {
        let mut cmd = tokio::process::Command::new(&self.switch.exe);
        cmd.args(std::env::args_os().skip(1).filter(|a| a != "--ui-handoff"))
            .arg("--ui-handoff")
            .stdin(Stdio::piped());
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(io::Error::other)?;
        let bytes = serde_json::to_vec(&self.saved).map_err(io::Error::other)?;
        self.switch.check(original)?;
        let mut child = cmd.spawn()?;
        let url = format!("http://127.0.0.1:{}/", self.saved.port);
        let result = tokio::time::timeout(Duration::from_secs(60), async {
            let mut pipe = child
                .stdin
                .take()
                .ok_or(io::Error::other("missing restart pipe"))?;
            pipe.write_all(&bytes).await?;
            drop(pipe);
            loop {
                if child.try_wait()?.is_some() {
                    return Err(io::Error::other("updated bfg exited"));
                }
                if let Ok(r) = client.get(&url).send().await
                    && r.headers()
                        .get("x-bfg-cycle")
                        .is_some_and(|h| h == self.saved.cycle.as_str())
                {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .unwrap_or_else(|_| Err(io::Error::other("bfg restart timed out")));
        if result.is_err() && child.try_wait()?.is_none() {
            child.kill().await?
        }
        result
    }
    pub async fn run(self) -> io::Result<()> {
        if self.start(false).await.is_err() {
            self.switch.rollback()?;
            std::eprintln!("bfg: update failed, restored previous version");
            self.start(true).await?;
        } else {
            std::eprintln!(
                "bfg {} · http://127.0.0.1:{}",
                self.switch.version,
                self.saved.port
            );
        }
        Ok(())
    }
}
