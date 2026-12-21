"""Verify container metadata without loading any program under inspection."""
import contextlib
import hashlib
import io
import os
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
APP = runpy.run_path(str(ROOT / "examples/skills/re/scripts/image_info.py"))
QEMU = os.environ.get("BFG_TEST_QEMU")
ALPINE = os.environ.get("BFG_TEST_ALPINE")


def fixture(kind, bits):
    raw = bytearray(512)
    if kind == "PE":
        raw[:2] = b"MZ"
        struct.pack_into("<I", raw, 60, 128)
        struct.pack_into("<4sHH", raw, 128, b"PE\0\0", 332 if bits == 32 else 34404, 2)
        struct.pack_into("<HHH", raw, 148, 112, 0, 267 if bits == 32 else 523)
    else:
        raw[:7] = b"\x7fELF" + bytes([bits//32, 1, 1])
        struct.pack_into("<HHI", raw, 16, 2, 3 if bits == 32 else 62, 1)
        if bits == 32:
            struct.pack_into("<I", raw, 32, 128)
            struct.pack_into("<HHHHH", raw, 40, 52, 0, 0, 40, 2)
        else:
            struct.pack_into("<Q", raw, 40, 128)
            struct.pack_into("<HHHHH", raw, 52, 64, 0, 0, 64, 2)
    return bytes(raw)


class Metadata(unittest.TestCase):
    def setUp(self):
        (ROOT/"target").mkdir(exist_ok=True)
        folder = tempfile.TemporaryDirectory(dir=ROOT/"target")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.work = self.root/"input"
        self.work.mkdir()
        change = contextlib.chdir(self.work)
        change.__enter__()
        self.addCleanup(change.__exit__, None, None, None)

    def test_only_single_local_regular_file(self):
        name = "test.bin"
        Path(name).write_bytes(b"abc")
        self.assertEqual(APP["sample"](name), b"abc")
        for bad in ["../test.bin", "./test.bin", "a\\b", "c:x", "app.", "NUL.exe", "-help"]:
            self.assertRaises(ValueError, APP["sample"], bad)
        self.assertRaises(ValueError, APP["read_plain"], Path(name), 2)
        os.link(name, "alias")
        self.assertRaises(ValueError, APP["sample"], name)

    def test_reject_ambiguous_or_inconsistent_output(self):
        line = b"LAYOUT PE 64 34404 2 4\n"
        end = b"FINISHED\n"
        report = APP["parse"](line+end, b"test")
        self.assertTrue(report["tainted"])
        self.assertEqual(report["architecture"], "x86_64")
        for bad in (line, line*2+end, b"INVALID\n"+end, line+end+end,
                    line.replace(b" 4\n", b" 3\n")+end, line.replace(b" 2 ", b" 4097 ")+end):
            self.assertRaises(ValueError, APP["parse"], bad, b"test")

    def test_guest_has_no_disks_network_or_inherited_credentials(self):
        qemu = self.root/"qemu-system-x86_64"
        qemu.touch()
        alpine = self.root/"runtime"
        for rel in ["bin/busybox", "lib/ld-musl-x86_64.so.1"]:
            (alpine/rel).parent.mkdir(parents=True)
            (alpine/rel).write_bytes(b"stub")
        with patch("subprocess.run") as run, patch.dict(os.environ, {"TEST_ENV": "unused"}):
            self.assertRaises(ValueError, APP["inspect"], b"test", qemu, self.work)
            run.assert_not_called()
            run.return_value.returncode = 0
            run.return_value.stdout = b"LAYOUT ELF 64 62 2 4\nFINISHED\n"
            APP["inspect"](b"test", qemu, alpine)
            args, kw = run.call_args
            cmd, = args
            self.assertEqual(cmd[cmd.index("-nic")+1], "none")
            self.assertTrue({"-no-user-config", "-nodefaults", "-no-reboot"} <= set(cmd))
            self.assertFalse({"-drive", "-hda", "-virtfs", "-fsdev", "-device"} & set(cmd))
            self.assertNotIn("TEST_ENV", kw["env"])
            self.assertFalse(Path(kw["cwd"]).exists())
        ram = io.BytesIO()
        APP["initramfs"](ram, alpine, b"DATA")
        index = ram.getvalue().index(b"image\0DATA") - 110
        self.assertEqual(int(ram.getvalue()[index+14:index+22],16), 0o100400)

    @unittest.skipUnless(QEMU and ALPINE, "local QEMU and Alpine required")
    def test_disposable_guest(self):
        def guest(data):
            return APP["inspect"](data, Path(QEMU), Path(ALPINE))
        for kind in ("PE", "ELF"):
            for bits in (32, 64):
                data = fixture(kind, bits)
                result = guest(data)
                self.assertEqual((result["format"],result["bits"],result["sections"]), (kind,bits,2))
                self.assertEqual(result["sha256"], hashlib.sha256(data).hexdigest())
        for data in (b"other", fixture("PE", 64)[:272], fixture("ELF",32)[:129]):
            with self.assertRaisesRegex(ValueError, "inconsistent"):
                guest(data)


if __name__ == "__main__":
    unittest.main()
