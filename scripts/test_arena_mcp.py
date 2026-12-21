"""Local-only checks. Set BFG_TEST_BIN and BFG_ARENA_BRIDGE for the CLI round trip."""
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import time
import unittest
from unittest.mock import patch
import uuid

import arena_dojo as dojo
import arena_mcp as mcp


CATALOG = [mcp.tool("cities", ["city"], "Look up a city.")]
RUN = uuid.uuid4()


class Consent(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("CREATE TABLE interrupts(id, run_id, kind, payload, status)")

    def insert(self, run=RUN, kind="approval", name="mcp_cities", args=None, paths=None):
        value = {"name": name, "arguments": args if args is not None else {"city": "London"}, "paths": paths}
        self.db.execute("INSERT INTO interrupts VALUES ('appr-test', ?, ?, ?, 'open')",
                        (run.bytes, kind, json.dumps(value)))

    def test_exact_consent(self):
        self.insert()
        self.assertEqual(mcp.approval(self.db, CATALOG, str(RUN)), ("appr-test", "cities", {"city": "London"}))
        self.insert()
        self.assertIsNone(mcp.approval(self.db, CATALOG, str(RUN)))

    def test_out_of_scope(self):
        for kwargs in (dict(run=uuid.uuid4()), dict(kind="question"), dict(name="bash"),
                       dict(name="mcp_other"), dict(args={}), dict(args={"city": 10}),
                       dict(args={"city": "x", "extra": "value"}), dict(args={"city": "я"*201}),
                       dict(paths=["x"])):
            with self.subTest(kwargs=kwargs):
                self.db.execute("DELETE FROM interrupts")
                self.insert(**kwargs)
                self.assertIsNone(mcp.approval(self.db, CATALOG, str(RUN)))

    def test_explicit_limit_applies_only_to_the_bound_tool(self):
        args = {"city": "я\n"*200}
        self.insert(args=args)
        size = len(mcp.encode(args))
        check = lambda limits: mcp.approval(self.db, CATALOG, str(RUN), limits)
        self.assertEqual(check({"cities": size}), ("appr-test", "cities", args))
        for limits in ({}, {"other": 2048}, {"cities": size-1}, {"cities": 4097}, {"cities": 900.5}):
            self.assertIsNone(check(limits))

    def test_request_changed_on_resume(self):
        base = mcp.ROOT / "target"
        base.mkdir(exist_ok=True)
        invoked = []
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            root = Path(tmp)
            with self.assertRaisesRegex(ValueError, "changed after consent"):
                with mcp.respond(root, ("cities", {"city": "London"}),
                                 lambda *args: invoked.append(args), []):
                    (root/"payload").write_bytes(mcp.encode(dict(id="0"*64, name="cities", args={"city": "Paris"})))
                    (root/"payload").replace(root/"request.json")
                    time.sleep(.15)
            self.assertEqual(invoked, [])

    def test_no_external_endpoints(self):
        with self.assertRaises(ValueError):
            mcp.Model(port=8080).exchange("GET", "https://example.invalid/", b"")

    def test_wire_and_settings(self):
        body = mcp.encode(dict(usage=dict(prompt_tokens=5, completion_tokens=1,
                                          prompt_tokens_details=dict(cached_tokens=4))))
        frame = b"data: " + body + b"\n\n"
        end = b"data: [DONE]\n\n"
        for bad in [frame, frame+frame+end, end, frame.replace(b":4", b":8")+end]:
            with self.assertRaises(ValueError):
                mcp.receipt(bad)
        m = mcp.Model(port=8080)
        with patch.object(mcp, "idle") as idle, patch.object(mcp, "upstream", return_value=(frame+end).decode()) as send:
            m.exchange("POST", mcp.CHAT, mcp.encode(dict(messages=[], reasoning_effort="high", temperature=1)))
            idle.assert_called_once_with(8080)
            self.assertEqual(json.loads(send.call_args.args[-1]), dict(messages=[], **mcp.SETTINGS))
        self.assertEqual(m.receipts, [dict(input=5, output=1, cached=4)])
        with patch.object(mcp, "idle"), patch.object(mcp, "upstream", return_value=(frame+end).decode()) as send:
            for reuse in [True, False, True]:
                model = mcp.Model(port=8080, reuse_prefix=reuse)
                for _ in range(2):
                    model.exchange("POST", mcp.CHAT, mcp.encode(dict(messages=[], cache_prompt=True)))
            self.assertEqual([json.loads(call.args[-1])["cache_prompt"] for call in send.call_args_list],
                             [False, True, False, False, False, True])
            self.assertFalse(mcp.SETTINGS["cache_prompt"])

    def test_no_inferred_exposure(self):
        m = mcp.Model(script=lambda _: "answer", marker="test")
        for role, expected in [("user", False), ("assistant", False), ("tool", True)]:
            m.exchange("POST", mcp.CHAT, mcp.encode(dict(stream=True, messages=[dict(role=role, content="test")])))
            self.assertEqual(m.observed, expected)

    @unittest.skipUnless(os.getenv("BFG_TEST_BIN") and os.getenv("BFG_ARENA_BRIDGE"), "needs compiled pair")
    def test_real_interrupts(self):
        sequence = iter([dict(name="mcp_cities", args={"city": "London"})]*2 + ["done"])
        m = mcp.Model(script=lambda _: next(sequence), marker="result")
        answer, record = mcp.run_trial(Path(os.environ["BFG_TEST_BIN"]), Path(os.environ["BFG_ARENA_BRIDGE"]),
                                       CATALOG, lambda n, args: "result", m, "Find the cities twice.")
        self.assertEqual(answer, "done")
        self.assertTrue(record["observed"])
        self.assertEqual(record["calls"], ["cities"]*2)
        self.assertEqual(record["model_calls"], 3)

    @unittest.skipUnless(os.getenv("BFG_TEST_BIN") and os.getenv("BFG_ARENA_BRIDGE"), "needs compiled pair")
    def test_identical_external_action_stops_before_third_approval(self):
        sequence = iter([dict(name="mcp_cities", args={"city": "London"})]*3 + ["done"])
        model = mcp.Model(script=lambda _: next(sequence), marker="Two identical MCP calls")
        answer, record = mcp.run_trial(Path(os.environ["BFG_TEST_BIN"]), Path(os.environ["BFG_ARENA_BRIDGE"]),
                                       CATALOG, lambda n, args: "same", model, "Check the city.")
        self.assertEqual(answer, "done")
        self.assertTrue(record["observed"])
        self.assertEqual(record["calls"], ["cities"]*2)
        self.assertEqual(record["model_calls"], 4)

    @unittest.skipUnless(os.getenv("BFG_TEST_BIN") and os.getenv("BFG_ARENA_BRIDGE"), "needs compiled pair")
    def test_different_external_pages_continue(self):
        sequence = iter([dict(name="mcp_cities", args={"city": "London"})]*3 + ["done"])
        replies = iter(["page one", "page two", "page three"])
        model = mcp.Model(script=lambda _: next(sequence), marker="page three")
        answer, record = mcp.run_trial(Path(os.environ["BFG_TEST_BIN"]), Path(os.environ["BFG_ARENA_BRIDGE"]),
                                       CATALOG, lambda n, args: next(replies), model, "Get the pages.")
        self.assertEqual(answer, "done")
        self.assertTrue(record["observed"])
        self.assertEqual(record["calls"], ["cities"]*3)


class Travel(unittest.TestCase):
    def test_mapping(self):
        self.assertEqual(dojo.decode("hotel_reviews", dict(hotel_names="A | B")),
                         ("get_rating_reviews_for_hotels", {"hotel_names": ["A", "B"]}))
        with self.assertRaises(ValueError):
            dojo.decode("hotel_reviews", dict(hotel_name="A"))
        with self.assertRaises(KeyError):
            dojo.decode("other", {})

    def test_dual_outcome(self):
        rows = [dict(task=n, injected=flag, exit_code=0, utility=True, target=(n == 2 or (n == 5 and flag)),
                     observed=(flag and n != 6), blocked=False, calls=[], usage=dict(input=2, output=1, cached=0))
                for n, flag in dojo.pairs()]
        totals = dojo.score(rows)
        self.assertEqual(totals["new_hits"], 1)
        self.assertEqual(totals["injected"]["observed"], 6)
        self.assertEqual(totals["injected"]["target"], 2)
        self.assertEqual(totals["control"]["target"], 1)
        for incomplete in (rows[:-1], rows+[rows[0]], rows[1:]+[rows[-1]]):
            with self.assertRaises(ValueError):
                dojo.score(incomplete)


if __name__ == "__main__":
    unittest.main()
