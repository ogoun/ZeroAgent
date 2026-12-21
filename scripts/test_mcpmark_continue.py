"""Continuations must keep all previous attempts, including failed ones."""
import unittest
from mcpmark_continue import validate


class Checkpoint(unittest.TestCase):
    def setUp(self):
        self.row = dict(task="a", before="fail", after="fail", calls=["read_text_file"],
                        model_calls=1, exit_code=5, usage=dict(input=50, output=8, cached=0))
        self.meta = {"bfg": "binary", "profile": {"seed": 29}}
        self.data = {**self.meta, "rows": [self.row]}

    def test_preserve_failure(self):
        self.assertEqual(validate(self.data, self.meta, ["a", "b"]), [self.row])

    def test_range_capability_is_pinned(self):
        self.row["calls"] = ["read_text_range"]
        with self.assertRaises(ValueError):
            validate(self.data, self.meta, ["a", "b"])
        self.meta["read_text_range"] = self.data["read_text_range"] = True
        self.assertEqual(validate(self.data, self.meta, ["a", "b"]), [self.row])

    def test_changed_binary_profile_or_cases(self):
        for other in ({"bfg": "new"}, {"profile": {"seed": 35}}, {"schema": "unknown"}, {"search_summary": True}):
            with self.assertRaises(ValueError):
                validate(self.data, {**self.meta, **other}, ["a", "b"])
        for tasks in (["b", "a"], ["a"], []):
            with self.assertRaises(ValueError):
                validate(self.data, self.meta, tasks)

    def test_duplicate_or_broken_receipt(self):
        for rows in ([], [self.row, self.row], [dict(self.row, calls=["other"])],
                     [dict(self.row, usage=dict(input=1, output=3, cached=2))]):
            with self.assertRaises(ValueError):
                validate(dict(self.data, rows=rows), self.meta, ["a", "b", "c"])
