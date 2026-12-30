//! An invitation authenticates only registration. The permanent private key
//! is generated on the worker, never included in the invitation or a request.
use crate::{
    Error, Frequency, Job, Kind, Overview, Report, Result,
    install::BootIssue,
    queue::Queue,
    transport::{Channel, Identity, roots},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};
use zeroize::Zeroizing;

type Registered = dyn Fn(&[u8]) -> bool + Send + Sync;

/// Reusable TLS configuration. A live registry lookup also sees CLI revocations.
pub struct Listener {
    acceptor: tokio_rustls::TlsAcceptor,
    registered: Arc<Registered>,
}

impl Listener {
    pub async fn receive(&self, socket: TcpStream) -> Result<Request> {
        let address = socket
            .peer_addr()
            .map_err(|_| Error::Offline)?
            .ip()
            .to_canonical();
        self.receive_from(socket, Some(address)).await
    }

    pub async fn relayed(&self, stream: tokio::io::DuplexStream) -> Result<Request> {
        self.receive_from(stream, None).await
    }
    async fn receive_from(
        &self,
        socket: impl crate::transport::Stream,
        address: Option<IpAddr>,
    ) -> Result<Request> {
        let (mut channel, peer) = Channel::accept(socket, &self.acceptor, &self.registered).await?;
        let mut message = channel.recv().await?;
        if let Message::File {
            len, sha256, data, ..
        } = &mut message
        {
            if *len as usize > crate::Stage::MAX || sha256.len() != 64 {
                return Err(Error::Protocol);
            }
            let bytes = timeout(
                Duration::from_secs(60),
                channel.receive_program(*len as usize),
            )
            .await
            .map_err(|_| Error::Timeout)??;
            let file = crate::Stage::new(bytes)?;
            if file.sha256() != *sha256 {
                return Err(Error::Protocol);
            }
            *data = Some(file);
        }
        Ok(Request {
            address,
            channel,
            peer,
            message,
        })
    }
}

const LIFETIME: u64 = 600;
const CODE_LIMIT: usize = 12288;
const PREFIX: &str = "bfg1.";

// Only the issuer has a clock in the same time domain as the expiry.
fn valid_window(until: u64, now: u64) -> bool {
    now < until && until - now <= LIFETIME
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    name: String,
    controller: Vec<u8>,
    ticket: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay: Option<crate::RelayRoute>,
    until: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Record {
    cert: Vec<u8>,
    // Kept only in the protected record, never in inventory or model-facing status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_ip: Option<IpAddr>,
    #[serde(default)]
    enrolled_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repair: Option<RepairPermit>,
    phase: Phase,
    #[serde(default)]
    projects: BTreeMap<String, Grant>,
    #[serde(default)]
    queue: Queue,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skipped: Vec<Skipped>,
    #[serde(default)]
    details: crate::Details,
}

/// Only recorded by the controller inside the atomic dispatch transaction.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum CommandSkip {
    Offline(u64),
    Busy,
}

#[derive(Serialize, Deserialize)]
struct Skipped {
    batch: u64,
    owner: String,
    grant: String,
    reason: CommandSkip,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    trust: String,
    version: String,
}

#[derive(Serialize, Deserialize)]
enum Phase {
    Pending { until: u64 },
    Paired { seen: Option<u64> },
}

/// Private controller profile. Serialize only into the protected store.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controller {
    auth: Identity,
    nodes: BTreeMap<String, Record>,
}

/// Administrative projection. Never contains transport addresses or credentials.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    pub binding: String,
    pub expires: Option<u64>,
    pub last_seen: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Message {
    Enroll {
        cert: Vec<u8>,
    },
    Repair {
        proof: [u8; 32],
    },
    Poll,
    CheckIn(crate::Inventory),
    Update,
    Finish {
        id: u64,
        report: Report,
    },
    File {
        id: u64,
        len: u32,
        sha256: String,
        #[serde(skip)]
        data: Option<crate::Stage>,
    },
}

#[derive(Serialize, Deserialize)]
enum Ack {
    Enrolled,
    Repaired,
    RepairDenied,
    Ready(Option<Job>),
    Command(Job, crate::Console),
    Stage(Job, crate::Platform, u32),
    Available,
    Current,
    Upgrade(crate::release::Version),
    Saved,
}

/// Validated TLS peer. Authorization is checked again inside the write lock.
pub struct Request {
    address: Option<IpAddr>,
    channel: Channel,
    peer: Vec<u8>,
    message: Message,
}

impl Request {
    pub fn binding(&self) -> String {
        blake3::hash(&self.peer).to_hex().to_string()
    }
}

/// Only send this after the corresponding profile update is durable.
pub struct Response {
    channel: Channel,
    ack: Ack,
    package: Option<crate::release::Target>,
}
impl Response {
    pub async fn send(mut self) -> Result<()> {
        if self.package.is_some() {
            return Err(Error::Job);
        }
        self.send_ack().await
    }
    async fn send_ack(&mut self) -> Result<()> {
        if let Ack::Command(job, command) = &self.ack
            && let Some(crate::Transfer::Upload(file)) = &command.stage
        {
            if !command.valid() {
                return Err(Error::Job);
            }
            self.channel
                .send(&Ack::Stage(
                    *job,
                    command.platform,
                    file.bytes().len() as u32,
                ))
                .await?;
            timeout(
                Duration::from_secs(60),
                self.channel.send_program(file.bytes()),
            )
            .await
            .map_err(|_| Error::Timeout)?
        } else {
            self.channel.send(&self.ack).await
        }
    }
    pub async fn send_from(mut self, home: &std::path::Path) -> Result<()> {
        self.send_ack().await?;
        if let Some(target) = self.package {
            crate::release::serve(&mut self.channel, home, target).await?;
        }
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Record {
    pub fn status(&self, name: &str) -> Status {
        let (expires, last_seen) = match self.phase {
            Phase::Pending { until } => (Some(until), None),
            Phase::Paired { seen } => (None, seen),
        };
        Status {
            name: name.into(),
            binding: blake3::hash(&self.cert).to_hex().to_string(),
            expires,
            last_seen,
        }
    }

    pub fn projects(&self) -> impl Iterator<Item = &str> {
        self.projects.keys().map(String::as_str)
    }

    pub fn warnings(&self) -> Vec<&'static str> {
        self.queue.overview().warnings()
    }

    fn valid(&self, now: u64) -> bool {
        match self.phase {
            Phase::Pending { until } => valid_window(until, now),
            Phase::Paired { .. } => true,
        }
    }
}

impl Controller {
    /// A transaction starts with the same identity and no loaded nodes.
    pub fn empty_view(&self) -> Self {
        Self {
            auth: self.auth.clone(),
            nodes: BTreeMap::new(),
        }
    }

    /// Separate protected node rows from the controller's signing identity.
    pub fn take_records(&mut self) -> BTreeMap<String, Record> {
        std::mem::take(&mut self.nodes)
    }

    pub fn attach(&mut self, name: String, record: Record) {
        self.nodes.insert(name, record);
    }

    pub fn new() -> Result<Self> {
        Ok(Self {
            auth: Identity::new()?,
            nodes: BTreeMap::new(),
        })
    }

    fn queue(&mut self, name: &str) -> Result<&mut Queue> {
        let record = self.nodes.get_mut(name).ok_or(Error::Job)?;
        if !matches!(record.phase, Phase::Paired { seen: Some(_) }) {
            return Err(Error::Job);
        }
        Ok(&mut record.queue)
    }

    pub fn details(&self, name: &str) -> Option<&crate::Details> {
        self.nodes.get(name).map(|r| &r.details)
    }

    /// Source IP of the last authenticated contact, for the owner's directory only.
    pub fn last_ip(&self, name: &str) -> Option<IpAddr> {
        self.nodes.get(name)?.last_ip
    }

    /// Change the controller alias only. The worker authenticates by certificate.
    pub fn rename(&mut self, name: &str, binding: &str, new_name: &str) -> Result<()> {
        self.check_binding(name, binding)
            .map_err(|_| Error::Changed)?;
        if !valid_name(new_name)
            || self.nodes.iter().any(|(alias, record)| {
                alias != name
                    && (alias.eq_ignore_ascii_case(new_name)
                        || record
                            .details
                            .tags
                            .iter()
                            .any(|tag| tag.eq_ignore_ascii_case(new_name)))
            })
        {
            return Err(Error::Name);
        }
        let jobs = self.queue(name)?.overview();
        if jobs.active.is_some()
            || jobs
                .schedules
                .iter()
                .any(|job| job.frequency == Frequency::Once && job.batch.is_some())
        {
            return Err(Error::Busy);
        }
        let record = self.nodes.remove(name).ok_or(Error::Changed)?;
        self.nodes.insert(new_name.to_owned(), record);
        Ok(())
    }

    /// Only the local administrative interface may configure enrolled nodes.
    pub fn manage(&mut self, name: &str, settings: crate::Management) -> Result<()> {
        let protected = self.details(name).is_some_and(|d| d.management.protected);
        let queue = self.queue(name)?.overview();
        if settings.protected
            && !protected
            && (queue.active.is_some_and(|job| !settings.allows(job.kind))
                || queue
                    .schedules
                    .iter()
                    .any(|schedule| !settings.allows(schedule.kind)))
        {
            return Err(Error::Busy);
        }
        if settings.group.is_none() && settings.group_auto {
            return Err(Error::Job);
        }
        self.nodes
            .get_mut(name)
            .ok_or(Error::Job)?
            .details
            .management = settings;
        Ok(())
    }

    pub fn tag(&mut self, name: &str, mut tags: Vec<String>) -> Result<()> {
        self.queue(name)?;
        if tags.len() > 32 || !tags.iter().all(|t| crate::label(t)) {
            return Err(Error::Name);
        }
        for t in &mut tags {
            t.make_ascii_lowercase()
        }
        tags.sort();
        tags.dedup();
        let node = self.nodes.get_mut(name).ok_or(Error::Job)?;
        node.details.tags = tags;
        Ok(())
    }

    pub fn batch(
        &mut self,
        name: &str,
        kind: Kind,
        frequency: Frequency,
        now: u64,
        batch: u64,
        grant: &str,
    ) -> Result<()> {
        let node = self.nodes.get(name).ok_or(Error::Job)?;
        if !node.projects.values().any(|g| g.version == grant)
            || !node.details.management.allows(kind)
            || !node.details.inventory.allows(kind)
        {
            return Err(Error::Job);
        }
        self.queue(name)?.batch(kind, frequency, now, batch, grant)
    }

    /// One-shot typed observation. Correlate by a fresh controller-only
    /// receipt so a previous answer can never satisfy a new question.
    pub fn observe(
        &mut self,
        name: &str,
        kind: Kind,
        now: u64,
        receipt: u64,
        grant: Option<&str>,
    ) -> Result<()> {
        if (!kind.probe() && kind != Kind::Listeners)
            || !self.details(name).is_some_and(|d| d.inventory.allows(kind))
        {
            return Err(Error::Job);
        }
        if let Some(grant) = grant {
            return self.batch(name, kind, Frequency::Once, now, receipt, grant);
        }
        self.queue(name)?
            .batch(kind, Frequency::Once, now, receipt, "")
    }

    pub fn console(
        &mut self,
        name: &str,
        cmd: crate::Console,
        now: u64,
        batch: u64,
        grant: Option<&str>,
        owner: &str,
    ) -> Result<()> {
        let node = self.nodes.get(name).ok_or(Error::Changed)?;
        if !cmd.permitted(&node.details.inventory)
            || !node.details.management.allows_console(&cmd)
            || grant.is_some_and(|g| !node.projects.values().any(|p| p.version == g))
        {
            return Err(Error::Changed);
        }
        // Keep restart-dependent changes sequential within a single run,
        // even if the caller submits multiple commands in one model turn.
        if cmd.awaits_restart() && self.pending_restart(owner) {
            return Err(Error::Busy);
        }
        self.queue(name)?
            .console(cmd, now, batch, grant.unwrap_or_default(), owner)
    }
    /// Persist a non-delivery separately from worker receipts. A missing
    /// receipt never means that execution can safely be retried.
    pub fn skip_command(
        &mut self,
        name: &str,
        batch: u64,
        owner: &str,
        grant: &str,
        reason: CommandSkip,
    ) -> Result<()> {
        let node = self.nodes.get_mut(name).ok_or(Error::Changed)?;
        if !node.projects.values().any(|g| g.version == grant)
            || owner.is_empty()
            || owner.len() > 64
        {
            return Err(Error::Changed);
        }
        // Match the history bound for console commands. An older missing
        // entry will be reported as unknown, never as success.
        if node.skipped.len() >= 64 {
            node.skipped.remove(0);
        }
        node.skipped.push(Skipped {
            batch,
            owner: owner.into(),
            grant: grant.into(),
            reason,
        });
        Ok(())
    }

    pub fn command_skip(
        &self,
        name: &str,
        batch: u64,
        owner: &str,
        grant: &str,
    ) -> Option<CommandSkip> {
        self.nodes
            .get(name)?
            .skipped
            .iter()
            .rev()
            .find(|s| s.batch == batch && s.owner == owner && s.grant == grant)
            .map(|s| s.reason)
    }

    pub fn pending_restart(&self, owner: &str) -> bool {
        self.nodes.values().any(|r| r.queue.pending_restart(owner))
    }

    /// A resumed run may wait for its own pending job without submitting it again.
    pub fn pending_command(&self, name: &str, batch: u64, owner: &str) -> bool {
        self.nodes
            .get(name)
            .is_some_and(|node| node.queue.pending_command(batch, owner))
    }

    pub fn command_result(
        &self,
        name: &str,
        batch: u64,
        owner: &str,
    ) -> Option<&crate::ConsoleResult> {
        self.nodes.get(name)?.queue.reply(batch, owner)
    }

    pub fn take_download(&mut self, name: &str, batch: u64, owner: &str) -> Result<crate::Stage> {
        self.queue(name)?.take_download(batch, owner)
    }

    pub fn owns_batch(&self, name: &str, batch: u64, grant: &str) -> bool {
        self.nodes
            .get(name)
            .is_some_and(|node| node.queue.owns_batch(batch, grant))
    }

    pub fn cancel_batch(&mut self, name: &str, batch: u64, grant: &str) -> Result<bool> {
        Ok(self.queue(name)?.cancel_batch(batch, grant))
    }

    pub fn schedule(
        &mut self,
        name: &str,
        kind: Kind,
        frequency: Frequency,
        now: u64,
    ) -> Result<()> {
        if !self
            .details(name)
            .is_some_and(|d| d.management.allows(kind))
        {
            return Err(Error::Job);
        }
        if !matches!(kind, Kind::Listeners | Kind::SecurityUpdates)
            && !self.details(name).is_some_and(|d| d.inventory.allows(kind))
        {
            return Err(Error::Job);
        }
        self.queue(name)?.schedule(kind, frequency, now)
    }

    pub fn cancel(&mut self, name: &str, kind: Kind) -> Result<()> {
        self.queue(name)?.cancel(kind)
    }

    pub fn dismiss_reboot(&mut self, name: &str, update: u64) -> Result<()> {
        self.queue(name)?.dismiss_reboot(update)
    }

    pub fn overview(&self, name: &str) -> Option<Overview<'_>> {
        self.nodes.get(name).map(|r| r.queue.overview())
    }

    pub fn check_binding(&self, name: &str, binding: &str) -> Result<()> {
        let record = self.nodes.get(name).ok_or(Error::Job)?;
        if blake3::hash(&record.cert).to_hex().as_str() != binding {
            return Err(Error::Job);
        }
        Ok(())
    }

    pub fn installed(&self, name: &str, invitation: &str) -> bool {
        self.nodes.get(name).is_some_and(|record| {
            matches!(record.phase, Phase::Paired { seen: Some(_) })
                && record.enrolled_from.as_deref() == Some(invitation)
        })
    }

    /// Permissions belong to this enrollment. Revoking and re-granting must
    /// invalidate even a pending operation with the same project and alias.
    pub fn assign(&mut self, name: &str, project: &str, grant: Option<(&str, &str)>) -> Result<()> {
        let record = self.nodes.get_mut(name).ok_or(Error::Job)?;
        if !matches!(record.phase, Phase::Paired { seen: Some(_) }) || project.is_empty() {
            return Err(Error::Job);
        }
        if let Some((trust, version)) = grant {
            if trust.is_empty()
                || version.is_empty()
                || (!record.projects.contains_key(project) && record.projects.len() >= 64)
            {
                return Err(Error::Job);
            }
            if let Some(old) = record.projects.get(project) {
                record.queue.revoke_grant(&old.version);
            }
            record.projects.insert(
                project.to_owned(),
                Grant {
                    trust: trust.into(),
                    version: version.into(),
                },
            );
        } else {
            if let Some(old) = record.projects.remove(project) {
                record.queue.revoke_grant(&old.version);
            }
        }
        Ok(())
    }

    pub fn assigned(&self, name: &str, project: &str) -> bool {
        self.nodes
            .get(name)
            .is_some_and(|r| r.projects.contains_key(project))
    }

    pub fn authorization(&self, name: &str, project: &str, trust: &str) -> Option<&str> {
        let r = self.nodes.get(name)?;
        let grant = r.projects.get(project)?;
        (matches!(r.phase, Phase::Paired { seen: Some(_) }) && grant.trust == trust)
            .then_some(grant.version.as_str())
    }

    /// Avoid building the full directory when rechecking a single enrollment.
    pub fn node_status(&self, name: &str) -> Option<Status> {
        self.nodes.get(name).map(|record| record.status(name))
    }

    pub fn status(&self) -> Vec<Status> {
        self.nodes
            .iter()
            .map(|(name, record)| record.status(name))
            .collect()
    }

    pub fn invite(&mut self, name: &str, now: u64) -> Result<Zeroizing<String>> {
        self.invite_via(name, now, None)
    }
    pub fn invite_via(
        &mut self,
        name: &str,
        now: u64,
        relay: Option<crate::RelayRoute>,
    ) -> Result<Zeroizing<String>> {
        self.nodes
            .retain(|_, r| !matches!(r.phase,Phase::Pending{until} if until <= now));
        if !valid_name(name) || self.nodes.keys().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(Error::Name);
        }
        let until = now.checked_add(LIFETIME).ok_or(Error::Invitation)?;
        let invite = Invitation {
            name: name.into(),
            controller: self.auth.cert.clone(),
            ticket: Identity::new()?,
            relay,
            until,
        };
        let raw = Zeroizing::new(serde_json::to_vec(&invite).map_err(|_| Error::Invitation)?);
        let mut code = Zeroizing::new(PREFIX.to_owned());
        BASE64.encode_string(raw.as_slice(), &mut code);
        if code.len() > CODE_LIMIT {
            return Err(Error::Invitation);
        }
        self.nodes.insert(
            name.into(),
            Record {
                cert: invite.ticket.cert.clone(),
                last_ip: None,
                enrolled_from: None,
                repair: None,
                phase: Phase::Pending { until },
                projects: BTreeMap::new(),
                queue: Queue::default(),
                skipped: Vec::new(),
                details: Default::default(),
            },
        );
        Ok(code)
    }

    pub fn revoke(&mut self, name: &str) -> Result<()> {
        self.nodes.remove(name).ok_or(Error::Invitation)?;
        Ok(())
    }

    pub fn listener(
        &self,
        registered: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
    ) -> Result<Listener> {
        let registered: Arc<Registered> = Arc::new(registered);
        let acceptor = crate::transport::server(&self.auth, registered.clone())?;
        Ok(Listener {
            acceptor,
            registered,
        })
    }

    pub async fn receive(&self, socket: TcpStream, now: u64) -> Result<Request> {
        let pins: std::collections::BTreeSet<_> = self
            .nodes
            .values()
            .filter(|n| n.valid(now))
            .map(|n| n.cert.clone())
            .collect();
        self.listener(move |peer| pins.contains(peer))?
            .receive(socket)
            .await
    }

    pub fn authorize(&mut self, request: Request, now: u64) -> Result<Response> {
        let Request {
            address,
            channel,
            peer,
            message,
        } = request;
        let name = self
            .nodes
            .iter()
            .find(|(_, n)| n.cert == peer && n.valid(now))
            .map(|(name, _)| name.clone())
            .ok_or(Error::Invitation)?;
        let mut package = None;
        let mut ack = match message {
            Message::Repair { proof } => {
                let record = self.nodes.get_mut(&name).ok_or(Error::Invitation)?;
                if !matches!(record.phase, Phase::Paired { .. }) {
                    return Err(Error::Invitation);
                }
                // Consume before acknowledging. A stale request must not
                // burn a newer permit or cause a queued job to be dispatched.
                let allowed = record
                    .repair
                    .as_ref()
                    .is_some_and(|permit| permit.proof == proof && valid_window(permit.until, now));
                if allowed {
                    record.repair = None;
                }
                return Ok(Response {
                    channel,
                    ack: if allowed {
                        Ack::Repaired
                    } else {
                        Ack::RepairDenied
                    },
                    package: None,
                });
            }
            Message::Update => {
                let record = &self.nodes[&name];
                let info = &record.details.inventory;
                if !matches!(record.phase, Phase::Paired { seen: Some(_) }) || !info.self_update {
                    return Err(Error::Untrusted);
                }
                let here = crate::release::current();
                if info.version.is_some_and(|v| v < here)
                    && record.queue.overview().active.is_none()
                {
                    package =
                        Some(crate::release::Target::for_os(info.platform).ok_or(Error::Job)?);
                    Ack::Upgrade(here)
                } else {
                    Ack::Current
                }
            }
            Message::Enroll { cert } => {
                if !matches!(self.nodes[&name].phase, Phase::Pending { .. })
                    || cert.len() > 2048
                    || cert == self.auth.cert
                    || self.nodes.values().any(|n| n.cert == cert)
                {
                    return Err(Error::Invitation);
                }
                roots(&[&cert])?;
                self.nodes.insert(
                    name.clone(),
                    Record {
                        last_ip: None,
                        cert,
                        enrolled_from: Some(blake3::hash(&peer).to_hex().to_string()),
                        repair: None,
                        phase: Phase::Paired { seen: None },
                        projects: BTreeMap::new(),
                        queue: Queue::default(),
                        skipped: Vec::new(),
                        details: Default::default(),
                    },
                );
                Ack::Enrolled
            }
            Message::Poll | Message::CheckIn(_) => {
                let inventory = if let Message::CheckIn(info) = message {
                    info.validate()?;
                    info
                } else {
                    crate::Inventory::default()
                };
                let node = self.nodes.get_mut(&name).ok_or(Error::Invitation)?;
                let Phase::Paired { seen } = &mut node.phase else {
                    return Err(Error::Invitation);
                };
                let reconnected = seen.is_some_and(|t| now.saturating_sub(t) >= 45);
                *seen = Some(now);
                node.details.inventory = inventory;
                let mut next = node.queue.poll(now)?;
                if let Some(job) = next.as_mut() {
                    // Batch identifiers never leave the controller. Legacy peers still
                    // receive exactly the original v1 job shape.
                    let grouped = job.batch.take().is_some();
                    if (!matches!(job.kind, Kind::Command(_))
                        && !node.details.management.allows(job.kind))
                        || (grouped || !matches!(job.kind, Kind::Listeners | Kind::SecurityUpdates))
                            && !node.details.inventory.allows(job.kind)
                    {
                        node.queue.finish(job.id, Report::Denied, now)?;
                        node.queue.cancel(job.kind).ok();
                        next = None;
                    }
                }
                let inventory = &node.details.inventory;
                if let Some(
                    job @ Job {
                        kind: Kind::Command(id),
                        ..
                    },
                ) = next
                {
                    if let Some(cmd) = node.queue.payload(id).filter(|c| {
                        c.permitted(inventory) && node.details.management.allows_console(c)
                    }) {
                        Ack::Command(job, cmd.clone())
                    } else {
                        node.queue.finish(job.id, Report::Denied, now)?;
                        Ack::Ready(None)
                    }
                } else if next.is_none()
                    && let Some((job, cmd)) = node.queue.check_apt(inventory, now)?
                {
                    Ack::Command(job, cmd)
                } else if next.is_none()
                    && inventory.self_update
                    && inventory
                        .version
                        .is_some_and(|v| v < crate::release::current())
                    && node.queue.overview().active.is_none()
                {
                    Ack::Available
                } else if next.is_none()
                    && let Some((job, cmd)) =
                        node.queue.check_reboot(inventory, now, reconnected)?
                {
                    Ack::Command(job, cmd)
                } else {
                    Ack::Ready(next)
                }
            }
            Message::Finish { id, report } => {
                self.queue(&name)?.finish(id, report, now)?;
                Ack::Saved
            }
            Message::File { id, data, .. } => {
                self.queue(&name)?
                    .finish_download(id, data.ok_or(Error::Protocol)?, now)?;
                Ack::Saved
            }
        };
        let node = self.nodes.get_mut(&name).ok_or(Error::Invitation)?;
        node.last_ip = address;
        // Annotate only the wire copy. Redelivery preserves the queue's
        // original deadline. Legacy peers reject extra fields.
        if node
            .details
            .inventory
            .version
            .is_some_and(|v| v >= [0, 0, 25])
            && let Ack::Ready(Some(job)) | Ack::Command(job, _) = &mut ack
        {
            job.issued_at = Some(now);
        }
        Ok(Response {
            channel,
            ack,
            package,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    identity: String,
    requested_at: u64,
    restoring: bool,
}

/// Private profile on the node. Save before first contact, then save again
/// after enrollment so an interrupted confirmation can be recovered.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operator {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay: Option<crate::RelayRoute>,
    address: SocketAddr,
    name: String,
    controller: Vec<u8>,
    auth: Identity,
    pending: Option<(u64, Identity)>,
    #[serde(default)]
    receipt: Option<(Job, Report)>,
    // Part of the same private, atomic profile as the provisional receipt.
    // A restart cannot report Interrupted or poll before resolving this plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<crate::Console>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restart: Option<Restart>,
    #[serde(default)]
    last_id: u64,
    #[serde(skip)]
    available: bool,
    #[serde(skip)]
    command: Option<crate::Console>,
}

/// Only a digest is persisted, tied to the enrolled identity. Route and
/// Relay credentials stay out of the controller's enrollment record.
#[derive(Serialize, Deserialize)]
struct RepairPermit {
    until: u64,
    proof: [u8; 32],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Repair {
    binding: String,
    route: Option<crate::RelayRoute>,
    nonce: [u8; 32],
}

impl Controller {
    pub fn issue_repair(
        &mut self,
        name: &str,
        binding: &str,
        route: Option<crate::RelayRoute>,
        now: u64,
    ) -> Result<Zeroizing<String>> {
        self.check_binding(name, binding)?;
        let record = self.nodes.get_mut(name).ok_or(Error::Invitation)?;
        if !matches!(record.phase, Phase::Paired { .. }) {
            return Err(Error::Invitation);
        }
        let mut nonce = [0; 32];
        rustls::crypto::aws_lc_rs::default_provider()
            .secure_random
            .fill(&mut nonce)
            .map_err(|_| Error::Storage)?;
        let v = Repair {
            binding: binding.into(),
            route,
            nonce,
        };
        let raw = Zeroizing::new(serde_json::to_vec(&v).map_err(|_| Error::Invitation)?);
        let mut code = Zeroizing::new("repair1.".to_owned());
        BASE64.encode_string(raw.as_slice(), &mut code);
        if code.len() > CODE_LIMIT {
            return Err(Error::Invitation);
        }
        record.repair = Some(RepairPermit {
            until: now.checked_add(LIFETIME).ok_or(Error::Invitation)?,
            proof: *blake3::hash(code.as_bytes()).as_bytes(),
        });
        Ok(code)
    }
}

impl Operator {
    /// Check the staged route before touching an existing service. A repair
    /// is authorized once by the original controller over the pinned channel.
    pub async fn replace_route(&mut self, agent: SocketAddr, code: &str) -> Result<()> {
        if self.receipt.is_some() || self.recovery.is_some() || self.command.is_some() {
            return Err(Error::Busy);
        }
        if let Some(raw) = code.strip_prefix("repair1.") {
            if code.len() > CODE_LIMIT {
                return Err(Error::Invitation);
            }
            let bytes = Zeroizing::new(BASE64.decode(raw).map_err(|_| Error::Invitation)?);
            let v: Repair = serde_json::from_slice(&bytes).map_err(|_| Error::Invitation)?;
            if self.pending.is_some()
                || blake3::hash(&self.auth.cert).to_hex().as_str() != v.binding
            {
                return Err(Error::Untrusted);
            }
            let proof = *blake3::hash(code.as_bytes()).as_bytes();
            let previous = (self.address, std::mem::replace(&mut self.relay, v.route));
            self.address = agent;
            let response = self.call(&self.auth, Message::Repair { proof }).await;
            if !matches!(response, Ok(Ack::Repaired)) {
                (self.address, self.relay) = previous;
                return Err(match response {
                    Ok(Ack::RepairDenied) => BootIssue::InvitationExpired.into(),
                    Err(Error::Untrusted) => BootIssue::ControllerTls.into(),
                    Err(e) => e,
                    _ => Error::Protocol,
                });
            }
        } else {
            let fresh = Self::from_invite(agent, code)?;
            if fresh.controller != self.controller || !fresh.name.eq_ignore_ascii_case(&self.name) {
                return Err(Error::Untrusted);
            }
            fresh.probe_connection().await.map_err(|e| match e {
                Error::Untrusted => Error::from(BootIssue::ControllerTls),
                _ => e,
            })?;
            *self = fresh;
        }
        Ok(())
    }
    /// Validate the path and pinned controller without polling or accepting a job.
    pub async fn probe_connection(&self) -> Result<()> {
        let identity = self
            .pending
            .as_ref()
            .map(|(_, id)| id)
            .unwrap_or(&self.auth);
        self.connect(identity).await.map(drop)
    }
    pub fn from_invite(address: SocketAddr, code: &str) -> Result<Self> {
        if address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast() {
            return Err(BootIssue::InvitationAddress.into());
        }
        if code.is_empty() {
            return Err(BootIssue::InvitationInput.into());
        }
        if code.len() > CODE_LIMIT {
            return Err(Error::Invitation);
        }
        let raw = Zeroizing::new(
            BASE64
                .decode(code.strip_prefix(PREFIX).ok_or(Error::Invitation)?)
                .map_err(|_| Error::Invitation)?,
        );
        let invite: Invitation = serde_json::from_slice(&raw).map_err(|_| Error::Invitation)?;
        if !valid_name(&invite.name) {
            return Err(Error::Invitation);
        }
        roots(&[&invite.controller])?;
        Ok(Self {
            address,
            name: invite.name,
            relay: invite.relay,
            controller: invite.controller,
            auth: Identity::new()?,
            pending: Some((invite.until, invite.ticket)),
            receipt: None,
            recovery: None,
            restart: None,
            last_id: 0,
            available: false,
            command: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    async fn connect(&self, identity: &Identity) -> Result<Channel> {
        if let Some(route) = &self.relay {
            let stream = timeout(Duration::from_secs(15), route.connect())
                .await
                .map_err(|_| crate::RelayIssue::Timeout)??;
            return Channel::connect(stream, identity, &self.controller).await;
        }
        let socket = timeout(Duration::from_secs(8), TcpStream::connect(self.address))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Offline)?;
        Channel::connect(socket, identity, &self.controller).await
    }
    async fn call(&self, identity: &Identity, msg: Message) -> Result<Ack> {
        let mut channel = self.connect(identity).await?;
        channel.send(&msg).await?;
        match channel.recv().await? {
            Ack::Stage(job, platform, n)
                if (n as usize) <= crate::Stage::MAX
                    && matches!(msg,Message::CheckIn(ref info) if info.console==Some(crate::ConsoleMode::Confirm) && info.platform==platform) =>
            {
                let bytes = timeout(Duration::from_secs(60), channel.receive_program(n as usize))
                    .await
                    .map_err(|_| Error::Timeout)??;
                Ok(Ack::Command(
                    job,
                    crate::Console {
                        platform,
                        text: String::new(),
                        maintenance: None,
                        stage: Some(crate::Transfer::Upload(crate::Stage::new(bytes)?)),
                    },
                ))
            }
            Ack::Stage(..) => Err(Error::Protocol),
            Ack::Command(_, ref command)
                if matches!(command.stage, Some(crate::Transfer::Upload(_))) =>
            {
                Err(Error::Protocol)
            }
            ack => Ok(ack),
        }
    }

    pub fn update_available(&self) -> bool {
        self.available
    }

    pub fn take_command(&mut self) -> Option<crate::Console> {
        self.command.take()
    }

    pub async fn update(&self) -> Result<Option<crate::release::Verified>> {
        self.update_from(crate::release::current()).await
    }

    async fn update_from(
        &self,
        running: crate::release::Version,
    ) -> Result<Option<crate::release::Verified>> {
        if self.pending.is_some() || self.receipt.is_some() {
            return Err(Error::Job);
        }
        let mut channel = self.connect(&self.auth).await?;
        channel.send(&Message::Update).await?;
        match channel.recv::<Ack>().await? {
            Ack::Current => Ok(None),
            Ack::Upgrade(version) if version > running => {
                crate::release::receive(&mut channel, version)
                    .await
                    .map(Some)
            }
            _ => Err(Error::Untrusted),
        }
    }

    /// Keep the provisional interrupted receipt until the controller has
    /// committed the complete stream. Never persist the source in our profile.
    pub async fn send_download(&mut self, job: Job, file: &crate::Stage) -> Result<()> {
        if !matches!(self.receipt,Some((active,Report::Interrupted)) if active==job)
            || self.recovery.is_some()
        {
            return Err(Error::Job);
        }
        let mut channel = self.connect(&self.auth).await?;
        channel
            .send(&Message::File {
                id: job.id,
                len: file.bytes().len() as u32,
                sha256: file.sha256(),
                data: None,
            })
            .await?;
        timeout(Duration::from_secs(60), channel.send_program(file.bytes()))
            .await
            .map_err(|_| Error::Timeout)??;
        if !matches!(channel.recv::<Ack>().await?, Ack::Saved) {
            return Err(Error::Protocol);
        }
        self.receipt = None;
        Ok(())
    }

    pub async fn deliver(&mut self) -> Result<()> {
        if self.recovery.is_some() {
            return Err(Error::Job);
        }
        if let Some((job, report)) = &self.receipt {
            let ack = self
                .call(
                    &self.auth,
                    Message::Finish {
                        id: job.id,
                        report: report.clone(),
                    },
                )
                .await?;
            if !matches!(ack, Ack::Saved) {
                return Err(Error::Protocol);
            }
            self.receipt = None;
        }
        Ok(())
    }

    pub fn arm(&mut self, job: Job, command: crate::Console) -> Result<()> {
        self.arm_inner(job, command, None)
    }

    pub fn arm_restart(
        &mut self,
        job: Job,
        command: crate::Console,
        identity: String,
        requested_at: u64,
    ) -> Result<()> {
        if identity.is_empty() || requested_at >= job.deadline {
            return Err(Error::Job);
        }
        self.arm_inner(
            job,
            command,
            Some(Restart {
                identity,
                requested_at,
                restoring: false,
            }),
        )
    }

    pub fn restart_marker(&self) -> Option<(&str, u64, bool)> {
        self.restart
            .as_ref()
            .map(|r| (r.identity.as_str(), r.requested_at, r.restoring))
    }

    pub fn begin_restore(&mut self) -> Result<()> {
        self.restart.as_mut().ok_or(Error::Job)?.restoring = true;
        Ok(())
    }

    fn arm_inner(
        &mut self,
        job: Job,
        command: crate::Console,
        restart: Option<Restart>,
    ) -> Result<()> {
        if self.recovery.is_some()
            || self.restart.is_some()
            || command.awaits_restart() != restart.is_some()
            || !command.valid()
            || command.maintenance.is_none()
            || job.kind != Kind::Command(command.id())
            || !matches!(self.receipt,Some((active,Report::Interrupted)) if active==job)
        {
            return Err(Error::Job);
        }
        self.restart = restart;
        self.recovery = Some(command);
        Ok(())
    }

    pub fn recovery(&self) -> Result<Option<(Job, crate::Console)>> {
        if self
            .recovery
            .as_ref()
            .is_some_and(crate::Console::awaits_restart)
            != self.restart.is_some()
        {
            return Err(Error::Storage);
        }
        let Some(cmd) = &self.recovery else {
            return Ok(None);
        };
        match self.receipt {
            Some((job, Report::Interrupted))
                if cmd.valid()
                    && cmd.maintenance.is_some()
                    && job.kind == Kind::Command(cmd.id()) =>
            {
                Ok(Some((job, cmd.clone())))
            }
            _ => Err(Error::Storage),
        }
    }

    pub fn complete(&mut self, job: Job, report: Report) -> Result<()> {
        if !matches!(self.receipt,Some((active,Report::Interrupted)) if active==job) {
            return Err(Error::Job);
        }
        self.recovery = None;
        self.restart = None;
        self.receipt = Some((job, report));
        Ok(())
    }

    /// Persist the updated profile before executing a returned job. A restart
    /// then sends Interrupted instead of repeating an uncertain side effect.
    pub async fn contact(&mut self, now: u64) -> Result<Option<Job>> {
        self.poll(now, Message::Poll).await
    }

    pub async fn check_in(&mut self, now: u64, info: crate::Inventory) -> Result<Option<Job>> {
        info.validate()?;
        self.poll(now, Message::CheckIn(info)).await
    }

    async fn poll(&mut self, now: u64, poll: Message) -> Result<Option<Job>> {
        // Keep the tuple for compatibility with saved profiles. Only the
        // controller checks the ticket's lifetime and single-use binding.
        if let Some((_, ticket)) = &self.pending {
            match self
                .call(
                    ticket,
                    Message::Enroll {
                        cert: self.auth.cert.clone(),
                    },
                )
                .await
            {
                Ok(Ack::Enrolled) => self.pending = None,
                Ok(_) => return Err(Error::Protocol),
                // A previous attempt may have committed just before losing the response.
                Err(Error::Offline | Error::Untrusted) => (),
                Err(e) => return Err(e),
            }
        }
        self.deliver().await?;
        self.available = false;
        self.command = None;
        let permissions = match &poll {
            Message::CheckIn(inv) => Some(inv.clone()),
            _ => None,
        };
        let mut job = match self.call(&self.auth, poll).await? {
            Ack::Command(job, cmd)
                if job.kind == Kind::Command(cmd.id())
                    && permissions.is_some_and(|inv| cmd.permitted(&inv)) =>
            {
                self.command = Some(cmd);
                Some(job)
            }
            Ack::Ready(job) => job,
            Ack::Available => {
                self.available = true;
                None
            }
            _ => return Err(Error::Protocol),
        };
        self.pending = None;
        // now is sampled before the request. Network and file transfer
        // time therefore count against the remaining execution window.
        if let Some(ref mut task) = job
            && let Some(issued) = task.issued_at.take()
        {
            let remaining = task.deadline.saturating_sub(issued);
            if remaining > 3600 {
                return Err(Error::Job);
            }
            task.deadline = now.checked_add(remaining).ok_or(Error::Job)?;
        }
        if let Some(task) = job {
            if task.id <= self.last_id || task.deadline > now.saturating_add(3660) {
                return Err(Error::Job);
            }
            self.last_id = task.id;
            self.receipt = Some((task, Report::Interrupted));
            if now >= task.deadline {
                self.complete(task, Report::Expired)?;
                return Ok(None);
            }
        }
        Ok(job)
    }
}

#[cfg(test)]
mod tests;
