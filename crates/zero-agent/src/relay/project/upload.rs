//! Push is create-only in the receiver's pre-existing incoming/ directory.
//! Only the authenticated header crosses the journal boundary. No file data goes in the log.
use super::{
    AuditNew, Channel, DEADLINE, Failure, Path, PeerTransport, ProjectStore, Reply, Request,
    Stream, Tunnel, Uuid, audit_action, read, run, task, timeout, transfer, write,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use transfer::{BLOCK, MAX, binding, checksum};
use za_core::paths::{self, ResolvedPath};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    id: Uuid,
    name: String,
    total: u64,
    whole: String,
    piece: Option<Piece>,
    #[serde(skip)]
    bytes: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Piece {
    binding: String,
    start: u64,
    digest: String,
}

fn name_ok(name: &str) -> bool {
    !name.contains('/') && transfer::relative(name) && name.len() <= 200
}

impl Offer {
    fn validate(&self) -> Result<(), Failure> {
        if !task::fresh(self.id)
            || !name_ok(&self.name)
            || self.total > MAX
            || !blake3::Hash::from_hex(&self.whole)
                .is_ok_and(|hash| hash.to_hex().as_str() == self.whole)
        {
            return Err(Failure::Refused);
        }
        Ok(())
    }

    pub(super) async fn read_body(&mut self, stream: &mut Stream) -> Result<(), Failure> {
        self.validate()?;
        if let Some(piece) = &self.piece {
            let size = self
                .total
                .checked_sub(piece.start)
                .ok_or(Failure::Protocol)?
                .min(BLOCK);
            self.bytes.resize(size as usize, 0);
            stream
                .read_exact(&mut self.bytes)
                .await
                .map_err(|_| Failure::Connection)?;
            if blake3::hash(&self.bytes).to_hex().as_str() != piece.digest {
                return Err(Failure::Protocol);
            }
        }
        Ok(())
    }
}

fn publish(file: &mut File, target: &ResolvedPath, offer: &Offer) -> Result<(), Failure> {
    file.rewind().map_err(|_| Failure::Refused)?;
    // The part may live on a different volume. Publish the verified copy by
    // creating a new directory entry. A racing creator always wins.
    let tmp = ResolvedPath {
        path: target
            .path
            .with_file_name(format!(".{}.part", Uuid::now_v7())),
        inside: true,
        protected: false,
    };
    let mut copy = paths::create_new_checked(&tmp).map_err(|_| Failure::Refused)?;
    let result = (|| {
        let n = std::io::copy(&mut file.take(MAX + 1), &mut copy).map_err(|_| Failure::Refused)?;
        copy.sync_all().map_err(|_| Failure::Refused)?;
        if n != offer.total
            || checksum(&mut copy)? != offer.whole
            || !paths::single_link(&copy).unwrap_or(false)
        {
            return Err(Failure::Protocol);
        }
        std::fs::hard_link(&tmp.path, &target.path).map_err(|_| Failure::Refused)
    })();
    drop(copy);
    paths::remove_checked(&tmp).map_err(|_| Failure::Refused)?;
    result?;
    let mut dest = paths::open_checked(target, false).map_err(|_| Failure::Refused)?;
    if !paths::single_link(&dest).unwrap_or(false) || checksum(&mut dest)? != offer.whole {
        return Err(Failure::Protocol);
    }
    Ok(())
}

fn append(part: ResolvedPath, target: ResolvedPath, offer: Offer) -> Result<(u64, bool), Failure> {
    #[cfg(unix)]
    paths::create_private_file(&part.path).map_err(|_| Failure::Refused)?;
    let mut file = paths::open_checked(&part, true).map_err(|_| Failure::Refused)?;
    if !paths::single_link(&file).unwrap_or(false) || file.try_lock().is_err() {
        return Err(Failure::Refused);
    }
    let at = file.seek(SeekFrom::End(0)).map_err(|_| Failure::Refused)?;
    if at > offer.total {
        return Err(Failure::Refused);
    }
    let Some(piece) = &offer.piece else {
        return Ok((at, false));
    };
    if at != piece.start || offer.bytes.len() as u64 != (offer.total - at).min(BLOCK) {
        return Err(Failure::Protocol);
    }
    file.write_all(&offer.bytes).map_err(|_| Failure::Refused)?;
    let n = at + offer.bytes.len() as u64;
    if n < offer.total {
        return Ok((n, false));
    }
    if checksum(&mut file)? != offer.whole {
        file.set_len(0).map_err(|_| Failure::Refused)?;
        return Err(Failure::Protocol);
    }
    publish(&mut file, &target, &offer)?;
    drop(file);
    let _ = paths::remove_checked(&part);
    Ok((n, true))
}

pub(super) async fn receive(
    home: &Path,
    root: &Path,
    store: &ProjectStore,
    source: &str,
    project: &str,
    offer: Offer,
) -> Result<Reply, Failure> {
    offer.validate()?;
    let target = transfer::resolve(home, root, &format!("incoming/{}", offer.name))?;
    let key = offer.id.to_string();
    let fingerprint = blake3::hash(
        &serde_json::to_vec(&(
            source,
            project,
            binding(&target.path),
            offer.total,
            &offer.whole,
        ))
        .map_err(|_| Failure::Refused)?,
    )
    .to_hex()
    .to_string();
    if offer
        .piece
        .as_ref()
        .is_some_and(|p| p.binding != fingerprint)
    {
        return Err(Failure::Refused);
    }
    let rows = store
        .audit_by(audit_action::PEER_UPLOAD, &key)
        .await
        .map_err(|_| Failure::Refused)?;
    if rows.iter().any(|r| r.payload["binding"] != fingerprint) {
        return Err(Failure::Refused);
    }
    if rows.iter().any(|r| r.payload["effect_key"] == "published") {
        return Ok(Reply::Upload {
            binding: fingerprint,
            received: offer.total,
            complete: true,
        });
    }
    let parent = transfer::resolve(home, root, "incoming")?;
    if !paths::stat_checked(&parent).is_ok_and(|m| m.is_dir())
        || target.path.try_exists().unwrap_or(true)
    {
        return Err(Failure::Refused);
    }
    let audit = || AuditNew {
        action: audit_action::PEER_UPLOAD.into(),
        target: key.clone(),
        actor: "peer".into(),
        payload: json!({"peer":source,"project":project,"binding":fingerprint,"tainted":true}),
    };
    if rows.is_empty()
        && (offer.piece.is_some()
            || store
                .append_audit_once(audit(), "reserved")
                .await
                .map_err(|_| Failure::Refused)?
                .is_none())
    {
        return Err(Failure::Refused);
    }
    let folder = paths::private_home_dir(home, "transfers").map_err(|_| Failure::Refused)?;
    let part = ResolvedPath {
        path: folder.join(format!("push-{key}-{fingerprint}.part")),
        inside: false,
        protected: false,
    };
    let (received, complete) = tokio::task::spawn_blocking(move || append(part, target, offer))
        .await
        .map_err(|_| Failure::Refused)??;
    if complete {
        store
            .append_audit_once(audit(), "published")
            .await
            .map_err(|_| Failure::Refused)?;
    }
    Ok(Reply::Upload {
        binding: fingerprint,
        received,
        complete,
    })
}

async fn send(
    tunnel: &Tunnel,
    peer: &str,
    project: &str,
    offer: &Offer,
) -> Result<(String, u64, bool), Failure> {
    let mut stream = tunnel.sender().open(peer, Channel::Files).await?;
    write(
        &mut stream,
        &Request::Push {
            project: project.into(),
            offer: Box::new(offer.clone()),
        },
    )
    .await?;
    stream
        .write_all(&offer.bytes)
        .await
        .map_err(|_| Failure::Connection)?;
    stream.flush().await.map_err(|_| Failure::Connection)?;
    let Reply::Upload {
        binding,
        received,
        complete,
    } = read::<Reply>(&mut stream).await?
    else {
        return Err(Failure::Refused);
    };
    if received > offer.total
        || complete && received != offer.total
        || blake3::Hash::from_hex(&binding).is_err()
    {
        return Err(Failure::Protocol);
    }
    Ok((binding, received, complete))
}

pub(super) async fn push(
    tunnel: &Tunnel,
    home: &Path,
    peer: &str,
    project: &str,
    name: &str,
    output: &str,
    id: Uuid,
) -> Result<(), Failure> {
    let root = run::canonical_project(Path::new(".")).map_err(|_| Failure::Refused)?;
    let src = transfer::resolve(home, &root, name)?;
    let mut file = paths::open_checked(&src, false).map_err(|_| Failure::Refused)?;
    let meta = file.metadata().map_err(|_| Failure::Refused)?;
    if !meta.is_file() || meta.len() > MAX || !paths::single_link(&file).unwrap_or(false) {
        return Err(Failure::Refused);
    }
    let mut offer = Offer {
        id,
        name: output.into(),
        total: meta.len(),
        whole: checksum(&mut file)?,
        piece: None,
        bytes: Vec::new(),
    };
    offer.validate()?;
    eprintln!("command_id={id}");
    let (binding, start, mut done) = timeout(DEADLINE, send(tunnel, peer, project, &offer))
        .await
        .map_err(|_| Failure::Connection)??;
    let mut offset = start;
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| Failure::Refused)?;
    while !done {
        let n = (offer.total - offset).min(BLOCK);
        offer.bytes.resize(n as usize, 0);
        file.read_exact(&mut offer.bytes)
            .map_err(|_| Failure::Refused)?;
        offer.piece = Some(Piece {
            binding: binding.clone(),
            start: offset,
            digest: blake3::hash(&offer.bytes).to_hex().to_string(),
        });
        let (actual, received, complete) = timeout(DEADLINE, send(tunnel, peer, project, &offer))
            .await
            .map_err(|_| Failure::Connection)??;
        if actual != binding || received != offset + n || complete != (received == offer.total) {
            return Err(Failure::Protocol);
        }
        offset = received;
        done = complete;
    }
    println!("{offset} bytes, BLAKE3 {}, resumed at {start}", offer.whole);
    Ok(())
}

#[test]
fn receiver_chooses_directory() {
    assert!(name_ok("report 1.md"));
    for name in [
        "",
        "../out",
        "files/inner.txt",
        "sub\\path",
        ".git",
        "AGENTS.md",
        "id.pem",
        "config:state",
    ] {
        assert!(!name_ok(name));
    }
}
