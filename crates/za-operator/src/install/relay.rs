//! Only fixed service operations. No paths, commands or secrets in SSH argv
//! come from the browser. Reuse the Operator's verified login and binary.
use super::*;

const FOLDER: &str = "ZeroAgent-Relay";
const CONFIG: &str = "ZeroAgent-Relay/relay.json";
const TLS_CACHE: &str = "ZeroAgent-Relay/relay-tls";

fn cache_entry(name: &str) -> bool {
    matches!(
        name,
        "account.json" | "account.lock" | "server.pem" | "server.lock"
    )
}
async fn remove_tls_cache(fs: &SftpSession) -> Result<()> {
    if !fs
        .try_exists(TLS_CACHE)
        .await
        .map_err(|_| Failure::Directory)?
    {
        return Ok(());
    }
    if !fs
        .symlink_metadata(TLS_CACHE)
        .await
        .map_err(|_| Failure::Directory)?
        .is_dir()
    {
        return Err(Failure::Directory);
    }
    let mut files = Vec::new();
    for entry in fs
        .read_dir(TLS_CACHE)
        .await
        .map_err(|_| Failure::Directory)?
    {
        let name = entry.file_name();
        if !entry.file_type().is_file() || !cache_entry(&name) {
            return Err(Failure::Directory);
        }
        files.push(entry.path());
    }
    for file in files {
        fs.remove_file(file).await.map_err(|_| Failure::Transfer)?;
    }
    fs.remove_dir(TLS_CACHE)
        .await
        .map_err(|_| Failure::Directory)
}
fn listen(address: SocketAddr) -> SocketAddr {
    if address.is_ipv4() {
        "0.0.0.0:443".parse().unwrap()
    } else {
        "[::]:443".parse().unwrap()
    }
}
pub async fn inspect(address: SocketAddr) -> Result<String> {
    preview(address, listen(address)).await.map(|p| p.1)
}
#[derive(Clone, Copy)]
enum Change {
    Install,
    Upgrade,
    Remove,
}
async fn execute(ssh: &client::Handle<Host>, os: Target, change: Change) -> Result<()> {
    let command = match (os, change) {
        (Target::Linux, Change::Upgrade) => include_str!("relay-update.sh"),
        (Target::Windows, Change::Upgrade) => include_str!("relay-update.ps1"),
        (Target::Linux, Change::Install) => include_str!("relay-start.sh"),
        (Target::Linux, Change::Remove) => include_str!("relay-stop.sh"),
        (Target::Windows, Change::Install) => include_str!("relay-start.ps1"),
        (Target::Windows, Change::Remove) => include_str!("relay-stop.ps1"),
    };
    let mut ch = ssh
        .channel_open_session()
        .await
        .map_err(|_| Failure::Autostart)?;
    let shell = match os {
        Target::Linux => "sh -s",
        Target::Windows => "powershell.exe -NoProfile -NonInteractive -Command -",
    };
    ch.exec(true, shell).await.map_err(|_| Failure::Autostart)?;
    let mut script = command.replace("\r\n", "\n");
    if matches!(os, Target::Windows) {
        // -Command - needs a blank line to execute a multiline block on stdin.
        // Each successful script exits explicitly.
        script.push_str("\nexit 1\n");
    }
    ch.data(script.as_bytes())
        .await
        .map_err(|_| Failure::Autostart)?;
    ch.eof().await.map_err(|_| Failure::Autostart)?;
    let mut n = 0;
    while let Some(event) = ch.wait().await {
        match event {
            ChannelMsg::ExitStatus { exit_status: 0 } => return Ok(()),
            ChannelMsg::ExitStatus { .. } => break,
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                n += data.len();
                if n > 16384 {
                    break;
                }
            }
            _ => (),
        }
    }
    Err(Failure::Autostart)
}
async fn apply(login: Login, key: &str, config: Option<&[u8]>, change: Change) -> Result<()> {
    let address = login.address();
    let bind = listen(address);
    let (callback, pin) = preview(address, bind).await?;
    if pin != login.fingerprint() {
        return Err(Failure::Connect);
    }
    let ssh = login.connect(bind, callback).await?;
    let os = platform::detect(&ssh).await?;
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
    let exe = match os {
        Target::Linux => "ZeroAgent-Relay/bfg",
        Target::Windows => "ZeroAgent-Relay/bfg.exe",
    };
    if let Some(data) = config {
        let source = os.source().await?;
        fs.create_dir(FOLDER)
            .await
            .map_err(|_| Failure::Directory)?;
        let mut executable = false;
        let mut settings = false;
        let put = async {
            upload(&fs, os, source, &mut executable, FOLDER, exe).await?;
            upload(
                &fs,
                os,
                (
                    Box::new(std::io::Cursor::new(data.to_vec())),
                    data.len() as u64,
                ),
                &mut settings,
                FOLDER,
                CONFIG,
            )
            .await
        }
        .await;
        if let Err(e) = put {
            if settings {
                let _ = fs.remove_file(CONFIG).await;
            }
            if executable {
                let _ = fs.remove_file(exe).await;
            }
            let _ = fs.remove_dir(FOLDER).await;
            return Err(e);
        }
        execute(&ssh, os, Change::Install).await
    } else {
        // Never stop an unrelated installation under a reused hostname.
        if !fs.symlink_metadata(FOLDER).await.is_ok_and(|m| m.is_dir())
            || !fs
                .symlink_metadata(CONFIG)
                .await
                .is_ok_and(|m| m.is_regular())
        {
            return Err(Failure::Directory);
        }
        let mut data = Vec::new();
        fs.open(CONFIG)
            .await
            .map_err(|_| Failure::Transfer)?
            .take(8193)
            .read_to_end(&mut data)
            .await
            .map_err(|_| Failure::Transfer)?;
        let config: serde_json::Value =
            serde_json::from_slice(&data).map_err(|_| Failure::Input)?;
        if data.len() > 8192
            || key.len() != 64
            || config.get("key").and_then(|v| v.as_str()) != Some(key)
        {
            return Err(Failure::Input);
        }
        if matches!(change, Change::Upgrade) {
            if !fs.symlink_metadata(exe).await.is_ok_and(|m| m.is_regular()) {
                return Err(Failure::Directory);
            }
            let next = match os {
                Target::Linux => "ZeroAgent-Relay/bfg.next",
                Target::Windows => "ZeroAgent-Relay/bfg.next.exe",
            };
            let mut created = false;
            let result = async {
                upload(&fs, os, os.source().await?, &mut created, FOLDER, next).await?;
                execute(&ssh, os, change).await
            }
            .await;
            if created && result.is_err() {
                let _ = fs.remove_file(next).await;
            }
            return result;
        }
        execute(&ssh, os, Change::Remove).await?;
        if config.get("auto_tls").and_then(|v| v.as_bool()) == Some(true) {
            remove_tls_cache(&fs).await?;
        }
        fs.remove_file(CONFIG)
            .await
            .map_err(|_| Failure::Transfer)?;
        fs.remove_file(exe).await.map_err(|_| Failure::Transfer)?;
        fs.remove_dir(FOLDER).await.map_err(|_| Failure::Directory)
    }
}
pub async fn deploy(login: Login, config: &[u8]) -> Result<()> {
    if config.len() > 8192 {
        return Err(Failure::Input);
    }
    tokio::time::timeout(
        Duration::from_secs(300),
        apply(login, "", Some(config), Change::Install),
    )
    .await
    .map_err(|_| Failure::Timeout)?
}
pub async fn upgrade(login: Login, key: &str) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(300),
        apply(login, key, None, Change::Upgrade),
    )
    .await
    .map_err(|_| Failure::Timeout)?
}
pub async fn uninstall(login: Login, key: &str) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(60),
        apply(login, key, None, Change::Remove),
    )
    .await
    .map_err(|_| Failure::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::cache_entry;

    #[test]
    fn relay_uninstall_only_accepts_generated_cache_names() {
        for file in ["server.pem", "server.lock", "account.json", "account.lock"] {
            assert!(cache_entry(file));
            assert!(!cache_entry(&format!("../{file}")));
            assert!(!cache_entry(&format!("{file}.bak")));
        }
        assert!(!cache_entry("relay.json"));
    }
}
