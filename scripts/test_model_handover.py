"""Verify the multi-file handover checks without invoking either endpoint."""
import copy
import unittest

from model_handover import audit_files


class HandoverFiles(unittest.TestCase):
    def setUp(self):
        self.steps = []
        for model, path in (("local", "first.py"), ("astra", "second.py")):
            for name in ("read", "edit"):
                self.steps.append(dict(source="agent", extra=dict(endpoint=model),
                                       metrics=dict(prompt_tokens=30, cached_tokens=7, completion_tokens=5),
                                       tool_calls=[dict(function_name=name, arguments={"path": path})]))
        self.steps.append(dict(source="agent", extra=dict(endpoint="astra"),
                               metrics=dict(prompt_tokens=37, cached_tokens=20, completion_tokens=2)))
        self.doc = dict(trajectory_id="test", session_id="test", extra=dict(pending_tool_receipts=0),
                        steps=self.steps)

    def test_strict_checkpoint_and_final(self):
        self.assertEqual(len(audit_files(dict(self.doc, steps=self.steps[:2]), "test", "local")), 2)
        self.assertEqual(len(audit_files(self.doc, "test", "local", "astra")), 5)

    def test_foreign_repeated_or_incomplete_step(self):
        for fault in ("wrong_file", "wrong_model", "double_edit", "pending", "no_cost"):
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                doc = copy.deepcopy(self.doc)
                if fault == "wrong_file":
                    doc["steps"][3]["tool_calls"][0]["arguments"]["path"] = "first.py"
                if fault == "wrong_model":
                    doc["steps"][2]["extra"]["endpoint"] = "local"
                if fault == "double_edit":
                    doc["steps"].insert(4, doc["steps"][3])
                if fault == "pending":
                    doc["extra"]["pending_tool_receipts"] = 1
                if fault == "no_cost":
                    doc["steps"][4]["metrics"].pop("cached_tokens")
                audit_files(doc, "test", "local", "astra")
