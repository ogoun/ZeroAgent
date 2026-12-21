"""Reproduce the installed fingerprint of a bundled ZeroAgent skill."""
import hashlib


def source_tree(folder):
    files = {f.relative_to(folder).as_posix(): f.read_bytes().replace(b"\r\n", b"\n")
             for f in folder.rglob("*") if f.is_file() and "__pycache__" not in f.parts}
    header = b"---\n"
    if not files["SKILL.md"].startswith(header):
        raise ValueError(f"{folder.name}: missing front matter")
    files["SKILL.md"] = header + b"bfg-managed: 1\n" + files["SKILL.md"][len(header):]
    return files


def fingerprint(files):
    digest = hashlib.sha256()
    for path in sorted(files):
        for part in (path.encode("utf8"), files[path]):
            digest.update(len(part).to_bytes(8, "big"))
            digest.update(part)
    return digest.hexdigest()
