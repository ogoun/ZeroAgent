//! Paired local checkouts must never silently compile different engine sources.
//! A standalone checkout needs neither Python nor the other project.
use std::fs;
use std::path::Path;

fn compare(local: &Path, peer: &Path) {
    if local.is_dir() {
        let entries = |path: &Path| {
            let mut names = fs::read_dir(path)
                .expect("missing paired directory")
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>();
            names.sort();
            names
        };
        let names = entries(local);
        assert!(
            names == entries(peer),
            "different Markdown files in {}. Run python -B crates/zero-markdown/check.py --pair",
            local.display()
        );
        for name in names {
            compare(&local.join(&name), &peer.join(&name));
        }
    } else {
        assert!(
            local.is_file()
                && peer.is_file()
                && fs::read(local).unwrap() == fs::read(peer).unwrap(),
            "Markdown sources diverged at {}. Run python -B crates/zero-markdown/check.py --pair",
            local.display()
        );
    }
}

fn main() {
    println!("cargo:rerun-if-changed=.");
    if !Path::new(".paired").is_file() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = root.ancestors().nth(2).unwrap();
    let sibling = match project.file_name().unwrap().to_str().unwrap() {
        "ZeroAIMemory" => "ZeroAgent",
        "ZeroAgent" => "ZeroAIMemory",
        _ => panic!("unexpected paired workspace"),
    };
    let other = project
        .parent()
        .unwrap()
        .join(sibling)
        .join("crates/zero-markdown");
    for name in ["Cargo.toml", "build.rs", "src", "tests"] {
        let peer = other.join(name);
        println!("cargo:rerun-if-changed={}", peer.display());
        compare(&root.join(name), &peer);
    }
}
