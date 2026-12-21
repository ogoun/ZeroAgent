"""Local title card and optional OpenPencil round trip."""
from collections import Counter
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "examples/skills/design/scripts/design.py"
CLI = os.environ.get("BFG_TEST_OPENPENCIL")
NODE = os.environ.get("BFG_TEST_NODE", "node")


class Design(unittest.TestCase):
    def setUp(self):
        out = ROOT / "target"
        out.mkdir(exist_ok=True)
        folder = tempfile.TemporaryDirectory(dir=out)
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)

    def invoke(self, *args, error=False):
        result = subprocess.run(args, cwd=self.work, timeout=60, capture_output=True)
        self.assertEqual(result.returncode, 2 if error else 0, result.stderr)
        return result.stdout

    def card(self, out, *args, error=False):
        self.invoke(sys.executable, "-I", "-B", "-X", "utf8", APP, "--out", out, *args, error=error)

    def test_create_once_and_keep_editable_text(self):
        self.card("test.pen", "--square", "--palette", "paper", "--caption", "Игра & обзор")
        root, = json.loads((self.work / "test.pen").read_bytes())["children"]
        nodes = root["children"]
        self.assertEqual(root["height"], 1080)
        self.assertEqual(len({n["id"] for n in nodes}), len(nodes))
        self.assertEqual(Counter(n["type"] for n in nodes)["text"], 5)
        self.assertIn("Игра & обзор", [n.get("content") for n in nodes])
        self.card("test.pen", error=True)

    def test_refuse_paths_and_substitutions(self):
        for name in ("../page.pen", "abc.txt", "aux.pen", ".pen", "a:b.pen"):
            self.card(name, error=True)
        for text in ("hi\n!", "$var", "a\u202eb", "x" * 15):
            self.card("file.pen", "--title", text, error=True)
        self.assertFalse(list(self.work.iterdir()))

    @unittest.skipUnless(CLI, "BFG_TEST_OPENPENCIL points to the installed CLI entry point")
    def test_roundtrip(self):
        self.card("sheet.pen", "--title", "Маяк", "--caption", "Лёд & свет")
        self.invoke(NODE, CLI, "convert", "sheet.pen", "-o", "cover.fig")
        info = json.loads(self.invoke(NODE, CLI, "info", "cover.fig", "--json"))
        self.assertEqual(info["totalNodes"], 34)
        self.assertEqual(info["types"]["TEXT"], 5)
        self.assertEqual(info["types"]["VECTOR"], 3)
        for ext in ("svg", "png"):
            self.invoke(NODE, CLI, "export", "cover.fig", "--format", ext, "-o", "preview." + ext)
        png = (self.work / "preview.png").read_bytes()
        self.assertEqual(png[:8], b"\x89PNG\r\n\x1a\n")
        self.assertEqual(struct.unpack_from(">II", png, 16), (1080, 720))
        xml = ElementTree.parse(self.work / "preview.svg")
        text = "".join(xml.getroot().itertext())
        self.assertIn("Маяк", text)
        self.assertIn("Лёд & свет", text)


if __name__ == "__main__":
    unittest.main()
