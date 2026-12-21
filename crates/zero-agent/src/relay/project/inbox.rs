//! У журнала один писатель. Если он занят запуском, запрос обрабатывает владелец
//! journal.lock в том же цикле, что и RunControl. Нет общего каталога между сеансами.
use super::{Duration, Failure, Path, PathBuf, Reply, Request, Uuid, dispatch, valid_name};
use std::fs;
use za_store::StopAction;

struct Inbox {
    path: PathBuf,
    marker: PathBuf,
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)
}

impl Inbox {
    fn bind(dir: &Path) -> std::io::Result<Self> {
        let id = Uuid::now_v7();
        let marker = dir.join("relay.active");
        let path = dir.join(format!("relay-{id}"));
        fs::create_dir(&path)?;
        let inbox = Self { path, marker };
        // Только держатель journal.lock заменяет отметку предыдущего запуска.
        let _ = fs::remove_file(&inbox.marker);
        write_new(&inbox.marker, id.as_bytes())?;
        Ok(inbox)
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.marker);
        let _ = fs::remove_dir(&self.path);
    }
}

struct Pending {
    dir: PathBuf,
    id: Uuid,
}
impl Pending {
    fn file(&self, ext: &str) -> PathBuf {
        self.dir.join(format!("{}.{ext}", self.id))
    }
    fn publish(&self, ext: &str, bytes: &[u8]) -> std::io::Result<()> {
        let tmp = self.file("tmp");
        write_new(&tmp, bytes)?;
        fs::rename(tmp, self.file(ext))
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        for ext in ["tmp", "req", "reply"] {
            let _ = fs::remove_file(self.file(ext));
        }
        if !self.dir.with_file_name("relay.active").exists() {
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

pub(super) async fn forward(dir: &Path, source: &str, request: Request) -> Result<Reply, Failure> {
    let marker = dir.join("relay.active");
    let id = fs::read(&marker)
        .ok()
        .and_then(|b| Uuid::from_slice(&b).ok())
        .ok_or(Failure::Refused)?;
    let call = Pending {
        dir: dir.join(format!("relay-{id}")),
        id: Uuid::now_v7(),
    };
    let raw = serde_json::to_vec(&(source, request)).map_err(|_| Failure::Protocol)?;
    call.publish("req", &raw).map_err(|_| Failure::Refused)?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(30)).await;
        if let Ok(bytes) = fs::read(call.file("reply")) {
            return serde_json::from_slice(&bytes).map_err(|_| Failure::Protocol);
        }
        if fs::read(&marker).as_deref().ok() != Some(id.as_bytes().as_slice()) {
            break;
        }
    }
    Err(Failure::Refused)
}

struct Lease {
    peer: String,
    id: Uuid,
    beat: u64,
    until: tokio::time::Instant,
}

fn renew(
    current: &mut Option<Lease>,
    peer: &str,
    id: Uuid,
    beat: u64,
    now: tokio::time::Instant,
) -> bool {
    match current {
        Some(active)
            if active.peer != peer
                || active.id != id
                || now >= active.until
                || beat < active.beat =>
        {
            return false;
        }
        Some(active) if beat == active.beat => return true, // Повтор не продлевает срок.
        None if beat != 0 => return false,
        _ => {}
    }
    *current = Some(Lease {
        peer: peer.to_owned(),
        id,
        beat,
        until: now + Duration::from_secs(12),
    });
    true
}

pub(crate) async fn observe_stop(ctl: &za_agent::RunControl) {
    let parent = ctl
        .store()
        .audit_by(
            za_protocol::audit_action::PEER_TASK,
            &ctl.run_id().to_string(),
        )
        .await;
    let delegated = !matches!(&parent,Ok(records) if records.is_empty());
    if let Ok(home) = crate::home::za_home()
        && let Ok(inbox) = Inbox::bind(ctl.store().journal_directory())
    {
        // A delegated run is guarded from the first turn. Only successful polls
        // from the submitting peer may extend it, including during model calls.
        let mut guard = match parent {
            Ok(records) if records.is_empty() => None,
            Ok(records) if records.len() == 1 => {
                let Some(peer) = records[0].payload["peer"].as_str() else {
                    ctl.pause();
                    return std::future::pending::<()>().await;
                };
                Some(Lease {
                    peer: peer.to_owned(),
                    id: ctl.run_id().0,
                    beat: 0,
                    until: tokio::time::Instant::now() + Duration::from_secs(12),
                })
            }
            _ => {
                ctl.pause();
                return std::future::pending::<()>().await;
            }
        };
        loop {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if guard
                .as_ref()
                .is_some_and(|g| tokio::time::Instant::now() >= g.until)
            {
                if ctl.request_stop(StopAction::Pause).await.is_err() {
                    ctl.pause();
                }
                guard = None;
            }
            let Ok(entries) = fs::read_dir(&inbox.path) else {
                continue;
            };
            for entry in entries.flatten().take(64) {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("req")
                    || !entry.file_type().is_ok_and(|t| t.is_file())
                    || !entry
                        .metadata()
                        .is_ok_and(|m| m.len() <= super::FRAME as u64)
                {
                    continue;
                }
                let Some(_) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                else {
                    continue;
                };
                let Ok(bytes) = fs::read(&path) else { continue };
                let Ok((source, request)) = serde_json::from_slice::<(String, Request)>(&bytes)
                else {
                    continue;
                };
                if !valid_name(&source)
                    || matches!(&request, Request::Guard{run,..} if *run!=ctl.run_id())
                {
                    continue;
                }
                let beat = match &request {
                    Request::TaskStatus {
                        command_id, beat, ..
                    } if delegated && *command_id == ctl.run_id().0 => Some(*beat),
                    _ => None,
                };
                let mut response = dispatch(&home, &source, request, Some(ctl.store()))
                    .await
                    .unwrap_or(Reply::Denied);
                if let Some(beat) = beat
                    && matches!(response, Reply::Task { .. })
                {
                    renew(
                        &mut guard,
                        &source,
                        ctl.run_id().0,
                        beat,
                        tokio::time::Instant::now(),
                    );
                }
                if let Reply::Guarded { lease, beat } = &response
                    && (delegated
                        || !renew(
                            &mut guard,
                            &source,
                            *lease,
                            *beat,
                            tokio::time::Instant::now(),
                        ))
                {
                    response = Reply::Denied;
                }
                let Ok(out) = serde_json::to_vec(&response) else {
                    continue;
                };
                let tmp = path.with_extension("answer");
                if write_new(&tmp, &out).is_ok() {
                    let _ = fs::rename(&tmp, path.with_extension("reply"));
                    let _ = fs::remove_file(tmp);
                }
                let _ = fs::remove_file(&path);
                if matches!(response, Reply::Accepted { .. })
                    && let Ok(Some(active)) = ctl.store().pending_stop(ctl.run_id()).await
                {
                    match active.action {
                        StopAction::Pause => ctl.pause(),
                        StopAction::Cancel => ctl.cancel(),
                        _ => {}
                    }
                }
            }
        }
    }
    if delegated {
        ctl.pause();
    }
    std::future::pending::<()>().await;
}

#[test]
fn retry_cannot_extend_or_steal_a_lease() {
    let start = tokio::time::Instant::now();
    let id = Uuid::now_v7();
    let mut lease = None;
    assert!(!renew(&mut lease, "parent", id, 1, start));
    assert!(renew(&mut lease, "parent", id, 0, start));
    assert!(!renew(&mut lease, "other", id, 1, start));
    assert!(!renew(&mut lease, "parent", Uuid::now_v7(), 0, start));
    assert!(renew(
        &mut lease,
        "parent",
        id,
        0,
        start + Duration::from_secs(9)
    ));
    assert!(!renew(
        &mut lease,
        "parent",
        id,
        1,
        start + Duration::from_secs(12)
    ));
}
