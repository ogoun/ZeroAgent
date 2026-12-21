//! One outbound session for the paired local page. No URL, token or HTML crosses this API.
use super::{
    DEADLINE, Duration, Failure, PAGE, PathBuf, Reply, Request, Settings, Tunnel, ask, timeout,
    transfer, valid_name,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Ticket {},
    Connect {},
    Disconnect {
        session: String,
    },
    Query {
        session: String,
        peer: String,
        query: Query,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Query {
    Projects,
    Resources {
        project: String,
        #[serde(default)]
        read: bool,
    },
    Terminal {
        project: String,
        cwd: String,
        line: String,
    },
    Chat {
        project: String,
        command_id: uuid::Uuid,
        question: Option<String>,
    },
    ReadTask {
        project: String,
        command_id: uuid::Uuid,
        goal: Option<String>,
    },
    Events {
        project: String,
        after: String,
    },
    Preview {
        project: String,
        file: String,
    },
}

type ResultData = Result<Value, Failure>;
struct Call {
    peer: String,
    query: Query,
    reply: oneshot::Sender<ResultData>,
}

struct Link {
    id: String,
    calls: mpsc::Sender<Call>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) struct Network {
    home: PathBuf,
    link: Mutex<Option<Link>>,
}

impl Network {
    pub(crate) fn new(home: PathBuf) -> Self {
        Self {
            home,
            link: Mutex::new(None),
        }
    }

    pub(crate) async fn reset(&self) {
        *self.link.lock().await = None;
    }

    pub(crate) async fn request(&self, action: Action) -> Value {
        match timeout(DEADLINE, self.handle(action))
            .await
            .unwrap_or(Err(Failure::Connection))
        {
            Ok(data) => data,
            Err(Failure::Authentication) => {
                json!({"error":"Проверьте «Настройки → Память», доступ к ключу в Vault и ключ сервера."})
            }
            Err(e) => json!({"error":super::super::message(e)}),
        }
    }

    async fn handle(&self, action: Action) -> ResultData {
        let mut state = self.link.try_lock().map_err(|_| Failure::Busy)?;
        match action {
            Action::Ticket {} => Ok(json!({"command_id":uuid::Uuid::now_v7()})),
            Action::Connect {} => {
                *state = None;
                let (cfg, endpoint) = Settings::load(&self.home)?;
                let id = format!(
                    "ui-{}-{:016x}",
                    &cfg.name[..cfg.name.len().min(24)],
                    getrandom::u64().map_err(|_| Failure::Connection)?
                );
                let mut peer = cfg.open(&self.home, &endpoint, &id).await?;
                let mut names = peer.peers().await?;
                names.retain(|n| n != &id);
                let tunnel = peer.multiplex().await?;
                let (calls, mut rx) = mpsc::channel::<Call>(1);
                // Dropping the tab without a disconnect must not leave the tunnel open.
                let task = tokio::spawn(crate::ui::dialog::peer_worker(async move {
                    while let Ok(Some(call)) = timeout(Duration::from_secs(90), rx.recv()).await {
                        let result = timeout(DEADLINE, read_query(&tunnel, &call.peer, call.query))
                            .await
                            .unwrap_or(Err(Failure::Connection));
                        let _ = call.reply.send(result);
                    }
                }));
                let result = json!({"names":names,"session":id});
                *state = Some(Link { id, calls, task });
                Ok(result)
            }
            Action::Disconnect { session } => {
                if state.as_ref().is_some_and(|s| s.id == session) {
                    *state = None;
                }
                Ok(json!({}))
            }
            Action::Query {
                session,
                peer,
                query,
            } => {
                let link = state
                    .as_ref()
                    .filter(|s| s.id == session)
                    .ok_or(Failure::Connection)?;
                let (reply, rx) = oneshot::channel();
                link.calls
                    .try_send(Call { peer, query, reply })
                    .map_err(|e| match e {
                        mpsc::error::TrySendError::Closed(_) => Failure::Connection,
                        mpsc::error::TrySendError::Full(_) => Failure::Busy,
                    })?;
                drop(state);
                rx.await.map_err(|_| Failure::Connection)?
            }
        }
    }
}

async fn read_query(tunnel: &Tunnel, peer: &str, query: Query) -> ResultData {
    if !valid_name(peer) {
        return Err(Failure::Refused);
    }
    match query {
        Query::Projects => {
            let Reply::Projects { names } = ask(tunnel, peer, Request::Projects).await? else {
                return Err(Failure::Protocol);
            };
            if names.len() > 64 || !names.iter().all(|n| valid_name(n)) {
                return Err(Failure::Protocol);
            }
            Ok(json!({"names":names}))
        }
        Query::Resources { project, read } if valid_name(&project) => {
            let mode = if read {
                super::task::TaskMode::Read
            } else {
                super::task::TaskMode::Chat
            };
            let offer = super::resources::query(tunnel, peer, &project, mode).await?;
            Ok(json!({"resources":offer}))
        }
        Query::Chat {
            project,
            command_id,
            question,
        } if valid_name(&project) => {
            let mode = super::task::TaskMode::Chat;
            let job = question.map(|goal| super::task::Job {
                command_id,
                goal,
                done_when: "Дан ответ на вопрос.".into(),
                mode,
                budget: 8192,
            });
            let receipt = super::task::send(tunnel, peer, &project, command_id, mode, job).await?;
            Ok(json!({"receipt":receipt,"pending":receipt.ongoing()}))
        }
        Query::ReadTask {
            project,
            command_id,
            goal,
        } if valid_name(&project) => {
            let mode = super::task::TaskMode::Read;
            let job = goal.map(|goal| super::task::Job {
                command_id,
                goal,
                done_when: "Ответ получен по содержимому файлов проекта.".into(),
                mode,
                budget: 24576,
            });
            let receipt = super::task::send(tunnel, peer, &project, command_id, mode, job).await?;
            Ok(json!({"receipt":receipt,"pending":receipt.ongoing()}))
        }
        Query::Terminal { project, cwd, line } if valid_name(&project) => {
            let Reply::Terminal { cwd, text } =
                ask(tunnel, peer, Request::Terminal { project, cwd, line }).await?
            else {
                return Err(Failure::Protocol);
            };
            if (!cwd.is_empty() && !transfer::relative(&cwd))
                || text.len() > 4096
                || text
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err(Failure::Protocol);
            }
            Ok(json!({"cwd":cwd,"text":text}))
        }
        Query::Events { project, after } if valid_name(&project) => {
            let after = after.parse::<u64>().map_err(|_| Failure::Refused)?;
            let Reply::Events { headers } =
                ask(tunnel, peer, Request::Events { project, after }).await?
            else {
                return Err(Failure::Protocol);
            };
            if headers.len() > PAGE {
                return Err(Failure::Protocol);
            }
            let mut rows = Vec::new();
            let mut cursor = after;
            for h in headers {
                if h.seq <= cursor
                    || h.seq > i64::MAX as u64
                    || h.kind.len() > 128
                    || h.kind.chars().any(char::is_control)
                {
                    return Err(Failure::Protocol);
                }
                cursor = h.seq;
                rows.push(json!({"seq":cursor.to_string(),"run":h.run,"kind":h.kind}));
            }
            Ok(json!({"rows":rows,"after":cursor.to_string(),"more":rows.len()==PAGE}))
        }
        Query::Preview { project, file } if valid_name(&project) && transfer::relative(&file) => {
            let (bytes, whole) = transfer::block(tunnel, peer, &project, &file, 0).await?;
            if !whole.is_some_and(|hash| blake3::hash(&bytes).to_hex().as_str() == hash)
                || bytes.contains(&0)
            {
                return Err(Failure::Refused);
            }
            let content = String::from_utf8(bytes).map_err(|_| Failure::Refused)?;
            Ok(json!({"text":content}))
        }
        _ => Err(Failure::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_page_cannot_supply_credentials_or_arbitrary_calls() {
        for data in [
            json!({"method":"connect","address":"wss://bad"}),
            json!({"method":"query","session":"s","peer":"a","query":{"type":"control"}}),
            json!({"method":"query","session":"s","peer":"a","query":{"type":"chat","project":"p","command_id":uuid::Uuid::now_v7(),"read":true}}),
            json!({"method":"query","session":"s","peer":"a","query":{"type":"read_task","project":"p","command_id":uuid::Uuid::now_v7(),"mode":"write"}}),
            json!({"method":"query","session":"s","peer":"a","query":{"type":"read_task","project":"p","command_id":uuid::Uuid::now_v7(),"budget":1_000_000}}),
            json!({"method":"query","session":"s","peer":"a","query":{"type":"preview","file":"a","project":"p","output":"new"}}),
        ] {
            assert!(serde_json::from_value::<Action>(data).is_err());
        }
    }
    #[tokio::test]
    async fn disconnected_view_and_unsafe_paths_are_rejected_without_transport() {
        let n = Network::new(PathBuf::new());
        assert!(
            n.request(Action::Query {
                session: "old".into(),
                peer: "a".into(),
                query: Query::Projects
            })
            .await["error"]
                .is_string()
        );
        let (t, _) = Tunnel::pair(false);
        for file in ["../secret", ".env", "AGENTS.md", "C:/keys"] {
            let q = Query::Preview {
                project: "demo".into(),
                file: file.into(),
            };
            assert!(matches!(
                read_query(&t, "a", q).await,
                Err(Failure::Refused)
            ));
        }
    }
}
