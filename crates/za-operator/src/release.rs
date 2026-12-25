//! The controller offers its exact release only. Both ends check the
//! publisher's SSH signature. No command, URL or path is accepted from a peer.
use crate::{Error, Platform, Result, transport::Channel};
use russh::keys::ssh_key::{PublicKey, SshSig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

pub type Version = [u32; 3];
const MAX: usize = 256 * 1024 * 1024;
const SIGNER: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB/XGh95hN1e4EZctXpHEcLooqWaGh+GPme1P1o60AnZ";

pub fn current() -> Version {
    [
        env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap(),
        env!("CARGO_PKG_VERSION_MINOR").parse().unwrap(),
        env!("CARGO_PKG_VERSION_PATCH").parse().unwrap(),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    Linux,
    Windows,
}

impl Target {
    pub(crate) fn for_os(os: Platform) -> Option<Self> {
        match os {
            Platform::Windows => Some(Self::Windows),
            Platform::Debian | Platform::Ubuntu | Platform::Linux => Some(Self::Linux),
            _ => None,
        }
    }
    fn local() -> Option<Self> {
        if !cfg!(target_arch = "x86_64") {
            return None;
        }
        if cfg!(windows) {
            Some(Self::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else {
            None
        }
    }
    fn platform(self) -> &'static str {
        match self {
            Self::Windows => "windows-x86_64",
            Self::Linux => "linux-x86_64",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Windows => "bfg.exe",
            Self::Linux => "bfg",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    manifest: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    platform: String,
    version: String,
    files: std::collections::BTreeMap<String, File>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    bytes: usize,
    sha256: String,
}

impl Header {
    fn check(&self, target: Target, version: Version) -> Result<File> {
        let key = PublicKey::from_openssh(SIGNER).map_err(|_| Error::Untrusted)?;
        let signature = SshSig::from_pem(&self.signature).map_err(|_| Error::Untrusted)?;
        key.verify("zeroagent-release", self.manifest.as_bytes(), &signature)
            .map_err(|_| Error::Untrusted)?;
        let mut m: Manifest = serde_json::from_str(&self.manifest).map_err(|_| Error::Untrusted)?;
        let [a, b, c] = version;
        let file = m.files.remove(target.name()).ok_or(Error::Untrusted)?;
        if m.format != "zeroagent-release-v1"
            || m.platform != target.platform()
            || m.version != format!("{a}.{b}.{c}")
            || !(1..=MAX).contains(&file.bytes)
        {
            return Err(Error::Untrusted);
        }
        Ok(file)
    }
}

/// Only a signed package for the selected OS and exact target version can
/// yield executable bytes. Recheck the staged file before any path switch.
pub struct Verified {
    program: Vec<u8>,
    checksum: String,
    version: Version,
}
impl Verified {
    fn new(info: File, program: Vec<u8>, version: Version) -> Result<Self> {
        if program.len() != info.bytes || format!("{:x}", Sha256::digest(&program)) != info.sha256 {
            return Err(Error::Untrusted);
        }
        Ok(Self {
            program,
            checksum: info.sha256,
            version,
        })
    }
    pub fn version(&self) -> Version {
        self.version
    }
    pub fn bytes(&self) -> &[u8] {
        &self.program
    }
    pub fn matches(&self, path: &Path) -> bool {
        use std::io::Read;
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let mut hash = Sha256::new();
        std::io::copy(&mut file.take(MAX as u64 + 1), &mut hash)
            .is_ok_and(|n| n == self.program.len() as u64)
            && format!("{:x}", hash.finalize()) == self.checksum
    }
}

/// The two independently signed programs in the UI update. The stream
/// supplies no paths. Sizes are authenticated before allocating either binary.
pub struct Distribution {
    native: (Header, Verified),
    other: (Target, Header, Verified),
}

impl Distribution {
    pub fn from_reader(mut stream: impl std::io::Read, version: Version) -> Result<Self> {
        fn header(r: &mut impl std::io::Read) -> Result<String> {
            let mut size = [0; 2];
            r.read_exact(&mut size).map_err(|_| Error::Untrusted)?;
            let n = usize::from(u16::from_be_bytes(size));
            if !(1..=6144).contains(&n) {
                return Err(Error::Untrusted);
            }
            let mut buf = vec![0; n];
            r.read_exact(&mut buf).map_err(|_| Error::Untrusted)?;
            String::from_utf8(buf).map_err(|_| Error::Untrusted)
        }
        let mut magic = [0; 4];
        stream
            .read_exact(&mut magic)
            .map_err(|_| Error::Untrusted)?;
        if magic != *b"BFG1" || version <= current() {
            return Err(Error::Untrusted);
        }
        let mut read_one = |target| -> Result<(Header, Verified)> {
            let h = Header {
                manifest: header(&mut stream)?,
                signature: header(&mut stream)?,
            };
            let info = h.check(target, version)?;
            let mut bytes = vec![0; info.bytes];
            stream
                .read_exact(&mut bytes)
                .map_err(|_| Error::Untrusted)?;
            Ok((h, Verified::new(info, bytes, version)?))
        };
        let linux = read_one(Target::Linux)?;
        let windows = read_one(Target::Windows)?;
        if !matches!(stream.read(&mut [0]), Ok(0)) {
            return Err(Error::Untrusted);
        }
        let (native, (t, (h, v))) = match Target::local().ok_or(Error::Storage)? {
            Target::Linux => (linux, (Target::Windows, windows)),
            Target::Windows => (windows, (Target::Linux, linux)),
        };
        Ok(Self {
            native,
            other: (t, h, v),
        })
    }

    pub fn program(&self) -> &Verified {
        &self.native.1
    }

    /// The caller creates a private, empty directory next to the executable.
    pub fn write_to(&self, dir: &Path) -> std::io::Result<()> {
        fn save(
            path: &Path,
            target: Target,
            h: &Header,
            program: &Verified,
        ) -> std::io::Result<()> {
            use std::{fs, io::Write};
            for (name, bytes) in [
                ("release.json", h.manifest.as_bytes()),
                ("release.json.sig", h.signature.as_bytes()),
                (target.name(), program.bytes()),
            ] {
                let mut file = fs::File::create_new(path.join(name))?;
                file.write_all(bytes)?;
                file.sync_all()?;
            }
            Ok(())
        }
        let (t, h, v) = &self.other;
        let paired = dir.join("operator-updates").join(t.platform());
        std::fs::create_dir(dir.join("operator-updates"))?;
        std::fs::create_dir(&paired)?;
        save(&paired, *t, h, v)?;
        save(
            dir,
            Target::local().expect("checked on construction"),
            &self.native.0,
            &self.native.1,
        )
    }
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    use std::{fs, io::Read};
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Storage)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(Error::Storage);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| Error::Storage)?;
    if bytes.len() != meta.len() as usize {
        return Err(Error::Changed);
    }
    Ok(bytes)
}

fn package(dir: &Path, target: Target) -> Result<(Header, Verified)> {
    let text =
        |name: &str| String::from_utf8(read(&dir.join(name), 6144)?).map_err(|_| Error::Untrusted);
    let header = Header {
        manifest: text("release.json")?,
        signature: text("release.json.sig")?,
    };
    let info = header.check(target, current())?;
    let program = Verified::new(info, read(&dir.join(target.name()), MAX)?, current())?;
    Ok((header, program))
}

fn find_at(home: &Path, exe: &Path, target: Target) -> Result<(Header, Verified)> {
    let staged = home.join("operator-updates").join(target.platform());
    let dir = exe.parent().ok_or(Error::Storage)?;
    // A standalone upgrade keeps its signed distribution under versions/.
    // A stale manual override must not shadow a valid current distribution.
    // Every candidate independently requires the pinned signature, exact
    // version, target and executable digest. Never mix files across roots.
    let installed = dir.join("versions").join(env!("CARGO_PKG_VERSION"));
    let location = |base: &Path| {
        if Target::local() == Some(target) {
            base.to_owned()
        } else {
            base.join("operator-updates").join(target.platform())
        }
    };
    let mut error = Error::Storage;
    for candidate in [staged, location(&installed), location(dir)] {
        if candidate
            .join("release.json")
            .try_exists()
            .map_err(|_| Error::Storage)?
        {
            match package(&candidate, target) {
                Ok(verified) => return Ok(verified),
                Err(e) => error = e,
            }
        }
    }
    Err(error)
}

pub(crate) async fn serve(channel: &mut Channel, home: &Path, target: Target) -> Result<()> {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    // Let a burst of reconnecting nodes share two transfers without making
    // the third worker fail immediately. Keep time for its 8s header deadline.
    let _slot = tokio::time::timeout(Duration::from_secs(4), CAPACITY.acquire())
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Job)?;
    let home = home.to_owned();
    let (header, package) = tokio::task::spawn_blocking(move || {
        let exe = std::env::current_exe().map_err(|_| Error::Storage)?;
        find_at(&home, &exe, target)
    })
    .await
    .map_err(|_| Error::Storage)??;
    tokio::time::timeout(Duration::from_secs(180), async {
        channel.send(&header).await?;
        channel.send_program(package.bytes()).await
    })
    .await
    .map_err(|_| Error::Timeout)?
}

pub(crate) async fn receive(channel: &mut Channel, version: Version) -> Result<Verified> {
    let target = Target::local().ok_or(Error::Protocol)?;
    let header: Header = channel.recv().await?;
    let info = header.check(target, version)?;
    let bytes = tokio::time::timeout(
        Duration::from_secs(180),
        channel.receive_program(info.bytes),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    Verified::new(info, bytes, version)
}

#[cfg(test)]
mod tests;
