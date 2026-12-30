//! Вход принадлежит отдельному профилю bfg. Из настроек основного Codex
//! используются только сетевые параметры. Секреты доступны одному эндпоинту.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::oneshot;
use za_jail::{CommandSpec, DirectRunner, EnvMode, Exit, Runner};
use za_llm::{EndpointId, Secret, http::CodexSession};
use za_secrets::MaskCell;

use crate::models::CommandError::{self, Subscription};
use std::sync::Arc;
mod refresh;
pub(crate) mod setup;

const NETWORK: CommandError = Subscription(
    "нужен HTTP-прокси HTTPS_PROXY в ~/.codex/.env и только локальные исключения NO_PROXY",
);
const LOGIN: CommandError =
    Subscription("выполните bfg models login для отдельного профиля ZeroAgent");
const PROXY: CommandError = Subscription("не удалось запустить отдельный zam proxy serve");
const PROFILE: CommandError = Subscription("небезопасный путь к отдельному профилю ZeroAgent");

struct Network {
    https: String,
    http: String,
}

impl Network {
    fn parse(text: &str) -> Result<Self, CommandError> {
        let mut https = None;
        let mut http = None;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((name, value)) = line.trim().trim_start_matches("export ").split_once('=')
            else {
                continue;
            };
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            let dst = match name.trim().to_ascii_uppercase().as_str() {
                "HTTP_PROXY" => &mut http,
                "HTTPS_PROXY" => &mut https,
                "NO_PROXY" => {
                    if value.split(',').any(|s| {
                        !matches!(s.trim(), "" | "localhost" | "127.0.0.1" | "::1" | "[::1]")
                    }) {
                        return Err(NETWORK);
                    }
                    continue;
                }
                _ => continue,
            };
            let uri = url::Url::parse(value).map_err(|_| NETWORK)?;
            if uri.scheme() != "http"
                || uri.host().is_none()
                || uri.query().is_some()
                || uri.fragment().is_some()
                || uri.path() != "/"
                || value.chars().any(|c| c.is_control() || c.is_whitespace())
                || dst.is_some()
            {
                return Err(NETWORK);
            }
            *dst = Some(value.to_owned());
        }
        let https = https.ok_or(NETWORK)?;
        Ok(Self {
            http: http.unwrap_or_else(|| https.clone()),
            https,
        })
    }

    fn inherited() -> Result<Self, CommandError> {
        let path = crate::home::user_home().ok_or(NETWORK)?.join(".codex/.env");
        Self::parse(&fs::read_to_string(path).map_err(|_| NETWORK)?)
    }

    fn load(home: &Path) -> Result<Self, CommandError> {
        setup::network(home).map_err(|_| NETWORK)
    }

    fn executable(name: &str) -> Option<PathBuf> {
        // Не искать в рабочем каталоге, даже при запуске из чужого проекта на Windows.
        let path = env::var_os("PATH").unwrap_or_default();
        env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
            .find(|p| p.is_file())
    }

    fn command(
        &self,
        name: &str,
        dir: &Path,
        timeout: Duration,
    ) -> Result<CommandSpec, CommandError> {
        let executable = Self::executable(name).ok_or(Subscription("в PATH нужны codex и zam"))?;
        let mut cmd = CommandSpec::new(executable, dir, timeout);
        cmd.env_mode = EnvMode::Clear;
        cmd.capture_limit = 0;
        cmd.tmp_dir = Some(dir.to_owned());
        for key in [
            "APPDATA",
            "LOCALAPPDATA",
            "USERPROFILE",
            "HOME",
            "LANG",
            "DISPLAY",
            "XAUTHORITY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "WAYLAND_DISPLAY",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env_set.push((key.into(), value));
            }
        }
        if !self.https.is_empty() {
            cmd.env_set.extend([
                ("HTTPS_PROXY".into(), self.https.clone().into()),
                ("HTTP_PROXY".into(), self.http.clone().into()),
            ]);
        }
        cmd.env_set.extend([
            ("NO_PROXY".into(), "localhost,127.0.0.1,::1".into()),
            ("CODEX_HOME".into(), dir.into()),
        ]);
        Ok(cmd)
    }
}

fn private_directory(path: &Path) -> std::io::Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn profile(home: &Path, create: bool) -> Result<PathBuf, CommandError> {
    if !home.is_absolute() {
        return Err(PROFILE);
    }
    let dir = home.join("chatgpt");
    if create && !dir.exists() {
        fs::create_dir_all(home).map_err(|_| PROFILE)?;
        private_directory(&dir).map_err(|_| PROFILE)?;
    }
    if !dir.is_dir() {
        return Err(LOGIN);
    }
    let real = dir.canonicalize().map_err(|_| PROFILE)?;
    if real.parent() != Some(home.canonicalize().map_err(|_| PROFILE)?.as_path())
        || dir.is_symlink()
        || dir.join("auth.json").is_symlink()
    {
        return Err(PROFILE);
    }
    Ok(dir)
}

/// Стандартный вход в браузере и локальный callback остаются у установленного CLI.
pub async fn login(home: &Path) -> Result<ExitCode, CommandError> {
    let net = Network::load(home)?;
    let dir = profile(home, true)?;
    let _guard = refresh::lock(&dir)
        .await
        .ok_or(Subscription("вход для этого профиля уже выполняется"))?;
    let mut cmd = net.command("codex", &dir, Duration::from_secs(600))?;
    cmd.args = ["login", "-c", "cli_auth_credentials_store=\"file\""]
        .map(Into::into)
        .into();
    // Не выводить одноразовый URL или сырые сообщения клиента в журнал bfg.
    eprintln!("Завершите вход в ChatGPT в открывшемся браузере.");
    let result = DirectRunner.run(cmd).await.map_err(|_| LOGIN)?;
    if result.exit != Exit::Code(0) {
        return Err(LOGIN);
    }
    tokens(&dir)?;
    eprintln!("Вход в ChatGPT для ZeroAgent выполнен.");
    Ok(ExitCode::SUCCESS)
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    account_id: String,
}

fn tokens(dir: &Path) -> Result<Tokens, CommandError> {
    #[derive(Deserialize)]
    struct Account {
        auth_mode: String,
        tokens: Tokens,
    }
    let file = dir.join("auth.json");
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024) {
        return Err(LOGIN);
    }
    let account: Account =
        serde_json::from_slice(&fs::read(file).map_err(|_| LOGIN)?).map_err(|_| LOGIN)?;
    if account.auth_mode != "chatgpt"
        || [&account.tokens.account_id, &account.tokens.access_token]
            .iter()
            .any(|v| v.is_empty() || !v.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(LOGIN);
    }
    Ok(account.tokens)
}

struct Proxy {
    dir: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // Только созданный нами одноразовый каталог, без профиля и данных входа.
        if self
            .dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("zam-"))
        {
            // После закрытия Job Object Windows может ещё держать каталог.
            // Повторяем только для своего пути, подмену ссылкой не обходим.
            for delay in [0, 5, 10, 20, 40, 80, 160] {
                if delay > 0 {
                    std::thread::sleep(Duration::from_millis(delay));
                }
                if self.dir.is_symlink() {
                    break;
                }
                match fs::remove_dir_all(&self.dir) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(_) if cfg!(windows) => continue,
                    Err(_) => break,
                }
            }
        }
    }
}

impl Proxy {
    async fn start(home: &Path, net: &Network) -> Result<(Self, u16, String), CommandError> {
        let dir = home.join(format!("zam-{}", uuid::Uuid::now_v7()));
        private_directory(&dir).map_err(|_| PROXY)?;
        let (stop, cancelled) = oneshot::channel();
        let mut guard = Self {
            dir: dir.clone(),
            stop: Some(stop),
            worker: None,
        };
        let mut cmd = net.command("zam", &dir, Duration::MAX)?;
        cmd.env_set.extend([
            ("USERPROFILE".into(), dir.clone().into()),
            ("HOME".into(), dir.clone().into()),
        ]);
        cmd.args = ["proxy", "serve", "--port", "0"].map(Into::into).into();
        // Drop может выполняться в однопоточном runtime агента. Отдельный поток
        // завершает future Runner и закрывает дерево до удаления рабочего каталога.
        let worker = std::thread::Builder::new()
            .name("bfg-zam".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(async move {
                        tokio::select! {
                            _ = cancelled => (),
                            _ = DirectRunner.run(cmd) => (),
                        }
                    });
                }
            })
            .map_err(|_| PROXY)?;
        guard.worker = Some(worker);
        // ZAM атомарно публикует run.json после захвата порта. Каталог новый.
        #[derive(Deserialize)]
        struct Ready {
            port: u16,
        }
        let root = dir.join(".zeroaimemory/proxy");
        let run = root.join("run.json");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !run.is_file() {
            if Instant::now() >= deadline || guard.worker.as_ref().is_none_or(|w| w.is_finished()) {
                return Err(PROXY);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let Ready { port } =
            serde_json::from_slice(&fs::read(run).map_err(|_| PROXY)?).map_err(|_| PROXY)?;
        if port == 0 {
            return Err(PROXY);
        }
        let key = fs::read_to_string(root.join("key")).map_err(|_| PROXY)?;
        Ok((guard, port, key.trim().to_owned()))
    }
}

pub(crate) struct Connection {
    id: EndpointId,
    session: CodexSession,
    renewal: Arc<refresh::Renewal>,
    _proxy: Proxy,
}

impl Connection {
    pub(crate) fn refresh(&self, id: &EndpointId) -> Option<Arc<dyn za_llm::http::CodexRefresh>> {
        (id == &self.id).then(|| self.renewal.clone() as Arc<dyn za_llm::http::CodexRefresh>)
    }

    pub(crate) fn session(&self, id: &EndpointId) -> Option<CodexSession> {
        (id == &self.id).then(|| self.session.clone())
    }
}

pub(crate) async fn connect(
    home: &Path,
    id: &EndpointId,
    cell: &Arc<MaskCell>,
) -> Result<Connection, CommandError> {
    let dir = profile(home, false)?;
    let net = Network::load(home)?;
    let credentials = tokens(&dir)?;
    let (proxy, port, key) = Proxy::start(&dir, &net).await?;
    let mut masks = vec![
        ("subscription".into(), credentials.access_token.clone()),
        ("account".into(), credentials.account_id.clone()),
        ("mediator".into(), key.clone()),
    ];
    if !net.https.is_empty() {
        masks.push(("https_proxy".into(), net.https));
        masks.push(("http_proxy".into(), net.http));
    }
    cell.extend(masks);
    Ok(Connection {
        id: id.clone(),
        renewal: Arc::new(refresh::Renewal::new(home, &credentials, cell)),
        session: CodexSession {
            port,
            key: Secret::new(key),
            access: Secret::new(credentials.access_token),
            account: Secret::new(credentials.account_id),
        },
        _proxy: proxy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn proxy_cleanup_retries_while_windows_releases_a_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/zero-agent-unit"),
            "zam-delayed-close",
        );
        let held = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(dir.join("held"))
            .unwrap();
        let proxy = Proxy {
            dir: dir.clone(),
            stop: None,
            worker: None,
        };
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            drop(held);
        });
        drop(proxy);
        closer.join().unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn mandatory_proxy_and_local_exceptions_only() {
        for value in [
            "",
            "HTTP_PROXY=http://localhost:81",
            "HTTPS_PROXY=",
            "HTTPS_PROXY=socks5://example.invalid:8000",
            "HTTPS_PROXY=http://example.invalid\nNO_PROXY=*",
            "HTTPS_PROXY=http://example.invalid\nno_proxy=chatgpt.com",
            "HTTPS_PROXY=http://example.invalid\nhttps_proxy=http://localhost",
        ] {
            assert!(Network::parse(value).is_err());
        }
        let net=Network::parse("\u{feff}# settings\nexport https_proxy='http://localhost:77'\nNO_PROXY=127.0.0.1,localhost\nOTHER=ignored").unwrap();
        assert_eq!(net.https, "http://localhost:77");
        assert_eq!(net.http, net.https);
    }

    #[test]
    fn dedicated_credentials_only_and_no_error_echo() {
        let root = crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/zero-agent-unit"),
            "subscription",
        );
        let profile_dir = profile(&root, true).unwrap();
        let path = profile_dir.join("auth.json");
        let marker = ["fixture", "only"].join(".");
        for mode in ["apikey", "chatgpt"] {
            let record = serde_json::json!({"auth_mode":mode,"tokens":{"access_token":marker,"account_id":"account"}});
            fs::write(&path, record.to_string()).unwrap();
            let result = tokens(&profile_dir);
            assert_eq!(result.is_ok(), mode == "chatgpt");
            if let Err(e) = result {
                assert!(!e.to_string().contains(&marker));
            }
        }
        fs::write(&path, &marker).unwrap();
        assert!(tokens(&profile_dir).is_err());
    }
}
