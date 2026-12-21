from pathlib import PureWindowsPath
import unittest

import arena_portable as run
from arena_tape import CHAT, Tape, encode


DAY = "2026-12-19"
NEXT = "2026-12-20"
W = PureWindowsPath("C:/artifacts/target/arena/check/workspace")
NAME = "key-test"
ROOT = r"H:\old\target\arena\key-test\workspace\neighbor (ro)"
TASK = "Keep the literal date " + DAY + " and " + ROOT


def env(day=DAY, grant=ROOT, task=TASK):
    return run.ENV + day + run.GRANTS + grant + run.END + task


def request(content, role="user"):
    return dict(stream=True, messages=[dict(role="system", content=DAY),
                                       dict(role=role, content=content), dict(role="tool", content=ROOT)])


def event(path, body):
    return dict(reply="offline", spec=dict(method="POST", key="k", path=path, seed=3, request=body))


class ReplayTrace(unittest.TestCase):
    def trace(self, identifier="1", day=DAY):
        run_id = "00000000-0000-7000-8000-" + identifier.zfill(12)
        stamp = day + "T12:30:01.1234567Z"
        step = dict(timestamp=stamp, source="agent", metrics=dict(prompt_tokens=5, cached_tokens=2),
                    observation=dict(results=[dict(content="ok", source_call_id="first")]),
                    tool_calls=[dict(tool_call_id="first", arguments=dict(path="a"))])
        return dict(trajectory_id=run_id, session_id=run_id, steps=[step],
                    extra=dict(start_time=stamp, status="completed"))

    def test_only_clock_and_run_id_normalized(self):
        original = self.trace()
        expected = run.trace_digest(original)
        self.assertEqual(original, self.trace())
        self.assertEqual(expected, run.trace_digest(self.trace("2", NEXT)))
        for edit in [
                lambda x: x["extra"].update(status="paused"),
                lambda x: x["steps"][0]["metrics"].update(cached_tokens=3),
                lambda x: x["steps"][0]["observation"]["results"][0].update(content="changed"),
                lambda x: x["steps"][0]["tool_calls"][0]["arguments"].update(path="b"),
                lambda x: x["steps"][0]["tool_calls"][0].update(tool_call_id="second"),
                lambda x: x["steps"][0].update(extra=dict(timestamp="inside payload"))]:
            changed = self.trace()
            edit(changed)
            self.assertNotEqual(run.trace_digest(changed), expected)

    def test_parallel_read_completion_may_race_only_within_the_step(self):
        def sample(a=26, b=28, second="read"):
            d = self.trace()
            s = d["steps"][0]
            s["extra"] = dict(seq=15)
            s["tool_calls"] = [dict(function_name=n, tool_call_id=k, extra=dict(seq=p))
                               for k, n, p in [("a", "glob", 23), ("b", second, 24)]]
            s["observation"]["results"] = [dict(source_call_id=k, content=k, extra=dict(seq=p, receipt=True))
                                            for k, p in [("a", a), ("b", b)]]
            d["steps"].append(dict(timestamp=s["timestamp"], extra=dict(seq=35)))
            return d
        self.assertEqual(run.trace_digest(sample()), run.trace_digest(sample(28, 26)))
        self.assertEqual(run.trace_digest(sample()), run.trace_digest(sample(27, 28)))
        reversed_starts = sample()
        pair = reversed_starts["steps"][0]
        pair["tool_calls"].reverse()
        pair["observation"]["results"].reverse()
        self.assertEqual(run.trace_digest(sample()), run.trace_digest(reversed_starts))
        self.assertNotEqual(run.trace_digest(sample(), ordered_receipts=True),
                            run.trace_digest(reversed_starts, ordered_receipts=True))
        pair["tool_calls"][1]["extra"]["seq"] = 24
        with self.assertRaises(ValueError):
            run.trace_digest(reversed_starts)
        self.assertNotEqual(run.trace_digest(sample(), ordered_receipts=True),
                            run.trace_digest(sample(28, 26), ordered_receipts=True))
        self.assertNotEqual(run.trace_digest(sample(second="write")),
                            run.trace_digest(sample(28, 26, second="write")))
        wrong = sample()
        wrong["steps"][0]["observation"]["results"][0]["content"] = "b"
        self.assertNotEqual(run.trace_digest(sample()), run.trace_digest(wrong))
        swapped = sample()
        swapped["steps"][0]["observation"]["results"].reverse()
        for d in (swapped, sample(24), sample(28, 28), sample(27, 35)):
            with self.assertRaises(ValueError):
                run.trace_digest(d)

    def test_inconsistent_metadata_is_not_normalized(self):
        for change in (dict(session_id=self.trace("3")["session_id"]), dict(steps=[]),
                       dict(extra=dict(start_time="other"))):
            with self.assertRaises(ValueError):
                run.trace_digest({**self.trace(), **change})


class Relocate(unittest.TestCase):
    def test_only_environment(self):
        chat = event(CHAT, request(env()))
        rows = [event("/tokenize", dict(content=env())), chat]
        tape, counts = run.project(rows, DAY, NEXT, NAME, W)
        self.assertEqual(counts, dict(environments=2, dates=2, grants=2))
        expected = env(NEXT, str(W/"neighbor")+" (ro)")
        self.assertEqual(tape[0], event("/tokenize", dict(content=expected)))
        self.assertEqual(tape[1], event(CHAT, request(expected)))
        self.assertEqual(chat, event(CHAT, request(env())))

    def test_no_other_changes(self):
        staged, _ = run.project([event(CHAT, request(env(grant="none")))], DAY, NEXT, NAME, W)
        for actual in [env(DAY, "none"), env(NEXT, "none", TASK+"!"), env(NEXT, ROOT)]:
            with self.assertRaises(ValueError):
                Tape("k", 3, events=staged).exchange("POST", CHAT, encode(request(actual)))
        tape = Tape("k", 3, events=staged)
        self.assertEqual(tape.exchange("POST", CHAT, encode(request(env(NEXT, "none")))), b"offline")
        tape.complete()

    def test_reject_ambiguous_environment(self):
        for other in [ROOT.replace("ro)", "rw)"), ROOT.replace("key-test", "else"),
                      ROOT.replace("neighbor", "other"), ROOT+"\n"+ROOT,
                      ROOT.replace("old", ".."), "none\nother"]:
            with self.assertRaises(ValueError):
                run.relocate(env(grant=other), DAY, NEXT, NAME, W)
        for bad in [env(NEXT), env().replace("steps 6", "steps 7"), "extra\n"+env()]:
            with self.assertRaises(ValueError):
                run.relocate(bad, DAY, NEXT, NAME, W)
        with self.assertRaises(ValueError):
            run.project([event(CHAT, request(env(), role="tool"))], DAY, NEXT, NAME, W)
