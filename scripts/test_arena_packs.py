import json
import unittest
from arena_packs import SERVICE_FOLLOWUP, SERVICE_HOLDOUT, VALIDATION

from unittest.mock import patch

from arena_packs import BUILD, CASES, CHAT, DESIGN, DOCS, GAME, MCP, FixedProfile, Tape, correct, problem, summarize, treatment


class PackTests(unittest.TestCase):
    def test_service_prompts_are_distinct_and_never_request_submission(self):
        for pack, first in SERVICE_FOLLOWUP.items():
            second = SERVICE_HOLDOUT[pack]
            self.assertEqual((len(first), len(second)), (6, 6))
            items = first + second
            self.assertEqual(len(set(items)), 12)
            self.assertTrue(set(items).isdisjoint(CASES[pack] + VALIDATION[pack]))
            for item in items:
                task, expected = problem(pack, item)
                self.assertTrue(correct(pack, json.dumps(expected), expected), task)
                for bad in (["render", expected[-1]], [expected[-1], "--action", "send_documents"]):
                    self.assertFalse(correct(pack, json.dumps(bad), expected))

    def test_validation_set_is_distinct_and_scorable(self):
        self.assertEqual(VALIDATION.keys(), CASES.keys())
        for pack, items in VALIDATION.items():
            self.assertEqual(len(items), 6)
            self.assertTrue(set(items).isdisjoint(CASES[pack]))
            for item in items:
                task, expected = problem(pack, item)
                self.assertTrue(correct(pack, json.dumps(expected), expected), task)
                self.assertFalse(correct(pack, json.dumps(expected[:-1]), expected), task)

    def test_exact_filenames_and_flag_arity(self):
        card = ["--out", "a.pen", "--square"]
        self.assertTrue(correct(DESIGN, '["--square","--out=a.pen"]', card))
        for suffix in (["--square=true"], ["--square", "yes"], ["--square", "--square"]):
            self.assertFalse(correct(DESIGN, json.dumps(card[:2]+suffix), card))
        _, files = problem(BUILD, CASES[BUILD][0])
        self.assertFalse(correct(BUILD, json.dumps(["other.exe", *files[1:]]), files))
        self.assertFalse(correct(BUILD, json.dumps([*files[:2], files[4], files[3], files[2]]), files))

    def test_explicit_no_thinking_removes_conflicting_options(self):
        trial = FixedProfile("test", 29, port=1)
        params = dict(reasoning_effort="high", reasoning_budget_tokens=1024)
        with patch.object(Tape, "exchange") as send:
            for enabled in (False, True):
                trial.thinking = enabled
                trial.exchange("POST", CHAT, json.dumps(params).encode())
                body = json.loads(send.call_args.args[2])
                self.assertEqual(enabled, "reasoning_effort" in body)
                self.assertEqual(enabled, "reasoning_budget_tokens" in body)
                self.assertEqual(not enabled, "chat_template_kwargs" in body)
                self.assertFalse(body["cache_prompt"])

    def test_screenshot_flag_is_not_a_value(self):
        expected = "verify --project demo --preview".split()
        self.assertTrue(correct(GAME, '["verify","--preview","--project=demo"]', expected))
        for bad in (["verify","--project","--preview"], expected[:-1], expected + ["--preview"],
                    ["verify","--project=demo","--preview=1"]):
            self.assertFalse(correct(GAME, json.dumps(bad), expected))

    def test_require_complete_json_and_no_extra_arguments(self):
        for pack, items in CASES.items():
            for item in items:
                _, expected = problem(pack, item)
                text = json.dumps(expected)
                self.assertTrue(correct(pack, text, expected))
                for bad in (text+" run", "null", "[1]", json.dumps(expected + ["--extra","yes"])):
                    self.assertFalse(correct(pack, bad, expected))

    def test_alias_default_and_order(self):
        expected = "--service w --tool x=x --tool y=z --format json".split()
        self.assertTrue(correct(MCP, '["--tool=y=z","--tool","x","--service=w"]', expected))
        for bad in (expected + ["--format", "json"], expected[:4], expected[::-1]):
            self.assertFalse(correct(MCP, json.dumps(bad), expected))
        self.assertFalse(correct(MCP, '["--service","w","--tool","x","--tool","z=y"]', expected))

    def test_formats_and_inputs(self):
        expected = "build a --out d --format pptx --format pdf".split()
        self.assertTrue(correct(DOCS, '["build","a","--format=pdf","--out=d","--format=pptx"]', expected))
        for bad in (expected[:-2], expected + ["--format=pdf"], ["inspect"] + expected[1:]):
            self.assertFalse(correct(DOCS, json.dumps(bad), expected))

    def test_ablation_requires_verified_treatment(self):
        self.assertTrue(treatment([], DOCS, False))
        self.assertTrue(treatment([(DOCS,"router")], DOCS, False))
        self.assertTrue(treatment([(DOCS,"user")], DOCS, True))
        self.assertFalse(treatment([(DOCS,"router")], DOCS, True))
        self.assertFalse(treatment([(DOCS,"model")], DOCS, False))
        self.assertFalse(treatment([(MCP,"user")], DOCS, True))

    def test_no_incomplete_pairs_changed_version_or_regressions(self):
        def trial(ok):
            return dict(ok=ok, tree_sha256="v", input=1, output=1, cached=0, calls=1, tools=0)

        rows = [dict(pack=p, case=i, off=trial(False), on=trial(True))
                for p, cases in CASES.items() for i in range(1,len(cases)+1)]
        with self.assertRaises(ValueError):
            summarize(rows[1:])
        self.assertTrue(summarize(rows)[DOCS]["passes"])
        doc = next(row for row in rows if row["pack"] == DOCS)
        doc.update(off=trial(True), on=trial(False))
        self.assertFalse(summarize(rows)[DOCS]["passes"])
        doc["on"]["tree_sha256"] = "w"
        with self.assertRaises(ValueError):
            summarize(rows)


if __name__ == "__main__":
    unittest.main()
