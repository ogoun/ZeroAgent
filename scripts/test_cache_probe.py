import json
import shutil
import unittest
from unittest.mock import patch
import cache_read_session as session

from cache_probe import audit, batch, fixed_answers, log_batch, model_profile, non_compact_share
from table_reply_probe import log_sample, sample, utc_sample, verify


def pair(k, total, cached, model="a", kind=None):
    info = dict(turn=k, endpoint=model, effect_key=str(k))
    if kind:
        info["kind"] = kind
    return [("model.request", info),
            ("model.usage", dict(info, usage=dict(input=total, cached=cached)))]


class CacheTest(unittest.TestCase):
    def test_cold_starts_only_override_first_chat_and_require_zero_hits(self):
        proxy = session.ColdStarts(8080)
        payload = b'{"stream":true,"cache_prompt":true}'
        with patch("arena_tape.idle"), patch("arena_tape.upstream", return_value="OK"):
            for _ in range(2):
                proxy.begin()
                proxy.exchange("GET", "/props", b"")
                for _ in range(3):
                    proxy.exchange("POST", session.CHAT, payload)
                proxy.finish(dict(calls=3, initial=dict(cached=0)))
            self.assertEqual([e["spec"]["request"]["cache_prompt"] for e in proxy.events
                              if e["spec"]["path"] == session.CHAT], [False, True, True]*2)
            proxy.begin()
            proxy.exchange("POST", session.CHAT, payload)
            for count, cached in [(1, 1), (2, 0)]:
                with self.assertRaises(RuntimeError):
                    proxy.finish(dict(calls=count, initial=dict(cached=cached)))
        with patch("cache_read_session.upstream", return_value='[{"is_processing":false,"n_ctx":65536,"text":"hidden"}]'):
            self.assertEqual(json.loads(proxy.exchange("GET", "/slots", b"")),
                             [{"is_processing": False, "n_ctx": 65536}])

    def test_unfenced_logs_each_have_one_hidden_target_and_one_enabled_mode(self):
        import tomllib
        profile = tomllib.loads(model_profile(8080, 5120, utc=True))
        self.assertEqual(profile["context"], dict(log_replies=True))
        plan = session.plan(True)
        self.assertEqual(len({record for record, _, _ in plan}), 12)
        for record, log, seed in plan:
            data, row = utc_sample(record, seed)
            self.assertTrue(log and 1 < record < 750 and 8192 <= len(data.encode()) < 32768)
            self.assertEqual(data.splitlines()[record], row)
            self.assertEqual(data.count("PINE"), 1)
            self.assertNotIn("```", data)
            self.assertIn("Z INFO PINE ", row)

    def test_short_session_counts_first_call_and_bad_answers(self):
        readings = []
        for i, log, seed in session.plan():
            text, row = (log_sample if log else sample)(i, seed)
            self.assertIn(row, text)
            initial = dict(requests=1, measured=1, input=11, cached=5)
            steady = dict(requests=2, measured=2, input=89, cached=85)
            readings.append(dict(calls=3, record=i, source_kind="log" if log else "csv", data_seed=seed,
                                 source_sha256=text, journal_exact=True, bytes=len(text.encode()),
                                 initial=initial, steady=steady, passed=True, exact_receipt=True,
                                 exact_answer=True, totals=dict(input=100, cached=90, output=7)))
        self.assertEqual(len(readings), 12)
        readings[2]["exact_answer"] = False
        summary = session.summarize(readings)
        self.assertEqual(summary["successes"], 11)
        self.assertEqual(summary["individually_at_target"], 12)
        self.assertEqual(summary["share"], .9)
        self.assertEqual(summary["excluding_first_hits"], 1075/1200)
        self.assertEqual(summary["initial_input"], 132)
        self.assertEqual(summary["following_share"], 85/89)
        self.assertEqual(summary["cold_ceiling"], .89)
        for altered in [readings[:-1], list(reversed(readings))]:
            with self.assertRaises(ValueError):
                session.summarize(altered)
        for change in (dict(source_sha256=readings[0]["source_sha256"]), dict(calls=1),
                       dict(journal_exact=False), dict(totals=dict(input=90, cached=90, output=7))):
            with self.assertRaises(ValueError):
                session.summarize(readings[:-1] + [dict(readings[-1], **change)])

    def test_log_fixture_keeps_source_and_needs_exact_lookup(self):
        import tomllib
        plain = tomllib.loads(model_profile(8080, 5120))
        logs = tomllib.loads(model_profile(8080, 5120, text=True))
        self.assertEqual(logs.pop("context"), {"text_replies": True})
        self.assertEqual(logs, plain)
        answers = list(fixed_answers(log=True))
        self.assertEqual(answers[6], log_batch())
        self.assertEqual(answers[:6] + answers[7:], list(fixed_answers())[:6] + list(fixed_answers())[7:])
        for i in [2, 842, 1349]:
            source, row = log_sample(i)
            self.assertTrue(8192 <= len(source.encode()) < 30000)
            self.assertEqual(source.count("PINE"), 1)
            self.assertEqual(source.splitlines()[i + 1], row)
            value = dict(is_error=False, content=f"{i}\t{row}\n")
            events = [("tool.started", dict(name="ask_user", effect_key="x")),
                      ("tool.started", dict(name="read_table", effect_key="y")),
                      ("effect.receipt", dict(key="y", result=dict(outcome="ok", value=value)))]
            answer = row.split()[-1]
            self.assertTrue(verify(events, i, row, answer, True)["passed"])
            self.assertFalse(verify(events, i+1, row, answer, True)["passed"])

    def test_interior_read_requires_one_exact_matching_receipt(self):
        source, row = sample(842)
        self.assertEqual(source.splitlines()[842], row)
        answer = row.split(",")[-1]
        start = [("tool.started", dict(name="ask_user", effect_key="x")),
                 ("tool.started", dict(name="read_table", effect_key="y"))]
        value = dict(is_error=False, content=f"842\t{row}\n")
        proof = ("effect.receipt", dict(key="y", result=dict(outcome="ok", value=value)))
        self.assertTrue(verify(start + [proof], 842, row, answer)["passed"])
        for invalid in [start, start + [proof, proof], start + [proof, start[-1]],
                        start + [(proof[0], {**proof[1], "key": "x"})]]:
            self.assertFalse(verify(invalid, 842, row, answer)["passed"])
        self.assertFalse(verify(start + [proof], 842, row, "approx " + answer)["passed"])
        value["content"] += "843\tanother row"
        self.assertFalse(verify(start + [proof], 842, row, answer)["passed"])

    def test_numeric_tables_are_optional_and_keep_the_same_input(self):
        import tomllib
        plain = tomllib.loads(model_profile(8080, 5120))
        tables = tomllib.loads(model_profile(8080, 5120, True))
        self.assertEqual(tables.pop("context"), {"table_replies": True})
        self.assertEqual(tables, plain)
        self.assertEqual(list(fixed_answers())[6], batch(7))

    def test_ceiling_is_conditional_on_the_last_request(self):
        rows = pair(1, 100, 50) + pair(2, 200, 120) + pair(3, 500, 300, model="b")
        self.assertIsNone(audit(rows)["single_slot_ceiling"])
        for kind, body in rows:
            if kind == "model.usage":
                body["usage"]["output"] = 20
        self.assertEqual(audit(rows)["single_slot_ceiling"], 720/800)
        self.assertEqual(non_compact_share(audit(rows)), 470/800)
        rows[3][1]["usage"]["cached"] += 1
        self.assertIsNone(audit(rows)["single_slot_ceiling"])
        rows.insert(2, ("context.pruned", {}))
        self.assertIsNone(audit(rows)["single_slot_ceiling"])  # no comparable pair

    def test_peak_skips_summary_and_compares_previous_non_summary(self):
        requests = pair(1, 150, 100) + pair(2, 2000, 0, kind="compact")
        requests += [("context.compacted", {})] + pair(3, 300, 10) + pair(4, 310, 20)
        requests[0][1].update(prefix="a"*64, messages=["b"*64, "c"*64])
        requests[5][1].update(prefix="a"*64, messages=["b"*64, "d"*64, "c"*64])
        self.assertEqual(audit(requests)["peak_fresh"], dict(turn=3, input=300, fresh=290, initial=True,
                         diff=dict(prefix_changed=False, previous_messages=2, current_messages=3, shared=1)))
        requests[5][1].update(prefix="c"*64)
        self.assertTrue(audit(requests)["peak_fresh"]["diff"]["prefix_changed"])
        requests[5][1].update(messages=["invalid"])
        self.assertIsNone(audit(requests)["peak_fresh"]["diff"])
        self.assertIsNone(audit(pair(1, 100, 100))["peak_fresh"])

    def test_fixed_csv_load_independent_of_compaction(self):
        answers = list(fixed_answers())
        self.assertEqual(len(answers), 11)
        self.assertEqual(answers[:6], [f"answer {n:02}: ok" for n in range(1, 7)])
        self.assertEqual(answers[6], batch(7))
        self.assertEqual(answers[7:], ["answer 08: ok", "answer 09: ok", "answer 10: ok", "stop"])

    @unittest.skipUnless(shutil.which("node"), "browser module requires node")
    def test_summary_keeps_dialogue_but_not_raw_csv(self):
        source, brief = list(fixed_answers()), list(fixed_answers(True))
        self.assertEqual(source[:6]+source[7:], brief[:6]+brief[7:])
        self.assertEqual(brief[6].splitlines()[0], "batch 07")
        self.assertIn(f"Строк данных: {len(source[6].splitlines())-3}.", brief[6])
        self.assertIn("end batch 07, continue", brief[6])
        self.assertNotIn(source[6].splitlines()[4], brief[6])
        self.assertLess(len(brief[6].encode()), 512)

    def test_row_selection_keeps_exact_values_and_framing(self):
        source = list(fixed_answers())
        raw = source[6].splitlines(keepends=True)
        picked = list(fixed_answers(selection="1441-1450"))
        self.assertEqual(picked[:6]+picked[7:], source[:6]+source[7:])
        self.assertEqual(picked[6], "".join(raw[:2]+raw[1442:1452]+raw[-1:]))
        for bad in ("--version", "1.5", "1,23"):
            with self.assertRaises(ValueError):
                list(fixed_answers(selection=bad))

    @unittest.skipUnless(shutil.which("node"), "requires Node")
    def test_selection_by_value_keeps_only_exact_matches_from_any_column(self):
        source = list(fixed_answers())[6].splitlines(keepends=True)
        expected = [line for line in source[2:-1] if "103" in line.rstrip().split(",")]
        self.assertGreater(len(expected), 1)
        self.assertEqual(list(fixed_answers(selection="=103"))[6],
                         "".join(source[:2] + expected + source[-1:]))
        for bad in ("=", "=(.*)", "=1-4"):
            with self.assertRaises(ValueError):
                list(fixed_answers(selection=bad))

    def test_only_the_budget_varies(self):
        import tomllib
        ordinary = tomllib.loads(model_profile(8080, None))
        lower = tomllib.loads(model_profile(8080, 5120))
        self.assertEqual(lower["models"]["endpoints"][0].pop("reasoning"), {"budget":5120})
        self.assertEqual(ordinary, lower)
        for invalid in [True, -10, 0, "5120", 16385]:
            with self.assertRaises(ValueError):
                model_profile(8080, invalid)

    def test_boundaries_and_weighted_share(self):
        rows = pair(1, 200, 30) + pair(2, 200, 200) + pair(3, 100, 10, kind="compact")
        rows += [("context.compacted", {})] + pair(4, 20, 10) + pair(5, 100, 70)
        rows += [("context.pruned", {})] + pair(6, 20, 0) + pair(7, 100, 80, "b")
        result = audit(rows)
        self.assertEqual(result["steady"]["share"], .9)
        self.assertEqual(result["steady"]["input"], 300)
        self.assertEqual(result["initial"]["requests"], 4)
        self.assertEqual(result["compact"]["cached"], 10)
        self.assertEqual(non_compact_share(result),390/640)
        self.assertEqual(non_compact_share(audit(pair(1,10,0))),0)
        self.assertIsNone(non_compact_share(audit(pair(1,10,0,kind="compact"))))

    def test_incomplete_measurements(self):
        rows = pair(1, 200, 0)
        for incomplete in [rows[:1], rows[1:], rows + rows[1:], pair(1, 10, 11),
                           rows[:1] + pair(1, 10, 0, "other")[1:], pair(1, 0, 0)]:
            with self.assertRaises(ValueError):
                audit(incomplete)


if __name__ == "__main__":
    unittest.main()
