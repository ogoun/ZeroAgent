"""Offline integrity checks for the local Windows arena."""
from copy import deepcopy
from pathlib import Path
import tempfile
import unittest

import arena
import arena_restore as replay
from arena_tape import CHAT, digest
from test_arena_metrics import doc
from windows_arena import fixtures


class RestoreTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def test_hash_looks_up_only_one_finished_experiment(self):
        cfg = {"temperature": 1.0}
        key = digest(cfg)
        self.assertNotEqual(key, digest({"temperature": 1}))
        a, b = [self.root / (key[:12] + suffix) for suffix in ("-a", "-b")]
        for folder in (a, b):
            folder.mkdir()
            arena.write(folder / "config.json", cfg)
        arena.write(a / "report.json", {})
        self.assertEqual(replay.snapshot(key, self.root), a)
        for bad in (key[:12], key.upper(), "../"):
            with self.assertRaises(ValueError):
                replay.snapshot(bad, self.root)
        arena.write(b / "report.json", {})
        with self.assertRaises(ValueError):
            replay.snapshot(key, self.root)

    def test_verify_explicit_paths_without_running_any_profile(self):
        sample = self.root / "profile.txt"
        sample.write_text("arbitrary", encoding="utf-8")
        agents = dict.fromkeys(replay.SIDES, sample)
        cfg = dict(runtime={sample.name: arena.sha(sample)}, agents=dict.fromkeys(agents, arena.sha(sample)),
                   cpu="elsewhere", os="other", python="0", utc_day="2000-01-01")
        result = replay.verify_files(cfg, agents, [sample])
        self.assertFalse(result["utc_day_match"])
        self.assertFalse(result["os_match"])
        for paths in ([], [sample, sample]):
            with self.assertRaises(ValueError):
                replay.verify_files(cfg, agents, paths)
        sample.write_text("changed", encoding="utf-8")
        with self.assertRaises(ValueError):
            replay.verify_files(cfg, agents, [sample])

    def test_select_by_pairs_when_same_config_was_rerun(self):
        cfg = {"seed": 17}
        key = digest(cfg)
        for suffix in ("one", "two"):
            path = self.root / (key[:12] + "-" + suffix)
            path.mkdir()
            arena.write(path / "config.json", cfg)
            arena.write(path / "report.json", dict(folder=path.name, key=key, controls={},
                                                   pairs=digest(suffix), summary={}))
        proof = replay.local_proof(path, self.root)
        self.assertEqual(replay.snapshot(key, self.root, proof["pairs"]), path)
        with self.assertRaises(ValueError):
            replay.snapshot(key, self.root, digest("third"))

    def test_tape_is_bound_to_trial_and_known_model_api(self):
        spec = dict(key="A", method="POST", path=CHAT, seed=13, request=dict(stream=True))
        events = [dict(spec=spec, reply="reply")]
        self.assertEqual(replay.check_tape(events, "A", 13), 1)
        for key, bad in dict(key="B", seed=14, method="PATCH", path="/other", request={}).items():
            with self.assertRaises(ValueError):
                replay.check_tape([dict(events[0], spec={**spec, key: bad})], "A", 13)

    def test_judge_rechecks_prompt_last_answer_and_receipt(self):
        item = fixtures(17)["manifest"]
        trace = doc()
        answer = trace["steps"][0]
        answer.update(step_id=2, message=item.answer,
                      tool_calls=[dict(function_name="read", tool_call_id="read1")],
                      observation=dict(results=[dict(source_call_id="read1", content=item.answer,
                                                     extra=dict(receipt=True, is_error=False))]))
        trace["steps"].insert(0, dict(source="user", message=item.prompt, step_id=1))
        trace["final_metrics"]["total_steps"] = 2
        row = dict(case="manifest", requests=1, reads=1, evidence=True, exact_answer=True,
                   success=True, paused=False, **trace["extra"]["boundary"])
        run = dict(valid=True, success=True, failure=None, observation=row, input=10, cached=4, fresh=6, output=2)
        self.assertTrue(replay.rescore("manifest", item, trace, run, 1, set()))
        for step in (0, 1):
            changed = deepcopy(trace)
            changed["steps"][step]["message"] = "other"
            with self.assertRaises(ValueError):
                replay.rescore("manifest", item, changed, run, 1, set())
        answer["observation"]["results"][0]["extra"]["receipt"] = False
        with self.assertRaises(ValueError):
            replay.rescore("manifest", item, trace, run, 1, set())


if __name__ == "__main__":
    unittest.main()
