//! Independent conversations per project, one listener and one device registry.
//! Only known catalogue entries can be opened via HTTP. A room key is a
//! routing hint, never a credential or a filesystem path.
use super::{
    App, Code, HeaderMap, Request, Response, Router, Shared, State, check, dialog, inner_routes,
    settings, token,
};
use crate::{
    home::project_id,
    interactive::{self, Selection},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
use tower_service::Service;

#[derive(Default)]
pub(super) struct Rooms(Mutex<BTreeMap<String, Room>>);
struct Room {
    root: std::path::PathBuf,
    app: Shared,
    router: Router,
    worker: JoinHandle<()>,
}
type Saved = Vec<(String, dialog::Restart)>;

fn status(session: &dialog::Session, room: &str, path: &Path) -> Value {
    let (state, model, cursor, attention, since) = session.room_status();
    json!({"room":room,"path":crate::interactive::plain(&path.to_string_lossy()),"state":state,"model":model,"cursor":cursor,"attention":attention,"since":since,"thread":session.thread.is_some()})
}

impl Rooms {
    pub(super) fn idle(&self) -> bool {
        self.0.lock().is_ok_and(|rooms| {
            rooms
                .values()
                .all(|r| r.worker.is_finished() || r.app.session.idle())
        })
    }

    fn start(
        &self,
        parent: &Shared,
        key: String,
        selection: Option<Selection>,
        saved: Option<dialog::Restart>,
    ) -> io::Result<String> {
        let thread = saved.as_ref().is_some_and(|s| s.thread.is_some());
        self.start_room(parent, key, selection, saved, thread)
    }

    fn start_room(
        &self,
        parent: &Shared,
        key: String,
        selection: Option<Selection>,
        saved: Option<dialog::Restart>,
        thread: bool,
    ) -> io::Result<String> {
        let mut rooms = self
            .0
            .lock()
            .map_err(|_| io::Error::other("sessions unavailable"))?;
        let root = selection
            .as_ref()
            .map(|s| &s.path)
            .or_else(|| saved.as_ref().map(|s| &s.project))
            .ok_or_else(|| io::Error::other("project missing"))?
            .clone();
        if !thread && saved.is_none() && parent.session.root().as_ref() == Some(&root) {
            parent.session.focus_project();
            return Ok(String::new());
        }
        if let Some((id, room)) = rooms.iter().find(|(id, r)| {
            r.root == root
                && !r.worker.is_finished()
                && if thread {
                    **id == key
                } else {
                    r.app.session.thread.is_none()
                }
        }) {
            if !thread {
                room.app.session.focus_project();
            }
            return Ok(id.clone());
        }
        if thread
            && (!threads::exists(&parent.home, &root, &key)?
                || rooms.get(&key).is_some_and(|r| !r.worker.is_finished()))
        {
            return Err(io::Error::other("conversation unavailable"));
        }
        let mut session = parent.session.sibling(parent.home.clone());
        if thread {
            session.thread = Some(key.clone());
        }
        if let Some(saved) = saved {
            session.install(saved)
        }
        let app = Arc::new(App {
            session,
            common: parent.common.clone(),
            rooms: Self::default(),
            parent: Some(Arc::downgrade(parent)),
        });
        let router = inner_routes(app.clone());
        let worker = app
            .session
            .start(parent.home.clone(), Arc::downgrade(&app), selection)?;
        rooms.retain(|_, r| !r.worker.is_finished());
        rooms.insert(
            key.clone(),
            Room {
                root,
                app,
                router,
                worker,
            },
        );
        Ok(key)
    }

    pub(super) fn restore(
        &self,
        parent: &Shared,
        key: String,
        saved: dialog::Restart,
    ) -> io::Result<()> {
        self.start(parent, key, None, Some(saved)).map(|_| ())
    }

    pub(super) fn snapshot(
        &self,
        parent: &Shared,
        id: u64,
        current: Option<&str>,
    ) -> Option<(dialog::Restart, Saved)> {
        let rooms = self.0.lock().ok()?;
        let current = current.unwrap_or_default();
        let ready = |s: &dialog::Session, key: &str| {
            s.restart(if key == current { id } else { s.ready_id()? })
        };
        if !current.is_empty() && !rooms.contains_key(current) {
            return None;
        }
        let main = ready(&parent.session, "")?;
        let mut saved = Vec::new();
        for (key, room) in rooms.iter().filter(|(_, r)| !r.worker.is_finished()) {
            saved.push((key.clone(), ready(&room.app.session, key)?));
        }
        Some((main, saved))
    }

    pub(super) fn stop(&self) {
        let rooms = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        for r in rooms.values() {
            r.app.session.stop()
        }
        for r in rooms.into_values() {
            let _ = r.worker.join();
        }
    }
}

pub(crate) fn open_project(next: Selection) -> io::Result<()> {
    let app = dialog::controller()
        .and_then(|w| w.upgrade())
        .ok_or_else(|| io::Error::other("UI unavailable"))?;
    let parent = app
        .parent
        .as_ref()
        .and_then(|p| p.upgrade())
        .unwrap_or_else(|| app.clone());
    let key = parent.rooms.start(&parent, token()?, Some(next), None)?;
    app.session.emit("room", key);
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Query {
    Defaults,
    Create {
        settings: interactive::NewProject,
    },
    Status,
    Threads {
        room: String,
    },
    AddThread {
        room: String,
        name: String,
    },
    OpenThread {
        room: String,
        key: String,
    },
    DeleteThread {
        room: String,
        key: String,
        cursor: u64,
    },
    List {
        page: u16,
    },
    Open {
        id: i64,
        project: String,
    },
    Forget {
        id: String,
        path: String,
    },
}

pub(super) async fn handle(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let query: Query = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let root = app.session.root().ok_or(Code::CONFLICT)?;
    let value = tokio::task::spawn_blocking(move || -> Result<Value, Code> {
        match query {
            Query::Threads {room}=>threads::list(&app,&root,&room),
            Query::AddThread {room,name}=>threads::create(&app,&root,&room,name),
            Query::OpenThread {room,key}=>threads::open(&app,&root,&room,key),
            Query::DeleteThread {room,key,cursor}=>threads::delete(&app,&root,&room,key,cursor),
            Query::Defaults => {
                let cfg=interactive::config(&app.home).map_err(|_| Code::CONFLICT)?;
                let default=cfg.models.as_ref().and_then(|m|m.roles.get("top").or(m.default.as_ref())).map(|i|i.0.as_str());
                Ok(json!({"parent":interactive::default_parent(&app.home,&root),"models":settings::connections(&cfg,default,true)["rows"]}))
            }
            Query::Create {settings:input}=>{
                let cfg=interactive::config(&app.home).map_err(|_| Code::CONFLICT)?;
                let selection=interactive::create_project(&app.home,&root,input,&settings::connections(&cfg,None,true)).map_err(|_|Code::BAD_REQUEST)?;
                let key=app.rooms.start(&app,token().map_err(|_|Code::INTERNAL_SERVER_ERROR)?,Some(selection),None).map_err(|_|Code::CONFLICT)?;
                Ok(json!({"room":key}))
            }
            Query::Status => {
                let rooms = app
                    .rooms
                    .0
                    .lock()
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
                let mut rows = vec![status(&app.session, "", &root)];
                let mut paths = vec![root];
                for (key, r) in rooms.iter().filter(|(_, r)| !r.worker.is_finished()) {
                    rows.push(status(&r.app.session, key, &r.root));
                    paths.push(r.root.clone());
                }
                drop(rooms);
                if let Ok(ids) = interactive::saved_ids(&app.home, &paths) {
                    for (row, id) in rows.iter_mut().zip(ids) {
                        row["saved"] = json!(id);
                    }
                }
                Ok(json!({"rows":rows}))
            }
            Query::Forget { id, path } => {
                let (number, folder) = interactive::saved_path(&app.home, &id, &path)
                    .map_err(|_| Code::CONFLICT)?;
                {
                    let rooms = app.rooms.0.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
                    if (root == folder && !app.session.idle()) || rooms.values().any(|r| {
                        r.root == folder && !r.worker.is_finished() && !r.app.session.idle()
                    }) {
                        return Ok(json!({"busy":true}));
                    }
                }
                interactive::forget_saved(&app.home, number, &folder).map_err(|_| Code::CONFLICT)?;
                Ok(json!({"removed":true}))
            }
            Query::List { page } => {
                interactive::overview(&app.home, &root, page, false).map_err(|_| Code::CONFLICT)
            }
            Query::Open { id, project } => {
                let selection =
                    interactive::select_known(&app.home, &root, id).map_err(|_| Code::CONFLICT)?;
                if project_id(&selection.path).ok().as_ref() != Some(&project) {
                    return Err(Code::CONFLICT);
                }
                let key = app
                    .rooms
                    .start(
                        &app,
                        token().map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
                        Some(selection),
                        None,
                    )
                    .map_err(|_| Code::CONFLICT)?;
                Ok(json!({"room":key}))
            }
        }
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)??;
    Ok(settings::response(value))
}

pub(super) async fn dispatch(
    State(app): State<Shared>,
    axum::extract::Path((key, method)): axum::extract::Path<(String, String)>,
    mut req: Request,
) -> Result<Response, Code> {
    check(&app, req.headers())?;
    // The local-only endpoints must never become reachable via a prefixed
    // path on the browser Relay, even through an older installation.
    if !matches!(
        method.as_str(),
        "events"
            | "act"
            | "tree"
            | "timeline"
            | "markdown"
            | "file-edit"
            | "workspace"
            | "templates"
            | "operator-alerts"
            | "operator-preview"
            | "operator-install"
            | "operators"
            | "settings"
            | "subscriptions"
            | "report"
            | "agent-import"
            | "memory"
            | "peers"
    ) {
        return Err(Code::NOT_FOUND);
    }
    let mut router = app
        .rooms
        .0
        .lock()
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .get(&key)
        .ok_or(Code::NOT_FOUND)?
        .router
        .clone();
    *req.uri_mut() = format!("/api/{method}")
        .parse()
        .map_err(|_| Code::BAD_REQUEST)?;
    Ok(router.call(req).await.expect("infallible UI router"))
}

mod threads;
