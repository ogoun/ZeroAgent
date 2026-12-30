//! Single-host, owner-initiated installation. The public interface cannot
//! select a local file, remote path, executable, shell text or SSH options.
mod boot;
pub use boot::BootIssue;
mod connection;
mod platform;
pub mod relay;
use connection::Host;
pub use connection::preview;
use platform::Target;
use russh::{
    ChannelMsg, client,
    keys::{PrivateKeyWithHashAlg, decode_secret_key},
};
use russh_sftp::{
    client::SftpSession,
    protocol::{FileAttributes, OpenFlags},
};
use serde::Deserialize;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroize;

const DIR: &str = "ZeroAgent-Operator";
const SETUP: &str = "ZeroAgent-Operator-Setup";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    address: SocketAddr,
    login: String,
    fingerprint: String,
    password: Option<String>,
    key: Option<String>,
    passphrase: Option<String>,
}
impl Drop for Login {
    fn drop(&mut self) {
        self.login.zeroize();
        self.password.zeroize();
        self.key.zeroize();
        self.passphrase.zeroize();
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Failure {
    #[error("Проверьте IP, порт, имя пользователя, отпечаток SHA256 и способ входа.")]
    Input,
    #[error("Проверьте адрес приёма. Для локальной сети включите приём на 0.0.0.0:7744.")]
    Address,
    #[error("Нет подходящей сборки для ОС и архитектуры узла. Используйте приглашение.")]
    Platform,
    #[error("Проверьте закрытый ключ Ed25519 и пароль к нему.")]
    Key,
    #[error("Нет защищённого соединения. Проверьте адрес и отпечаток ключа хоста Ed25519.")]
    Connect,
    #[error("Узел отклонил вход по SSH.")]
    Auth,
    #[error("Для установки требуется доступ по SFTP.")]
    Sftp,
    #[error("Не удалось создать каталог ZeroAgent-Operator. Существующий каталог не заменяется.")]
    Directory,
    #[error("Передача или проверка файла не завершена. Проверьте каталог ZeroAgent-Operator.")]
    Transfer,
    #[error("Время установки истекло. Проверьте узел перед повтором.")]
    Timeout,
    #[error(
        "Автозапуск недоступен. Проверьте systemd пользователя и право на linger в Linux или Планировщик заданий и права на запуск при загрузке в Windows."
    )]
    Autostart,
    #[error(transparent)]
    Boot(BootIssue),
}
type Result<T> = std::result::Result<T, Failure>;

impl Login {
    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    fn valid(&self) -> bool {
        let user = self.login.as_bytes();
        let fingerprint = self.fingerprint.strip_prefix("SHA256:");
        !self.address.ip().is_unspecified()
            && !self.address.ip().is_multicast()
            && self.address.port() != 0
            && !user.is_empty()
            && user.len() <= 128
            && !self.login.chars().any(char::is_control)
            && fingerprint.is_some_and(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
            })
            && match (&self.password, &self.key, &self.passphrase) {
                (Some(p), None, None) => !p.is_empty() && p.len() <= 1024,
                (None, Some(k), p) => {
                    k.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
                        && k.len() <= 16384
                        && p.as_ref().is_none_or(|v| v.len() <= 1024)
                }
                _ => false,
            }
    }

    async fn connect(
        mut self,
        listen: SocketAddr,
        expected: SocketAddr,
    ) -> Result<client::Handle<Host>> {
        if !self.valid() {
            return Err(Failure::Input);
        }
        let mut ssh =
            connection::verified(self.address, listen, expected, self.fingerprint.clone()).await?;
        let user = std::mem::take(&mut self.login);
        let auth = if let Some(password) = self.password.take() {
            ssh.authenticate_password(user, password).await
        } else {
            let private = decode_secret_key(
                self.key.as_deref().ok_or(Failure::Input)?,
                self.passphrase.as_deref(),
            )
            .map_err(|_| Failure::Key)?;
            if private.algorithm() != russh::keys::Algorithm::Ed25519 {
                return Err(Failure::Key);
            }
            ssh.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(private), None))
                .await
        };
        if !auth.is_ok_and(|r| r.success()) {
            return Err(Failure::Auth);
        }
        Ok(ssh)
    }
}

async fn upload(
    fs: &SftpSession,
    target: Target,
    source: (Box<dyn tokio::io::AsyncRead + Unpin + Send>, u64),
    created: &mut bool,
    dir: &str,
    file_name: &str,
) -> Result<()> {
    let (mut source, size) = source;
    if !(1..=512 * 1024 * 1024).contains(&size) {
        return Err(Failure::Transfer);
    }
    let mut mode = FileAttributes::empty();
    mode.permissions = Some(0o700);
    if target == Target::Linux {
        fs.set_metadata(dir, mode.clone())
            .await
            .map_err(|_| Failure::Transfer)?;
    }
    let mut target = fs
        .open_with_flags_and_attributes(
            file_name,
            OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
            mode,
        )
        .await
        .map_err(|_| Failure::Transfer)?;
    *created = true;
    let mut buffer = vec![0u8; 65536];
    let mut expected = blake3::Hasher::new();
    let mut sent = 0;
    while sent < size {
        let n = source
            .read(&mut buffer)
            .await
            .map_err(|_| Failure::Transfer)?;
        if n == 0 || sent + n as u64 > size {
            return Err(Failure::Transfer);
        }
        expected.update(&buffer[..n]);
        target
            .write_all(&buffer[..n])
            .await
            .map_err(|_| Failure::Transfer)?;
        sent += n as u64;
    }
    target.flush().await.map_err(|_| Failure::Transfer)?;
    target.close().await.map_err(|_| Failure::Transfer)?;
    let file = fs.open(file_name).await.map_err(|_| Failure::Transfer)?;
    let mut read = file.take(size + 1);
    let mut received = 0;
    let mut actual = blake3::Hasher::new();
    loop {
        let n = read
            .read(&mut buffer)
            .await
            .map_err(|_| Failure::Transfer)?;
        if n == 0 {
            break;
        }
        actual.update(&buffer[..n]);
        received += n as u64;
    }
    if received != size || actual.finalize() != expected.finalize() {
        return Err(Failure::Transfer);
    }
    Ok(())
}

// The only remote command enrolls this host and starts the unprivileged
// Operator under the authenticated account, with no optional job permissions.
async fn enroll(
    ssh: &client::Handle<Host>,
    target: Target,
    agent: SocketAddr,
    invite: &str,
    replace: bool,
) -> Result<()> {
    let mut ch = ssh
        .channel_open_session()
        .await
        .map_err(|_| Failure::Boot(BootIssue::SshExec))?;
    let executable = target
        .executable()
        .replace(DIR, if replace { SETUP } else { DIR });
    let mode = if replace { " --replace" } else { "" };
    ch.exec(
        true,
        format!("{executable} operator join --agent {agent} --autostart{mode}"),
    )
    .await
    .map_err(|_| Failure::Boot(BootIssue::SshExec))?;
    loop {
        match ch.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::WindowAdjusted { .. }) => continue,
            _ => return Err(Failure::Boot(BootIssue::SshExec)),
        }
    }
    ch.data(invite.as_bytes())
        .await
        .map_err(|_| Failure::Boot(BootIssue::SshClosed))?;
    ch.eof()
        .await
        .map_err(|_| Failure::Boot(BootIssue::SshClosed))?;
    let mut output = Vec::new();
    while let Some(event) = ch.wait().await {
        match event {
            ChannelMsg::ExitStatus { exit_status: 0 } if boot_ack(&output) => return Ok(()),
            ChannelMsg::ExitStatus { exit_status } => {
                return Err(boot::failure(&output, exit_status));
            }
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                if output.len() + data.len() > 8192 {
                    return Err(Failure::Boot(BootIssue::NoAck));
                }
                output.extend_from_slice(&data);
            }
            ChannelMsg::Eof | ChannelMsg::WindowAdjusted { .. } => {}
            ChannelMsg::ExitSignal { .. } => return Err(Failure::Boot(BootIssue::Launch)),
            _ => break,
        }
    }
    Err(Failure::Boot(BootIssue::SshClosed))
}

fn boot_ack(data: &[u8]) -> bool {
    data.split(|&v| v == b'\n')
        .any(|line| line.trim_ascii() == b"BFG_BOOT_ENABLED")
}

pub struct Installed {
    pub linux: bool,
    pub autostart: bool,
}

pub async fn install(
    login: Login,
    listen: SocketAddr,
    agent: SocketAddr,
    invite: &str,
    registered: impl FnOnce() -> bool,
) -> Result<Installed> {
    if agent.ip().is_unspecified()
        || agent.ip().is_multicast()
        || agent.port() == 0
        || (agent.ip().is_loopback() && !login.address.ip().is_loopback())
    {
        return Err(Failure::Input);
    }
    let (ssh, fs, target, source, replace) = tokio::time::timeout(Duration::from_secs(35), async {
        let ssh = login.connect(listen, agent).await?;
        let target = platform::detect(&ssh).await?;
        let source = target.source().await?;
        let ch = ssh
            .channel_open_session()
            .await
            .map_err(|_| Failure::Sftp)?;
        ch.request_subsystem(true, "sftp")
            .await
            .map_err(|_| Failure::Sftp)?;
        let fs = SftpSession::new(ch.into_stream())
            .await
            .map_err(|_| Failure::Sftp)?;
        let repair = invite.starts_with("repair1.");
        let replace = if fs.symlink_metadata(DIR).await.is_ok_and(|m| m.is_dir()) {
            if fs
                .read_dir(DIR)
                .await
                .map_err(|_| Failure::Directory)?
                .next()
                .is_none()
            {
                if repair {
                    return Err(Failure::Boot(BootIssue::Ownership));
                }
                // An interrupted upload may have left an empty folder.
                fs.remove_dir(DIR).await.map_err(|_| Failure::Directory)?;
                false
            } else {
                if !fs
                    .symlink_metadata(target.file())
                    .await
                    .is_ok_and(|m| m.is_regular())
                {
                    return Err(Failure::Directory);
                }
                true
            }
        } else {
            if repair {
                return Err(Failure::Boot(BootIssue::Ownership));
            }
            false
        };
        fs.create_dir(if replace { SETUP } else { DIR })
            .await
            .map_err(|_| Failure::Directory)?;
        Ok((ssh, fs, target, source, replace))
    })
    .await
    .map_err(|_| Failure::Timeout)??;
    let mut created = false;
    let mut joining = false;
    let dir = if replace { SETUP } else { DIR };
    let file = target.file().replace(DIR, dir);
    let result = tokio::time::timeout(Duration::from_secs(300), async {
        upload(&fs, target, source, &mut created, dir, &file).await?;
        joining = true;
        enroll(&ssh, target, agent, invite, replace).await
    })
    .await
    .unwrap_or(Err(Failure::Timeout));
    // A lost SSH acknowledgement must not remove a working installation.
    // Conversely, exit status alone is not proof of registration.
    let success = joining && (!replace || result.is_ok()) && registered();
    if replace || !success {
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            if created {
                let _ = fs.remove_file(file).await;
            }
            let _ = fs.remove_dir(dir).await;
        })
        .await;
    }
    if success {
        drop(fs);
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            let _ = ssh
                .disconnect(russh::Disconnect::ByApplication, "", "")
                .await;
            let _ = ssh.await;
        })
        .await;
        return Ok(Installed {
            linux: target == Target::Linux,
            autostart: result.is_ok(),
        });
    }
    Err(result.err().unwrap_or(Failure::Boot(BootIssue::NotSeen)))
}
