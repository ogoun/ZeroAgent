from pathlib import Path
import itertools
import json
import random
import subprocess
import sys
import unittest

from arena_packs import CASES, VALIDATION, PM, PM_FOLLOWUP, problem

SCRIPT = Path(__file__).resolve().parents[1] / "examples/skills/pm/scripts/plan.py"


def task(name, remaining, *after):
    return dict(id=name, remaining=remaining, after=after)


PLAN = [
    task("ship", 1, "api", "ui"), task("spec", 0), task("api", 6, "spec"),
    task("ui", 3, "spec"), task("docs", 2, "ui"),
]


class PlanTests(unittest.TestCase):
    def invoke(self, plan, args, expect=0):
        payload = plan if isinstance(plan, bytes) else json.dumps(plan).encode()
        proc = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", SCRIPT, *args],
                              input=payload, capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, expect, proc.stderr)
        if expect:
            self.assertEqual(proc.stdout, b"")
            self.assertNotIn(b"PRIVATE", proc.stderr)
            return
        return json.loads(proc.stdout)

    def test_partial_parallel_and_done(self):
        self.assertEqual(self.invoke(PLAN, ["overview"]),
                         dict(total=5, done=1, ready=["api", "ui"], days=7))
        self.assertEqual(self.invoke(PLAN[::-1], ["path", "--goal", "ship"]),
                         dict(goal="ship", days=7, path=["api", "ship"]))
        self.assertEqual(self.invoke(PLAN, ["path", "--goal", "spec"]),
                         dict(goal="spec", days=0, path=[]))
        self.assertEqual(self.invoke([task("one", 0)], ["overview"]),
                         dict(total=1, done=1, days=0, ready=[]))

    def test_tied_critical_paths_have_stable_choice(self):
        plan = [task("end", 2, "B", "A"), task("B", 3), task("A", 3)]
        for order in itertools.permutations(plan):
            self.assertEqual(self.invoke(order, ["path", "--goal", "end"])["path"], ["A", "end"])

    def test_slack_and_affected_descendants(self):
        for days, expected, affected in [(2, 0, ["docs", "ui"]), (4, 2, ["docs", "ship", "ui"])]:
            self.assertEqual(self.invoke(PLAN, ["delay", "--task", "ui", "--days", str(days)]),
                             dict(task="ui", extra=days, before=7, after=7+expected, slip=expected,
                                  affected=affected))

    def test_reject_inconsistent_or_unbounded_input(self):
        cases = [
            [task("A", 2, "B"), task("B", 1, "A")], [task("A", 0, "missing")],
            [task("B", 1), task("A", 0, "B")], [task("a", 0), task("a", 1)],
            [task("A", 1, "B", "B"), task("B", 1)], [task("A", True)],
            [task("A", -1)], [task("A", 0.5)], [task("A", 10001)],
            [task("PRIVATE\ntext", 1)], [dict(task("A", 1), notes="PRIVATE")],
            b'[{"id":"x","id":"a","remaining":2,"after":[]}]', b"\xff", b"[]" + b" " * 262144,
            [task(f"A{i}", 1) for i in range(513)], b"[" * 1100, [],
        ]
        for data in cases:
            self.invoke(data, ["overview"], 2)

    def test_selection_and_delay_bounds(self):
        for options in ["delay --task spec --days 1", "delay --task ui --days 0",
                        "delay --task ui --days 10001", "path --goal unknown", "path --go ui"]:
            self.invoke(PLAN, options.split(), 2)

    def test_all_scored_commands_run(self):
        self.assertEqual(len(PM_FOLLOWUP[PM]), 6)
        self.assertTrue(set(PM_FOLLOWUP[PM]).isdisjoint(CASES[PM]+VALIDATION[PM]))
        for suite in (CASES, VALIDATION, PM_FOLLOWUP):
            for item in suite[PM]:
                _, args = problem(PM, item)
                key = next((args[args.index(opt)+1] for opt in ("--goal", "--task") if opt in args), "A")
                out = self.invoke([task(key, 1)], args)
                if args[0] == "delay":
                    self.assertEqual(out["slip"], int(args[args.index("--days")+1]))
                else:
                    self.assertEqual(out["days"], 1)

    def test_random_dags_against_enumeration(self):
        rng = random.Random(29)
        for i in range(12):
            routes, rows = {}, []
            for n in range(8):
                key = f"T{n}"
                parents = [k for k in routes if rng.random() < 0.45]
                days = rng.randint(1, 8)
                routes[key] = [d + days for p in parents for d in routes[p]] or [days]
                rows.append(task(key, days, *parents))
            rng.shuffle(rows)
            actual = self.invoke(rows, ["overview"])
            self.assertEqual(actual["days"], max(max(v) for v in routes.values()), i)


if __name__ == "__main__":
    unittest.main()
