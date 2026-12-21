//! Просмотр только отчётов /study. Никакой навигации по рабочему каталогу.
use super::{MAX_ENTRIES, MIB, Roots, StoreSecrets, Value, checked, json, paths};
use std::fs::File;
use std::io::{ErrorKind, Read};

const DIR: &str = ".zero-agent/work/studies";
const HEADER: &str = "# Сверка источников\n\n    Проверено источников ";
const LIMIT: u64 = 2 * MIB;
const RECENT: usize = 80;

fn canonical(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| {
        u.get_version_num() == 7 && u.get_variant() == uuid::Variant::RFC4122 && u.to_string() == id
    })
}

fn report(roots: &Roots, id: &str) -> Option<File> {
    if !canonical(id) {
        return None;
    }
    let path = checked(roots, &format!("{DIR}/{id}/report.md"))?;
    if !paths::stat_checked(&path).ok()?.is_file() {
        return None;
    }
    let file = paths::open_checked(&path, false).ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.len() <= LIMIT && paths::single_link(&file).ok()?).then_some(file)
}

fn counts(prefix: &[u8]) -> Option<(u16, u16)> {
    let line = prefix.strip_prefix(HEADER.as_bytes())?;
    let end = line.iter().position(|&b| b == b'\n')?;
    let (a, b) = std::str::from_utf8(&line[..end]).ok()?.split_once(" из ")?;
    let (used, total) = (a.parse::<u16>().ok()?, b.parse::<u16>().ok()?);
    (used > 0 && used <= total && total <= 500).then_some((used, total))
}

fn summary(roots: &Roots, id: &str) -> Option<Value> {
    let file = report(roots, id)?;
    let at = file
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis();
    // Return only numbers. Do not fetch, parse or return the findings for the list.
    let mut prefix = Vec::new();
    file.take(128).read_to_end(&mut prefix).ok()?;
    let (used, total) = counts(&prefix)?;
    Some(json!({"id":id,"at":at,"used":used,"total":total}))
}

pub(super) fn read(roots: &Roots, secrets: &StoreSecrets, id: &str) -> Option<Value> {
    if !id.is_empty() {
        let mut text = String::new();
        report(roots, id)?
            .take(LIMIT + 1)
            .read_to_string(&mut text)
            .ok()?;
        if text.len() as u64 > LIMIT
            || counts(text.as_bytes()).is_none()
            || text
                .lines()
                .skip(1)
                .any(|s| !s.is_empty() && !s.starts_with("    "))
            || text.chars().any(|c| c.is_control() && c != '\n')
            || secrets.masker().mask(&text) != text
        {
            return None;
        }
        return Some(json!({"text":text}));
    }
    let dir = checked(roots, DIR)?;
    let names = match paths::directory_snapshot(&dir, MAX_ENTRIES) {
        Ok(v) => v,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(json!({"rows":[]})),
        Err(_) => return None,
    };
    let mut ids: Vec<_> = names
        .iter()
        .filter_map(|s| s.to_str())
        .filter(|s| canonical(s))
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    let rows: Vec<_> = ids
        .iter()
        .take(RECENT)
        .filter_map(|s| summary(roots, s))
        .collect();
    Some(json!({"rows":rows,"limited":ids.len()>RECENT}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_run_names_and_bounded_source_counts() {
        let id = za_protocol::RunId::new().to_string();
        assert!(canonical(&id));
        for other in [
            format!("{id}/.."),
            id.replace('-', ""),
            uuid::Uuid::nil().to_string(),
        ] {
            assert!(!canonical(&other));
        }
        for bad in [
            "0 из 3\n",
            "3 из 2\n",
            "3 из 501\n",
            "1 из 1",
            "1 из 2 secret\n",
        ] {
            assert_eq!(counts(format!("{HEADER}{bad}").as_bytes()), None);
        }
        assert_eq!(
            counts(format!("{HEADER}4 из 250\n").as_bytes()),
            Some((4, 250))
        );
    }
}
