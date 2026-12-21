"""Verify the reviewed docs-office sources without loading the skill or its dependencies."""
import argparse
import email
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
PACK = Path("examples/skills/docs-office")
REVIEW = ROOT / "docs/research/2026-12-20-office-sources.json"


def digest(path):
    # The repository checks out .ps1 as CRLF on both platforms.
    return hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest()


def reject_link(path):
    if path.is_symlink() or getattr(path, "is_junction", lambda: False)():
        raise ValueError(f"unreviewed link: {path}")


def files(folder):
    reject_link(folder)
    for path in folder.iterdir():
        reject_link(path)
        if path.is_dir():
            yield from files(path)
        elif path.is_file():
            yield path
        else:
            raise ValueError(f"unexpected file type: {path}")


def compare(actual, expected):
    for name in sorted(set(actual) | set(expected)):
        if name not in actual or name not in expected or actual[name] != expected[name]:
            raise ValueError(f"source or license review required: {name}")


def locked_packages(lock):
    pins = {}
    for line in lock.read_text(encoding="utf-8").replace("\\\n", "").splitlines():
        if line.startswith("#") or not line.strip():
            continue
        pin = re.fullmatch(r"([a-z0-9-]+)==([0-9.]+)(?: +--hash=sha256:[a-f0-9]{64})+", line)
        if not pin or pin[1] in pins:
            raise ValueError("expected one exact version with hashes per dependency")
        pins[pin[1]] = pin[2]
    return pins


def verify(root, review):
    license_file = root / "LICENSE"
    reject_link(license_file)
    if (not license_file.is_file() or review["source"] != "ZeroAgent" or review["license"] != "MIT"
            or digest(license_file) != review["license_sha256"]):
        raise ValueError("review ZeroAgent LICENSE")
    pack = root / PACK
    compare({f.relative_to(pack).as_posix(): digest(f) for f in files(pack)}, review["files"])
    deps = review["dependencies"]
    compare(locked_packages(pack / "requirements.txt"), {k: v["version"] for k, v in deps.items()})
    for name, dep in deps.items():
        if (not dep["license"].strip() or not dep["notices"]
                or not all(re.fullmatch("[0-9a-f]{64}", h) for h in dep["notices"].values())):
            raise ValueError(f"incomplete license record: {name}")


def check_installation(site, dependencies):
    """Compare Windows x64 wheel metadata and notices. Never import from site."""
    for name, dep in dependencies.items():
        dist = site / f"{name.replace('-', '_')}-{dep['version']}.dist-info"
        if not dist.is_dir():
            raise ValueError(f"missing reviewed distribution: {name}")
        notices = {}
        for file in files(dist):
            key = file.relative_to(dist).as_posix()
            if re.search(r"license|copying|notice", key, flags=re.I):
                notices[key] = digest(file)
        compare(notices, dep["notices"])
        metadata = email.message_from_bytes((dist / "METADATA").read_bytes())
        label = metadata.get("License-Expression") or metadata.get("License")
        if (metadata.get("Name", "").lower().replace("_", "-") != name
                or metadata.get("Version") != dep["version"] or label != dep["license"]):
            raise ValueError(f"unexpected distribution metadata: {name}")
        # Some older wheels include LICENSE without a License-File header.
        declared = metadata.get_all("License-File", [])
        if any(path not in notices and f"licenses/{path}" not in notices for path in declared):
            raise ValueError(f"unreviewed License-File: {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--windows-site", type=Path, help="Windows x64 Lib/site-packages")
    args = parser.parse_args()
    try:
        review = json.loads(REVIEW.read_text(encoding="utf-8"))
        verify(ROOT, review)
        deps = review["dependencies"]
        print(f"docs-office: {len(review['files'])} reviewed files, {len(deps)} locked dependencies")
        if args.windows_site:
            check_installation(args.windows_site, deps)
            print(f"Windows x64: {sum(len(d['notices']) for d in deps.values())} notices verified")
    except (ValueError, KeyError, OSError) as exc:
        parser.exit(1, f"docs-office: {exc}\n")


if __name__ == "__main__":
    main()
