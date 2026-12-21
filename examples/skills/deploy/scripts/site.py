"""Build, verify and stage one static, self-contained project guide."""
import argparse
from hashlib import sha256
from html import escape
import json
import os
from pathlib import Path
import re
import stat
import sys
import unicodedata

CSS = """
*{box-sizing:border-box}
body{margin:0;background:#f7f6f1;color:#192f34;font:17px/1.55 system-ui,sans-serif;overflow-wrap:anywhere}
main{width:min(90%,920px);margin:clamp(28px,6vw,92px) auto}
header{background:#103937;color:#f6faf1;border-radius:26px;padding:clamp(20px,5vw,58px);margin-bottom:20px}
header div{font-weight:600;letter-spacing:.13em;color:#bbebce;text-transform:uppercase;font-size:13px}
h1{font-size:clamp(32px,6vw,64px);line-height:1.04;letter-spacing:-.04em;margin:28px 0 18px}
p{margin:0;max-width:65ch;white-space:pre-wrap}
details{border-radius:16px;background:white;padding:0 clamp(16px,4vw,36px);margin:10px 0;border:1px solid #e0e2d9}
details p{padding:0 0 26px;color:#30484d}
summary{padding:20px 0;cursor:pointer;font-size:clamp(18px,3vw,23px);font-weight:630}
summary::marker{color:#188673}
summary:focus-visible{outline:3px solid #ee7646}
"""


def require(ok):
    if not ok:
        raise ValueError("invalid input or changed release")


def filename(name):
    require(re.fullmatch(r"[a-zA-Z][a-zA-Z0-9._-]{0,62}", name) and not name.endswith("."))
    require(not re.fullmatch(r"(?:CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(?:\..*)?", name, re.I))
    return Path(name)


def read(path, limit):
    meta = path.lstat()
    require(stat.S_ISREG(meta.st_mode) and not getattr(meta,"st_file_attributes",0) & 0x400
            and meta.st_nlink == 1 and 0 < meta.st_size <= limit)
    with path.open("rb") as f:
        require(os.path.samestat(meta,os.fstat(f.fileno())))
        data = f.read(limit+1)
    require(len(data) == meta.st_size)
    return data


def unique(items):
    result = dict(items)
    require(len(result) == len(items))
    return result


def plain(value, limit):
    require(isinstance(value,str) and value.strip() and len(value)<=limit)
    require(all(c == "\n" or not unicodedata.category(c).startswith("C") for c in value))
    return escape(value)


def render(source):
    brief = json.loads(source.decode("utf-8-sig"), object_pairs_hook=unique)
    require(type(brief) is dict and set(brief)=={"title","label","intro","sections"})
    title = plain(brief["title"],100)
    label = plain(brief["label"],54)
    intro = plain(brief["intro"],800)
    sections = brief["sections"]
    require(type(sections) is list and 1 <= len(sections) <= 24)
    rows = []
    for item in sections:
        require(type(item) is dict and set(item)=={"heading","text"})
        opened = "" if rows else " open"
        rows.append(f'<details{opened}><summary>{plain(item["heading"],100)}</summary>'
                    f'<p>{plain(item["text"],3000)}</p></details>')
    return f"""<!doctype html>
<html lang="ru"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title><style>{CSS}</style></head>
<body><main><header><div>{label}</div><h1>{title}</h1><p>{intro}</p></header>
{''.join(rows)}</main></body></html>
""".encode()


def verify(folder, data):
    stat_dir = folder.lstat()
    require(stat.S_ISDIR(stat_dir.st_mode) and not getattr(stat_dir,"st_file_attributes",0)&0x400)
    require([p.name for p in folder.iterdir()] == ["index.html"])
    require(read(folder/"index.html", 512 << 10)==data)


def write(folder, data):
    folder.mkdir()
    with (folder/"index.html").open("xb") as page:
        page.write(data)
    verify(folder, data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    operations = parser.add_subparsers(dest="action",required=True)
    for name in ("build","verify","stage"):
        op = operations.add_parser(name,allow_abbrev=False)
        op.add_argument("--source",required=True)
        if name != "build":
            op.add_argument("--site",required=True)
        if name != "verify":
            op.add_argument("--out",required=True)
        if name == "stage":
            op.add_argument("--sha256",required=True)
    args = parser.parse_args()
    try:
        page = render(read(filename(args.source), 65536))
        digest = sha256(page).hexdigest()
        if args.action != "build":
            location = filename(args.site)
            verify(location, page)
        if args.action == "stage":
            require(args.sha256 == digest)
        if args.action != "verify":
            location = filename(args.out)
            write(location,page)
    except (OSError,ValueError,RecursionError):
        print("Check the source schema, directory names, files and digest. Use a new destination.",file=sys.stderr)
        return 2
    print(json.dumps(dict(page=location.as_posix()+"/index.html",sha256=digest,bytes=len(page))))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
