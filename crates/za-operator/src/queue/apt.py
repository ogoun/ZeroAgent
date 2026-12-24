"""Read the same prerequisites as security.py. Emit only booleans and a count."""
import json
import subprocess
from pathlib import Path


def cached_count():
    # An empty/missing or unreadable local index is not evidence of zero updates.
    if not any(Path("/var/lib/apt/lists").glob("*_Packages*")):
        return None
    proc = subprocess.run(
        ["/usr/bin/apt", "-o", "Dir::Cache::pkgcache=", "-o", "Dir::Cache::srcpkgcache=",
         "-o", "APT::Color=0", "list", "--upgradable"],
        stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
        env={"LC_ALL": "C", "PATH": "/usr/sbin:/usr/bin:/sbin:/bin"})
    if proc.returncode or any(line.startswith((b"W:", b"E:")) for line in proc.stderr.splitlines()):
        return None
    lines = proc.stdout.splitlines()
    if not lines or not lines[0].startswith(b"Listing..."):
        return None
    items = lines[1:]
    if any(b"/" not in line or b"[upgradable from:" not in line for line in items):
        return None
    return len(items)


def check():
    data = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines() if "=" in line)
    quote = chr(34)
    try:
        import apt
        import apt_pkg
        modules = True
    except ImportError:
        modules = False
    try:
        count = cached_count()
    except (OSError, subprocess.SubprocessError):
        count = None
    return dict(os_id=data.get("ID", "").strip(quote) in ("debian", "ubuntu"),
                codename=bool(data.get("VERSION_CODENAME", "").strip(quote)),
                python3_apt=modules, cached_upgradable=count)


if __name__ == "__main__":
    print(json.dumps(check()))
