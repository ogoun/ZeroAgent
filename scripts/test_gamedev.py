"""Offline starter tests. Optional local engine via BFG_TEST_GODOT."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "examples/skills/gamedev/scripts/game.py"
GODOT = os.environ.get("BFG_TEST_GODOT")


class Game(unittest.TestCase):
    def setUp(self):
        out = ROOT / "target"
        out.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=out)
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)

    def cli(self, *args, error=False):
        result = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", SCRIPT, *args],
                                capture_output=True, timeout=15, cwd=self.work)
        self.assertEqual(result.returncode, 2 if error else 0, result.stderr)
        if not error:
            return json.loads(result.stdout)

    def test_create_verify_and_preserve_changes(self):
        first = self.cli("new", "--out", "demo", "--title", "Лёд")
        self.assertEqual(first, self.cli("verify", "--project", "demo", "--title", "Лёд"))
        self.assertEqual(len(first["template_sha256"]), 5)
        self.cli("verify", "--project", "demo", error=True)
        user = self.work / "demo" / "board.gd"
        user.write_bytes(b"# changed")
        self.cli("new", "--out", "demo", error=True)
        self.cli("verify", "--project", "demo", "--title", "Лёд", error=True)
        self.assertEqual(user.read_bytes(), b"# changed")

    def test_path_title_and_links(self):
        for name in ("..", "foo/bar", "a:stream", ".godot", "NUL", "a\\b", str(self.work)):
            self.cli("new", "--out", name, error=True)
        self.cli("new", "--out", "sample", "--title", 'x"\n[editor]', error=True)
        self.assertFalse(list(self.work.iterdir()))
        self.cli("new", "--out", "sample")
        inside = self.work / "sample/grid.gd"
        os.link(inside, self.work / "other")
        self.cli("verify", "--project", "sample", error=True)

    def test_png_missing_or_invalid(self):
        self.cli("new", "--out", "sample")
        self.cli("verify", "--project", "sample", "--preview", error=True)
        (self.work / "sample/preview.png").write_bytes(b"not an image")
        self.cli("verify", "--project", "sample", "--preview", error=True)

    @unittest.skipUnless(GODOT, "set BFG_TEST_GODOT to the local Godot 4.5 executable")
    def test_engine(self):
        self.cli("new", "--out", "sample")
        for args in (["--headless", "--editor", "--import"],
                     ["--headless", "--quit-after", "10", "--script", "res://check.gd"]):
            result = subprocess.run([GODOT, "--path", "sample", *args],
                                    cwd=self.work, timeout=45, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(b"ERROR:", result.stdout + result.stderr)
        self.assertIn(b"POLAR_TEST stages=3 errors=0", result.stdout)
        self.cli("verify", "--project", "sample")


if __name__ == "__main__":
    unittest.main()
