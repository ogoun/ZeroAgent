"""Run selected cross-compiled MUSL integration tests under an isolated x86_64 Linux kernel."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-musl"
SUITES = ("crash", "conformance", "control", "resume", "zero_agent_relay", "r0_acceptance", "trace",
          "journal", "detect_repeat")


class Newc:
    """An initramfs with explicit Unix modes. Backslashes in Cargo paths are literal on Linux."""
    def __init__(self, stream):
        self.stream = stream
        self.names = set()

    def add(self, name, data=b"", mode=stat.S_IFREG | 0o755):
        if not name or name.startswith("/") or "\0" in name or set(name.split("/")) & {"", ".", ".."}:
            raise ValueError(f"unsafe archive name {name!r}")
        if name in self.names:
            raise ValueError(f"duplicate archive entry {name!r}")
        parent = name.rpartition("/")[0]
        if parent and parent not in self.names:
            self.add(parent, mode=stat.S_IFDIR | 0o755)
        self.names.add(name)
        path = name.encode() + b"\0"
        fields = (len(self.names), mode, 0, 0, 1, 0, len(data), 0, 0, 0, 0, len(path), 0)
        self.stream.write(b"070701" + b"".join(b"%08x" % v for v in fields) + path)
        self.stream.write(b"\0" * (-self.stream.tell() % 4))
        self.stream.write(data)
        self.stream.write(b"\0" * (-len(data) % 4))


def make_image(stream, alpine, target_dir, suites, binaries=()):
    base = Path(target_dir) / TARGET / "debug"
    kernel = alpine/"boot/vmlinuz-virt"
    inventory = {"kernel": hashlib.sha256(kernel.read_bytes()).hexdigest()}
    cpio = Newc(stream)

    def put(name, source):
        data = source.read_bytes()
        inventory[source.name] = hashlib.sha256(data).hexdigest()
        cpio.add(name, data)

    for folder in ("dev", "proc", "sys", "tmp", "work", "root", "etc"):
        cpio.add(folder, mode=stat.S_IFDIR | 0o755)
    for name in ("bin/busybox", "lib/ld-musl-x86_64.so.1"):
        put(name, alpine/name)
    cpio.add("bin/sh", b"busybox", stat.S_IFLNK | 0o777)
    cpio.add("etc/hosts", b"127.0.0.1 localhost\n")
    cpio.add("etc/passwd", b"root:x:0:0:root:/root:/bin/sh\n")
    cpio.add("etc/group", b"root:x:0:\n")
    for package in ("za-store", "za-agent", "zero-agent", "zero-agent-relay"):
        name = "work/" + str(ROOT/"crates"/package)
        cpio.add(name, mode=stat.S_IFDIR | 0o755)
    golden = ROOT/"crates/za-agent/tests/golden"
    for src in sorted(golden.rglob("*")):
        if src.is_file() and not src.is_symlink():
            path = "za-agent/tests/golden/" + src.relative_to(golden).as_posix()
            cpio.add("work/"+path, src.read_bytes(), stat.S_IFREG | 0o644)
    cpio.add("work/"+str(ROOT/"crates/za-agent")+"/tests", b"../za-agent/tests", stat.S_IFLNK | 0o777)
    if "crash" in suites:
        # Cargo retains separators from CARGO_TARGET_DIR verbatim and appends the remaining path.
        put("work/"+target_dir.rstrip("/\\")+"\\"+TARGET+"\\debug\\crash_writer", base/"crash_writer")
    put("bin/bfg", base/"bfg")
    if "relay_control" in suites:
        put("bin/zero-agent-relay", base/"zero-agent-relay")
    if {"r0_acceptance", "journal", "relay_control", "operator_guest"}.intersection(suites):
        # A Windows backslash is part of argv[0]'s basename in Linux. exec the actual
        # binary at its Linux path so clap sees "bfg" and all arguments are unchanged.
        cpio.add("work/"+target_dir.rstrip("/\\")+"\\"+TARGET+"\\debug\\bfg",
                 b'#!/bin/sh\nexec /bin/bfg "$@"\n')
    for suite in suites:
        candidates = [p for p in (base/"deps").glob(suite+"-*") if re.fullmatch(suite+r"-[a-f0-9]{16}", p.name)]
        if any(name.startswith(suite + "-") for name in binaries):
            candidates = [p for p in candidates if p.name in binaries]
        if len(candidates) != 1:
            raise ValueError(f"expected exactly one compiled {suite} test, got {len(candidates)}")
        put("bin/"+suite, candidates[0])
    init = """#!/bin/sh
export PATH=/bin:/work HOME=/root TERM=dumb RUST_TEST_THREADS=1
/bin/busybox --install -s /bin
mount -t devtmpfs devtmpfs /dev
exec </dev/console >/dev/console 2>&1
mount -t proc proc /proc
mount -t sysfs sysfs /sys
ip link set lo up
ulimit -c 0
cd /work || exit 1
uname -srmo
rc=0
bfg --help >/dev/null || rc=1
for t in """ + " ".join(suites) + """; do
    echo "RUN $t"
    if [ "$t" = relay_control ]; then
        BFG_TEST_RELAY=/bin/zero-agent-relay /bin/relay_control --ignored --nocapture --test-threads=1 || rc=1
    else
        /bin/$t --test-threads=1 || rc=1
    fi
done
echo "GUEST_EXIT $rc"
poweroff -f
"""
    cpio.add("init", init.encode())
    cpio.add("TRAILER!!!", mode=0)
    return inventory


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, required=True)
    parser.add_argument("--alpine", type=Path, required=True)
    parser.add_argument("--target-dir", required=True, help="exact CARGO_TARGET_DIR at compile time")
    parser.add_argument("--suites", choices=(*SUITES, "relay_control", "operator_guest"), nargs="+", default=SUITES)
    parser.add_argument("--binary", action="append", default=[],
                        help="select one exact suite-hash name from debug/deps for an ambiguous suite")
    args = parser.parse_args()
    if any(not any(re.fullmatch(s+r"-[a-f0-9]{16}", name) for s in args.suites) for name in args.binary):
        parser.error("--binary must name a selected suite with its 16-digit Cargo suffix")
    if sys.platform != "win32" or not Path(args.target_dir).is_absolute():
        parser.error("this runner expects an absolute Windows target directory")
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as folder:
        image = Path(folder)/"initramfs"
        with image.open("xb") as stream:
            inventory = make_image(stream, args.alpine, args.target_dir, args.suites, args.binary)
        print(json.dumps(inventory), flush=True)
        cmd = [args.qemu, "-L", args.qemu.parent/"share", "-machine", "pc", "-accel", "tcg",
               "-cpu", "max", "-smp", "2", "-m", "1536", "-nodefaults", "-no-user-config",
               "-no-reboot", "-nic", "none", "-display", "none", "-monitor", "none", "-serial", "stdio",
               "-kernel", args.alpine/"boot/vmlinuz-virt", "-initrd", image,
               "-append", "console=ttyS0 quiet panic=-1 loglevel=3"]
        result = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, cwd=folder, timeout=600)
        log = result.stdout.decode("utf8", errors="replace").replace("\r", "")
        print(log, flush=True)
        passed = re.findall(r"^test result: ok\. ([1-9]\d*) passed; 0 failed;", log, re.M)
        if (result.returncode or "\nGUEST_EXIT 0\n" not in log or len(passed) != len(args.suites)
                or re.findall(r"^RUN (\w+)$", log, re.M) != list(args.suites)):
            raise SystemExit(1)


if __name__ == "__main__":
    main()
