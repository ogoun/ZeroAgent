//! Codex owns refresh credentials. Only the dedicated bfg profile is eligible.
use super::{
    Arc, DirectRunner, Duration, MaskCell, Network, Path, PathBuf, Runner, Secret, Tokens, profile,
    tokens,
};
use std::sync::RwLock;
use za_jail::LineHandler;
use za_llm::http::CodexRefresh;

pub(super) async fn lock(dir: &Path) -> Option<std::fs::File> {
    let file = crate::ui::profile::SUBSCRIPTION.lock(dir).ok()?;
    for _ in 0..150 {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(_) => return None,
        }
    }
    None
}

pub(super) struct Renewal {
    home: PathBuf,
    account: Secret,
    access: RwLock<Secret>,
    mask: Arc<MaskCell>,
}

impl std::fmt::Debug for Renewal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Renewal")
    }
}

impl Renewal {
    pub(super) fn new(home: &Path, credentials: &Tokens, cell: &Arc<MaskCell>) -> Self {
        Self {
            home: home.to_owned(),
            account: Secret::new(credentials.account_id.clone()),
            access: RwLock::new(Secret::new(credentials.access_token.clone())),
            mask: cell.clone(),
        }
    }

    fn read(&self, dir: &Path) -> Option<String> {
        let t = tokens(dir).ok()?;
        (t.account_id == self.account.expose()).then_some(t.access_token)
    }

    async fn renew(&self, rejected: &Secret) -> Option<Secret> {
        let dir = profile(&self.home, false).ok()?;
        let _guard = lock(&dir).await?;
        // Another process may already have rotated this single-use credential.
        let mut access = self.read(&dir)?;
        if access == rejected.expose() {
            request(&self.home, &dir).await?;
            access = self.read(&dir)?;
            if access == rejected.expose() {
                return None;
            }
        }
        self.mask
            .extend(vec![("subscription".into(), access.clone())]);
        let next = Secret::new(access);
        *self.access.write().ok()? = next.clone();
        Some(next)
    }
}

impl CodexRefresh for Renewal {
    fn current(&self) -> Secret {
        self.access
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn refresh<'a>(&'a self, rejected: &'a Secret) -> za_llm::BoxFuture<'a, Option<Secret>> {
        Box::pin(self.renew(rejected))
    }
}

const INIT: &[u8] = concat!(
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"zeroagent","title":"ZeroAgent","version":""#,
    env!("CARGO_PKG_VERSION"),
    "\"}}}\n"
)
.as_bytes();
const REFRESH: &[u8] = b"{\"method\":\"initialized\",\"params\":{}}\n{\"id\":2,\"method\":\"account/read\",\"params\":{\"refreshToken\":true}}\n";

fn handler() -> (LineHandler, tokio::sync::oneshot::Receiver<()>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    let mut initialized = false;
    let handler = LineHandler {
        first_timeout: None,
        on_line: Box::new(move |line| {
            use std::io::ErrorKind::InvalidData;
            let msg: serde_json::Value =
                serde_json::from_slice(line.ok_or(InvalidData)?).map_err(|_| InvalidData)?;
            if msg.get("id").is_none() && msg["method"].is_string() {
                return Ok(Some(Vec::new())); // notification, no response
            }
            if msg.get("error").is_some() || !msg["result"].is_object() {
                return Err(InvalidData.into());
            }
            match (initialized, msg["id"].as_u64()) {
                (false, Some(1)) => {
                    initialized = true;
                    Ok(Some(REFRESH.to_vec()))
                }
                (true, Some(2)) if msg["result"]["account"]["type"] == "chatgpt" => {
                    let _ = tx.take().ok_or(InvalidData)?.send(());
                    Ok(None)
                }
                _ => Err(InvalidData.into()),
            }
        }),
    };
    (handler, rx)
}

async fn request(home: &Path, dir: &Path) -> Option<()> {
    let mut cmd = Network::load(home)
        .ok()?
        .command("codex", dir, Duration::from_secs(15))
        .ok()?;
    cmd.args = [
        "app-server",
        "-c",
        "cli_auth_credentials_store=\"file\"",
        "--listen",
        "stdio://",
    ]
    .map(Into::into)
    .into();
    cmd.capture_limit = 128 * 1024;
    cmd.stdin = Some(INIT.to_vec());
    let (handler, mut reply) = handler();
    // Codex may emit final notifications after closing stdin. Never log the
    // RPC response, the account, or stderr. Check the persisted profile next.
    let _ = DirectRunner.exchange(cmd, handler).await;
    reply.try_recv().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_waits_for_chatgpt_reply_and_rejects_errors() {
        for valid in [false, true] {
            let (mut h, mut rx) = handler();
            let send = &mut h.on_line;
            assert_eq!(
                send(Some(br#"{"id":1,"result":{}}"#)).unwrap().unwrap(),
                REFRESH
            );
            assert_eq!(
                send(Some(br#"{"method":"account/updated"}"#)).unwrap(),
                Some(Vec::new())
            );
            assert!(rx.try_recv().is_err());
            if valid {
                assert!(
                    send(Some(br#"{"id":2,"result":{"account":{"type":"chatgpt"}}}"#))
                        .unwrap()
                        .is_none()
                );
            } else {
                assert!(send(Some(br#"{"id":2,"error":{"code":-1}}"#)).is_err());
            }
            assert_eq!(rx.try_recv().is_ok(), valid);
        }
    }

    #[tokio::test]
    async fn concurrent_renewal_uses_same_profile_and_masks_replacement() {
        let root = crate::test_unique_dir::unique_dir_in(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/zero-agent-unit"),
            "refresh",
        );
        let dir = profile(&root, true).unwrap();
        let write = |account: &str, token: &str| {
            let record = serde_json::json!({"auth_mode":"chatgpt","tokens":{"access_token":token,"account_id":account}});
            std::fs::write(dir.join("auth.json"), record.to_string()).unwrap();
        };
        let cell = Arc::new(MaskCell::new(Vec::new()));
        write("alpha", "sample-old");
        let rotation = Renewal::new(&root, &tokens(&dir).unwrap(), &cell);
        let old = rotation.current();
        write("beta", "sample-other");
        assert!(rotation.refresh(&old).await.is_none());
        assert!(rotation.current().expose() == old.expose());
        write("alpha", "sample-new");
        assert!(rotation.refresh(&old).await.is_some());
        assert!(rotation.current().expose() == "sample-new");
        assert!(!cell.current().mask("sample-new").contains("sample-new"));
    }
}
