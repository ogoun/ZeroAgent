use super::super::{profile::RELAYS, settings::response};
use super::*;
use serde_json::json;
use std::path::PathBuf;
use tokio::sync::watch;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Target {
    pub id: String,
    pub url: String,
    pub alias: String,
    pub key: String,
    #[serde(default)]
    pub ssh: Option<SocketAddr>,
    #[serde(default)]
    pub channel: Option<channel::Channel>,
}
impl Target {
    pub fn endpoint(&self) -> String {
        match &self.channel {
            Some(c) => format!("https://{}", c.address)
                .trim_end_matches(":443")
                .to_owned(),
            None => self.url.clone(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    target: Target,
    clients: Vec<Client>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Client {
    id: String,
    name: String,
    hash: Option<String>,
    created: u64,
}
const CLIENT_LIFETIME: u64 = 30 * 86400;
fn now() -> u64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}
impl Client {
    fn active(&self, at: u64) -> bool {
        self.hash.is_some() && at.saturating_sub(self.created) < CLIENT_LIFETIME
    }
}
struct Invitation {
    browser: String,
    code: String,
    issued: Instant,
    attempts: u8,
}
#[derive(Default)]
struct Live {
    operators: bool,
    certificate: Option<Certificate>,
    stop: Option<watch::Sender<()>>,
    online: bool,
    problem: Option<agent::Problem>,
    invite: Option<Invitation>,
    last: Option<Instant>,
    seen: HashMap<String, Instant>,
}
impl Live {
    fn expire(&mut self) {
        if self
            .invite
            .as_ref()
            .is_some_and(|i| i.issued.elapsed() >= TTL)
        {
            self.invite = None;
        }
    }
}
struct Registry {
    bytes: Option<Vec<u8>>,
    entries: Vec<Entry>,
    live: HashMap<String, Live>,
}
// Opaque references are for selecting rows in the owner UI only. Never return
// the owner's status response (it may contain live login codes) to a tool.
fn reference(id: &str) -> String {
    blake3::hash(id.as_bytes()).to_hex()[..16].to_owned()
}

fn client_online(
    client: &Client,
    live: Option<&Live>,
    devices: &super::super::devices::Devices,
    at: u64,
) -> bool {
    client.active(at)
        && (live
            .and_then(|v| v.seen.get(&client.id))
            .is_some_and(|last| last.elapsed() < Duration::from_secs(30))
            || devices
                .clients
                .get(&client.id)
                .is_some_and(|auth| auth.viewers.receiver_count() > 0))
}

fn service_info(
    entry: &Entry,
    live: Option<&Live>,
    nodes: Option<&[(std::net::IpAddr, String)]>,
) -> serde_json::Value {
    let t = &entry.target;
    let candidates = t.ssh.map(|a|a.ip()).or_else(|| t.channel.as_ref().map(|c|c.address.ip()))
        .zip(nodes).map(|(addr, nodes)| {
            let mut matching = nodes.iter().filter(|(ip,_)|*ip == addr.to_canonical());
            match (matching.next(),matching.next()) {
                (Some((_,name)),None) => json!({"candidate":name,"basis":"last contact IP only, verify service before acting"}),
                (Some(_),Some(_)) => json!({"ambiguous":true}),
                _ => json!(null),
            }
        });
    let mode = if t.channel.is_none() {
        "legacy"
    } else if t.url.is_empty() {
        "proxy"
    } else {
        "direct"
    };
    json!({"alias":t.alias,"mode":mode,"port":t.channel.as_ref().map(|c|c.address.port()),
        "online":live.is_some_and(|v|v.online),"problem":live.and_then(|v|v.problem),
        "certificate":live.and_then(|v|v.certificate),"devices":entry.clients.len(),
        "operator":candidates})
}

pub(in crate::ui) fn diagnose(
    app: &App,
    clients: bool,
    offset: usize,
    nodes: Option<&[(std::net::IpAddr, String)]>,
) -> serde_json::Value {
    const PAGE: usize = 10;
    let reg = app.relay.state.lock().unwrap();
    let devices = app.auth.lock().unwrap();
    let at = now();
    let (total, rows) = if clients {
        let total = reg.entries.iter().map(|e| e.clients.len()).sum::<usize>();
        let rows = reg
            .entries
            .iter()
            .flat_map(|e| e.clients.iter().map(move |c| (e, c)))
            .skip(offset)
            .take(PAGE)
            .map(|(entry, c)| {
                // Custom device labels originate on the remote browser.
                let kind = match c.name.as_str() {
                    "Phone" | "Телефон" => "phone",
                    "Browser" | "Браузер" => "browser",
                    _ => "custom",
                };
                json!({"alias":entry.target.alias,"device":reference(&c.id),"kind":kind,
                    "created_unix":c.created, "remembered":c.active(at),
                    "online":client_online(c,reg.live.get(&entry.target.id),&devices,at)})
            })
            .collect::<Vec<_>>();
        (total, rows)
    } else {
        (
            reg.entries.len(),
            reg.entries
                .iter()
                .skip(offset)
                .take(PAGE)
                .map(|e| service_info(e, reg.live.get(&e.target.id), nodes))
                .collect::<Vec<_>>(),
        )
    };
    let end = offset.saturating_add(rows.len());
    json!({"total":total,"rows":rows,"next_offset":(end<total).then_some(end)})
}

pub(in crate::ui) struct Manager {
    pub(super) home: PathBuf,
    dir: PathBuf,
    state: Mutex<Registry>,
    pub(super) installing: Arc<tokio::sync::Mutex<()>>,
}
fn protect(value: &[u8], save: bool) -> Result<Vec<u8>, ()> {
    #[cfg(windows)]
    {
        super::super::profile::protect(value, save)
    }
    #[cfg(not(windows))]
    {
        let _ = save;
        Ok(value.to_vec())
    }
}
impl Manager {
    pub(in crate::ui) fn new(home: &Path) -> io::Result<Self> {
        let cwd = std::env::current_dir()?.canonicalize()?;
        let scope = blake3::hash(cwd.as_os_str().as_encoded_bytes()).to_hex();
        let dir = home.join("browser-relays").join(scope.as_str());
        let bytes = RELAYS.read(&dir).map_err(|_| err())?;
        let entries = match &bytes {
            Some(data) => serde_json::from_slice(&protect(data, false).map_err(|_| err())?)
                .map_err(|_| err())?,
            None => Vec::new(),
        };
        Ok(Self {
            home: home.to_owned(),
            dir,
            state: Mutex::new(Registry {
                bytes,
                entries,
                live: HashMap::new(),
            }),
            installing: Default::default(),
        })
    }
    // A second UI for this profile can revoke clients while this instance
    // has yielded its connection. Check the persisted revision before every
    // browser request, including after a takeover or rollback.
    fn refresh(&self, state: &mut Registry) -> Result<(), Code> {
        let bytes = RELAYS
            .read(&self.dir)
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        if state.bytes == bytes {
            return Ok(());
        }
        let entries: Vec<Entry> = match &bytes {
            Some(data) => serde_json::from_slice(
                &protect(data, false).map_err(|_| Code::SERVICE_UNAVAILABLE)?,
            )
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?,
            None => Vec::new(),
        };
        state.live.retain(|id, live| {
            live.invite = None;
            entries.iter().any(|e| &e.target.id == id)
        });
        state.bytes = bytes;
        state.entries = entries;
        Ok(())
    }
    fn save(&self, state: &mut Registry, entries: Vec<Entry>) -> Result<(), Code> {
        let bytes = protect(
            &serde_json::to_vec(&entries).map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
            true,
        )
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        RELAYS
            .replace(&self.dir, state.bytes.as_deref(), Some(&bytes))
            .map_err(|_| Code::CONFLICT)?;
        state.bytes = Some(bytes);
        state.entries = entries;
        Ok(())
    }
    pub(super) fn operators(&self, id: &str, enabled: bool) {
        if let Some(live) = self.state.lock().unwrap().live.get_mut(id) {
            live.operators = enabled;
        }
    }
    pub(super) fn status(&self, id: &str, problem: Option<agent::Problem>) {
        if let Some(live) = self.state.lock().unwrap().live.get_mut(id) {
            live.problem = problem;
            live.online = problem.is_none();
            if problem.is_some() {
                live.certificate = None;
                live.operators = false;
                live.invite = None;
                live.seen.clear()
            }
        }
    }
    pub(super) fn certificate(&self, id: &str, status: Certificate) {
        if let Some(live) = self.state.lock().unwrap().live.get_mut(id) {
            live.certificate = Some(status);
        }
    }
    pub(in crate::ui) fn configured(&self) -> bool {
        !self.state.lock().unwrap().entries.is_empty()
    }
}
fn connect(app: &Shared, target: Target, reg: &mut Registry) {
    let (tx, mut rx) = watch::channel(());
    reg.live.entry(target.id.clone()).or_default().stop = Some(tx);
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        // The entry is saved before SSH transfer. Do not accumulate connection
        // failures or backoff while the installer is still uploading bfg.
        if target.ssh.is_some() {
            let Some(app) = weak.upgrade() else { return };
            tokio::select! {
                biased;
                _ = rx.changed() => return,
                _guard = app.relay.installing.lock() => (),
            }
        }
        agent::run(weak, target, rx).await;
    });
}
pub(in crate::ui) fn start(app: &Shared) {
    let mut reg = app.relay.state.lock().unwrap();
    for entry in reg.entries.clone() {
        connect(app, entry.target, &mut reg)
    }
}
pub(super) fn add(
    app: &Shared,
    url: String,
    alias: String,
    key: String,
    ssh: Option<SocketAddr>,
    channel: Option<channel::Channel>,
) -> Result<String, Code> {
    let valid_url = if channel.is_some() {
        url.is_empty() || origin(&url).is_some_and(|u| u.scheme() == "https")
    } else {
        origin(&url).is_some()
    };
    if !valid_url || !valid_name(&alias) || !valid_key(&key) {
        return Err(Code::BAD_REQUEST);
    }
    let target = Target {
        id: secret()?,
        url,
        alias,
        key,
        ssh,
        channel,
    };
    let mut reg = app.relay.state.lock().unwrap();
    let endpoint = target.endpoint();
    if reg.entries.iter().any(|e| {
        e.target.endpoint() == endpoint || (!target.url.is_empty() && e.target.url == target.url)
    }) {
        return Err(Code::CONFLICT);
    }
    let mut entries = reg.entries.clone();
    entries.push(Entry {
        target: target.clone(),
        clients: vec![],
    });
    app.relay.save(&mut reg, entries)?;
    let id = target.id.clone();
    connect(app, target, &mut reg);
    Ok(id)
}
pub(in crate::ui) fn routes_for_nodes(app: &App) -> serde_json::Value {
    let reg = app.relay.state.lock().unwrap();
    json!(reg.entries.iter().map(|e|{
        let t=&e.target;
        let live=reg.live.get(&t.id);
        json!({"id":t.id,"alias":t.alias,"url":t.url,"online":live.is_some_and(|s|s.online),"operators":live.is_some_and(|s|s.operators)})
    }).collect::<Vec<_>>())
}

pub(in crate::ui) fn node_route(
    app: &App,
    selection: &Selection,
) -> Result<za_operator::RelayRoute, Code> {
    let reg = app.relay.state.lock().unwrap();
    let t = &reg
        .entries
        .iter()
        .find(|e| e.target.id == selection.id)
        .ok_or(Code::CONFLICT)?
        .target;
    if !reg
        .live
        .get(&t.id)
        .is_some_and(|live| live.online && live.operators)
        || (!t.url.is_empty() && t.url != selection.origin)
        || origin(&selection.origin).is_none_or(|u| u.scheme() != "https")
    {
        return Err(Code::CONFLICT);
    }
    let nonce = secret()?;
    Ok(za_operator::RelayRoute {
        origin: selection.origin.clone(),
        alias: t.alias.clone(),
        pass: format!("{nonce}.{}", pass(&t.key, &t.alias, &nonce)),
    })
}

pub(super) fn target(app: &App, id: &str) -> Result<Target, Code> {
    app.relay
        .state
        .lock()
        .unwrap()
        .entries
        .iter()
        .find(|e| e.target.id == id)
        .map(|e| e.target.clone())
        .ok_or(Code::NOT_FOUND)
}
pub(super) fn revoke(app: &App, id: &str, who: Option<&str>, remove: bool) -> Result<(), Code> {
    let mut reg = app.relay.state.lock().unwrap();
    let mut entries = reg.entries.clone();
    let entry = entries
        .iter_mut()
        .find(|e| e.target.id == id)
        .ok_or(Code::NOT_FOUND)?;
    let mut keys = vec![];
    for c in &mut entry.clients {
        if who.is_none_or(|k| k == c.id) {
            keys.push(c.id.clone());
            c.hash = None;
        }
    }
    if who.is_some() && keys.is_empty() {
        return Err(Code::NOT_FOUND);
    }
    if remove {
        if let Some(key) = who {
            entry.clients.retain(|c| c.id != key)
        } else {
            entries.retain(|e| e.target.id != id)
        }
    }
    app.relay.save(&mut reg, entries)?;
    let mut devices = app.auth.lock().unwrap();
    for key in keys {
        devices.clients.remove(&key);
    }
    if remove && who.is_none() {
        reg.live.remove(id);
    } else if let Some(live) = reg.live.get_mut(id) {
        live.invite = None;
    }
    Ok(())
}
fn secret() -> Result<String, Code> {
    token().map_err(|_| Code::INTERNAL_SERVER_ERROR)
}
fn hash(raw: &str) -> String {
    blake3::hash(raw.as_bytes()).to_hex().to_string()
}
fn issue(target: &Target, challenge: bool, raw: String) -> Response {
    let secure = target.channel.is_some() || target.url.starts_with("https:");
    let cookie = format!(
        "{}={raw}; Path=/; Max-Age={}; HttpOnly; SameSite=Strict{}",
        cookie_name(&target.alias, challenge, secure),
        if challenge {
            TTL.as_secs()
        } else {
            CLIENT_LIFETIME
        },
        if secure { "; Secure" } else { "" }
    );
    ([("set-cookie", cookie)], "ok").into_response()
}
pub(super) fn invite(app: &App, target: &Target) -> Result<Response, Code> {
    let mut reg = app.relay.state.lock().unwrap();
    app.relay.refresh(&mut reg)?;
    let live = reg.live.get_mut(&target.id).ok_or(Code::NOT_FOUND)?;
    live.expire();
    if live.invite.is_some()
        || live
            .last
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
    {
        return Err(Code::TOO_MANY_REQUESTS);
    }
    let raw = secret()?;
    let code = format!(
        "{:08}",
        getrandom::u32().map_err(|_| Code::INTERNAL_SERVER_ERROR)? % 100_000_000
    );
    let issued = Instant::now();
    eprintln!(
        "Relay · {} · {} · {}  {code}  (5 min)",
        target.endpoint(),
        target.alias,
        if super::super::dialog::russian() {
            "Код входа"
        } else {
            "Sign-in code"
        }
    );
    live.invite = Some(Invitation {
        browser: hash(&raw),
        code,
        issued,
        attempts: 0,
    });
    live.last = Some(issued);
    Ok(issue(target, true, raw))
}
#[derive(Deserialize)]
struct Login {
    code: String,
    name: String,
}
pub(super) fn login(
    app: &App,
    target: &Target,
    browser: &str,
    body: &[u8],
) -> Result<Response, Code> {
    let login: Login = serde_json::from_slice(body).map_err(|_| Code::BAD_REQUEST)?;
    if login.name.is_empty() || login.name.len() > 128 || login.name.chars().any(char::is_control) {
        return Err(Code::BAD_REQUEST);
    }
    let mut reg = app.relay.state.lock().unwrap();
    app.relay.refresh(&mut reg)?;
    let live = reg.live.get_mut(&target.id).ok_or(Code::NOT_FOUND)?;
    live.expire();
    let pin = live.invite.as_mut().ok_or(Code::UNAUTHORIZED)?;
    if !same(&pin.browser, &hash(browser)) {
        return Err(Code::UNAUTHORIZED);
    }
    if !same(&pin.code, &login.code) {
        pin.attempts += 1;
        if pin.attempts >= 5 {
            live.invite = None;
        }
        return Err(Code::UNAUTHORIZED);
    }
    live.invite = None;
    let raw = secret()?;
    let mut entries = reg.entries.clone();
    let entry = entries
        .iter_mut()
        .find(|e| e.target.id == target.id)
        .ok_or(Code::NOT_FOUND)?;
    let created = now();
    entry
        .clients
        .retain(|c| c.hash.is_some() || c.name != login.name);
    entry.clients.push(Client {
        id: secret()?,
        name: login.name,
        hash: Some(hash(&raw)),
        created,
    });
    app.relay.save(&mut reg, entries)?;
    Ok(issue(target, false, raw))
}
pub(super) fn access(app: &App, target: &Target, raw: &str) -> Result<(String, String), Code> {
    if !valid_key(raw) {
        return Err(Code::UNAUTHORIZED);
    }
    let digest = hash(raw);
    let mut reg = app.relay.state.lock().unwrap();
    app.relay.refresh(&mut reg)?;
    let id = reg
        .entries
        .iter()
        .find(|e| e.target.id == target.id)
        .and_then(|e| {
            e.clients
                .iter()
                .find(|c| c.active(now()) && c.hash.as_deref().is_some_and(|h| same(h, &digest)))
        })
        .map(|c| c.id.clone())
        .ok_or(Code::UNAUTHORIZED)?;
    let live = reg.live.get_mut(&target.id).ok_or(Code::UNAUTHORIZED)?;
    live.seen.insert(id.clone(), Instant::now());
    let mut devices = app.auth.lock().unwrap();
    let auth = match devices.clients.entry(id) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            let mut auth = Auth::new(0).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
            auth.launch = None;
            e.insert(auth)
        }
    };
    Ok((auth.cookie.clone(), auth.proof.clone()))
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum RequestBody {
    Status,
    Add {
        #[serde(default)]
        url: String,
        alias: String,
        key: String,
    },
    Reset {
        id: String,
        client: Option<String>,
    },
    Remove {
        id: String,
        client: Option<String>,
    },
    Dismiss {
        id: String,
    },
    Preview {
        address: SocketAddr,
    },
    Install {
        config: install::Setup,
        credentials: za_operator::install::Login,
    },
    Upgrade {
        id: String,
        credentials: za_operator::install::Login,
    },
    Uninstall {
        id: String,
        credentials: za_operator::install::Login,
    },
    Key {
        id: String,
    },
}
pub(in crate::ui) async fn manage(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    app.auth
        .lock()
        .unwrap()
        .owner
        .authenticate(&headers, Credential::Tab)?;
    let input = zeroize::Zeroizing::new(input);
    let request: RequestBody = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    match request {
        RequestBody::Status => (),
        RequestBody::Add { url, alias, key } => {
            if url.is_empty() {
                let i = channel::Invitation::decode(&key)?;
                add(&app, i.url, alias, i.key, None, Some(i.channel))?;
            } else {
                add(&app, url, alias, key, None, None)?;
            }
        }
        RequestBody::Reset { id, client } => revoke(&app, &id, client.as_deref(), false)?,
        RequestBody::Remove { id, client } => revoke(&app, &id, client.as_deref(), true)?,
        RequestBody::Dismiss { id } => {
            if let Some(l) = app.relay.state.lock().unwrap().live.get_mut(&id) {
                l.invite = None;
            }
        }
        RequestBody::Preview { address } => return install::preview(&app, address).await,
        RequestBody::Install {
            config,
            credentials,
        } => return install::deploy(&app, config, credentials).await,
        RequestBody::Upgrade { id, credentials } => {
            return install::upgrade(&app, &id, credentials).await;
        }
        RequestBody::Uninstall { id, credentials } => {
            return install::uninstall(&app, &id, credentials).await;
        }
        RequestBody::Key { id } => {
            let t = target(&app, &id)?;
            let key = match t.channel {
                Some(channel) => channel::Invitation {
                    url: t.url,
                    key: t.key,
                    channel,
                }
                .encode()?,
                None => t.key,
            };
            return Ok(response(json!({"key":key})));
        }
    }
    let mut reg = app.relay.state.lock().unwrap();
    app.relay.refresh(&mut reg)?;
    for l in reg.live.values_mut() {
        l.expire()
    }
    let devices = app.auth.lock().unwrap();
    let at = now();
    let services: Vec<_> = reg
        .entries
        .iter()
        .map(|entry| {
            let target = &entry.target;
            let live = reg.live.get(&target.id);
            let clients: Vec<_> = entry
                .clients
                .iter()
                .map(|client| {
                    let active = client.active(at);
                    json!({
                        "id":client.id, "name":client.name, "created":client.created,
                        "ref":reference(&client.id),
                        "active":active, "online":client_online(client,live,&devices,at)
                    })
                })
                .collect();
            json!({
                "id":target.id, "url":target.url, "alias":target.alias, "ssh":target.ssh,
                "channel":target.channel.as_ref().map(|c|c.address),
                "certificate":live.and_then(|v|v.certificate),
                "clients":clients, "online":live.is_some_and(|v|v.online), "operators":live.is_some_and(|v|v.online && v.operators),
                "problem":live.and_then(|v|v.problem),
                "code":live.and_then(|v|v.invite.as_ref()).map(|i|&i.code)
            })
        })
        .collect();
    Ok(response(
        json!({"services":services,"instances":crate::ui::instances::lines(&app.home),"port":app.host}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_ui_revoking_access_survives_reconnection() {
        let dir = std::env::temp_dir().join(uuid::Uuid::now_v7().to_string());
        let manager = Manager::new(&dir).unwrap();
        let entry = Entry {
            target: Target {
                id: token().unwrap(),
                alias: "test".into(),
                key: token().unwrap(),
                url: String::new(),
                channel: None,
                ssh: None,
            },
            clients: vec![Client {
                id: token().unwrap(),
                name: "test".into(),
                hash: Some(token().unwrap()),
                created: now(),
            }],
        };
        let mut state = manager.state.lock().unwrap();
        manager.save(&mut state, vec![entry.clone()]).unwrap();
        let other = Manager::new(&dir).unwrap();
        let mut revoked = entry;
        revoked.clients.clear();
        other
            .save(&mut other.state.lock().unwrap(), vec![revoked])
            .unwrap();
        manager.refresh(&mut state).unwrap();
        assert!(state.entries[0].clients.is_empty());
        other
            .save(&mut other.state.lock().unwrap(), vec![])
            .unwrap();
        manager.refresh(&mut state).unwrap();
        assert!(state.entries.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expire_pending_codes_and_remembered_devices_independently() {
        let mut live = Live {
            invite: Some(Invitation {
                browser: token().unwrap(),
                code: String::new(),
                issued: Instant::now(),
                attempts: 0,
            }),
            ..Default::default()
        };
        live.expire();
        live.invite.as_mut().unwrap().issued -= TTL;
        live.expire();
        assert!(live.invite.is_none());
        let mut client = Client {
            id: token().unwrap(),
            name: "mobile".into(),
            hash: Some(token().unwrap()),
            created: 100,
        };
        assert!(client.active(100 + CLIENT_LIFETIME - 1));
        assert!(!client.active(100 + CLIENT_LIFETIME));
        client.hash = None;
        assert!(!client.active(101));
    }

    #[test]
    fn secure_cookies_are_separate_per_agent_and_purpose() {
        let target = Target {
            id: token().unwrap(),
            url: "https://relay.example".into(),
            alias: "lab".into(),
            key: token().unwrap(),
            ssh: None,
            channel: None,
        };
        for (pairing, name, ttl) in [(true, "code", 300), (false, "access", 2592000)] {
            let raw = token().unwrap();
            let response = issue(&target, pairing, raw.clone());
            assert_eq!(
                response.headers()["set-cookie"].to_str().unwrap(),
                format!(
                    "__Host-za-{name}-lab={raw}; Path=/; Max-Age={ttl}; HttpOnly; SameSite=Strict; Secure"
                )
            );
        }
    }
}
