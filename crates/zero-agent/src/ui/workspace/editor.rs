//! Manual text replacement or an exclusive new copy of a pinned result from a paired, idle page.
use super::{
    Code, HeaderMap, Response, Shared, State, StoreSecrets, check, checked, relative, reply,
    settings,
};
use crate::{config, trust};
use serde::Deserialize;
use serde_json::json;
use std::{io::Read, path::Path, sync::Arc};
use za_agent::{Decision, PolicyCx, PolicySnapshot};
use za_core::{
    Access, CheckpointRequest, ToolCx, ToolKind,
    paths::{self, Roots},
};
use za_protocol::{EffectKey, RunId, RunMode};

const LIMIT: usize = 64 * 1024;
const STALE: &str = "changed";
const DENIED: &str = "denied";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    id: u64,
    path: String,
    revision: String,
    artifact: Option<String>,
    text: String,
    confirm: bool,
}

fn plain(text: &str) -> bool {
    text.len() <= LIMIT
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

pub(super) fn revision(id: u64, name: &str, text: &str) -> Option<String> {
    let file = name.rsplit('/').next()?.to_ascii_lowercase();
    if !relative(name)
        || matches!(file.as_str(), "agents.md" | "claude.md" | "skill.md")
        || text.len() > LIMIT
        || text.contains("\r\n") && text.replace("\r\n", "").contains('\n')
        || !plain(&text.replace("\r\n", "\n"))
    {
        return None;
    }
    let mut hash = blake3::Hasher::new();
    hash.update(&id.to_le_bytes())
        .update(name.as_bytes())
        .update(&[0])
        .update(text.as_bytes());
    Some(hash.finalize().to_hex().to_string())
}

pub(in crate::ui) async fn save(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    check(&app, &headers)?;
    let req: Save = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let valid = match &req.artifact {
        Some(id) => {
            id.len() == 32
                && req.text.is_empty()
                && req.revision.is_empty()
                && revision(req.id, &req.path, "").is_some()
                && req.path.len() <= 1024
                && !req.path.chars().any(za_core::text::hidden_char)
        }
        None => req.revision.len() == 64 && plain(&req.text),
    };
    if !req.confirm || !relative(&req.path) || !valid {
        return Err(Code::BAD_REQUEST);
    }
    let (home, project) = app.session.current_project(req.id).ok_or(Code::CONFLICT)?;
    let permit = app.session.reserve_edit(req.id).ok_or(Code::CONFLICT)?;
    // A disconnected browser must not release the prompt halfway through a save.
    let result = tokio::spawn(async move {
        let result = write(
            &home,
            &project,
            permit.mode,
            req,
            app.session.memory.token(),
        )
        .await;
        drop(permit);
        result
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    Ok(reply(match result {
        Ok(id) => json!({"saved":true,"checkpoint":id}),
        Err(reason) => json!({"saved":false,"reason":reason}),
    }))
}

async fn write(
    home: &Path,
    project: &Path,
    mode: RunMode,
    req: Save,
    token: Option<za_memory::Token>,
) -> Result<String, &'static str> {
    let (reader, trust) = settings::trusted_snapshot(home, project, None)
        .await
        .map_err(|_| DENIED)?
        .ok_or(DENIED)?;
    let roots = crate::home::with_user_home(Roots::canonical(project, home).map_err(|_| DENIED)?)
        .map_err(|_| DENIED)?;
    let (cfg, src, _) = settings::base(home).ok_or(DENIED)?;
    let project_cfg = trust::read_trusted(project, &trust, config::PROJECT_CONFIG)
        .map_err(|_| DENIED)?
        .as_deref()
        .map(config::parse_project_config)
        .transpose()
        .map_err(|_| DENIED)?;
    let policy = PolicySnapshot::build(&cfg.policy, project_cfg.as_ref().map(|c| &c.policy))
        .map_err(|_| DENIED)?;
    policy.check_mode(mode).map_err(|_| DENIED)?;
    let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
    let filter = secrets.checkpoint_filter();
    let mask = secrets.masker();
    let name = &req.path;
    let lex = paths::classify(&roots.project, name).map_err(|_| DENIED)?;
    let p = paths::resolve(&roots, &lex, Access::Write).map_err(|_| DENIED)?;
    if p.protected
        || !p.inside
        || checked(&roots, name).ok_or(DENIED)?.path != p.path
        || mask.mask(name) != *name
        || req.artifact.is_none()
            && !paths::stat_checked(&p).is_ok_and(|m| m.is_file() && !m.permissions().readonly())
    {
        return Err(DENIED);
    }
    let run = RunId::new();
    let agent_home = za_tools::AgentHome {
        za_home: home.to_owned(),
        project_id: crate::home::project_id(project).map_err(|_| DENIED)?,
    };
    // No model turn or transcript. Omit file content from the replay marker.
    let tool = za_tools::edit_tool_masked(
        za_tools::ReadTracker::new(),
        agent_home,
        false,
        Some(Arc::new(|_| String::new())),
    );
    let cx = PolicyCx {
        policy: &policy,
        mode,
        roots: &roots,
        trusted: true,
        trust_refused: false,
        taint: &Default::default(),
        grants: &[],
    };
    let subjects = tool.subjects(&json!({"path":name}));
    if !matches!(
        za_agent::decide(&cx, tool.spec(), &subjects, std::slice::from_ref(&p)),
        Decision::Allow | Decision::Ask { .. }
    ) {
        return Err(DENIED);
    }
    if let Some(id) = &req.artifact {
        let (row, bytes) =
            crate::ui::results::read(home, project, id, &secrets).map_err(|_| DENIED)?;
        if Path::new(&row.path).extension() != Path::new(name).extension() {
            return Err(DENIED);
        }
        let now = trust::trust_check(&reader, project)
            .await
            .map_err(|_| DENIED)?;
        if !now.trusted || now.set != trust || settings::base(home).ok_or(DENIED)?.1 != src {
            return Err(DENIED);
        }
        use std::io::Write;
        let mut file = paths::create_new_checked(&p).map_err(|_| "exists")?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "write")?;
        return Ok(String::new());
    }
    let f = paths::open_checked(&p, false).map_err(|_| STALE)?;
    if !paths::single_link(&f).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut raw = String::new();
    f.take(LIMIT as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|_| STALE)?;
    if revision(req.id, name, &raw).as_ref() != Some(&req.revision) {
        return Err(STALE);
    }
    let bom = raw.starts_with('\u{feff}');
    let old = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let next = if old.contains("\r\n") {
        req.text.replace('\n', "\r\n")
    } else {
        req.text
    };
    if old == next
        || next.len() + if bom { 3 } else { 0 } > LIMIT
        || next.starts_with('\u{feff}')
        || filter.matches(raw.as_bytes())
        || filter.matches(next.as_bytes())
        || mask.mask(&raw) != raw
        || mask.mask(&next) != next
    {
        return Err("content");
    }
    let args = json!({"path":name,"old":old,"new":next,"allow_shrink":true});
    let basis = za_core::read_basis(run, &p.path, &blake3::hash(raw.as_bytes()).to_hex());
    let key = EffectKey::derive(run, 1, 1);
    let ck = crate::checkpoints::reader(home, project)
        .map_err(|_| DENIED)?
        .with_secret_filter(filter);
    let snapshot = ck
        .editor_snapshot(
            CheckpointRequest {
                project_dir: project.to_owned(),
                run,
                effect_key: key.clone(),
                kind: ToolKind::Edit,
                paths: vec![p.path.clone()],
                trusted: true,
            },
            raw.into_bytes(),
        )
        .await
        .map_err(|_| "snapshot")?;
    let now = trust::trust_check(&reader, project)
        .await
        .map_err(|_| DENIED)?;
    if !now.trusted || now.set != trust || settings::base(home).ok_or(DENIED)?.1 != src {
        return Err(DENIED);
    }
    let call = ToolCx {
        run,
        project_dir: project.to_owned(),
        call_id: "editor".into(),
        effect_key: key,
        paths: vec![p],
        roots: Arc::new(roots),
        deadline: None,
        output_budget: None,
    };
    if tool.call_with_basis(args, call, Some(basis)).await.is_error {
        return Err("write");
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revisions_require_one_safe_text_in_one_prompt() {
        let rev = |id, path, text| revision(id, path, text);
        let token = rev(1, "a.txt", "\u{feff}a\r\nb");
        assert!(token.is_some());
        assert_ne!(token, rev(2, "a.txt", "\u{feff}a\r\nb"));
        assert_ne!(token, rev(1, "b.txt", "\u{feff}a\r\nb"));
        assert_ne!(token, rev(1, "a.txt", "a\r\nb"));
        assert!(rev(1, "a.txt", "").is_some());
        for path in ["../a", "x/AGENTS.md", "skill.MD", ".env", "dir/.git/config"] {
            assert!(rev(1, path, "ok").is_none());
        }
        for text in ["a\0b", "a\rb", "a\r\nb\n", &"a".repeat(LIMIT + 1)] {
            assert!(rev(1, "a", text).is_none());
        }
    }
}
