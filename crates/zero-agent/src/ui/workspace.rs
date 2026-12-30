//! Локальная работа с проектом. Данные не проходят через диалог и модель.
pub(super) mod compare;
pub(super) mod editor;
mod replay;
mod studies;
use super::{Code, Shared, check, settings};
use crate::{interactive::files::visible, secret::StoreSecrets};
use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;
use za_core::{
    Access,
    paths::{self, ResolvedPath, Roots},
};
use za_protocol::{Event, EventKind};

const MIB: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_CHANGES: usize = 1000;
static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

#[derive(Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Action {
    List,
    Find,
    Status,
    Preview,
    Download,
    Artifacts,
    Artifact,
    ArtifactMeta,
    Proof,
    Thumbnail,
    History,
    Commits,
    GitCompare,
    Compare,
    References,
    Replay,
    Outside,
    Checks,
    Checkpoints,
    Studies,
    Migrations,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    action: Action,
    #[serde(default)]
    path: String,
    reference: Option<String>,
}

fn reply(data: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        data.to_string(),
    )
        .into_response()
}

pub(super) fn relative(path: &str) -> bool {
    !path.contains('\\') && visible(path)
}

pub(super) fn checked(roots: &Roots, name: &str) -> Option<ResolvedPath> {
    let lex = paths::classify(&roots.project, name).ok()?;
    let p = paths::resolve(roots, &lex, Access::Read).ok()?;
    (p.inside && !p.protected && p.path == lex.as_path() && !paths::protected_place(roots, &p.path))
        .then_some(p)
}

fn list(
    roots: &Roots,
    folder: &ResolvedPath,
    secrets: &StoreSecrets,
    changes: Option<HashMap<String, String>>,
) -> Option<Response> {
    let names = paths::read_dir_checked(folder).ok()?;
    let masker = secrets.masker();
    let mut entries = Vec::new();
    let mut statuses = Vec::new();
    let mut listed = 0;
    let mut truncated = false;
    for name in names {
        let Some(name) = name.to_str() else { continue };
        if !relative(name) || masker.mask(name) != name {
            continue;
        }
        let path = folder.path.join(name);
        if paths::protected_place(roots, &path) {
            continue;
        }
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // Junctions and other reparse points are not project folders.
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
        }
        if !meta.is_dir() && !meta.is_file() {
            continue;
        }
        if listed == MAX_ENTRIES {
            truncated = true;
            break;
        }
        listed += 1;
        if let Some(changes) = &changes {
            if meta.is_file()
                && let Some(code) = changes.get(name)
            {
                statuses.push((name.to_owned(), code.clone()));
            }
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
            .map(|v| v.as_millis());
        entries
            .push(json!({"name":name,"dir":meta.is_dir(),"size":meta.len(),"modified":modified}));
    }
    if changes.is_some() {
        return Some(reply(json!({"statuses":statuses})));
    }
    let git = roots
        .project
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir());
    let project = roots
        .project
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Проект");
    Some(reply(
        json!({"project":masker.mask(project),"entries":entries,"truncated":truncated,"git":git}),
    ))
}

// Never derive a response type just from the extension. No HTML, SVG or arbitrary
// user-supplied bytes are served as active content by this endpoint.
pub(super) fn media(ext: &str, data: &[u8]) -> Option<&'static str> {
    match ext {
        "png" if data.starts_with(b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        "jpg" | "jpeg" if data.starts_with(&[255, 216, 255]) => Some("image/jpeg"),
        "gif" if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") => Some("image/gif"),
        "webp" if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") => {
            Some("image/webp")
        }
        "bmp" if data.starts_with(b"BM") => Some("image/bmp"),
        "mp4" | "m4v" if data.get(4..8) == Some(b"ftyp") => Some("video/mp4"),
        "mov" if data.get(4..8) == Some(b"ftyp") => Some("video/quicktime"),
        "webm" if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => Some("video/webm"),
        "ogv" if data.starts_with(b"OggS") => Some("video/ogg"),
        _ => None,
    }
}

fn preview(
    file: &ResolvedPath,
    secrets: &StoreSecrets,
    req: &Request,
    can_edit: bool,
) -> Option<Response> {
    let thumb = req.action == Action::Thumbnail;
    let ext = file
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let limit = match ext.as_str() {
        _ if req.action == Action::Download => 64 * MIB,
        _ if thumb => 4 * MIB,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => 16 * MIB,
        "mp4" | "m4v" | "mov" | "webm" | "ogv" => 64 * MIB,
        _ => MIB,
    };
    let f = paths::open_checked(file, false).ok()?;
    if !paths::single_link(&f).ok()? {
        return None;
    }
    if f.metadata().ok()?.len() > limit {
        return Some(reply(json!({"limit":limit})));
    }
    let mut data = Vec::new();
    f.take(limit + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > limit || secrets.checkpoint_filter().matches(&data) {
        return None;
    }
    if req.action == Action::Download {
        // The authenticated caller supplies the visible basename to the browser.
        // Never put arbitrary project filenames or MIME types into HTTP headers.
        return Some(
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (header::CONTENT_DISPOSITION, "attachment"),
                    (header::CACHE_CONTROL, "private, no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                data,
            )
                .into_response(),
        );
    }
    if let Some(kind) = media(&ext, &data) {
        if req.action == Action::Proof
            && req.reference.as_deref()? != blake3::hash(&data).to_hex().as_str()
        {
            return None;
        }
        if thumb && !kind.starts_with("image/") {
            return None;
        }
        return Some(([(header::CONTENT_TYPE, kind)], data).into_response());
    }
    if thumb || req.action == Action::Proof {
        return None;
    }
    if data.len() as u64 <= MIB
        && let Ok(text) = std::str::from_utf8(&data)
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c'))
    {
        let masker = secrets.masker();
        let shown = masker.mask(text);
        let revision = if can_edit
            && shown == text
            && masker.mask(&req.path) == req.path
            && paths::stat_checked(file).is_ok_and(|m| !m.permissions().readonly())
        {
            editor::revision(req.id, &req.path, text)
        } else {
            None
        };
        return Some(reply(json!({"text":shown,"revision":revision})));
    }
    Some(reply(json!({"binary":true})))
}

// The needle is a literal substring. It is never resolved or passed to a shell.
fn find_files(roots: &Roots, secrets: &StoreSecrets, needle: &str) -> Response {
    use std::time::{Duration, Instant};
    let limits = za_tools::WalkLimits::new(Instant::now() + Duration::from_secs(2));
    let needle = needle.trim().replace('\\', "/").to_lowercase();
    let masker = secrets.masker();
    let mut files = Vec::new();
    let mut truncated = false;
    let complete = za_tools::visit_project_files(roots, &limits, |path| {
        let Some(name) = path
            .strip_prefix(&roots.project)
            .ok()
            .and_then(Path::to_str)
        else {
            return;
        };
        #[cfg(windows)]
        let name: &str = &name.replace('\\', "/");
        if name.len() > 4096
            || !relative(name)
            || !name.to_lowercase().contains(&needle)
            || masker.mask(name) != name
            || checked(roots, name).is_none()
        {
            return;
        }
        if files.len() == 80 {
            truncated = true;
            limits.cancel();
        } else {
            files.push(name.to_string());
        }
    });
    reply(json!({"files":files, "truncated":truncated || !complete}))
}

fn browse(
    home: &Path,
    project: &Path,
    req: Request,
    token: Option<za_memory::Token>,
    changes: Option<HashMap<String, String>>,
    can_edit: bool,
) -> Option<Response> {
    let roots = crate::home::with_user_home(Roots::canonical(project, home).ok()?).ok()?;
    let (cfg, _, _) = settings::base(home)?;
    let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
    if matches!(
        req.action,
        Action::Artifacts | Action::Artifact | Action::ArtifactMeta
    ) {
        let key = req.reference.as_deref().unwrap_or("0");
        if req.action == Action::Artifacts {
            let offset = key.parse().ok()?;
            let mut rows = super::results::list(home, project, None, offset).ok()?;
            let mask = secrets.masker();
            for row in &mut rows {
                row.path = mask.mask(&row.path).into_owned();
                row.title = mask.mask(&row.title).into_owned();
            }
            return Some(reply(
                json!({"items":rows,"more":rows.len()==super::results::PAGE}),
            ));
        }
        if req.action == Action::ArtifactMeta {
            let mut row = super::results::metadata(home, project, key).ok()?;
            row.path = secrets.masker().mask(&row.path).into_owned();
            row.title = secrets.masker().mask(&row.title).into_owned();
            return Some(reply(json!(row)));
        }
        let (_, bytes) = super::results::read(home, project, key, &secrets).ok()?;
        return Some(
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (header::CONTENT_DISPOSITION, "attachment"),
                    (header::CACHE_CONTROL, "private, no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                bytes,
            )
                .into_response(),
        );
    }
    if req.action == Action::Find {
        return Some(find_files(&roots, &secrets, &req.path));
    }
    if req.action == Action::Studies {
        return studies::read(&roots, &secrets, &req.path).map(reply);
    }
    let directory = matches!(req.action, Action::List | Action::Status);
    let name = if req.path.is_empty() && directory {
        "."
    } else {
        &req.path
    };
    let p = checked(&roots, name)?;
    if directory {
        return list(&roots, &p, &secrets, changes);
    }
    if !paths::stat_checked(&p).ok()?.is_file() {
        return None;
    }
    preview(&p, &secrets, &req, can_edit)
}

async fn history(
    store: za_store::ProjectStore,
    home: &Path,
    project: &Path,
    name: &str,
) -> Option<Response> {
    let events = store.recent_file_changes(MAX_CHANGES).await.ok()?;
    let file = project.join(name);
    let mut changes = Vec::new();
    for event in &events {
        let Some(path) = event.payload["path"].as_str() else {
            continue;
        };
        if Path::new(path) == file || Path::new(path) == Path::new(name) {
            changes.push(json!({"at":event.ts.as_millisecond(),"run":event.run_id.to_string(),"seq":event.seq.0}));
        }
    }
    // Manual snapshots are local copies, not model calls. Their existence
    // proves that a before-image was taken, not that replacement succeeded.
    if let Ok(ck) = crate::checkpoints::reader(home, project)
        && let Ok((_, edits)) = ck.list_with_editor(project, false).await
    {
        for edit in edits.into_iter().filter(|e| e.path == name) {
            changes.push(json!({"at":edit.at,"snapshot":edit.id}));
        }
    }
    changes.sort_by_key(|row| std::cmp::Reverse(row["at"].as_i64()));
    let limited = events.len() == MAX_CHANGES || changes.len() > MAX_CHANGES;
    changes.truncate(MAX_CHANGES);
    Some(reply(json!({"changes":changes,"limited":limited})))
}

// The journal records attempted access before the tool returns. Never turn
// an external path into a file-system request, link or preview capability.
const MAX_OUTSIDE: usize = 100;

fn outside_rows(events: &[Event], masker: &za_secrets::SecretMasker) -> Value {
    let mut rows = Vec::new();
    for event in events {
        if event.kind != EventKind::BoundaryOutside
            || event.actor != za_protocol::Actor::Runtime
            || event.tainted
            || event.schema_v != za_protocol::SCHEMA_V
        {
            continue;
        }
        let Some(paths) = event.payload["paths"].as_array() else {
            continue;
        };
        for item in paths {
            let Some(access @ ("read" | "write" | "exec")) = item["access"].as_str() else {
                continue;
            };
            let Some(path) = item["path"].as_str() else {
                continue;
            };
            if rows.len() == MAX_OUTSIDE {
                return json!({"rows":rows,"limited":true});
            }
            let name = path
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| s.len() <= 255 && visible(s) && masker.mask(s) == *s);
            rows.push(json!({"at":event.ts.as_millisecond(),"seq":event.seq.0,
                             "access":access,"name":name}));
        }
    }
    json!({"rows":rows,"limited":events.len() > MAX_OUTSIDE})
}

#[derive(serde::Serialize)]
struct Note {
    at: i64,
    files: Vec<String>,
    changes: Vec<u64>,
}

// Only show project-relative names from successful edits. Never expose the
// checkpoint's own list of excluded paths, tool input or an external path.
fn edited_file(roots: &Roots, masker: &za_secrets::SecretMasker, path: &str) -> Option<String> {
    let path = roots.project.join(path);
    let name = paths::display(&roots.project, &path);
    (relative(&name) && !paths::protected_place(roots, &path) && masker.mask(&name) == name)
        .then_some(name)
}

fn notes_for_events(
    roots: &Roots,
    masker: &za_secrets::SecretMasker,
    mut events: Vec<Event>,
) -> HashMap<String, Note> {
    // A model can reuse a call id. Scope by run and advance strictly by journal
    // sequence, including skipped snapshots, even if the wall clock moved back.
    events.sort_unstable_by_key(|event| event.seq.0);
    let mut notes = HashMap::new();
    let mut pending = HashMap::new();
    for event in &events {
        let payload = &event.payload;
        let Some(call) = payload["call_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let key = (event.run_id, call);
        if event.kind == EventKind::CheckpointCreated {
            pending.remove(&key);
            let Some(id) = payload["id"].as_str() else {
                continue;
            };
            if !matches!(payload["kind"].as_str(), Some("git" | "files")) {
                continue;
            }
            notes.insert(
                id.to_owned(),
                Note {
                    at: event.ts.as_millisecond(),
                    files: Vec::new(),
                    changes: Vec::new(),
                },
            );
            if payload["secret_skipped"].is_null() {
                pending.insert(key, id);
            }
        } else if event.kind == EventKind::FileChanged
            && let Some(id) = pending.get(&key)
            && let Some(note) = notes.get_mut(*id)
            && let Some(name) = payload["path"]
                .as_str()
                .and_then(|path| edited_file(roots, masker, path))
        {
            if !note.files.contains(&name) {
                note.files.push(name);
            }
            note.changes.push(event.seq.0);
        }
    }
    notes
}

async fn notes(
    store: &za_store::ProjectStore,
    home: &Path,
    project: &Path,
    token: Option<&za_memory::Token>,
) -> Option<HashMap<String, Note>> {
    let mut events = store.recent_file_changes(MAX_CHANGES).await.ok()?;
    events.extend(
        store
            .recent_project_events(EventKind::CheckpointCreated, MAX_CHANGES)
            .await
            .ok()?,
    );
    let roots = crate::home::with_user_home(Roots::canonical(project, home).ok()?).ok()?;
    let (cfg, _, _) = settings::base(home)?;
    let masker = StoreSecrets::unrevealed(&cfg, token).masker();
    Some(notes_for_events(&roots, &masker, events))
}

async fn checkpoints(
    store: za_store::ProjectStore,
    home: &Path,
    project: &Path,
    token: Option<za_memory::Token>,
) -> Option<Response> {
    let ck = crate::checkpoints::reader(home, project).ok()?;
    let (all, edits) = ck.list_with_editor(project, true).await.ok()?;
    let mut notes = if all.is_empty() {
        HashMap::new()
    } else {
        notes(&store, home, project, token.as_ref())
            .await
            .unwrap_or_default()
    };
    if !edits.is_empty() {
        let roots = crate::home::with_user_home(Roots::canonical(project, home).ok()?).ok()?;
        let (cfg, _, _) = settings::base(home)?;
        let masker = StoreSecrets::unrevealed(&cfg, token.as_ref()).masker();
        for edit in edits {
            if let Some(name) = edited_file(&roots, &masker, &edit.path) {
                notes.insert(
                    edit.id,
                    Note {
                        at: edit.at as i64,
                        files: vec![name],
                        changes: Vec::new(),
                    },
                );
            }
        }
    }
    let points: Vec<_> = all
        .into_iter()
        .rev()
        .map(|cp| json!({"id":cp.id,"kind":cp.kind,"commit":cp.commit,"note":notes.remove(&cp.id)}))
        .collect();
    Some(reply(json!({"points":points})))
}

async fn commits(home: &Path, project: &Path, path: &str, app: &Shared) -> Option<Response> {
    let ck = crate::checkpoints::reader(home, project).ok()?;
    let commits = ck.file_commits(path).await?;
    let (cfg, _, _) = settings::base(home)?;
    let token = app.session.memory.token();
    let mask = StoreSecrets::unrevealed(&cfg, token.as_ref()).masker();
    let limited = commits.len() > 20;
    let rows: Vec<_> = commits
        .into_iter()
        .take(20)
        .map(|c| json!({"id":c.id, "at":c.unix_seconds*1000, "title":mask.mask(&c.subject)}))
        .collect();
    Some(reply(json!({"rows":rows,"limited":limited})))
}

pub(super) async fn show(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let mut req: Request = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    if req.reference.is_some()
        && !matches!(
            req.action,
            Action::References
                | Action::Compare
                | Action::GitCompare
                | Action::Proof
                | Action::Artifacts
                | Action::Artifact
                | Action::ArtifactMeta
        )
    {
        return Err(Code::BAD_REQUEST);
    }
    let id = req.id;
    let current = || app.session.workspace_project(id).ok_or(Code::CONFLICT);
    let (home, project) = current()?;
    if matches!(
        req.action,
        Action::Outside
            | Action::Checks
            | Action::Proof
            | Action::Artifacts
            | Action::Artifact
            | Action::ArtifactMeta
    ) {
        if !req.path.is_empty() {
            return Err(Code::BAD_REQUEST);
        }
    } else if req.action == Action::Find {
        if req.path.trim().is_empty()
            || req.path.len() > 1024
            || req.path.chars().any(char::is_control)
        {
            return Err(Code::BAD_REQUEST);
        }
    } else if !(relative(&req.path)
        || (req.path.is_empty()
            && matches!(
                req.action,
                Action::List | Action::Status | Action::Checkpoints | Action::Studies
            )))
    {
        return Err(Code::BAD_REQUEST);
    }
    let _slot = READERS
        .acquire()
        .await
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    let active = app.session.workspace_store(id);
    let Some((reader, trust)) = settings::trusted_snapshot(&home, &project, active.as_ref())
        .await
        .map_err(|_| Code::CONFLICT)?
    else {
        return Ok(reply(json!({"untrusted":true})));
    };
    if req.action == Action::Proof {
        let reference = req
            .reference
            .as_deref()
            .filter(|s| s.len() <= 150)
            .ok_or(Code::BAD_REQUEST)?;
        let Some((path, digest)) = crate::inspect::resolve_media(&reader, reference).await else {
            return Ok(reply(json!({"unavailable":true})));
        };
        if !relative(&path) {
            return Err(Code::BAD_REQUEST);
        }
        req.path = path;
        req.reference = Some(digest);
    }
    // Release the standalone journal lock before the second trust check.
    // Simple previews and Git need no reader while loading the actual file.
    let result = match req.action {
        Action::Checks => {
            let (cfg, _, _) = settings::base(&home).ok_or(Code::CONFLICT)?;
            let token = app.session.memory.token();
            let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
            let items = crate::memory::checks::inspect_trusted(&home, &project, &secrets, &reader)
                .await
                .map_err(|_| Code::CONFLICT)?;
            drop(reader);
            let rows: Vec<_> = items.iter().map(|(check, proof)| {
                json!({"command":check.command,"file":check.manifest,"purpose":check.purpose,
                    "seq":proof.as_ref().map(|p|p.seq().0.to_string()),"date":proof.as_ref().map(|p|p.date().to_string())})
            }).collect();
            Some(reply(
                json!({"rows":rows,"editable":app.session.can_edit(id),
                "full":app.session.current_memory_mode()==crate::memory::MemoryMode::Full}),
            ))
        }
        Action::Outside => {
            let events = reader
                .recent_project_events(EventKind::BoundaryOutside, MAX_OUTSIDE + 1)
                .await;
            drop(reader);
            let (cfg, _, _) = settings::base(&home).ok_or(Code::CONFLICT)?;
            let token = app.session.memory.token();
            let mask = StoreSecrets::unrevealed(&cfg, token.as_ref()).masker();
            events
                .ok()
                .map(|events| reply(outside_rows(&events, &mask)))
        }
        Action::History => history(reader, &home, &project, &req.path).await,
        Action::Compare | Action::GitCompare => {
            compare::show(reader, &home, &project, &req, &app).await
        }
        Action::Commits | Action::References => {
            drop(reader);
            let (h, p, path) = (home.clone(), project.clone(), req.path.clone());
            let visible = tokio::task::spawn_blocking(move || {
                let roots = crate::home::with_user_home(Roots::canonical(&p, &h).ok()?).ok()?;
                let file = checked(&roots, &path)?;
                paths::stat_checked(&file).ok()?.is_file().then_some(())?;
                let f = paths::open_checked(&file, false).ok()?;
                (f.metadata().ok()?.is_file() && paths::single_link(&f).ok()?).then_some(())
            })
            .await
            .ok()
            .flatten();
            if visible.is_none() || current()? != (home.clone(), project.clone()) {
                return Err(Code::CONFLICT);
            }
            if req.action == Action::Commits {
                commits(&home, &project, &req.path, &app).await
            } else {
                let mode = app.session.current_memory_mode();
                let data = super::memory::file_references(
                    &app.session.memory,
                    &project,
                    &trust,
                    mode,
                    &req.path,
                    req.reference.as_deref(),
                )
                .await;
                if app.session.current_memory_mode() != mode {
                    return Err(Code::CONFLICT);
                }
                Some(reply(
                    data.unwrap_or_else(|message| json!({"message":message})),
                ))
            }
        }
        Action::Replay => {
            replay::show(
                reader,
                &home,
                &project,
                req.path.parse().map_err(|_| Code::BAD_REQUEST)?,
                app.session.memory.token(),
            )
            .await
        }
        Action::Checkpoints => {
            checkpoints(reader, &home, &project, app.session.memory.token()).await
        }
        Action::Migrations => {
            drop(reader);
            let report = crate::migrations::preview(&home, &project, &req.path).await;
            Some(reply(
                json!({"report":report.render(false),"ok":report.success()}),
            ))
        }
        _ => {
            drop(reader);
            let (h, p) = (home.clone(), project.clone());
            let token = app.session.memory.token();
            let changes = if req.action == Action::Status {
                let ck = crate::checkpoints::reader(&home, &project).map_err(|_| Code::CONFLICT)?;
                let Some(rows) = ck.working_changes().await else {
                    return Ok(reply(json!({"unavailable":true})));
                };
                let mut changes = HashMap::new();
                for (path, code) in rows {
                    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
                    if folder == req.path {
                        changes.insert(name.to_owned(), code);
                    }
                }
                Some(changes)
            } else {
                None
            };
            let can_edit = app.session.can_edit(id);
            tokio::task::spawn_blocking(move || browse(&h, &p, req, token, changes, can_edit))
                .await
                .ok()
                .flatten()
        }
    };
    if !settings::trusted_snapshot(&home, &project, active.as_ref())
        .await
        .is_ok_and(|pair| pair.is_some_and(|(_, set)| set == trust))
        || current()? != (home, project)
    {
        return Err(Code::CONFLICT);
    }
    Ok(result.unwrap_or_else(|| reply(json!({"unavailable":true}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use za_protocol::{Actor, EventId, RunId, Seq};

    fn roots() -> Roots {
        let project = std::env::current_dir().unwrap().join("project");
        Roots {
            za_home: project.join("agent"),
            project,
            home: None,
            sealed: vec![],
        }
    }

    #[test]
    fn outside_is_a_bounded_log_without_paths_or_tool_data() {
        let value = ["for", "testing", "only"].join("-");
        let mask = za_secrets::SecretMasker::new(vec![("fixture".to_owned(), value.clone())]);
        let mut event = Event {
            seq: Seq(7),
            id: EventId::new(),
            run_id: RunId::new(),
            parent_seq: None,
            ts: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Runtime,
            kind: EventKind::BoundaryOutside,
            schema_v: za_protocol::SCHEMA_V,
            payload: json!({"tool":"private","paths":[
                {"path":"/private/notes.txt","access":"read"},
                {"path":r"D:\private\english.md","access":"write"},
                {"path":"/private/.env","access":"exec"},
                {"path":value,"access":"read"},
                {"path":"unexpected","access":"private"}
            ]}),
            blob_ref: None,
            tainted: false,
        };
        let report = outside_rows(std::slice::from_ref(&event), &mask);
        assert_eq!(report["rows"].as_array().unwrap().len(), 4);
        assert_eq!(report["rows"][0]["name"], "notes.txt");
        assert_eq!(report["rows"][1]["name"], "english.md");
        assert!(report["rows"][2]["name"].is_null());
        assert!(report["rows"][3]["name"].is_null());
        assert!(!report.to_string().contains("private"));
        let limited = outside_rows(&vec![event.clone(); MAX_OUTSIDE], &mask);
        assert_eq!(limited["limited"], true);
        assert_eq!(limited["rows"].as_array().unwrap().len(), MAX_OUTSIDE);
        event.tainted = true;
        let mut fake = event.clone();
        fake.tainted = false;
        fake.actor = Actor::Tool;
        assert_eq!(outside_rows(&[fake, event], &mask)["rows"], json!([]));
    }

    #[test]
    fn checkpoint_names_do_not_disclose_excluded_files() {
        let roots = roots();
        let value = ["for", "testing", "only"].join("-");
        let masker = za_secrets::SecretMasker::new(vec![("fixture".to_owned(), value.clone())]);
        let file = roots.project.join("книга").join("введение.md");
        assert_eq!(
            edited_file(&roots, &masker, file.to_str().unwrap()).as_deref(),
            Some("книга/введение.md")
        );
        let outside = roots.project.parent().unwrap().join("outside.txt");
        for path in [
            ".env",
            "private.key",
            "agent/journal.db",
            "../outside.txt",
            outside.to_str().unwrap(),
            &value,
        ] {
            assert!(edited_file(&roots, &masker, path).is_none());
        }
    }

    #[test]
    fn link_edit_only_to_preceding_snapshot_of_same_call_and_run() {
        let run = RunId::new();
        let event = |seq, run_id, kind, payload| Event {
            seq: Seq(seq),
            id: EventId::new(),
            run_id,
            parent_seq: None,
            ts: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Tool,
            kind,
            schema_v: za_protocol::SCHEMA_V,
            payload,
            blob_ref: None,
            tainted: false,
        };
        let change = |seq, run_id| {
            event(
                seq,
                run_id,
                EventKind::FileChanged,
                json!({"call_id":"c","path":"one.md"}),
            )
        };
        let snapshot = |seq, id: &str, kind: &str| {
            event(
                seq,
                run,
                EventKind::CheckpointCreated,
                json!({"id":id,"call_id":"c","kind":kind}),
            )
        };
        let mut excluded = snapshot(9, "third", "files");
        excluded.payload["secret_skipped"] = json!(["one.md"]);
        let events = vec![
            change(10, run),
            excluded,
            change(8, run),
            snapshot(7, "none", "skipped"),
            change(6, run),
            snapshot(5, "second", "files"),
            change(4, RunId::new()),
            change(3, run),
            snapshot(2, "first", "git"),
            change(1, run),
        ];
        let notes = notes_for_events(&roots(), &za_secrets::SecretMasker::default(), events);
        assert_eq!(notes.len(), 3);
        assert_eq!(notes["first"].changes, [3]);
        assert_eq!(notes["second"].changes, [6]);
        assert_eq!(notes["second"].files, ["one.md"]);
        assert!(notes["third"].files.is_empty());
        assert!(notes["third"].changes.is_empty());
    }

    #[test]
    fn only_relative_visible_entries() {
        for name in [
            "", "/", "../other", "dir/.env", "f:zone", "a\\b", "dir//f", "a\nb", "C:/file",
        ] {
            assert!(!relative(name), "{name:?}");
        }
        assert!(relative("каталог/глава 1.md"));
    }
    #[test]
    fn media_needs_format_and_signature() {
        assert_eq!(media("jpg", b"<html>"), None);
        assert_eq!(media("svg", b"<svg>"), None);
        assert_eq!(media("txt", b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(media("png", b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(media("mp4", b"\0\0\0\x20ftyp"), Some("video/mp4"));
    }
}
