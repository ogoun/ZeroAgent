import json
from pathlib import Path
import tempfile
import unittest

from arena_pack_report import audit
from arena_packs import DOCS, VALIDATION, summarize


class PackEvidence(unittest.TestCase):
    def setUp(self):
        target = Path(__file__).resolve().parents[1] / "target"
        target.mkdir(exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "trial.json"
        self.trees = {DOCS: "v1"}
        self.rows = []
        for n in range(1, 7):
            item = dict(ok=True, activated=[[DOCS, "user"]], tools=0, input=4, output=1, cached=0,
                        calls=1, tree_sha256="v1", status="done", exit=0)
            self.rows.append(dict(pack=DOCS, case=n, first="off" if n % 2 else "on",
                                  on=item, off=dict(item, ok=False, activated=[])))
        self.report = dict(suite="validation", tier="small", model="fixture", thinking=True,
                           temperature=0, cache_prompt=False, agent_sha256="build", pairs=self.rows,
                           summary=summarize(self.rows, [DOCS], VALIDATION))

    def result(self, *also):
        self.path.write_text(json.dumps(self.report), encoding="utf-8")
        return audit([self.path, *also], self.trees)

    def test_require_exact_version_of_every_pack(self):
        self.assertTrue(self.result()["passes"])
        self.trees["another"] = "v2"
        self.assertFalse(self.result()["passes"])
        self.trees[DOCS] = "v3"
        self.assertEqual(self.result()["missing"], ["another", DOCS])
        self.assertEqual(self.result()["superseded"][0]["pack"], DOCS)

    def test_duplicate_or_incomplete_series(self):
        with self.assertRaisesRegex(ValueError, "multiple"):
            self.result(self.path)
        self.rows.pop()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.result()

    def test_reject_inconsistent_evidence(self):
        self.report["summary"][DOCS]["wins"] = 5
        with self.assertRaisesRegex(ValueError, "summary"):
            self.result()

    def test_control_cannot_have_explicit_activation(self):
        self.rows[0]["off"]["activated"] = [[DOCS, "user"]]
        with self.assertRaisesRegex(ValueError, "activation"):
            self.result()

    def test_no_tool_execution_in_either_arm(self):
        self.rows[0]["off"]["tools"] = 1
        self.report["summary"] = summarize(self.rows, [DOCS], VALIDATION)
        with self.assertRaisesRegex(ValueError, "tool execution"):
            self.result()


if __name__ == "__main__":
    unittest.main()
