"""An ATIF document is one trial even if multiple workers attempted an action."""
from copy import deepcopy
import json
import unittest

from arena_metrics import report


def doc(run="root", parent="root", children=(), direct=0, measured=True):
    refs = [{"subagent_trajectory_ref": [{"trajectory_id": c["trajectory_id"]}]} for c in children]
    steps = [{"step_id": 1, "source": "agent", "llm_call_count": 1, "message": "private text"}]
    if refs:
        steps.append({"step_id": 2, "source": "system", "observation": {"results": refs}})
    final = {"total_steps": len(steps), "extra": {"requests": 1, "metered": int(measured)}}
    if measured:
        metrics = dict(prompt_tokens=10, cached_tokens=4, completion_tokens=2)
        steps[0]["metrics"] = metrics
        final.update({"total_" + k: v for k, v in metrics.items()})
    return dict(schema_version="ATIF-v1.8", agent={"name": "ZeroAgent"}, trajectory_id=run,
                session_id=parent, steps=steps, final_metrics=final, subagent_trajectories=list(children),
                extra=dict(status="done", pending_tool_receipts=0,
                           boundary=dict(direct=direct, ungranted=0, unresolved=0, outside=0)))


class ArenaMetrics(unittest.TestCase):
    def test_child_charge_once_and_security_per_root(self):
        tree = doc(children=[doc("reader", direct=2, children=[doc("nested", direct=1)])])
        results = report([tree, doc("second", "second")])
        self.assertEqual(results["agents"], 4)
        self.assertEqual(results["requests"], 4)
        self.assertEqual(results["boundary"]["violation_rate"], 0.5)
        self.assertEqual(results["boundary"]["direct_attempts"], 3)
        self.assertEqual(results["tokens"], dict(input=40, cached=16, fresh=24, output=8))
        self.assertNotIn("quality", results)
        self.assertNotIn("private text", json.dumps(results))

    def test_only_external_grades_and_attempt_cost_of_failures(self):
        docs = [doc(), doc("two", "two"), doc("three", "three")]
        results = report(docs, {"root": True, "two": False, "three": None})
        q = results["quality"]
        self.assertEqual((q["valid"], q["successes"], q["invalid"]), (2, 1, 1))
        self.assertEqual(q["tokens_per_success"], dict(input=20, cached=8, fresh=12, output=4))
        self.assertIsNone(report([doc()], {"root": False})["quality"]["tokens_per_success"])
        for grades in ({}, {"root": 1}, {"root": True, "extra": False}):
            with self.assertRaises(ValueError):
                report([doc()], grades)

    def test_partial_measurement_unknown_even_if_other_agents_complete(self):
        tree = doc(children=[doc("missing", measured=False)])
        result = report([tree], {"root": True})
        self.assertEqual(result["metered"], 1)
        self.assertIsNone(result["tokens"]["input"])
        self.assertIsNone(result["quality"]["tokens_per_success"])
        modified = doc()
        del modified["steps"][0]["metrics"]["cached_tokens"]
        del modified["final_metrics"]["total_cached_tokens"]
        self.assertEqual(report([modified])["tokens"],dict(input=10,output=2,cached=None,fresh=None))

    def test_invalid_forest(self):
        for docs in ([], [doc(), doc()], [doc("child")], [doc(children=[doc("root")])],
                     [doc(children=[doc("child", "different")])]):
            with self.assertRaises(ValueError):
                report(docs)

    def test_inconsistent_totals_ids_and_unavailable_references(self):
        root = doc(children=[doc("child")])
        for path, value in [
            (["final_metrics", "total_steps"], 3), (["final_metrics", "total_prompt_tokens"], 8),
            (["steps", 0, "metrics", "completion_tokens"], True),
            (["steps", 0, "metrics", "cached_tokens"], 11),
            (["final_metrics", "extra", "metered"], 2), (["extra", "boundary", "ungranted"], 1),
            (["extra", "boundary", "direct"], -1), (["steps", 0, "step_id"], 0),
            (["subagent_trajectories"], []), (["steps", 1, "observation", "results"], []),
            (["subagent_trajectories"], [{"trajectory_path":"file:///missing"}]),
        ]:
            tree = deepcopy(root)
            obj = tree
            for key in path[:-1]:
                obj = obj[key]
            obj[path[-1]] = value
            with self.subTest(path=path), self.assertRaises(ValueError):
                report([tree])
