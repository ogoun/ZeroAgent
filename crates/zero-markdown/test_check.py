"""Exercise editor and checkout behavior on private fixtures."""
import os
from pathlib import Path
import tempfile
import unittest

import check


class PairTests(unittest.TestCase):
    def setUp(self):
        scratch = check.ROOT / ".tmp"
        scratch.mkdir(exist_ok=True)
        sandbox = tempfile.TemporaryDirectory(dir=scratch)
        self.addCleanup(sandbox.cleanup)
        self.a, self.b = [
            Path(sandbox.name) / project / "crates" / "zero-markdown"
            for project in ("ZeroAIMemory", "ZeroAgent")
        ]
        for root in (self.a, self.b):
            (root / "src").mkdir(parents=True)
            (root / "tests").mkdir()
            for name in (*check.FILES, "src/lib.rs", "tests/chat.rs"):
                (root / name).write_text("one\n", encoding="utf-8")
            (root / check.STAMP).write_text(check.stamp(check.sources(root)), encoding="utf-8")
        check.pair(self.a, self.b)

    def test_in_place_and_detach(self):
        for first, second, value in [(self.a, self.b, "изменение"), (self.b, self.a, "другое")]:
            (first / "src/lib.rs").write_text(value, encoding="utf-8")
            self.assertEqual((second / "src/lib.rs").read_text(encoding="utf-8"), value)
        with self.assertRaises(ValueError):
            check.check(self.a)
        check.pair(self.a, self.b)
        self.assertEqual(check.check(self.a), check.check(self.b))
        check.detach(self.a, self.b)
        self.assertFalse((self.a / "src/lib.rs").samefile(self.b / "src/lib.rs"))
        self.assertEqual(check.check(self.a), check.check(self.b))

    def test_atomic_save_and_added_module(self):
        check.replace(self.b / "src/lib.rs", text="updated")
        (self.a / "src/new.rs").write_text("new", encoding="utf-8")
        with self.assertRaises(ValueError):
            check.check(self.b)
        check.pair(self.b, self.a)
        self.assertEqual(check.check(self.a), check.check(self.b))
        self.assertEqual((self.a / "src/lib.rs").read_text(encoding="utf-8"), "updated")
        self.assertTrue(os.path.samefile(self.a / "src/new.rs", self.b / "src/new.rs"))

    def test_conflict_and_removal_do_not_overwrite(self):
        for root, value in ((self.a, "left"), (self.b, "right")):
            check.replace(root / "tests/chat.rs", text=value)
        with self.assertRaises(ValueError):
            check.pair(self.a, self.b)
        self.assertEqual((self.b / "tests/chat.rs").read_text(encoding="utf-8"), "right")
        (self.b / "tests/chat.rs").unlink()
        with self.assertRaises(ValueError):
            check.pair(self.b, self.a)
        self.assertEqual((self.a / "tests/chat.rs").read_text(encoding="utf-8"), "left")


if __name__ == "__main__":
    unittest.main()
