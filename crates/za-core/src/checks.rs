//! Identifiers shared by project discovery, the executor and the memory gateway.
//! Never reuse a script body or an arbitrary shell string as a recommendation.
use crate::{
    Access,
    paths::{self, Roots},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Check {
    pub command: &'static str,
    pub manifest: &'static str,
    pub purpose: &'static str,
}

const fn check(command: &'static str, manifest: &'static str, purpose: &'static str) -> Check {
    Check {
        command,
        manifest,
        purpose,
    }
}

pub const CHECKS: &[Check] = &[
    check("cargo test", "Cargo.toml", "Тесты"),
    check("cargo build", "Cargo.toml", "Сборка"),
    check("cargo clippy", "Cargo.toml", "Линт"),
    check("cargo fmt --check", "Cargo.toml", "Форматирование"),
    check("npm test", "package.json", "Тесты"),
    check("npm run build", "package.json", "Сборка"),
    check("npm run lint", "package.json", "Линт"),
    check("python -m pytest", "pyproject.toml", "Тесты"),
    check("python -m ruff check .", "pyproject.toml", "Линт"),
    check("go test ./...", "go.mod", "Тесты"),
    check("go build ./...", "go.mod", "Сборка"),
    check("go vet ./...", "go.mod", "Линт"),
];

pub fn from_args(args: &Value) -> Option<Check> {
    let args = args.as_object()?;
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "cmd" | "cwd" | "timeout"))
        || args.get("cwd").is_some_and(|v| !v.is_null() && v != ".")
        || args
            .get("timeout")
            .is_some_and(|v| !v.is_null() && !v.is_u64())
    {
        return None;
    }
    let cmd = args.get("cmd")?.as_str()?;
    CHECKS.iter().find(|c| c.command == cmd).copied()
}

/// Receipt-only, never returned as tool output. HEAD is context, not a clean-tree claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectStamp {
    pub manifest_hash: String,
    pub commit: Option<String>,
}

fn read(roots: &Roots, name: &str, limit: u64) -> Option<Vec<u8>> {
    let lex = paths::classify(&roots.project, name).ok()?;
    let path = paths::resolve(roots, &lex, Access::Read).ok()?;
    // Only the two Git metadata paths below may be in .git. Sealed roots
    // and links are always off limits, including for metadata.
    if !path.inside || path.path != lex.as_path() || paths::sealed_place(roots, &path.path) {
        return None;
    }
    let meta = paths::stat_checked(&path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut buf = Vec::new();
    paths::open_checked(&path, false)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() as u64 <= limit).then_some(buf)
}

pub fn valid_commit(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && s.bytes().any(|c| c != b'0')
}

fn commit(roots: &Roots) -> Option<String> {
    let head = String::from_utf8(read(roots, ".git/HEAD", 1024)?).ok()?;
    let head = head.trim_end();
    let value = match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => {
            if !branch.split('/').all(|part| {
                !part.is_empty()
                    && !part.starts_with('.')
                    && !part.contains("..")
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            }) {
                return None;
            }
            String::from_utf8(read(roots, &format!(".git/refs/heads/{branch}"), 128)?).ok()?
        }
        None => head.to_owned(),
    };
    let value = value.trim_end();
    valid_commit(value).then(|| value.to_owned())
}

pub fn stamp(roots: &Roots, check: Check) -> Option<ProjectStamp> {
    if !CHECKS.contains(&check) {
        return None;
    }
    let _scope = paths::DriveScope::enter();
    let manifest = read(roots, check.manifest, 256 * 1024)?;
    Some(ProjectStamp {
        manifest_hash: blake3::hash(&manifest).to_hex().to_string(),
        commit: commit(roots),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_root_commands_only() {
        for c in CHECKS {
            assert_eq!(
                from_args(&json!({"cmd":c.command,"cwd":".","timeout":8})),
                Some(*c)
            );
        }
        for args in [
            json!({"cmd":"npm test && echo ok"}),
            json!({"cmd":"cargo test","cwd":"child"}),
            json!({"cmd":"cargo test","env":{}}),
            json!({"cmd":"cargo test\n"}),
        ] {
            assert!(from_args(&args).is_none());
        }
        assert!(!valid_commit(&"0".repeat(40)));
        assert!(!valid_commit(&format!("{}\n", "a".repeat(39))));
    }
}
