//! Local control plane. No invitation passes through the chat or event stream.
pub(super) mod install;
use super::{Code, HeaderMap, Shared, State, check};
use crate::operator;
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use operator::listener::{self, Service};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::PathBuf, sync::Mutex};
use za_operator::{Error, Frequency, Kind};

struct Receiver {
    active: Option<Service>,
    failed: Option<SocketAddr>,
}

impl Receiver {
    fn check(&mut self) {
        if let Some(server) = &self.active
            && server.worker.is_finished()
        {
            self.failed = Some(server.address);
            self.active = None;
        }
    }

    fn start(&mut self, home: &std::path::Path, listen: SocketAddr) -> Result<(), Error> {
        if self.active.is_some() {
            return Err(Error::Offline);
        }
        self.active = Some(listener::start(home, listen)?);
        self.failed = None;
        Ok(())
    }
}

pub(super) struct Panel {
    installing: std::sync::Arc<tokio::sync::Mutex<Option<install::Approval>>>,
    attempts: Mutex<std::collections::VecDeque<Value>>,
    home: PathBuf,
    serving: Mutex<Receiver>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "action")]
enum Action {
    List {},
    Manage {
        revision: String,
        edit: operator::directory::Edit,
    },
    Start {
        listen: SocketAddr,
    },
    Stop {
        listen: SocketAddr,
    },
    Invite {
        name: String,
    },
    Rename {
        name: String,
        binding: String,
        new_name: String,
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
        args: Box<operator::fleet::Args>,
        proof: Option<String>,
    },
    DismissReboot {
        name: String,
        binding: String,
        update: u64,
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
    #[serde(default)]
    view: operator::directory::View,
}

impl Panel {
    pub fn new(home: PathBuf) -> Self {
        let (active, failed) = listener::startup(&home);
        Self {
            installing: Default::default(),
            attempts: Default::default(),
            home,
            serving: Mutex::new(Receiver { active, failed }),
        }
    }

    pub(super) fn listening(&self) -> bool {
        self.serving.lock().is_ok_and(|s| s.active.is_some())
    }
    pub(super) fn stop_listener(&self) {
        if let Ok(mut s) = self.serving.lock() {
            s.active.take();
        }
    }
    pub fn configured(&self) -> bool {
        super::profile::CONTROLLER.exists(&self.home)
    }

    fn apply(
        &self,
        op: Action,
        project: &str,
        trust: Option<&str>,
        query: &str,
        offset: usize,
        view: &operator::directory::View,
    ) -> Result<Value, Error> {
        let home = &self.home;
        let mut current = self.serving.lock().map_err(|_| Error::Storage)?;
        current.check();
        let mut code = None;
        match op {
            Action::List {} => (),
            Action::Manage { revision, edit } => operator::directory::apply(home, revision, edit)?,
            Action::Rename {
                name,
                binding,
                new_name,
            } => {
                if let Err(e) = operator::directory::rename(home, &name, &binding, &new_name) {
                    return Ok(json!({"error":match e {
                        Error::Name => "name",
                        Error::Busy => "busy",
                        Error::Changed => "changed",
                        _ => "storage",
                    }}));
                }
            }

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
            Action::Start { listen } => current.start(home, listen)?,
            Action::Stop { listen } => {
                if current.active.as_ref().is_none_or(|s| s.address != listen) {
                    return Err(Error::Offline);
                }
                current.active = None;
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
            Action::DismissReboot {
                name,
                binding,
                update,
            } => {
                operator::change(home, &name, &binding, |hub| {
                    hub.dismiss_reboot(&name, update)
                })?;
            }
            Action::Tasks { name, binding } => return operator::overview(home, &name, &binding),
            Action::Schedule {
                name,
                binding,
                kind,
                frequency,
            } => {
                operator::change(home, &name, &binding, |hub| {
                    if !hub.details(&name).is_some_and(|d| d.inventory.allows(kind)) {
                        return Err(Error::Job);
                    }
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
        }
        let mut page = operator::directory::page(home, project, trust, query, offset, view)?;
        page["now"] = operator::now()?.into();
        page["listen"] = json!(current.active.as_ref().map(|s| s.address));
        page["failed"] = json!(current.failed);
        page["installations"] = json!(*self.attempts.lock().map_err(|_| Error::Storage)?);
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
        view,
    } = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let browsing = matches!(op, Action::List {} | Action::Tasks { .. });
    let path = if browsing {
        app.session.visible_project(id).ok_or(Code::CONFLICT)?.1
    } else {
        app.session.with_ready(id, |p| (p.to_path_buf(), false))?
    };
    let project = crate::home::project_id(&path).map_err(|_| Code::CONFLICT)?;
    let trust = if matches!(
        op,
        Action::Assign { .. }
            | Action::DismissReboot { .. }
            | Action::Tags { .. }
            | Action::Rename { .. }
            | Action::Manage { .. }
            | Action::Fleet { .. }
            | Action::List {}
            | Action::Start { .. }
            | Action::Stop { .. }
            | Action::Revoke { .. }
            | Action::Invite { .. }
    ) {
        super::settings::trusted_files(
            &app.operators.home,
            &path,
            app.session.view_store(id).as_ref(),
        )
        .await
        .ok()
        .flatten()
        .map(|t| t.hash())
    } else {
        None
    };
    // Reading the fleet must not hold up the agent's event stream.
    if browsing {
        let mut data = app
            .operators
            .apply(op, &project, trust.as_deref(), &query, offset, &view)
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        data["relays"] = super::gateway::routes_for_nodes(&app);
        if app.session.visible_project(id).ok_or(Code::CONFLICT)?.1 != path {
            return Err(Code::CONFLICT);
        }
        if app.session.current_project(id).is_none() {
            data["read_only"] = json!(true);
        }
        return Ok(super::settings::response(data));
    }
    app.session.with_ready(id, |current| {
        if current != path {
            return (Code::CONFLICT.into_response(), false);
        }
        let mut body = app
            .operators
            .apply(op, &project, trust.as_deref(), &query, offset, &view)
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        body["relays"] = super::gateway::routes_for_nodes(&app);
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
