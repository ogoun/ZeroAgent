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
UPDATES = "operator-updates"
COMPANION = {"windows-x86_64": "linux-x86_64", "linux-x86_64": "windows-x86_64"}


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


def checked_directory(source):
    meta = source.lstat()
    if (not stat.S_ISDIR(meta.st_mode)
            or getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("expected a local build directory")


def collect(source, version, *, build=False, target=None):
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}", version):
        raise ValueError("expected a numeric release version, for example 0.1.0")
    checked_directory(source)
    target = target or platform_id()
    suffix = ".exe" if target.startswith("windows-") else ""
    names = ("bfg" + suffix, "zero-agent-relay" + suffix)
    files = {name: read(source / name, MAX_BINARY, build=build) for name in names}
    doc = {"format": "zeroagent-release-v1", "version": version, "platform": target,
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


def authenticated(package, version, trusted, *, target=None, paired=True):
    if not trusted.is_absolute() or trusted.resolve(strict=True).is_relative_to(package.resolve(strict=True)):
        raise ValueError("use an independent absolute allowed-signers path")
    regular(trusted, 64 * 1024)
    files, doc = collect(package, version, target=target)
    expected = {*files, MANIFEST, SIGNATURE}
    entries = set(p.name for p in package.iterdir())
    other = COMPANION.get(doc["platform"])
    has_updates = paired and other and entries == expected | {UPDATES}
    if not has_updates and entries != expected:
        raise ValueError("unexpected distribution contents")
    # Match the entire canonical record. The input never chooses a path, version or program.
    payload = encode(doc)
    if read(package / MANIFEST, 8192) != payload:
        raise ValueError("manifest, version, platform or binary mismatch")
    signature = package / SIGNATURE
    signed = read(signature, 16384)
    if not re.fullmatch(rb"-----BEGIN SSH SIGNATURE-----\r?\n(?:[A-Za-z0-9+/=]+\r?\n)+"
                        rb"-----END SSH SIGNATURE-----(?:\r?\n)?", signed):
        raise ValueError("unexpected signature format")
    result = subprocess.run([openssh(), "-Y", "verify", "-f", trusted, "-I", "zeroagent",
                             "-n", "zeroagent-release", "-s", signature.absolute()],
                            input=payload, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            cwd=openssh().parent, timeout=15)
    if result.returncode or read(signature, 16384) != signed:
        raise ValueError("release signature rejected")
    files.update({MANIFEST: payload, SIGNATURE: signed})
    companion = None
    if has_updates:
        root = package / UPDATES
        checked_directory(root)
        if {p.name for p in root.iterdir()} != {other}:
            raise ValueError("unexpected Operator platform")
        companion, _, _ = authenticated(root / other, version, trusted, target=other, paired=False)
    return files, doc, companion


def distribute(dest, files, doc, companion):
    create(dest, files)
    if companion is not None:
        root = dest / UPDATES
        root.mkdir(mode=0o700)
        create(root / COMPANION[doc["platform"]], companion)


def pair(source, companion, version, trusted, dest):
    """Package two independently signed x86-64 releases without re-signing."""
    for path in (source, companion):
        if trusted.resolve(strict=True).is_relative_to(path.resolve(strict=True)):
            raise ValueError("use an independent signer list")
    linux, lin, _ = authenticated(source, version, trusted, target="linux-x86_64", paired=False)
    windows, win, _ = authenticated(companion, version, trusted, target="windows-x86_64", paired=False)
    dest.mkdir(mode=0o700)
    distribute(dest / lin["platform"], linux, lin, windows)
    distribute(dest / win["platform"], windows, win, linux)
    return [lin, win]


def verify(package, version, trusted, dest=None):
    files, doc, companion = authenticated(package, version, trusted)
    if dest is not None:
        # Stage the exact verified bytes. Never reopen executables from the download.
        distribute(dest, files, doc, companion)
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
        files, doc, _ = authenticated(folder, version, trusted)
        create(dest, files)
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
    files, doc, companion = authenticated(package, version, trusted)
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
        distribute(target, files, doc, companion)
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


def feed(package, version, trusted, dest):
    """Fixed order, no paths from the wire. The agent checks both signatures again."""
    linux, doc, windows = authenticated(package, version, trusted, target="linux-x86_64")
    if not windows:
        raise ValueError("the update feed needs both signed platforms")
    write_feed(linux, windows, dest)
    return doc


def write_feed(linux, windows, dest):
    import gzip
    with dest.open("xb") as out, gzip.GzipFile(filename="", mode="wb", fileobj=out,
                                               compresslevel=5, mtime=0) as stream:
        stream.write(b"BFG1")
        for files, executable in ((linux, "bfg"), (windows, "bfg.exe")):
            for name in (MANIFEST, SIGNATURE):
                data = files[name]
                if not 0 < len(data) <= 6144:
                    raise ValueError("invalid feed header")
                stream.write(len(data).to_bytes(2, "big") + data)
            stream.write(files[executable])


def assets(package, version, trusted, dest):
    """Build the complete GitHub asset set from the same authenticated bytes."""
    import gzip
    import io
    import tarfile
    import zipfile
    signers = read(trusted, 64 * 1024)
    match = re.fullmatch(rb'zeroagent namespaces="zeroagent-release" (ssh-ed25519 [A-Za-z0-9+/=]+)\r?\n?', signers)
    if not match:
        raise ValueError("use the single public ZeroAgent release signer without comments")
    linux, doc, windows = authenticated(package, version, trusted, target="linux-x86_64")
    if not windows or signers != read(trusted, 64 * 1024):
        raise ValueError("need a verified pair and unchanged signers")
    prefix = f"ZeroAgent-{version}"
    dest.mkdir(mode=0o700)
    (dest / "ZeroAgent.allowed").write_bytes(signers)
    (dest / "ZeroAgent-release-key.pub").write_bytes(match[1] + b"\n")
    write_feed(linux, windows, dest / f"{prefix}-update.gz")
    # Explicit file names and fixed timestamps. Never archive arbitrary neighbours.
    for platform, native, other in (("linux-x86_64", linux, windows), ("windows-x86_64", windows, linux)):
        root = f"{prefix}-{platform}"
        files = {f"{root}/{name}": data for name, data in native.items()}
        files.update({f"{root}/{UPDATES}/{COMPANION[platform]}/{name}": data for name, data in other.items()})
        if platform == "linux-x86_64":
            with (dest / f"{root}.tar.gz").open("xb") as output, \
                    gzip.GzipFile(filename="", mode="wb", fileobj=output, compresslevel=5, mtime=0) as raw, \
                    tarfile.open(fileobj=raw, mode="w|") as archive:
                for name, data in sorted(files.items()):
                    item = tarfile.TarInfo(name)
                    item.size = len(data)
                    item.mode = 0o755 if name.rsplit("/", 1)[-1] in ("bfg", "zero-agent-relay") else 0o644
                    archive.addfile(item, io.BytesIO(data))
        else:
            with zipfile.ZipFile(dest / f"{root}.zip", "x") as archive:
                for name, data in sorted(files.items()):
                    archive.writestr(zipfile.ZipInfo(name), data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=5)
    sums = {}
    for suffix in ("-linux-x86_64.tar.gz", "-windows-x86_64.zip", "-update.gz"):
        sums[prefix + suffix] = None
    sums.update({"ZeroAgent-release-key.pub": None, "ZeroAgent.allowed": None})
    with (dest / "SHA256SUMS").open("x", encoding="ascii", newline="\n") as out:
        for name in sorted(sums):
            with (dest / name).open("rb") as file:
                sums[name] = hashlib.file_digest(file, "sha256").hexdigest()
            out.write(f"{sums[name]}  {name}\n")
    return sums


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("prepare", "fetch", "verify", "stage", "update", "pair", "feed", "assets"):
        sub = commands.add_parser(name)
        sub.add_argument("source", type=str if name == "fetch" else Path)
        sub.add_argument("--version", required=True)
        if name != "prepare":
            sub.add_argument("--trusted-signers", type=Path, required=True)
        if name == "pair":
            sub.add_argument("--windows", type=Path, required=True)
        if name in {"prepare", "stage", "fetch", "pair", "feed", "assets"}:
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
        elif args.action == "assets":
            doc = assets(args.source, args.version, args.trusted_signers, args.into)
        elif args.action == "feed":
            doc = feed(args.source, args.version, args.trusted_signers, args.into)
        elif args.action == "pair":
            doc = pair(args.source, args.windows, args.version, args.trusted_signers, args.into)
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
