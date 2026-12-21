//! Read-only comparison. Selected lines go through the ordinary editor, which
//! rechecks permissions, revision and trust and captures another before-image.
use super::{Request, Response, Shared, StoreSecrets, checked, notes, reply, settings};
use serde_json::json;
use similar::{ChangeTag, TextDiff};
use std::io::Read;
use std::path::Path;
use std::time::Duration;
use za_core::paths::{self, Roots};

pub(in crate::ui) fn lines(raw: &str) -> String {
    raw.strip_prefix('\u{feff}')
        .unwrap_or(raw)
        .replace("\r\n", "\n")
}

// Empty strings mean insertion or deletion. Equal pairs retain all context,
// including the original final newline. Bound both the work and the DOM size.
pub(in crate::ui) fn blocks(current: &str, previous: &str) -> Vec<(String, String)> {
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(100))
        .diff_lines(current, previous);
    let mut groups = Vec::new();
    let mut equal = None;
    for change in diff.iter_all_changes() {
        let keep = change.tag() == ChangeTag::Equal;
        if equal != Some(keep) {
            if groups.len() >= 255 {
                return vec![(current.to_owned(), previous.to_owned())];
            }
            groups.push((String::new(), String::new()));
            equal = Some(keep);
        }
        let (before, after) = groups.last_mut().unwrap();
        if change.tag() != ChangeTag::Insert {
            before.push_str(change.value());
        }
        if change.tag() != ChangeTag::Delete {
            after.push_str(change.value());
        }
    }
    groups
}

pub(super) async fn show(
    reader: za_store::ProjectStore,
    home: &Path,
    project: &Path,
    req: &Request,
    app: &Shared,
) -> Option<Response> {
    let id = req
        .reference
        .as_deref()
        .filter(|s| !s.is_empty() && s.len() <= 106)?;
    let token = app.session.memory.token();
    let git = req.action == super::Action::GitCompare;
    let logged = !git
        && notes(&reader, home, project, token.as_ref())
            .await?
            .get(id)
            .is_some_and(|entry| entry.files.contains(&req.path));
    drop(reader);
    let (cfg, _, _) = settings::base(home)?;
    let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
    let filter = secrets.checkpoint_filter();
    let ck = crate::checkpoints::reader(home, project)
        .ok()?
        .with_secret_filter(filter);
    let previous = if git {
        ck.file_revision(&req.path, id).await?
    } else {
        ck.snapshot_text(project, id, &req.path, logged).await?
    };
    let (name, prompt, home, project) = (
        req.path.clone(),
        req.id,
        home.to_owned(),
        project.to_owned(),
    );
    let editable = app.session.can_edit(prompt);
    tokio::task::spawn_blocking(move || {
        let roots = crate::home::with_user_home(Roots::canonical(&project, &home).ok()?).ok()?;
        let path = checked(&roots, &name)?;
        let meta = paths::stat_checked(&path).ok()?;
        if !meta.is_file() || meta.len() > 65536 {
            return None;
        }
        let file = paths::open_checked(&path, false).ok()?;
        if !paths::single_link(&file).ok()? {
            return None;
        }
        let mut current = String::new();
        file.take(65537).read_to_string(&mut current).ok()?;
        let revision = super::editor::revision(prompt, &name, &current)?;
        super::editor::revision(prompt, &name, &previous)?;
        let mask = secrets.masker();
        if secrets.checkpoint_filter().matches(current.as_bytes())
            || [&name, &current, &previous]
                .iter()
                .any(|s| mask.mask(s) != **s)
        {
            return None;
        }
        let (now, before) = (lines(&current), lines(&previous));
        if now
            .chars()
            .chain(before.chars())
            .any(|c| !matches!(c, '\n' | '\t') && za_core::text::hidden_char(c))
        {
            return None;
        }
        if git {
            return Some(reply(json!({"parts":blocks(&before,&now)})));
        }
        let parts = blocks(&now, &before);
        let allow = editable && !meta.permissions().readonly();
        Some(reply(
            json!({"text":current, "revision":allow.then_some(revision), "parts":parts}),
        ))
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_roundtrip_for_each_side_and_independent_changes() {
        let old = lines("\u{feff}один\r\nмежду\r\nтри\r\n");
        let now = "1\nмежду\n3";
        let parts = blocks(now, &old);
        assert_eq!(parts.len(), 3);
        assert_eq!(
            format!("{}{}{}", parts[0].1, parts[1].0, parts[2].0),
            "один\nмежду\n3"
        );
        for (a, b) in [("", "ok"), ("ok", ""), ("x", "x\n"), (now, &old), ("", "")] {
            let groups = blocks(a, b);
            assert_eq!(groups.iter().map(|g| g.0.as_str()).collect::<String>(), a);
            assert_eq!(groups.iter().map(|g| g.1.as_str()).collect::<String>(), b);
        }
    }
}
