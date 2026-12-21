"""Summarize the container and target of an owner's own build, without loading it."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile

LIMIT = 64 << 20

# 64 KiB covers the fields we use. No strings, paths or instructions from the
# sample are copied to the console. No sample bytes are interpolated as code.
INIT = b"""#!/bin/sh
export PATH=/bin
/bin/busybox --install -s /bin
mount -t devtmpfs devtmpfs /dev
exec </dev/console >/dev/console 2>&1
mount -t proc proc /proc
ulimit -c 0
size=$(wc -c </image)
od -v -An -tu1 -N65536 /image | awk -v size="$size" -f /layout.awk
echo FINISHED
poweroff -f
"""

LAYOUT = b"""
function u16(p) {return a[p]+256*a[p+1]}
function u32(p) {return u16(p)+65536*u16(p+2)}
function stop() {print "INVALID"; exit}
BEGIN {n=0}
{for (i=1;i<=NF;i++) a[n++]=$i+0}
END {
    if (n<64) stop()
    if (u32(0)==1179403647 && a[5]==1 && a[6]==1) {
        kind="ELF"
        if (a[4]==2) {
            bits=64; offset=u32(40); width=u16(58); count=u16(60)
            if (u32(44)!=0 || u16(52)!=64 || width!=64) stop()
        } else if (a[4]==1) {
            bits=32; offset=u32(32); width=u16(46); count=u16(48)
            if (u16(40)!=52 || width!=40) stop()
        } else stop()
        machine=u16(18)
        if (offset<(bits==64 ? 64 : 52) || (u16(16)!=2 && u16(16)!=3)) stop()
    } else if (u16(0)==23117) {
        kind="PE"; p=u32(60)
        if (p<64 || p+26>n || u32(p)!=17744) stop()
        machine=u16(p+4); count=u16(p+6); ext=u16(p+20)
        if (u16(p+24)==523 && ext>=112) bits=64
        else if (u16(p+24)==267 && ext>=96) bits=32
        else stop()
        offset=p+24+ext; width=40
    } else stop()
    if (count<1 || count>4096 || offset+count*width>size || machine==0) stop()
    print "LAYOUT", kind, bits, machine, count, size
}
"""

ARCH = {"ELF": {3: "x86", 62: "x86_64", 40: "arm", 183: "arm64", 243: "riscv"},
        "PE": {332: "x86", 34404: "x86_64", 452: "arm", 43620: "arm64"}}


def read_plain(path, limit, unique=False):
    meta = path.lstat()
    if (not stat.S_ISREG(meta.st_mode) or getattr(meta, "st_file_attributes", 0) & 0x400
            or (unique and meta.st_nlink != 1) or not 1 <= meta.st_size <= limit):
        raise ValueError("plain file within the size limit required")
    with path.open("rb") as stream:
        if not os.path.samestat(meta, os.fstat(stream.fileno())):
            raise ValueError("file changed")
        data = stream.read(limit+1)
    if len(data) != meta.st_size:
        raise ValueError("size changed")
    return data


def sample(name):
    if (not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,95}", name) or name.endswith(".")
            or re.fullmatch(r"(?:con|aux|nul|prn|com[0-9]|lpt[0-9])(?:\..*)?", name, re.I)):
        raise ValueError("use a plain filename in the current folder")
    return read_plain(Path(name), LIMIT, unique=True)


def initramfs(stream, alpine, data):
    # Fixed paths, no writable disk or shared filesystem. No execute bit on /image.
    entries = [(d, stat.S_IFDIR | 0o755, b"") for d in ("dev","proc","bin","lib")]
    for rel in ("bin/busybox","lib/ld-musl-x86_64.so.1"):
        entries.append((rel, stat.S_IFREG | 0o755, read_plain(alpine/rel, 8 << 20)))
    entries.extend([("bin/sh", stat.S_IFLNK | 0o777, b"busybox"),
                    ("init", stat.S_IFREG | 0o755, INIT),
                    ("layout.awk", stat.S_IFREG | 0o444, LAYOUT),
                    ("image", stat.S_IFREG | 0o400, data),
                    ("TRAILER!!!", 0, b"")])
    for i, (name, mode, body) in enumerate(entries, 1):
        path = name.encode() + b"\0"
        fields = (i,mode,0,0,1,0,len(body),0,0,0,0,len(path),0)
        stream.write(b"070701"+b"".join(b"%08x" % k for k in fields)+path)
        stream.write(b"\0" * (-stream.tell() % 4))
        stream.write(body)
        stream.write(b"\0" * (-len(body) % 4))


def parse(raw, data):
    lines = raw.replace(b"\r", b"").splitlines()
    markers = [line for line in lines if line.startswith((b"LAYOUT", b"INVALID", b"FINISHED"))]
    if len(markers) != 2 or markers[1] != b"FINISHED":
        raise ValueError("incomplete or ambiguous report")
    match = re.fullmatch(rb"LAYOUT (PE|ELF) (32|64) ([0-9]{1,5}) ([0-9]{1,4}) ([0-9]{1,8})", markers[0])
    if not match:
        raise ValueError("unsupported format or inconsistent header")
    kind = match[1].decode("ascii")
    bits, machine, count, size = map(int, match.groups()[1:])
    if not (1 <= count <= 4096 and 1 <= machine <= 65535 and size == len(data)):
        raise ValueError("invalid result")
    return dict(tainted=True, format=kind, bits=bits, architecture=ARCH[kind].get(machine,"unknown"),
                machine=machine, sections=count, bytes=size, sha256=hashlib.sha256(data).hexdigest())


def inspect(data, qemu, alpine):
    root = Path.cwd().resolve()
    for runtime in (qemu, alpine):
        if not runtime.is_absolute() or runtime.resolve(strict=True).is_relative_to(root):
            raise ValueError("use absolute paths to reviewed tools outside the sample directory")
    if qemu.name.lower() not in ("qemu-system-x86_64.exe","qemu-system-x86_64"):
        raise ValueError("expected QEMU system x86_64")
    with tempfile.TemporaryDirectory(dir=root) as folder:
        init = Path(folder) / "ram"
        with init.open("xb") as file:
            initramfs(file, alpine, data)
        cmd = [qemu, "-machine","pc", "-accel","tcg", "-cpu","max", "-smp","1", "-m","512",
               "-nodefaults","-no-user-config","-no-reboot","-nic","none","-display","none",
               "-monitor","none","-serial","stdio", "-kernel",alpine/"boot/vmlinuz-virt",
               "-initrd", init, "-append","console=ttyS0 quiet panic=-1 loglevel=3"]
        if os.name == "nt":
            cmd[1:1] = ["-L", qemu.parent/"share"]
        env = {k:v for k,v in os.environ.items() if k.upper() in ("WINDIR","SYSTEMROOT","SYSTEMDRIVE")}
        env.update(HOME=folder, TMP=folder, TEMP=folder, TMPDIR=folder)
        run = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True,
                             cwd=folder, timeout=60, env=env)
        if run.returncode:
            raise ValueError("virtual machine failed")
        return parse(run.stdout, data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file")
    parser.add_argument("--qemu", type=Path, required=True)
    parser.add_argument("--alpine", type=Path, required=True)
    args = parser.parse_args()
    try:
        report = inspect(sample(args.file), args.qemu, args.alpine)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print("image_info:", ascii(str(error)) if isinstance(error, ValueError) else type(error).__name__,
              file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
