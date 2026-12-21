"""Verify or explicitly pair two independent checkouts of zero-markdown."""
import argparse
import hashlib
import os
from pathlib import Path
import tempfile


ROOT = Path(__file__).resolve().parent
FILES = (".gitignore", "Cargo.toml", "README.md", "build.rs", "check.py", "test_check.py")
MARKER = ".paired"
STAMP = "SHA256"


def sources(folder):
    files = [folder / p for p in FILES]
    for part in ("src", "tests"):
        files.extend(p for p in sorted((folder / part).rglob("*")) if not p.is_dir())
    result = {}
    for p in files:
        if not p.is_file() or p.is_symlink() or p.resolve() != p:
            raise ValueError(f"expected a regular source file: {p}")
        result[p.relative_to(folder).as_posix()] = hashlib.sha256(
            p.read_text(encoding="utf-8").encode("utf-8")
        ).hexdigest()
    return result


def stamp(items):
    return "".join(f"{h}  {p}\n" for p, h in sorted(items.items()))


def peer(root):
    name = root.parent.parent.name
    if name not in ("ZeroAIMemory", "ZeroAgent"):
        raise ValueError("pairing requires sibling ZeroAIMemory and ZeroAgent checkouts")
    other = "ZeroAgent" if name == "ZeroAIMemory" else "ZeroAIMemory"
    path = root.parents[2] / other / "crates" / "zero-markdown"
    if path.resolve() != path or not path.is_dir() or path.samefile(root):
        raise ValueError("missing or redirected peer directory")
    return path


def replace(path, *, source=None, text=None):
    if path.parent.resolve() != path.parent or path.is_symlink():
        raise ValueError(f"redirected path: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    scratch = ROOT / ".tmp"
    scratch.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        stage = Path(tmp) / "new"
        if source is not None:
            os.link(source, stage)
        else:
            stage.write_text(text, encoding="utf-8", newline="\n")
        os.replace(stage, path)


def different(a, b):
    return sorted(p for p in a.keys() | b.keys() if a.get(p) != b.get(p))


def pair(root, other):
    if peer(root) != other or peer(other) != root:
        raise ValueError("use only the two sibling checkouts")
    a, b = sources(root), sources(other)
    old = (root / STAMP).read_text(encoding="utf-8")
    if old != (other / STAMP).read_text(encoding="utf-8"):
        raise ValueError("different saved versions, reconcile the snapshots first")
    base = {p: h for h, p in (line.split("  ", 1) for line in old.splitlines())}
    conflicts = [p for p in different(a, b)
                 if (p in base and (p not in a or p not in b))
                 or (a.get(p) != base.get(p) and b.get(p) != base.get(p))]
    if conflicts:
        raise ValueError("resolve both edits or removals first: " + ", ".join(conflicts))
    # Never choose a side by modification time. A replaced file can only overwrite
    # an unchanged peer, and a one-sided deletion is never propagated.
    for p in sorted(a.keys() | b.keys()):
        src, dst = root / p, other / p
        if a.get(p) == base.get(p) and b.get(p) != base.get(p):
            src, dst = dst, src
        if not dst.exists() or not src.samefile(dst):
            replace(dst, source=src)
    items = sources(root)
    if items != sources(other):
        raise ValueError("concurrent change while pairing")
    for folder in (root, other):
        replace(folder / STAMP, text=stamp(items))
        replace(folder / MARKER, text="paired\n")


def detach(root, other):
    for p in sources(root):
        path = root / p
        if (other / p).is_file() and path.samefile(other / p):
            replace(path, text=path.read_text(encoding="utf-8"))
    for folder in (root, other):
        (folder / MARKER).unlink(missing_ok=True)


def check(root, other=None):
    actual = sources(root)
    if (root / MARKER).exists():
        other = peer(root)
        detached = [p for p in actual if not (other / p).is_file()
                    or not (root / p).samefile(other / p)]
        if detached:
            raise ValueError("detached files, run check.py --pair: " + ", ".join(detached))
    if other is not None:
        diff = different(actual, sources(other))
        if diff:
            raise ValueError("different sources: " + ", ".join(diff))
        if (other / STAMP).read_text(encoding="utf-8") != stamp(actual):
            raise ValueError("stale peer SHA256, run check.py --pair")
    if (root / STAMP).read_text(encoding="utf-8") != stamp(actual):
        raise ValueError("updated engine, run check.py --pair in paired checkouts")
    return hashlib.sha256(stamp(actual).encode()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--compare", type=Path, help="root of the other checkout")
    mode.add_argument("--pair", action="store_true", help="link the two checkouts and seal both")
    mode.add_argument("--detach", action="store_true", help="split links before independent branch changes")
    args = parser.parse_args()
    try:
        if args.detach:
            detach(ROOT, peer(ROOT))
            return
        if args.pair:
            pair(ROOT, peer(ROOT))
        path = args.compare.resolve() / "crates" / "zero-markdown" if args.compare else None
        print("zero-markdown", check(ROOT, path))
    except (ValueError, OSError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
