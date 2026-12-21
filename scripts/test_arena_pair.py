import copy
import json
import unittest
from unittest.mock import patch

from arena_pair import SIDES, iqm, schedule, sign_test, summarize
from arena_tape import CHAT, Tape, digest, encode


def dataset(base, other, aa=False, k=3):
    cfg = dict(seed=19, k=k, alpha=.05, margin=.02, aa=aa,
               strata={str(i): i % 2 for i in range(len(base))},
               agents=dict(base="A", candidate="A" if aa else "B"))
    plan = schedule(sorted(cfg["strata"]), cfg["k"], cfg["seed"])
    pairs = []
    for spec in plan:
        runs = {}
        for side, scores in zip(SIDES, (base, other)):
            ok = scores[int(spec["case"])]
            runs[side] = dict(success=ok, valid=True, failure=None if ok else "answer",
                              input=10, cached=3, fresh=7, output=1, elapsed_ms=101,
                              agent=cfg["agents"][side])
        pairs.append(dict(plan=spec, runs=runs))
    return cfg, pairs


class Paired(unittest.TestCase):
    def test_schedule(self):
        plan = schedule(["b", "c"], 10, 123)
        self.assertEqual(plan, schedule(["b", "c"], 10, 123))
        self.assertEqual(len(set(row["seed"] for row in plan)), 20)
        self.assertEqual(sum(row["case"] == "b" for row in plan), 10)
        self.assertEqual({row["order"][0] for row in plan}, set(SIDES))
        for bad in (0, -1, 101, True):
            with self.assertRaises(ValueError):
                schedule(["a"], bad, 1)

    def test_sign_and_iqm(self):
        self.assertEqual(sign_test([0, 0]), 1)
        self.assertEqual(sign_test([0, 1, -1]), 1)
        self.assertEqual(sign_test([-1] * 6), .03125)
        self.assertEqual(iqm([0, 0, 1, 2, 20]), 1)

    def test_aa_keeps_pairs_and_costs(self):
        xs = [True, False, True]
        data = dataset(xs, xs, True)
        result = summarize(*data)
        self.assertEqual(result["verdict"], "aa_no_signal")
        self.assertEqual(result["ci"], [0, 0])
        self.assertEqual(result["sign_p"], 1)
        self.assertEqual(result["tasks"], 3)
        self.assertEqual(result["pairs"], 9)
        self.assertEqual(result["cost_per_success"]["base"]["input"], 15)

    def test_invalid_is_not_a_loss(self):
        cfg, pairs = dataset([True], [False])
        pairs[0]["runs"]["base"].update(success=None, valid=False, failure="infra")
        result = summarize(cfg, pairs)
        self.assertEqual(result["invalid_pairs"], [0])
        self.assertEqual(result["successes"]["base"], 2)
        self.assertEqual(result["cost"]["candidate"]["input"], 20)
        self.assertNotIn("ci", result)
        self.assertEqual(result["verdict"], "undecided")

    def test_missing_duplicate_unpaired_wrong_identity_and_miscount(self):
        cfg, pairs = dataset([True], [False])
        for bad in (pairs[:-1], [pairs[0], pairs[0], pairs[2]], pairs[::-1]):
            with self.assertRaises(ValueError):
                summarize(cfg, bad)
        for override in (dict(agent="X"), dict(fresh=3), dict(success=1), dict(elapsed_ms=-1)):
            bad = copy.deepcopy(pairs)
            bad[0]["runs"]["base"].update(override)
            with self.assertRaises(ValueError):
                summarize(cfg, bad)
        with self.assertRaises(ValueError):
            summarize({**cfg, "aa": True}, pairs)

    def test_signal_control_and_divergence(self):
        x, y = [True] * 7, [False] * 7
        self.assertEqual(summarize(*dataset(x, y, True))["verdict"], "aa_difference")
        loss = summarize(*dataset(x, y))
        self.assertEqual(loss["verdict"], "reject")
        self.assertEqual(loss["new_failures"], ["answer"])
        self.assertIsNone(loss["cost_per_success"]["candidate"])
        self.assertEqual(loss["differences"][0]["base"], "0000-base/trajectory.json")
        self.assertEqual(summarize(*dataset(y, x))["verdict"], "non_inferior")

    def test_repeat_means_not_individual_votes(self):
        cfg, pairs = dataset([True, True], [True, True])
        pairs[0]["runs"]["base"].update(success=False, failure="evidence")
        result = summarize(cfg, pairs)
        self.assertAlmostEqual(result["delta"], 1/6)
        self.assertAlmostEqual(result["ci"][0], 1/6)
        self.assertEqual(result["sign_p"], 1)


class Replay(unittest.TestCase):
    request = encode(dict(model="fixture", stream=True, messages=[]))

    def test_seed_recording_and_no_replay_network(self):
        tape = Tape("key", 77, port=42)
        with patch("arena_tape.idle"), patch("arena_tape.upstream", return_value="data: ok") as server:
            tape.exchange("POST", CHAT, self.request)
            self.assertEqual(json.loads(server.call_args.args[-1])["seed"], 77)
        tape.complete()
        with patch("arena_tape.upstream", side_effect=AssertionError):
            local = Tape("key", 77, events=tape.events)
            self.assertEqual(local.exchange("POST", CHAT, self.request), b"data: ok")
            local.complete()
            for key, seed, request in (("bad", 77, self.request), ("key", 76, self.request),
                                       ("key", 77, b'{"stream":true}')):
                with self.assertRaises(ValueError):
                    Tape(key, seed, events=tape.events).exchange("POST", CHAT, request)
            with self.assertRaises(ValueError):
                local.exchange("POST", CHAT, self.request)
            with self.assertRaises(ValueError):
                Tape("key", 77, events=tape.events).complete()

    def test_reject_arbitrary_routes_and_duplicate_fields(self):
        tape = Tape("key", 1, port=42)
        with patch("arena_tape.upstream", side_effect=AssertionError):
            for method, path, body in (("POST", "/other", b"{}"), ("GET", "/slots", b""),
                                       ("POST", CHAT, b'{"stream":true,"stream":true}')):
                with self.assertRaises(ValueError):
                    tape.exchange(method, path, body)
        self.assertEqual(digest({"a": 2, "b": 3}), digest({"b": 3, "a": 2}))
