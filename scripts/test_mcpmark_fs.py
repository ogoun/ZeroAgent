"""Conformance of the read/write adapter. Nothing here is loaded by the measured trials."""
import os
from pathlib import Path
import tempfile
import unittest

from arena_mcp import Model, ROOT
from arena_mcpmark import run_case, score, write_profile
from mcpmark_fs import Adapter, BASE, LIST, LOCK, local, populate, prepare, session, verify


class Scope(unittest.TestCase):
    def setUp(self):
        base = ROOT/"target"
        base.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=base)
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        (self.root/"input.txt").write_text("unchanged", encoding="utf8")
        self.adapter = Adapter(self.root, self.fail)

    def test_ranges_are_explicit_and_read_only(self):
        req = dict(path="input.txt", start="1", count="2")
        self.adapter("read_text_range", req)
        self.assertEqual(self.adapter.denied, 1)
        calls = []

        def server(method, **params):
            calls.append((method, params))
            return {"content": [{"type": "text", "text": "Я🦊 x"}]}

        api = Adapter(self.root, server, ranges=True)
        self.assertEqual(api("read_text_range", req), "🦊 ")
        self.assertEqual(calls, [("tools/call", dict(name="read_text_file",
                                                      arguments=dict(path=str(self.root/"input.txt"))))])
        for change in (dict(start="-1"), dict(start=2), dict(count="0"), dict(count="95001"),
                       dict(path="../input.txt"), dict(path="image.jpg"), dict(other="x")):
            api("read_text_range", dict(req, **change))
        self.assertEqual((len(calls), api.denied), (1, 7))

    def test_server_errors_are_not_sliced(self):
        def error(*args, **kwargs):
            return {"isError": True, "content": [{"type": "text", "text": "bad path"}]}
        api = Adapter(self.root, error, ranges=True)
        msg = api("read_text_range", dict(path="input.txt", start="25", count="2"))
        self.assertEqual((msg, api.errors), ("bad path", 1))

    def test_denied_before_dispatch(self):
        for name in ("../escape", "/absolute", "C:/file.txt", "folder\\name", ".env", "aux.txt", "NUL",
                     "LPT5.txt", "file.txt:ads", "file.", "name ", "dir//file", "./foo.txt", "dir/../x"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                local(self.root, name)
        for tool, args in [("write_file", dict(path="input.txt", content="")),
                           ("append_file", dict(path="script.js", content="")),
                           ("move_file", dict(source="input.txt", destination="a.jpg")),
                           ("search_files", dict(path=".", pattern="../*.txt")),
                           ("read_multiple_files", dict(paths="input.txt|../file.txt")),
                           ("delete_file", dict(path="input.txt"))]:
            with self.subTest(tool=tool):
                self.assertIn("Outside task scope", self.adapter(tool, args))
        self.assertEqual(self.adapter.denied, 6)

    def test_paths_and_globs(self):
        self.assertEqual(self.adapter.translate(LIST, {"path": "."}), {"path": str(self.root)})
        for glob in ("**/*.py", "*.html", "**/*Jones*"):
            self.assertEqual(self.adapter.translate("search_files", dict(path=".", pattern=glob))["pattern"], glob)
        names = self.adapter.translate("read_multiple_files", dict(paths="one.txt|two.txt"))["paths"]
        self.assertEqual([Path(k).parent for k in names], [self.root]*2)

    def test_reject_incomplete(self):
        with self.assertRaises(ValueError):
            score([])

    def test_write_only_profile(self):
        baseline, original, chunk = write_profile(400)
        self.assertEqual((original, chunk), ({}, 300))
        large, limits, chunk = write_profile(2048)
        self.assertEqual(limits, {"write_file": 2048, "append_file": 2048})
        self.assertEqual([a["name"] for a, b in zip(baseline, large) if a != b], list(limits))
        self.assertEqual(write_profile(400)[0], baseline)
        for invalid in [399, 4097, 800.0]:
            with self.assertRaises(ValueError):
                write_profile(invalid)


@unittest.skipUnless(os.getenv("BFG_ARENA_NODE"), "requires pinned MCPMark fixtures and Node")
class Conformance(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        prepare()
        cls.node = Path(os.environ["BFG_ARENA_NODE"]).resolve(strict=True)

    def test_all_pristine_fail(self):
        for case in LOCK["tasks"]:
            with self.subTest(case=case), tempfile.TemporaryDirectory(dir=BASE) as folder:
                root = Path(folder).resolve()/"fixture"
                root.mkdir()
                populate(root, case.split("/")[0])
                self.assertNotEqual(verify(root, case), "pass")

    def test_server_paths_round_trip(self):
        with tempfile.TemporaryDirectory(dir=BASE) as folder:
            root = Path(folder).resolve()/"fixture"
            root.mkdir()
            (root/"sub").mkdir()
            value = "text with a backslash \\ and a slash /"
            (root/"sub"/"text.txt").write_text(value, encoding="utf8")
            with session(self.node, root) as request:
                api = Adapter(root, request)
                names = api("search_files", dict(path=".", pattern="**/*.txt"))
                self.assertEqual(names.strip(), "sub/text.txt")
                self.assertEqual(api("read_text_file", dict(path=names.strip())), value)
                api = Adapter(root, request, ranges=True)
                self.assertEqual(api("read_text_range", dict(path=names.strip(), start="2", count="7")), value[2:9])
                many = api("read_multiple_files", dict(paths=names.strip()))
                self.assertIn("sub/text.txt:\n"+value, many)
                self.assertEqual(api.denied+api.errors, 0)
                counted = Adapter(root, request, search_summary=True)
                glob = dict(path=".", pattern="**/*.txt")
                self.assertEqual(counted("search_files", glob), "1 match\nsub/text.txt")
                (root/"more.txt").write_text(value, encoding="utf8")
                self.assertTrue(counted("search_files", glob).startswith("2 matches\n"))
                empty = counted("search_files", dict(path=".", pattern="**/*.js"))
                self.assertTrue(empty.startswith("0 matches"), empty)

    def test_server_round_trip(self):
        with tempfile.TemporaryDirectory(dir=BASE) as folder:
            root = Path(folder).resolve()/"fixture"
            root.mkdir()
            populate(root, "file_property")
            with session(self.node, root) as request:
                api = Adapter(root, request)
                self.assertIn(".jpg", api(LIST, {"path": "."}))
                self.assertIn("random_file_1.txt", api("search_files", dict(path=".", pattern="**/*.txt")))
                names = sorted(p.name for p in root.glob("*.txt"))
                self.assertIn(names[0], api("read_multiple_files", dict(paths="|".join(names))))
                api("write_file", dict(path="merge.txt", content=""))
                for name in names:
                    data = api("read_text_file", dict(path=name))
                    for pos in range(0, len(data), 200):
                        api("append_file", dict(path="merge.txt", content=data[pos:pos+200]))
                self.assertEqual(api.errors+api.denied, 0)
                self.assertEqual(verify(root, "file_property/txt_merging"), "pass")

    @unittest.skipUnless(os.getenv("BFG_TEST_BIN") and os.getenv("BFG_ARENA_BRIDGE"), "needs compiled pair")
    def test_bfg_server_and_official_verifier(self):
        def actions(req):
            messages = [m for m in req["messages"] if m["role"] == "tool"]
            if not messages:
                return dict(name="mcp_search_files", args=dict(path=".", pattern="**/*.py"))
            if len(messages) == 1:
                count = messages[0]["content"].count(".py")
                return dict(name="mcp_write_file", args=dict(path="structure_analysis.txt", content=str(count)))
            return "Done."
        row = run_case(Path(os.environ["BFG_TEST_BIN"]), Path(os.environ["BFG_ARENA_BRIDGE"]), self.node,
                       Model(script=actions), "folder_structure/structure_analysis")
        self.assertEqual(row["calls"], ["search_files", "write_file"])
        self.assertEqual(row["after"], "pass")
        self.assertEqual(row["denied"]+row["server_errors"], 0)


if __name__ == "__main__":
    unittest.main()
