use super::{New, PAGE, insert, list, read, snapshot};
use crate::{
    memory::{
        MemoryMode,
        sync::publish::{Destination, Review},
    },
    secret::StoreSecrets,
    ui::{App, components::Runtime, dialog, settings, workspace},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use za_core::{
    Access, Approval, BoxFuture, RawPath, RiskClass, Subjects, Tool, ToolCx, ToolKind, ToolOutput,
    ToolRegistry, ToolSchema, ToolSpec,
};
use za_protocol::{EffectClass, RunRole, Tier};
use za_store::ProjectStore;

#[derive(Clone)]
struct OutputTool {
    gateway: Option<Arc<za_web::WebGateway>>,
    spec: ToolSpec,
    home: PathBuf,
    store: ProjectStore,
    trust: String,
    project: String,
    controller: Option<Weak<App>>,
    thread: String,
    memory: Option<Arc<za_memory::ZamMemory>>,
}

pub(in crate::ui) fn register(
    tools: &mut ToolRegistry,
    home: &Path,
    store: &ProjectStore,
    rt: &Runtime,
) {
    let memory = rt.memory.as_ref().and_then(|(mode, port)| {
        (*mode == MemoryMode::Full && port.solution_guid().is_some()).then(|| port.clone())
    });
    let id = json!({"type":"string","description":"Exact artifact id, from show_artifact or list_artifacts"});
    for (name, description, props, required, kind, risk, class) in [
        (
            "web_media",
            "Display and pin one permitted public image, audio, video or PDF from a direct HTTPS file URL, within web size limits. Cite the source and verify usage rights. No login, streaming pages or protected recordings. For intermediate inputs such as montage photos set display=false and use restore_artifact to access the files. If only a page is available share the verified page link.",
            json!({"url":{"type":"string"},"title":{"type":"string"},"display":{"type":"boolean","description":"Show in chat (default true). Set false to collect in Results only."}}),
            json!(["url", "title"]),
            ToolKind::Read,
            RiskClass::Network,
            EffectClass::Idempotent,
        ),
        (
            "show_artifact",
            "After creating a plot or useful file, ALWAYS call this to display and pin the exact project file in chat. For plots show PNG so a follow-up report embeds the image. For interactive charts also show CSV with named numeric axes. To show a prior result use id instead of path. Never paste base64.",
            json!({"path":{"type":"string","description":"Project relative file, up to 64 MiB"},"title":{"type":"string"},"id":id}),
            json!([]),
            ToolKind::Read,
            RiskClass::Read,
            EffectClass::Idempotent,
        ),
        (
            "list_artifacts",
            "Find previous results and exact versions before asking for a file or repeating work. Current conversation first. Set project=true to include other chats in this project. Follow next_offset.",
            json!({"project":{"type":"boolean"},"offset":{"type":"integer","minimum":0}}),
            json!([]),
            ToolKind::Read,
            RiskClass::Read,
            EffectClass::ReadOnly,
        ),
        (
            "restore_artifact",
            "Copy a pinned result to a NEW project file with the same extension for reuse, analysis or operator upload. Never replaces existing files.",
            json!({"path":{"type":"string"},"id":id}),
            json!(["id", "path"]),
            ToolKind::Edit,
            RiskClass::LocalWrite,
            EffectClass::NonIdempotent,
        ),
        (
            "publish_artifacts",
            "Only when requested, save a permanent ZeroAIMemory project report including exact artifacts in order. Write Markdown explanations in body. Files and plots are appended automatically. Never include file links, base64 or secrets.",
            json!({"title":{"type":"string"},"body":{"type":"string"},"artifacts":{"type":"array","items":id,"minItems":1,"maxItems":64}}),
            json!(["title", "body", "artifacts"]),
            ToolKind::Remote,
            RiskClass::Publish,
            EffectClass::Idempotent,
        ),
    ] {
        if rt
            .frozen
            .as_ref()
            .is_some_and(|tools| !tools.contains(name))
            || risk == RiskClass::Network && rt.media_gateway.is_none()
            || risk == RiskClass::Publish && memory.is_none()
        {
            continue;
        }
        let schema = ToolSchema {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type":"object","properties":props,"required":required,"additionalProperties":false}),
        };
        let spec = ToolSpec {
            schema,
            class,
            kind,
            risk,
            approval: if risk == RiskClass::Publish {
                Approval::Always
            } else {
                Approval::Mode
            },
            roles: vec![RunRole::Top],
            min_tier: Tier::Small,
            timeout: Duration::from_secs(60),
            output_limit: Some(8192),
            tainted: true,
        };
        tools
            .register(Arc::new(OutputTool {
                gateway: rt.media_gateway.clone(),
                spec,
                home: home.into(),
                store: store.clone(),
                trust: rt.trust.clone(),
                project: rt.project.clone(),
                controller: dialog::controller(),
                thread: dialog::thread_id().unwrap_or_default(),
                memory: memory.clone(),
            }))
            .expect("distinct output tools");
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Args {
    path: Option<String>,
    id: Option<String>,
    title: String,
    offset: usize,
    project: bool,
}

const BAD: &str = "Use an existing, non-secret project file (1 byte to 64 MiB), or an exact artifact id from list_artifacts. No hidden paths or links.";
const UNAVAILABLE: &str = "Artifact not available in this project. Use list_artifacts.";

impl OutputTool {
    fn apply(&self, cx: ToolCx, args: Args, secrets: StoreSecrets) -> Result<Value, &'static str> {
        let project = &cx.project_dir;
        let home = &self.home;
        let name = self.spec.schema.name.as_str();
        let mask = secrets.masker();
        if name == "list_artifacts" {
            let rows = list(
                home,
                project,
                (!args.project).then_some(self.thread.as_str()),
                args.offset,
            )
            .map_err(|_| UNAVAILABLE)?;
            let mut out = Vec::new();
            for r in &rows {
                let row = json!({"id":r.id,"path":mask.mask(&r.path),"title":mask.mask(&r.title),"version":r.version,"bytes":r.size,"current_chat":!args.project || r.thread==self.thread,"created_ms":r.created});
                if !out.is_empty()
                    && serde_json::to_vec(&out).unwrap().len() + row.to_string().len() > 6900
                {
                    break;
                }
                out.push(row);
            }
            return Ok(
                json!({"next_offset":(rows.len()==PAGE || out.len()<rows.len()).then_some(args.offset+out.len()),"items":out}),
            );
        }
        let write = name == "restore_artifact";
        let result = if let Some(path) = &args.path {
            if path.len() > 1024
                || !workspace::relative(path)
                || mask.mask(path) != *path
                || path.chars().any(za_core::text::hidden_char)
            {
                return Err(BAD);
            }
            let p = cx
                .paths
                .first()
                .filter(|p| p.inside && !p.protected)
                .ok_or(BAD)?;
            if p.path != workspace::checked(&cx.roots, path).ok_or(BAD)?.path {
                return Err(BAD);
            }
            if write {
                let (row, bytes) =
                    read(home, project, &args.id.ok_or(BAD)?, &secrets).map_err(|_| UNAVAILABLE)?;
                if Path::new(&row.path).extension() != Path::new(path).extension() {
                    return Err("Keep the original file extension.");
                }
                let mut file = za_core::paths::create_new_checked(p)
                    .map_err(|_| "Choose an unused path in an existing project directory.")?;
                file.write_all(&bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(|_| "Write incomplete. Verify the destination before reuse.")?;
                return Ok(
                    json!({"created":path,"bytes":bytes.len(),"digest":blake3::hash(&bytes).to_hex().as_str()}),
                );
            }
            if args.id.is_some()
                || args.title.len() > 512
                || args.title.chars().any(za_core::text::hidden_char)
                || mask.mask(&args.title) != args.title
            {
                return Err(BAD);
            }
            let bytes = snapshot(p, &secrets).map_err(|_| BAD)?;
            let title = if args.title.trim().is_empty() {
                path.rsplit('/').next().unwrap()
            } else {
                args.title.trim()
            };
            insert(
                home,
                project,
                New {
                    path,
                    title,
                    run: &cx.run.to_string(),
                    thread: &self.thread,
                    effect: &cx.effect_key.0,
                    display: true,
                },
                &bytes,
            )
            .map_err(|_| "Unable to store this result. Check profile storage.")?
        } else if !write {
            let row = read(home, project, &args.id.ok_or(BAD)?, &secrets)
                .map_err(|_| UNAVAILABLE)?
                .0;
            super::redisplay(
                home,
                project,
                &cx.effect_key.0,
                &row.id,
                &cx.run.to_string(),
                &self.thread,
            )
            .map_err(|_| UNAVAILABLE)?;
            row
        } else {
            return Err(BAD);
        };
        if let Some(app) = self.controller.as_ref().and_then(Weak::upgrade) {
            app.session
                .emit("artifact", json!({"id":result.id}).to_string());
        }
        Ok(
            json!({"artifact":result.id,"title":mask.mask(&result.title),"version":result.version,"path":mask.mask(&result.path),"bytes":result.size}),
        )
    }

    async fn publish(
        &self,
        cx: &ToolCx,
        args: Value,
        app: Option<&App>,
    ) -> Result<Value, &'static str> {
        const FAILED: &str = "Report not confirmed. Check project write access, attachment sizes and Markdown. Retry only with identical ids and text.";
        let port = self.memory.as_ref().ok_or(FAILED)?;
        let current = || app.is_none_or(|a| a.session.current_memory_mode() == MemoryMode::Full);
        if !current() || !port.verify_write_access().await {
            return Err(FAILED);
        }
        let review = Review::artifacts(
            args,
            port.solution_guid().ok_or(FAILED)?,
            port.link().client().base(),
        )
        .ok_or(FAILED)?;
        let result = review
            .save(
                &self.home,
                &cx.project_dir,
                current,
                Destination::Report,
                Some(&self.store),
            )
            .await
            .map_err(|_| FAILED)?;
        if let Some(app) = app {
            app.session
                .emit("artifact", json!({"report":result}).to_string())
        }
        // Keep private server addresses out of the model context.
        Ok(json!({"saved":true,"report":result["id"]}))
    }

    async fn fetch_media(&self, cx: ToolCx, args: Value) -> ToolOutput {
        let Some(gw) = self.gateway.as_ref() else {
            return ToolOutput::error("Web disabled");
        };
        let Some(url) = args["url"]
            .as_str()
            .and_then(|s| za_web::parse_url(s).ok())
            .filter(|url| {
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
            })
        else {
            return ToolOutput::error("Use a direct public HTTPS file URL without credentials.");
        };
        let display = args["display"].as_bool().unwrap_or(true);
        let title = args["title"].as_str().unwrap_or("").trim().to_string();
        let Some((cfg, _, _)) = settings::base(&self.home) else {
            return ToolOutput::error(BAD);
        };
        let app = self.controller.as_ref().and_then(Weak::upgrade);
        let token = app
            .as_ref()
            .and_then(|a| a.session.memory.token())
            .or_else(crate::config::memory_token_from_env);
        let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
        if title.is_empty()
            || title.len() > 512
            || title.chars().any(za_core::text::hidden_char)
            || secrets.masker().mask(&title) != title
            || secrets.masker().mask(url.as_str()) != url.as_str()
            || !self.authorized(&cx).await
        {
            return ToolOutput::error(
                "Check project access and provide a public URL and short title without secrets.",
            );
        }
        let deadline = cx.deadline.unwrap_or_else(|| {
            za_core::call_deadline(std::time::Instant::now(), self.spec.timeout)
        });
        let reply = gw.get(&url, tokio::time::Instant::from_std(deadline)).await;
        let mut out = match reply.result {
            Err(e) => ToolOutput::error(e.text()),
            Ok(b) if b.truncated => {
                ToolOutput::error("File exceeds the configured web limit. Share the source link.")
            }
            Ok(b) if b.status != 200 || b.final_url.scheme() != "https" => {
                ToolOutput::error(format!("No complete HTTPS file (HTTP {}).", b.status))
            }
            Ok(b) => {
                if let Some(ext) = media_format(b.content_type.as_deref().unwrap_or(""), &b.bytes)
                    && self.authorized(&cx).await
                {
                    let tool = self.clone();
                    match tokio::task::spawn_blocking(move || {
                        if b.bytes.len() as u64 > super::MAX
                            || secrets.checkpoint_filter().matches(&b.bytes)
                        {
                            return None;
                        }
                        let path =
                            format!("media-{}.{}", &blake3::hash(&b.bytes).to_hex()[..16], ext);
                        insert(
                            &tool.home,
                            &cx.project_dir,
                            New {
                                path: &path,
                                title: &title,
                                run: &cx.run.to_string(),
                                thread: &tool.thread,
                                effect: &cx.effect_key.0,
                                display,
                            },
                            &b.bytes,
                        )
                        .ok()
                    })
                    .await
                    {
                        Ok(Some(row)) => {
                            if display && let Some(a) = app {
                                a.session.emit("artifact", json!({"id":row.id}).to_string())
                            }
                            ToolOutput::ok(json!({"artifact":row.id,"title":row.title,"format":ext,"displayed":display,"bytes":row.size}).to_string())
                        }
                        _ => ToolOutput::error(UNAVAILABLE),
                    }
                } else {
                    ToolOutput::error(
                        "Expected a supported direct media file. For a player page, provide a link instead.",
                    )
                }
            }
        };
        out.requests = reply.requests.into_boxed_slice();
        out.taint = Some(za_protocol::taint_origin::WEB.into());
        out
    }

    async fn authorized(&self, cx: &ToolCx) -> bool {
        let t = crate::trust::trust_check(&self.store, &cx.project_dir).await;
        t.is_ok_and(|t| t.trusted && t.set.hash() == self.trust)
            && crate::home::project_id(&cx.project_dir).ok().as_ref() == Some(&self.project)
    }

    async fn invoke(&self, cx: ToolCx, args: Value) -> Result<Value, &'static str> {
        if !self.authorized(&cx).await {
            return Err("Project access changed");
        }
        let app = self.controller.as_ref().and_then(Weak::upgrade);
        if self.spec.risk == RiskClass::Publish {
            let publish = self.publish(&cx, args, app.as_deref());
            return match &app {
                Some(a) => dialog::with_memory_profile(&a.session, publish).await,
                None => publish.await,
            };
        }
        let token = app
            .as_ref()
            .and_then(|a| a.session.memory.token())
            .or_else(crate::config::memory_token_from_env);
        let args = serde_json::from_value(args).map_err(|_| BAD)?;
        let tool = self.clone();
        tokio::task::spawn_blocking(move || {
            let (cfg, _, _) = settings::base(&tool.home).ok_or(BAD)?;
            tool.apply(cx, args, StoreSecrets::unrevealed(&cfg, token.as_ref()))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    }
}

// Pin passive formats only. Never infer the type from a URL, or turn a web page
// or a signed URL into a browser request or an executable project file.
fn media_format(header: &str, data: &[u8]) -> Option<&'static str> {
    let mime = header.split(';').next()?.trim().to_ascii_lowercase();
    match mime.as_str() {
        "application/pdf" if data.starts_with(b"%PDF-") => Some("pdf"),
        "audio/mpeg"
            if data.starts_with(b"ID3")
                || data.first() == Some(&0xff) && data.get(1).is_some_and(|b| b & 0xe0 == 0xe0) =>
        {
            Some("mp3")
        }
        "audio/wav" | "audio/x-wav"
            if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE") =>
        {
            Some("wav")
        }
        "audio/flac" if data.starts_with(b"fLaC") => Some("flac"),
        "audio/ogg" if data.starts_with(b"OggS") => Some("ogg"),
        "audio/mp4" if data.get(4..8) == Some(b"ftyp") => Some("m4a"),
        "audio/webm" if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => Some("weba"),
        _ => [
            "png", "jpg", "gif", "webp", "bmp", "mp4", "webm", "ogv", "mov",
        ]
        .into_iter()
        .find(|ext| workspace::media(ext, data) == Some(mime.as_str())),
    }
}

#[test]
fn only_matching_passive_media() {
    assert_eq!(
        media_format("image/gif; charset=binary", b"GIF89a..."),
        Some("gif")
    );
    assert_eq!(media_format("audio/wav", b"RIFF1234WAVE"), Some("wav"));
    assert_eq!(media_format("audio/wav", b"RIFF1234WEBP"), None);
    assert_eq!(media_format("video/mp4", b"<html>Player</html>"), None);
    assert_eq!(media_format("text/html", b"GIF89a"), None);
    assert_eq!(media_format("image/svg+xml", b"<svg/>"), None);
}

impl Tool for OutputTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    fn subjects(&self, args: &Value) -> Subjects {
        let mut s = Subjects::default();
        if self.spec.risk == RiskClass::Network {
            let host = args["url"]
                .as_str()
                .and_then(|s| za_web::parse_url(s).ok())
                .and_then(|u| u.host_str().and_then(za_core::net::normalize_host));
            s.network = true;
            s.hosts_unknown = host.is_none();
            s.hosts = host.into_iter().collect();
            return s;
        }
        if let Some(p) = args["path"].as_str() {
            s.paths.push(RawPath {
                arg: p.to_owned(),
                access: if self.spec.kind == ToolKind::Edit {
                    Access::Write
                } else {
                    Access::Read
                },
            });
        }
        s
    }
    fn call(&self, args: Value, cx: ToolCx) -> BoxFuture<'static, ToolOutput> {
        let tool = self.clone();
        Box::pin(async move {
            if tool.spec.risk == RiskClass::Network {
                return tool.fetch_media(cx, args).await;
            }
            match tool.invoke(cx, args).await {
                Ok(data) => ToolOutput {
                    content: data.to_string(),
                    ..Default::default()
                },
                Err(e) => ToolOutput::error(e),
            }
        })
    }
}
