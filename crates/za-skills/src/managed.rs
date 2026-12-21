//! Optional packs compiled into bfg. No network resolution and no installer scripts.
use crate::{Place, SKILL_FILE, tree};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

pub const LOCK: &str = "skills.lock";
pub const MARKER: &str = "bfg-managed";
pub const NAMES: &[&str] = &[
    "docs-office",
    "mcp-adapt",
    "gamedev",
    "design",
    "re",
    "deploy",
    "pm",
    "marketing-seo",
    "career",
    "compliance-finance",
    "docuseal",
    "comfy",
];

pub struct Package {
    pub name: &'static str,
    pub files: BTreeMap<&'static str, Vec<u8>>,
    pub sha256: String,
}

// Bundled packs are reviewed as code. Keep their installer surface deliberately
// narrow. This check is not a scanner for arbitrary third-party archives.
fn source_file(path: &str, data: &[u8]) -> Option<Vec<u8>> {
    let script = path.strip_prefix("scripts/").is_some_and(|file| {
        let Some((stem, ext)) = file.split_once('.') else {
            return false;
        };
        !stem.is_empty()
            && stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && matches!(ext, "py" | "ps1")
    });
    let game_template = matches!(
        path,
        "template/board.gd"
            | "template/grid.gd"
            | "template/check.gd"
            | "template/project.godot"
            | "template/main.tscn"
    );
    if data.is_empty()
        || data.len() as u64 > tree::TRUST_LIMITS.max_file
        || !(script || game_template || matches!(path, SKILL_FILE | "requirements.txt"))
    {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?.replace("\r\n", "\n");
    let lower = text.to_ascii_lowercase();
    if text
        .chars()
        .any(|c| !matches!(c, '\n' | '\t') && za_core::text::hidden_char(c))
        || [
            "http://",
            "https://",
            "file://",
            "ftp://",
            "data:application/",
        ]
        .iter()
        .any(|prefix| lower.contains(prefix))
        || text
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '-' | '_'))
            .any(|part| part.len() >= 128)
        || (path == "requirements.txt" && !pinned(&text))
    {
        return None;
    }
    Some(text.into_bytes())
}

fn pinned(text: &str) -> bool {
    let mut hashes = false;
    let mut names = std::collections::BTreeSet::new();
    for line in text.lines().map(str::trim) {
        if !hashes && (line.is_empty() || line.starts_with('#')) {
            continue;
        }
        let field = line.strip_suffix(" \\").unwrap_or(line);
        if hashes {
            let Some(digest) = field.strip_prefix("--hash=sha256:") else {
                return false;
            };
            if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
                return false;
            }
        } else {
            let Some((name, version)) = field.split_once("==") else {
                return false;
            };
            if field == line
                || !name.starts_with(|c: char| c.is_ascii_lowercase())
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                || !version
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
                || !names.insert(name)
            {
                return false;
            }
        }
        hashes = field != line;
    }
    !names.is_empty() && !hashes
}

macro_rules! resources {
    ($name:literal, $($file:literal),+ $(,)?) => {
        BTreeMap::from([$(($file, include_bytes!(concat!("../../../examples/skills/", $name, "/", $file)).to_vec())),+])
    };
}

fn tree_digest(files: &BTreeMap<&str, Vec<u8>>) -> String {
    // Lengths in bytes make path and content boundaries unambiguous.
    let mut sha = Sha256::new();
    for (name, data) in files {
        if *name == LOCK {
            continue;
        }
        sha.update((name.len() as u64).to_be_bytes());
        sha.update(name.as_bytes());
        sha.update((data.len() as u64).to_be_bytes());
        sha.update(data);
    }
    format!("{:x}", sha.finalize())
}

/// Unknown names never become paths.
pub fn package(requested: &str) -> Option<Package> {
    let name = *NAMES.iter().find(|&&n| n == requested)?;
    let mut files = match name {
        "docs-office" => resources!(
            "docs-office",
            "SKILL.md",
            "requirements.txt",
            "scripts/office.py",
            "scripts/artifact.py",
            "scripts/ocr.ps1",
            "scripts/speech.ps1"
        ),
        "mcp-adapt" => resources!("mcp-adapt", "SKILL.md"),
        "pm" => resources!("pm", "SKILL.md", "scripts/plan.py"),
        "marketing-seo" => resources!("marketing-seo", "SKILL.md", "scripts/pages.py"),
        "career" => resources!("career", "SKILL.md", "scripts/evidence.py"),
        "docuseal" => resources!("docuseal", "SKILL.md", "scripts/docuseal.py"),
        "comfy" => resources!("comfy", "SKILL.md", "scripts/comfy.py"),
        "compliance-finance" => {
            resources!("compliance-finance", "SKILL.md", "scripts/reconcile.py")
        }
        "design" => resources!("design", "SKILL.md", "scripts/design.py"),
        "re" => resources!("re", "SKILL.md", "scripts/image_info.py"),
        "deploy" => resources!(
            "deploy",
            "SKILL.md",
            "scripts/site.py",
            "scripts/coolify.py"
        ),
        "gamedev" => resources!(
            "gamedev",
            "SKILL.md",
            "scripts/game.py",
            "template/board.gd",
            "template/grid.gd",
            "template/check.gd",
            "template/main.tscn",
            "template/project.godot"
        ),
        _ => return None,
    };
    for (path, data) in &mut files {
        *data = source_file(path, data)?;
    }
    let skill = std::str::from_utf8(files.get(SKILL_FILE)?).ok()?;
    let skill = format!("---\n{MARKER}: 1\n{}", skill.strip_prefix("---\n")?);
    let parsed = crate::parse_skill_md(&skill, name).ok()?;
    if parsed.name.as_deref() != Some(name)
        || !parsed.warnings.is_empty()
        || parsed.fields.contains_key("allowed-tools")
    {
        return None;
    }
    files.insert(SKILL_FILE, skill.into_bytes());
    let sha256 = tree_digest(&files);
    let commit = option_env!("BFG_SOURCE_COMMIT")
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()));
    let meta = serde_json::json!({
        "version": 1, "source": format!("bundled:zero-agent/{name}"),
        "release": env!("CARGO_PKG_VERSION"), "commit": commit, "tree_sha256": sha256
    });
    files.insert(LOCK, serde_json::to_vec_pretty(&meta).ok()?);
    Some(Package {
        name,
        files,
        sha256,
    })
}

/// Compare an older installation with its own record. This only detects local
/// changes before a user-requested replacement. Never use it to authorize code.
/// The returned fingerprint also covers skills.lock, unlike tree_sha256.
pub fn update_candidate(dir: &Path, pack: &Package) -> Option<String> {
    let roots = tree::skill_roots(dir).ok()?;
    if roots.project != dir {
        return None;
    }
    let (Place::Found, Some(listing)) = tree::tree_listing(&roots, "", &tree::TRUST_LIMITS).ok()?
    else {
        return None;
    };
    let mut files = BTreeMap::new();
    for (path, hash) in &listing.files {
        let (&rel, _) = pack.files.get_key_value(path.as_str())?;
        if hash.len() != 64 {
            return None;
        }
        let data = tree::read_in(&roots, rel, tree::TRUST_LIMITS.max_file).ok()?;
        if blake3::hash(&data).to_hex().as_str() != hash {
            return None;
        }
        files.insert(rel, data);
    }
    if !files.contains_key(SKILL_FILE) || files == pack.files {
        return None;
    }
    let lock: serde_json::Value = serde_json::from_slice(files.get(LOCK)?).ok()?;
    if lock["version"] != 1
        || lock["source"] != format!("bundled:zero-agent/{}", pack.name)
        || lock["release"].as_str()?.is_empty()
        || lock["tree_sha256"] != tree_digest(&files)
    {
        return None;
    }
    Some(tree::tree_hash(&listing))
}

/// Check the entire installed tree against the embedded version. A locally
/// rewritten lock cannot authorize different code, even after re-trusting.
pub fn verify(dir: &Path, name: &str, expected_lock: &str) -> bool {
    let Some(package) = package(name) else {
        return false;
    };
    let Ok(roots) = tree::skill_roots(dir) else {
        return false;
    };
    if roots.project != dir {
        return false;
    }
    let Ok((Place::Found, Some(listing))) = tree::tree_listing(&roots, "", &tree::TRUST_LIMITS)
    else {
        return false;
    };
    if listing.files.len() != package.files.len()
        || listing.files.get(LOCK).map(String::as_str) != Some(expected_lock)
    {
        return false;
    }
    let mut actual = BTreeMap::new();
    for path in package.files.keys() {
        let Some(value) = listing.files.get(*path) else {
            return false;
        };
        let Ok(bytes) = tree::read_in(&roots, path, tree::TRUST_LIMITS.max_file) else {
            return false;
        };
        if value != blake3::hash(&bytes).to_hex().as_str() {
            return false;
        }
        actual.insert(*path, bytes);
    }
    actual.get(LOCK) == package.files.get(LOCK) && tree_digest(&actual) == package.sha256
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_files_are_bounded_plain_text() {
        for path in [
            "setup.exe",
            "data.zip",
            "scripts/../extra.py",
            "scripts/a.py.zip",
        ] {
            assert!(source_file(path, b"x").is_none());
        }
        for data in [
            "",
            "a\u{202e}b",
            "\0",
            "HTTP://example.invalid",
            &"A".repeat(128),
        ] {
            assert!(source_file("scripts/a.py", data.as_bytes()).is_none());
        }
        assert_eq!(source_file("scripts/a.py", b"a\r\nb").unwrap(), b"a\nb");
    }

    #[test]
    fn dependencies_require_version_and_digest_for_every_line() {
        let item = format!("demo==1.0 \\\n   --hash=sha256:{}\n", "1".repeat(64));
        assert!(pinned(&item));
        for bad in [
            "demo==1",
            "demo==1 \\",
            "demo==1 \\\n --hash=sha256:abc",
            "--extra-index-url x",
            &item,
        ] {
            assert!(!pinned(&format!("{item}{bad}")));
        }
    }
}
