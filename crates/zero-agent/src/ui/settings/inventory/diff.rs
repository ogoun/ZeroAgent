//! Explicit line comparison for one bundled file. Both the path and its
//! counterpart come from the binary. Never open a path supplied by the UI.
use super::{base, managed, skills, trusted_files};
use crate::{
    secret::StoreSecrets,
    ui::workspace::compare::{blocks, lines},
};
use serde_json::{Value, json};
use std::{fmt::Write, io::Read, path::Path};
use za_core::{
    Access,
    paths::{self, Roots},
};

const MAX: usize = 65536;

fn changes(old: &str, new: &str) -> Option<String> {
    let (a, b) = (lines(old), lines(new));
    if a.chars()
        .chain(b.chars())
        .any(|c| !matches!(c, '\n' | '\t') && za_core::text::hidden_char(c))
    {
        return None;
    }
    if a == b {
        return Some("Различаются только BOM или окончания строк.".to_owned());
    }
    let mut result = String::from("− Поставка\n+ Проект\n\n");
    let (mut left, mut right) = (1, 1);
    for (before, after) in blocks(&a, &b) {
        if before == after {
            let count = before.lines().count();
            left += count;
            right += count;
            continue;
        }
        for (prefix, part, n) in [("−", before, &mut left), ("+", after, &mut right)] {
            for line in part.split_inclusive('\n') {
                if result.len() + line.len() + 64 > MAX {
                    result.push_str("… Показана часть различий.");
                    return Some(result);
                }
                let text = line.strip_suffix('\n');
                writeln!(
                    result,
                    "{prefix} {n}  {}{}",
                    text.unwrap_or(line),
                    if text.is_none() {
                        " ⟵ без перевода строки"
                    } else {
                        ""
                    }
                )
                .ok()?;
                *n += 1;
            }
        }
    }
    Some(result)
}

pub(in crate::ui::settings) async fn diff(
    home: &Path,
    project: &Path,
    token: Option<za_memory::Token>,
    (name, index): (String, u16),
    active: Option<&za_store::ProjectStore>,
) -> Option<Value> {
    let pack = managed::package(&name)?;
    let (file, bundled) = pack.files.into_iter().nth(usize::from(index))?;
    if bundled.len() > MAX {
        return None;
    }
    let trust = trusted_files(home, project, active).await.ok()??;
    let snapshot = trust.clone();
    let (cfg, _, _) = base(home)?;
    let (root, profile) = (project.to_owned(), home.to_owned());
    let text = tokio::task::spawn_blocking(move || {
        let (project_skills, _) = skills::project_skills(&root, &snapshot).ok()?;
        let project_skills = project_skills?;
        let tree = project_skills
            .trees
            .iter()
            .find(|t| t.rel == ".zero-agent/skills")?;
        let rel = format!("{name}/{file}");
        let expected = tree.files.get(&rel)?;
        if expected.len() != 64 || expected == blake3::hash(&bundled).to_hex().as_str() {
            return None;
        }
        let roots = crate::home::with_user_home(Roots::canonical(&root, &profile).ok()?).ok()?;
        let lex = paths::classify(&roots.project, &format!("{}/{rel}", tree.rel)).ok()?;
        let path = paths::resolve(&roots, &lex, Access::Read).ok()?;
        if !path.inside || path.protected || path.path != lex.as_path() {
            return None;
        }
        let meta = paths::stat_checked(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX as u64 {
            return None;
        }
        let f = paths::open_checked(&path, false).ok()?;
        if !paths::single_link(&f).ok()? {
            return None;
        }
        let mut current = String::new();
        f.take(MAX as u64 + 1).read_to_string(&mut current).ok()?;
        if current.len() > MAX || blake3::hash(current.as_bytes()).to_hex().as_str() != expected {
            return None;
        }
        let previous = std::str::from_utf8(&bundled).ok()?;
        let secrets = StoreSecrets::unrevealed(&cfg, token.as_ref());
        let filter = secrets.checkpoint_filter();
        let mask = secrets.masker();
        if [current.as_str(), previous]
            .into_iter()
            .any(|s| filter.matches(s.as_bytes()) || mask.mask(s) != s)
        {
            return None;
        }
        changes(previous, &current)
    })
    .await
    .ok()??;
    (trusted_files(home, project, active).await.ok()?? == trust).then(|| json!({"lines":text}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_are_per_side_and_unchanged_lines_are_omitted() {
        let text = changes("a\r\nb\r\nc\r\nd", "а\nа2\nb\nc\nд\n").unwrap();
        assert_eq!(
            text,
            "− Поставка\n+ Проект\n\n− 1  a\n+ 1  а\n+ 2  а2\n− 4  d ⟵ без перевода строки\n+ 5  д\n"
        );
        assert!(
            changes("\u{feff}тест\r\n", "тест\n")
                .unwrap()
                .contains("BOM")
        );
        assert!(changes("a", "a\0b").is_none());
        assert!(changes("a", "a\u{202e}b").is_none());
    }
}
