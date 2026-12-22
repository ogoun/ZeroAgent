//! Fixed platform checks after host verification and login, before any write.
use super::{Failure, Host, Result};
use russh::{ChannelMsg, client};
use tokio::io::AsyncRead;

static LINUX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/linux-x86_64.gz"));

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Target {
    Windows,
    Linux,
}

impl Target {
    pub fn file(self) -> &'static str {
        match self {
            Self::Linux => "ZeroAgent-Operator/bfg",
            Self::Windows => "ZeroAgent-Operator/bfg.exe",
        }
    }

    pub fn executable(self) -> &'static str {
        match self {
            Self::Linux => "./ZeroAgent-Operator/bfg",
            Self::Windows => r".\ZeroAgent-Operator\bfg.exe",
        }
    }

    pub async fn source(self) -> Result<(Box<dyn AsyncRead + Unpin + Send>, u64)> {
        if cfg!(target_arch = "x86_64")
            && match self {
                Self::Linux => cfg!(target_os = "linux"),
                Self::Windows => cfg!(windows),
            }
        {
            let path = std::env::current_exe().map_err(|_| Failure::Transfer)?;
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|_| Failure::Transfer)?;
            let size = file.metadata().await.map_err(|_| Failure::Transfer)?.len();
            return Ok((Box::new(file), size));
        }
        if self == Self::Linux && !LINUX.is_empty() {
            let bytes = tokio::task::spawn_blocking(|| {
                use std::io::Read;
                let mut out = Vec::new();
                flate2::read::GzDecoder::new(LINUX)
                    .take(512 * 1024 * 1024 + 1)
                    .read_to_end(&mut out)?;
                Ok::<_, std::io::Error>(out)
            })
            .await
            .map_err(|_| Failure::Transfer)?
            .map_err(|_| Failure::Transfer)?;
            let size = bytes.len() as u64;
            return Ok((Box::new(std::io::Cursor::new(bytes)), size));
        }
        Err(Failure::Platform)
    }
}

async fn identify(ssh: &client::Handle<Host>, command: &'static str) -> Option<Vec<u8>> {
    let mut ch = ssh.channel_open_session().await.ok()?;
    ch.exec(true, command).await.ok()?;
    let mut result = Vec::new();
    let mut count = 0;
    while let Some(event) = ch.wait().await {
        match event {
            ChannelMsg::Data { data } => {
                count += data.len();
                result.extend_from_slice(&data)
            }
            ChannelMsg::ExtendedData { data, .. } => count += data.len(),
            ChannelMsg::ExitStatus { exit_status: 0 } => return Some(result),
            ChannelMsg::Success | ChannelMsg::Eof | ChannelMsg::WindowAdjusted { .. } => (),
            _ => return None,
        }
        if count > 4096 {
            return None;
        }
    }
    None
}

pub(super) async fn detect(ssh: &client::Handle<Host>) -> Result<Target> {
    if let Some(os) = identify(ssh, "uname -sm").await {
        return match os.trim_ascii() {
            b"Linux x86_64" => Ok(Target::Linux),
            _ => Err(Failure::Platform),
        };
    }
    if identify(ssh, "cmd.exe /d /c echo %PROCESSOR_ARCHITECTURE%")
        .await
        .is_some_and(|s| s.trim_ascii().eq_ignore_ascii_case(b"AMD64"))
    {
        return Ok(Target::Windows);
    }
    Err(Failure::Platform)
}
