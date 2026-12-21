//! Project console. Only the commands below are interpreted, no shell or process runner.
use super::{Failure, Path, ProjectStore, Reply, Seq, Share, Verb, transfer};
use std::io::Read;
use za_core::paths::{self, ResolvedPath};

fn parse(line: &str) -> (&str, &str) {
    let s = line.trim();
    s.split_once(' ')
        .map_or((s, ""), |(op, arg)| (op, arg.trim()))
}

pub(super) fn permitted(share: &Share, line: &str) -> bool {
    if line.len() > 1024
        || line
            .chars()
            .any(|c| c.is_control() || za_core::text::hidden_char(c))
    {
        return false;
    }
    match parse(line) {
        ("help" | "pwd", "") => true,
        ("ls" | "cd" | "cat", _) => share.allows(Verb::Read),
        ("events", _) => share.allows(Verb::View),
        _ => false,
    }
}

fn joined(cwd: &str, arg: &str) -> Result<String, Failure> {
    let value = match arg {
        "." => cwd.into(),
        "" | "/" => String::new(),
        ".." if !cwd.is_empty() => cwd.rsplit_once('/').map_or("", |p| p.0).into(),
        name if cwd.is_empty() => name.to_owned(),
        name => format!("{cwd}/{name}"),
    };
    if !value.is_empty() && !transfer::relative(&value) {
        return Err(Failure::Refused);
    }
    Ok(value)
}

fn files(
    home: &Path,
    root: &Path,
    mut cwd: String,
    line: &str,
) -> Result<(String, String), Failure> {
    let (cmd, arg) = parse(line);
    let rel = if cmd == "ls" && arg.is_empty() {
        cwd.clone()
    } else {
        joined(&cwd, arg)?
    };
    let checked = if rel.is_empty() {
        ResolvedPath {
            path: root.into(),
            inside: true,
            protected: false,
        }
    } else {
        transfer::resolve(home, root, &rel)?
    };
    let text = match cmd {
        "cd" => {
            if !paths::stat_checked(&checked).is_ok_and(|m| m.is_dir()) {
                return Err(Failure::Refused);
            }
            cwd = rel;
            format!("/{cwd}")
        }
        "ls" => {
            let mut names =
                paths::directory_snapshot(&checked, 4096).map_err(|_| Failure::Refused)?;
            names.sort_unstable();
            let mut items = Vec::new();
            for name in names {
                let Some(name) = name.to_str().filter(|n| transfer::relative(n)) else {
                    continue;
                };
                let Ok(path) = joined(&rel, name) else {
                    continue;
                };
                let Ok(child) = transfer::resolve(home, root, &path) else {
                    continue;
                };
                let Ok(meta) = paths::stat_checked(&child) else {
                    continue;
                };
                if meta.is_dir() {
                    items.push(format!("{name}/"))
                } else if meta.is_file() {
                    items.push(name.to_string())
                }
                if items.len() == 128 {
                    items.push("…".into());
                    break;
                }
            }
            items.join("\n")
        }
        "cat" if !rel.is_empty() && !arg.is_empty() => {
            if !paths::stat_checked(&checked).is_ok_and(|m| m.is_file() && m.len() <= 4096) {
                return Err(Failure::Refused);
            }
            let file = paths::open_checked(&checked, false).map_err(|_| Failure::Refused)?;
            if !paths::single_link(&file).unwrap_or(false) {
                return Err(Failure::Refused);
            }
            let mut data = String::new();
            file.take(4097)
                .read_to_string(&mut data)
                .map_err(|_| Failure::Refused)?;
            if data.len() > 4096 || data.contains('\0') {
                return Err(Failure::Refused);
            }
            let mask =
                za_memory::process_mask(crate::config::memory_token_from_env().as_ref()).current();
            mask.mask(&data).into_owned()
        }
        _ => return Err(Failure::Refused),
    };
    Ok((cwd, text))
}

pub(super) async fn execute(
    home: &Path,
    path: &Path,
    store: &ProjectStore,
    cwd: String,
    line: String,
) -> Result<Reply, Failure> {
    if !cwd.is_empty() && !transfer::relative(&cwd) {
        return Err(Failure::Refused);
    }
    let (cwd, mut text) = match parse(&line) {
        ("help", "") => (
            cwd,
            "pwd · ls [путь] · cd [путь] · cat файл · events [seq] · clear · exit".into(),
        ),
        ("pwd", "") => {
            let prompt = format!("/{cwd}");
            (cwd, prompt)
        }
        ("events", seq) => {
            let after = if seq.is_empty() {
                0
            } else {
                seq.parse().map_err(|_| Failure::Refused)?
            };
            if after > i64::MAX as u64 {
                return Err(Failure::Refused);
            }
            let events = store
                .read_after(Seq(after), 32)
                .await
                .map_err(|_| Failure::Refused)?;
            let lines = events
                .into_iter()
                .map(|e| format!("#{}  {}  {}", e.seq.0, e.kind.as_str(), e.run_id))
                .collect::<Vec<_>>();
            (cwd, lines.join("\n"))
        }
        _ => {
            let home = home.to_owned();
            let root = path.to_owned();
            tokio::task::spawn_blocking(move || files(&home, &root, cwd, &line))
                .await
                .map_err(|_| Failure::Refused)??
        }
    };
    text.retain(|c| {
        matches!(c, '\n' | '\t') || (!c.is_control() && !za_core::text::hidden_char(c))
    });
    if text.len() > 4096 {
        let mut end = 4088;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n…");
    }
    Ok(Reply::Terminal { cwd, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_does_not_inherit_extra_permissions() {
        let mut share = Share {
            path: ".".into(),
            verbs: Some(vec![Verb::Terminal]),
            worker_model: None,
            resource_label: None,
            hidden: false,
        };
        assert!(permitted(&share, "pwd"));
        for cmd in ["ls", "events", "cat data", "pwd ; ls", "bash", "cat a\nls"] {
            assert!(!permitted(&share, cmd));
        }
        share.verbs = Some(vec![Verb::Read, Verb::Terminal]);
        assert!(permitted(&share, "cat data"));
        assert!(!permitted(&share, "events"));
    }
    #[test]
    fn parent_stops_at_root() {
        assert_eq!(joined("src/bin", "..").unwrap(), "src");
        assert_eq!(joined("src", "..").unwrap(), "");
        for bad in [
            "..",
            "../a",
            "x/../../a",
            ".env",
            "keys/.git",
            "C:/win",
            "/etc",
        ] {
            assert!(joined("", bad).is_err());
        }
    }
}
