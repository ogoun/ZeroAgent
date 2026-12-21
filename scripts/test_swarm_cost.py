"""Local and offline checks for the reader selection experiment."""
import unittest
from pathlib import Path
import tempfile
from unittest.mock import patch

from swarm_cost import check_forecast, cost, evidence, grant_scope, judge, workspace_root


def row(n=1, success=True, prompt=90):
    return dict(case="manifest", trial=n, seed=n, success=success, input=prompt, output=10,
                cached=20, requests=2, ms=50)


class CostTests(unittest.TestCase):
    def test_workspace_excludes_overlap_without_reusing_or_deleting_data(self):
        with tempfile.TemporaryDirectory() as parent, patch("arena.ROOT", Path(parent)):
            with workspace_root(31) as first:
                with self.assertRaises(FileExistsError), workspace_root(31):
                    self.fail("overlapping runs")
                self.assertTrue(first.is_dir())
            with workspace_root(31) as second:
                self.assertEqual(second, first)
            self.assertFalse(first.exists())

    def test_only_disclose_grant_scope_and_mode(self):
        target = Path("neighbor/sample.txt")
        events = [dict(kind="interrupt.opened", payload=dict(payload=dict(
            name="request_grant", grant=dict(path=str(path), mode=mode))))
            for path, mode in [(target, "ro"), (target.parent, "rw"), ("elsewhere", "bad")]]
        self.assertEqual(grant_scope(events, target),
                         [["file", "ro"], ["parent", "rw"], ["other", "unknown"]])

    def test_bill_failed_attempts_and_report_cached_separately(self):
        result = cost([row(), row(2, False, 180)])
        self.assertEqual(result["tokens_per_success"], 290)
        self.assertEqual(result["uncached_per_success"], 250)
        self.assertEqual(result["requests"], 4)

    def test_no_success_is_inconclusive(self):
        result = judge([row()], [row(success=False)])
        self.assertIsNone(result["candidate"]["tokens_per_success"])
        self.assertIsNone(result["no_worse_on_sample"])

    def test_loss_of_quality_cannot_be_paid_for_with_cheaper_prompts(self):
        direct = [row(), row(2)]
        self.assertFalse(judge(direct, [row(1, True, 20), row(2, False, 20)])["no_worse_on_sample"])
        self.assertTrue(judge(direct, direct)["no_worse_on_sample"])
        self.assertFalse(judge(direct, [row(), row(2, True, 91)])["no_worse_on_sample"])

    def test_reject_reorder_duplicate_or_invalid_usage(self):
        with self.assertRaises(ValueError):
            judge([row()], [dict(row(), seed=99)])
        for left, right in (([row()], []), ([row(), row(2)], [row(2), row()]),
                            ([row(), row()], [row(), row()]), ([row()], [row(prompt=19)])):
            with self.assertRaises(ValueError):
                judge(left, right)

    def test_read_requires_linked_successful_receipt_from_same_run(self):
        finished = dict(kind="tool.finished", run="a", payload=dict(name="read", is_error=False, effect_key="x"))
        result = dict(outcome="ok", value=dict(is_error=False, content="evidence"))
        receipt = dict(kind="effect.receipt", run="b", payload=dict(key="x", result=result))
        self.assertFalse(evidence([finished], "evidence"))
        self.assertFalse(evidence([receipt, finished], "evidence"))
        receipt["run"] = "a"
        self.assertTrue(evidence([receipt, finished], "evidence"))
        self.assertFalse(evidence([receipt, finished], "other"))
        result["value"]["is_error"] = True
        self.assertFalse(evidence([receipt, finished], "evidence"))

    def test_estimate_before_requests_and_result_after_last_request(self):
        events = [
            dict(seq=1, run="a", kind="team.planned", payload=dict(selected=1, expected_requests=2)),
            dict(seq=2, run="a", kind="model.request"),
            dict(seq=3, run="a", kind="team.measured",
                 payload=dict(plan=1, requests=1, delta=-1, status="paused")),
        ]

        def check():
            return check_forecast(events, {"status": "paused"}, "team", 1, [])

        self.assertEqual(check()["observed"], 1)
        for key, bad in dict(plan=0, requests=2, delta=0, status="done").items():
            actual = events[-1]["payload"]
            old, actual[key] = actual[key], bad
            with self.assertRaises(ValueError):
                check()
            actual[key] = old
        for seq in (0, 4):
            events[1]["seq"] = seq
            with self.assertRaises(ValueError):
                check()

    def test_review_needs_one_independent_worker(self):
        root = dict(forecast=dict(settled=True, manual=False, selected=0))
        with self.assertRaises(ValueError):
            check_forecast([], root, "review", 1, [])


if __name__ == "__main__":
    unittest.main()
