//! Local control plane. No invitation passes through the chat or event stream.
pub(super) mod install;
use super::{Code, HeaderMap, Shared, State, check};
use crate::operator;
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::PathBuf, sync::Mutex};
use tokio::{net::TcpListener, task::JoinHandle};
use za_operator::{Error, Frequency, Kind};

struct Service {
    address: SocketAddr,
    worker: JoinHandle<()>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub(super) struct Panel {
    installing: tokio::sync::Mutex<Option<install::Approval>>,
    home: PathBuf,
    serving: Mutex<Option<Service>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "action")]
enum Action {
    List {},
    Start {
        listen: SocketAddr,
    },
    Stop {
        listen: SocketAddr,
    },
    Invite {
        name: String,
    },
    Revoke {
        name: String,
        binding: String,
    },
    Tags {
        name: String,
        binding: String,
        tags: Vec<String>,
    },
    Fleet {
        args: operator::fleet::Args,
        proof: Option<String>,
    },
    Tasks {
        name: String,
        binding: String,
    },
    Assign {
        name: String,
        binding: String,
        enabled: bool,
    },
    Schedule {
        name: String,
        binding: String,
        kind: Kind,
        frequency: Frequency,
    },
    Cancel {
        name: String,
        binding: String,
        kind: Kind,
    },
    Baseline {
        name: String,
        binding: String,
        id: u64,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    id: u64,
    op: Action,
    #[serde(default)]
    query: String,
    #[serde(default)]
    offset: usize,
}

impl Panel {
    pub fn new(home: PathBuf) -> Self {
        Self {
            installing: tokio::sync::Mutex::new(None),
            home,
            serving: Mutex::new(None),
        }
    }

    pub fn configured(&self) -> bool {
        super::profile::CONTROLLER.exists(&self.home)
    }

    fn start(&self, listen: SocketAddr) -> Result<Service, Error> {
        if listen.ip().is_multicast() {
            return Err(Error::Offline);
        }
        let listener = std::net::TcpListener::bind(listen).map_err(|_| Error::Offline)?;
        listener.set_nonblocking(true).map_err(|_| Error::Offline)?;
        let address = listener.local_addr().map_err(|_| Error::Offline)?;
        let listener = TcpListener::from_std(listener).map_err(|_| Error::Offline)?;
        let dir = self.home.clone();
        let worker = tokio::spawn(async move {
            let _ = operator::serve(&dir, listener).await;
        });
        Ok(Service { address, worker })
    }

    fn apply(
        &self,
        op: Action,
        project: &str,
        trust: Option<&str>,
        query: &str,
        offset: usize,
    ) -> Result<Value, Error> {
        let home = &self.home;
        let mut current = self.serving.lock().map_err(|_| Error::Storage)?;
        if current.as_ref().is_some_and(|s| s.worker.is_finished()) {
            *current = None;
        }
        let mut code = None;
        match op {
            Action::List {} => (),
            Action::Tags {
                name,
                binding,
                tags,
            } => {
                operator::change(home, &name, &binding, |hub| hub.tag(&name, tags))?;
            }
            Action::Fleet { args, proof } => {
                return operator::fleet::panel(
                    home,
                    project,
                    trust.ok_or(Error::Job)?,
                    &args,
                    proof.as_deref(),
                );
            }
            Action::Start { listen } => {
                if current.is_some() {
                    return Err(Error::Offline);
                }
                *current = Some(self.start(listen)?);
            }
            Action::Stop { listen } => {
                if current.as_ref().is_none_or(|s| s.address != listen) {
                    return Err(Error::Offline);
                }
                *current = None;
            }
            Action::Invite { name } => code = Some(operator::invite(home, &name)?),
            Action::Assign {
                name,
                binding,
                enabled,
            } => {
                let version = za_protocol::RunId::new().to_string();
                let permission = if enabled {
                    Some((trust.ok_or(Error::Job)?, version.as_str()))
                } else {
                    None
                };
                operator::change(home, &name, &binding, |hub| {
                    hub.assign(&name, project, permission)
                })?;
            }
            Action::Revoke { name, binding } => {
                operator::change(home, &name, &binding, |hub| hub.revoke(&name))?
            }
            Action::Tasks { name, binding } => return operator::overview(home, &name, &binding),
            Action::Schedule {
                name,
                binding,
                kind,
                frequency,
            } => {
                operator::change(home, &name, &binding, |hub| {
                    hub.schedule(&name, kind, frequency, operator::now()?)
                })?;
                return operator::overview(home, &name, &binding);
            }
            Action::Cancel {
                name,
                binding,
                kind,
            } => {
                operator::change(home, &name, &binding, |hub| hub.cancel(&name, kind))?;
                return operator::overview(home, &name, &binding);
            }
            Action::Baseline { name, binding, id } => {
                operator::change(home, &name, &binding, |hub| hub.baseline(&name, id))?;
                return operator::overview(home, &name, &binding);
            }
        }
        let mut page = operator::project_nodes(home, project, trust, query, offset)?;
        page["now"] = operator::now()?.into();
        page["listen"] = json!(current.as_ref().map(|s| s.address));
        page["invitation"] = json!(code.as_ref().map(|s| s.as_str()));
        Ok(page)
    }
}

pub(super) async fn warnings(
    State(app): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let home = app.operators.home.clone();
    let notices = tokio::task::spawn_blocking(move || operator::warnings(&home))
        .await
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let body = serde_json::to_vec(&notices).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

pub(super) async fn settings(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let Form {
        id,
        op,
        query,
        offset,
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let path = app.session.with_ready(id, |p| (p.to_path_buf(), false))?;
    let project = crate::home::project_id(&path).map_err(|_| Code::CONFLICT)?;
    let trust = if matches!(
        op,
        Action::Assign { .. }
            | Action::Tags { .. }
            | Action::Fleet { .. }
            | Action::List {}
            | Action::Start { .. }
            | Action::Stop { .. }
            | Action::Revoke { .. }
            | Action::Invite { .. }
    ) {
        super::settings::trusted_files(&app.operators.home, &path)
            .await
            .ok()
            .flatten()
            .map(|t| t.hash())
    } else {
        None
    };
    app.session.with_ready(id, |current| {
        if current != path {
            return (Code::CONFLICT.into_response(), false);
        }
        let body = app
            .operators
            .apply(op, &project, trust.as_deref(), &query, offset)
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        (
            (
                [(header::CONTENT_TYPE, "application/json")],
                body.to_string(),
            )
                .into_response(),
            false,
        )
    })
}
