"""Materialize the reviewed starter. Runs no project code and never starts the editor."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import sys

FILES = ("grid.gd", "board.gd", "check.gd", "main.tscn", "project.godot")
ROOT = Path(__file__).resolve().parents[1]
TITLE = "Polar Relay"


def plain(path, directory=False):
    st = path.lstat()
    if (getattr(st, "st_file_attributes", 0) & 0x400 or
            not (stat.S_ISDIR(st.st_mode) if directory else stat.S_ISREG(st.st_mode) and st.st_nlink == 1)):
        raise ValueError("plain directory or unlinked file required")


def read(path, size=1 << 20):
    plain(path)
    with path.open("rb") as file:
        data = file.read(size + 1)
    if not 0 < len(data) <= size:
        raise ValueError("empty or oversized file")
    return data


def location(name):
    if (not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_-]{0,47}", name)
            or re.fullmatch(r"(?:con|prn|aux|nul|com[0-9]|lpt[0-9])", name, re.I)):
        raise ValueError("choose a new simple ASCII folder name under the current project")
    return Path.cwd().resolve() / name


def sources(title):
    if not re.fullmatch(r"[\w][\w -]{0,47}", title) or title != title.strip():
        raise ValueError("title must be 1..48 letters, digits, spaces, underscores or hyphens")
    template = ROOT / "template"
    plain(template, directory=True)
    data = {rel: read(template / rel) for rel in FILES}
    key = b'config/name="Polar Relay"'
    if data["project.godot"].count(key) != 1:
        raise ValueError("wrong template")
    data["project.godot"] = data["project.godot"].replace(key, f'config/name="{title}"'.encode())
    return data


def run(cmd, name, title, preview):
    base = location(name)
    data = sources(title)
    if cmd == "new":
        base.mkdir()
        # The project marker is last. A partial write cannot be imported as the starter.
        for rel, body in data.items():
            plain(base, directory=True)
            with (base / rel).open("xb") as file:
                file.write(body)
    plain(base, directory=True)
    hashes = {}
    for rel, expected in data.items():
        actual = read(base / rel)
        if actual != expected:
            raise ValueError("starter source changed: " + rel)
        hashes[rel] = hashlib.sha256(actual).hexdigest()
    result = dict(project=name, template_sha256=hashes)
    if preview:
        png = read(base / "preview.png", 12 << 20)
        if len(png) < 33 or not png.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"):
            raise ValueError("expected captured PNG")
        result["preview"] = dict(sha256=hashlib.sha256(png).hexdigest(),
                                 width=int.from_bytes(png[16:20], "big"),
                                 height=int.from_bytes(png[20:24], "big"))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)
    make = sub.add_parser("new")
    make.add_argument("--out", required=True)
    check = sub.add_parser("verify")
    check.add_argument("--project", dest="out", required=True)
    check.add_argument("--preview", action="store_true")
    for p in (make, check):
        p.add_argument("--title", default=TITLE)
    args = parser.parse_args()
    try:
        result = run(args.cmd, args.out, args.title, getattr(args, "preview", False))
    except (OSError, ValueError) as error:
        print("game:", ascii(str(error)), file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
