"""OPS-018. Prepare, verify or stage a local ZeroAgent distribution without running it."""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import platform
import re
import stat
import ssl
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from urllib.parse import urlsplit

MANIFEST = "release.json"
SIGNATURE = MANIFEST + ".sig"
MAX_BINARY = 256 * 1024 * 1024
NAMES = tuple(name + (".exe" if os.name == "nt" else "") for name in ("bfg", "zero-agent-relay"))


def openssh():
    # Always use the operating system tool, never a program in the download.
    if os.name == "nt":
        return Path(os.environ["SystemRoot"]) / "System32/OpenSSH/ssh-keygen.exe"
    return Path("/usr/bin/ssh-keygen")


def platform_id():
    system = platform.system().lower()
    arch = platform.machine().lower()
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(arch, arch)
    if system not in {"windows", "linux"} or arch not in {"x86_64", "aarch64"}:
        raise ValueError("unsupported build platform")
    return system + "-" + arch


def regular(path, limit, *, build=False):
    meta = path.lstat()
    if (not stat.S_ISREG(meta.st_mode) or (not build and meta.st_nlink != 1) or not 0 < meta.st_size <= limit
            or getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("expected a bounded single-link file")
    return meta


def read(path, limit, *, build=False):
    before = regular(path, limit, build=build)
    with path.open("rb") as stream:
        if not os.path.samestat(before, os.fstat(stream.fileno())):
            raise ValueError("file changed while opening")
        data = stream.read(before.st_size + 1)
    if len(data) != before.st_size:
        raise ValueError("file changed while reading")
    return data


def encode(doc):
    return (json.dumps(doc, sort_keys=True, separators=(",", ":"), ensure_ascii=True) + "\n").encode("ascii")


def collect(source, version, *, build=False):
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}", version):
        raise ValueError("expected a numeric release version, for example 0.1.0")
    meta = source.lstat()
    if (not stat.S_ISDIR(meta.st_mode)
            or getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("expected a local build directory")
    files = {name: read(source / name, MAX_BINARY, build=build) for name in NAMES}
    doc = {"format": "zeroagent-release-v1", "version": version, "platform": platform_id(),
           "files": {name: {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
                     for name, data in files.items()}}
    return files, doc


def create(dest, files):
    dest.mkdir(mode=0o700)
    for name, data in files.items():
        path = dest / name
        with path.open("xb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        if read(path, MAX_BINARY) != data:
            raise ValueError("copy verification failed")
    if os.name != "nt":
        for name in files.keys() & set(NAMES):
            (dest / name).chmod(0o755)


def prepare(source, dest, version):
    # Cargo normally links each local artifact to a second name in deps/.
    files, doc = collect(source, version, build=True)
    create(dest, {**files, MANIFEST: encode(doc)})
    return doc


def authenticated(package, version, trusted):
    if not trusted.is_absolute() or trusted.resolve(strict=True).is_relative_to(package.resolve(strict=True)):
        raise ValueError("use an independent absolute allowed-signers path")
    regular(trusted, 64 * 1024)
    files, doc = collect(package, version)
    if set(p.name for p in package.iterdir()) != {*NAMES, MANIFEST, SIGNATURE}:
        raise ValueError("unexpected distribution contents")
    # Match the entire canonical record. The input never chooses a path, version or program.
    payload = encode(doc)
    if read(package / MANIFEST, 8192) != payload:
        raise ValueError("manifest, version, platform or binary mismatch")
    signature = package / SIGNATURE
    regular(signature, 16384)
    result = subprocess.run([openssh(), "-Y", "verify", "-f", trusted, "-I", "zeroagent",
                             "-n", "zeroagent-release", "-s", signature.absolute()],
                            input=payload, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            cwd=openssh().parent, timeout=15)
    if result.returncode:
        raise ValueError("release signature rejected")
    return files, doc


def verify(package, version, trusted, dest=None):
    files, doc = authenticated(package, version, trusted)
    if dest is not None:
        # Stage the exact verified bytes. Never reopen executables from the download.
        create(dest, files)
    return doc


def fetch(url, version, trusted, dest):
    """Fetch only four fixed names. No cookies, credentials, proxy or redirects."""
    location = urlsplit(url)
    if (location.scheme != "https" or not location.hostname or location.username is not None
            or location.query or location.fragment or "\\" in url or not url.isascii()
            or any(ord(c) < 33 or ord(c) == 127 for c in url)
            or not re.fullmatch(r"[a-zA-Z0-9._:/-]+", location.hostname + location.path)
            or any(part in {".", ".."} for part in location.path.split("/"))):
        raise ValueError("use an HTTPS directory URL without credentials or parameters")
    if dest.exists():
        raise ValueError("download folder already exists")
    ctx = ssl.create_default_context()
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        folder = Path(tmp)
        for name, limit in [(MANIFEST, 8192), (SIGNATURE, 16384), *((n, MAX_BINARY) for n in NAMES)]:
            conn = http.client.HTTPSConnection(location.hostname, location.port, timeout=30, context=ctx)
            try:
                conn.request("GET", location.path.rstrip("/") + "/" + name)
                with conn.getresponse() as response:
                    length = response.getheader("Content-Length")
                    if (response.status != 200 or response.getheader("Content-Encoding", "identity") != "identity"
                            or (length is not None and (not length.isdecimal() or not 0 < int(length) <= limit))):
                        raise ValueError("unexpected HTTP response")
                    with (folder / name).open("xb") as stream:
                        while chunk := response.read(1024 * 1024):
                            if stream.tell() + len(chunk) > limit:
                                raise ValueError("download exceeds size limit")
                            stream.write(chunk)
                        if length is not None and int(length) != stream.tell():
                            raise ValueError("incomplete download")
            finally:
                conn.close()
        files, doc = authenticated(folder, version, trusted)
        create(dest, {**files, MANIFEST: encode(doc), SIGNATURE: read(folder / SIGNATURE, 16384)})
        return doc


def run_agent(exe, profile, *args):
    env = {k: v for k, v in os.environ.items()
           if k.upper() in {"PATH", "SYSTEMROOT", "WINDIR", "USERPROFILE", "HOME", "TEMP", "TMP", "TMPDIR", "LANG"}}
    env["ZA_HOME"] = str(profile)
    result = subprocess.run([exe, *args], cwd=exe.parent, env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=120)
    if result.returncode:
        raise ValueError(f"{args[0]} failed, exit code {result.returncode}")
    return result.stdout.decode("utf-8").strip()


def schema(exe, profile, project):
    data = json.loads(run_agent(exe, profile, "doctor", "--journal", "--json", "--project", project))
    if not isinstance(data, dict) or not isinstance(data.get("journal"), dict) or data["journal"].get("status") != "ok":
        raise ValueError("journal health check failed")
    plan = data.get("schema")
    if not isinstance(plan, dict) or "current" not in plan or plan.get("pending") != []:
        raise ValueError("check pending journal migrations separately")
    number = plan["current"]
    if number is not None and (type(number) is not int or number < 1 or number != plan.get("supported")):
        raise ValueError("journal schema mismatch")
    return number


def snapshot(exe, profile, project):
    number = schema(exe, profile, project)
    if number is None:
        return None, None
    result = run_agent(exe, profile, "backup", "--project", project)
    name = Path(result).name
    if (not re.fullmatch(rf"backup-v{number}-[a-zA-Z0-9-]+", name)
            or name not in run_agent(exe, profile, "backup", "--list", "--project", project).splitlines()):
        raise ValueError("journal backup was not confirmed")
    return number, name


def health(exe, version, profile, projects, numbers):
    if run_agent(exe, profile, "--version") != f"bfg {version}":
        raise ValueError("executable version mismatch")
    if [schema(exe, profile, project) for project in projects] != numbers:
        raise ValueError("journal changed during upgrade")


@contextmanager
def exclusive(root):
    lock = root / ".bfg-switch.lock"
    stream = lock.open("xb")
    try:
        yield
    finally:
        stream.close()
        lock.unlink()


def swap(exe, expected, data, mode):
    handle = tempfile.NamedTemporaryFile(dir=exe.parent, delete=False)
    src = Path(handle.name)
    try:
        with handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        src.chmod(mode)
        if read(src, MAX_BINARY) != data or read(exe, MAX_BINARY) != expected:
            raise ValueError("another writer changed the active installation")
        os.replace(src, exe)
    except BaseException:
        src.unlink(missing_ok=True)
        raise


def update(package, version, trusted, current, profile, projects):
    """Only update a trusted standalone bfg. Leave relay processes and project data alone."""
    files, doc = authenticated(package, version, trusted)
    if not current.is_absolute() or current.name != NAMES[0] or current.parent.resolve() == package.resolve():
        raise ValueError("specify an existing trusted installation, separate from the download")
    if not projects or any(not p.is_absolute() or not p.is_dir() for p in (profile, *projects)):
        raise ValueError("use absolute paths to the existing profile and each project")
    root = current.parent
    versions = root / "versions"
    with exclusive(root):
        mode = regular(current, MAX_BINARY).st_mode & 0o777
        prior = read(current, MAX_BINARY)
        target = versions / version
        if versions.exists() and (versions.resolve() != root.resolve() / "versions" or not versions.is_dir()):
            raise ValueError("untrusted versions directory")
        if target.exists():
            raise ValueError("version already staged, inspect it before continuing")
        snapshots = [snapshot(current, profile, project) for project in projects]
        versions.mkdir(mode=0o700, exist_ok=True)
        create(target, files)
        create(target / "previous", {current.name: prior})
        candidate = files[current.name]
        numbers = [v for v, _ in snapshots]
        swap(current, prior, candidate, mode)
        try:
            health(current, version, profile, projects, numbers)
            if read(current, MAX_BINARY) != candidate:
                raise ValueError("active executable changed during health check")
        except BaseException:
            try:
                swap(current, candidate, prior, mode)
            except BaseException as error:
                raise ValueError(f"rollback failed, check the saved binary under {target / 'previous'}") from error
            print("Health check failed. Previous executable restored.", file=sys.stderr)
            raise
        return dict(doc, backups=[name for _, name in snapshots], schemas=numbers)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("prepare", "fetch", "verify", "stage", "update"):
        sub = commands.add_parser(name)
        sub.add_argument("source", type=str if name == "fetch" else Path)
        sub.add_argument("--version", required=True)
        if name != "prepare":
            sub.add_argument("--trusted-signers", type=Path, required=True)
        if name in {"prepare", "stage", "fetch"}:
            sub.add_argument("--into", type=Path, required=True)
        if name == "update":
            sub.add_argument("--current", type=Path, required=True)
            sub.add_argument("--profile", type=Path, required=True)
            sub.add_argument("--project", type=Path, action="append", required=True)
    args = parser.parse_args()
    try:
        if args.action == "prepare":
            doc = prepare(args.source, args.into, args.version)
            print("Unsigned bundle. Sign release.json independently before distribution.", file=sys.stderr)
        elif args.action == "fetch":
            doc = fetch(args.source, args.version, args.trusted_signers, args.into)
        elif args.action == "update":
            doc = update(args.source, args.version, args.trusted_signers, args.current, args.profile, args.project)
        else:
            doc = verify(args.source, args.version, args.trusted_signers, getattr(args, "into", None))
    except (OSError, ValueError, subprocess.SubprocessError, http.client.HTTPException) as error:
        parser.exit(1, f"Release {args.action} failed. {error}\n")
    print(json.dumps(doc, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
