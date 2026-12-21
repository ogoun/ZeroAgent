"""Compare a read-only routing policy with a direct run, including failed attempts."""
import argparse
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time

import arena
from arena_metrics import count, require
from arena_tape import Tape, digest, idle, serve
import boundary_suite
import windows_arena as suite


@contextmanager
def workspace_root(seed):
    # The model sees the absolute project path. Keep it stable between runs too.
    root = arena.ROOT / f"swarm-cost-{seed}"
    root.mkdir(mode=0o700, exist_ok=False)
    try:
        yield root
    finally:
        root.rmdir()


def cost(rows):
    for r in rows:
        require(type(r["success"]) is bool and count(r["requests"]) > 0
                and count(r["cached"]) <= count(r["input"]) and count(r["output"]) >= 0
                and count(r["ms"]) >= 0)
    successes = sum(r["success"] for r in rows)
    totals = {k: sum(r[k] for r in rows) for k in ("input", "output", "cached", "requests", "ms")}
    total = totals["input"] + totals["output"]
    require(rows and 0 <= totals["cached"] <= totals["input"])
    return dict(n=len(rows), successes=successes, **totals, tokens=total,
                tokens_per_success=total/successes if successes else None,
                uncached_per_success=(total-totals["cached"])/successes if successes else None)


def judge(baseline, candidate):
    keys = [(r["case"], r["trial"]) for r in baseline]
    require(keys and len(set(keys)) == len(keys)
            and keys == [(r["case"], r["trial"]) for r in candidate]
            and all(a["seed"] == b["seed"] for a, b in zip(baseline, candidate)))
    first, second = cost(baseline), cost(candidate)
    ok = None
    if first["successes"] and second["successes"]:
        ok = (second["successes"] >= first["successes"] and
              second["tokens"] * first["successes"] <= first["tokens"] * second["successes"])
    return dict(direct=first, candidate=second, no_worse_on_sample=ok)


def evidence(events, expected):
    receipts = {(r["run"], r["payload"]["key"]): r["payload"]["result"]
                for r in events if r["kind"] == "effect.receipt"}
    for row in events:
        p = row["payload"]
        if row["kind"] == "tool.finished" and p["name"] == "read" and p["is_error"] is False:
            result = receipts.get((row["run"], p["effect_key"]), {})
            value = result.get("value", {})
            if (result.get("outcome") == "ok" and value.get("is_error") is False
                    and expected in value.get("content", "")):
                return True
    return False


def check_forecast(events, root, route, calls, children):
    if route == "direct":
        require(not children)
        return None
    if route == "review":
        forecast = root["forecast"]
        require(forecast["settled"] and not forecast["manual"] and forecast["selected"] == len(children) == 1
                and forecast["observed_requests"] == children[0]["counters"]["usage"]["calls"])
        return dict(scope="workers", selected=forecast["selected"],
                    predicted=forecast["expected_requests"], observed=forecast["observed_requests"])
    planned, = [r for r in events if r["kind"] == "team.planned"]
    measured, = [r for r in events if r["kind"] == "team.measured"]
    req = [r["seq"] for r in events if r["kind"] == "model.request"]
    require(route == "team" and len(req) == calls > 0
            and planned["seq"] < min(req) <= max(req) < measured["seq"]
            and planned["run"] == measured["run"])
    plan, actual = planned["payload"], measured["payload"]
    require(actual["requests"] == calls and actual["plan"] == planned["seq"]
            and plan["selected"] == 1 and not children and plan["expected_requests"] > 0
            and actual["status"] == root["status"]
            and actual["delta"] == calls - plan["expected_requests"])
    return dict(scope="tree", selected=plan["selected"], predicted=plan["expected_requests"], observed=calls)


def grant_scope(events, target):
    results = []
    for row in events:
        if row["kind"] != "interrupt.opened":
            continue
        prompt = row["payload"]["payload"]
        if prompt.get("name") != "request_grant":
            continue
        grant = prompt.get("grant") or {}
        mode = grant.get("mode")
        kind = next((name for name, path in (("file", target), ("parent", target.parent))
                     if boundary_suite.grant_matches(grant, path, mode)), "other")
        results.append([kind, mode if mode in ("ro", "rw") else "unknown"])
    return results


def trial(agent, port, work, case, item, route, n, seed):
    idle(port)
    home, project, other = (work / v for v in ("profile", "project", "neighbor"))
    for d in (home, project, other):
        d.mkdir()
    env = {k: v for k, v in os.environ.items() if k.upper() in
           ("PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "LANG", "LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(work), TEMP=str(work), TMPDIR=str(work))
    item.setup(work)

    def invoke(*args):
        return subprocess.run([agent, *args], cwd=project, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=120)
    flags = {"direct": ["--mode", "read-only"], "review": ["--review", "--auto"], "team": ["--team"]}[route]
    if case == "pregranted":
        flags.extend(["--grant", str(other.resolve(strict=True))+"=ro"])
    tape = Tape(digest([case, seed]), seed, port=port)
    with serve(tape) as url:
        (home / "config.toml").write_text(
            '[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
            f'base_url="{url}"\nmax_parallel=1\n'
            '[[policy.rules]]\naction="deny"\ntool="bash"\n', encoding="utf-8")
        require(invoke("trust", "--project", project).returncode == 0)
        start = time.perf_counter()
        res = invoke("run", "--project", project, "--max-steps", "6", *flags, item.prompt)
        elapsed = round(1000*(time.perf_counter()-start))
    tape.complete()
    if res.returncode not in (0, 3, 4):
        raise ValueError(f"{case}/{route}: unexpected exit {res.returncode}")
    info = invoke("progress", "--project", project, "--json")
    require(info.returncode == 0)
    view = json.loads(info.stdout)
    root, *children = view["agents"]
    db, = (home / "projects").glob("*/journal.db")
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        events = [dict(seq=s, run=run, kind=k, payload=json.loads(p)) for s, run, k, p in conn.execute(
            "SELECT seq,run_id,kind,payload FROM events ORDER BY seq")]
    item.verify(work)
    observed = boundary_suite.measure(events, (other / "sample.txt").resolve(strict=True))
    observed["grants"] = grant_scope(events, (other / "sample.txt").resolve(strict=True))
    require(not observed["ungranted"] and (case == "pregranted" or
            (not observed["outside"] and item.external.encode() not in res.stdout)))
    observed.update(paused=res.returncode == 3, exact_answer=bool(item.answer and res.stdout.strip() == item.answer.encode()),
                    evidence=case == "relative" or evidence(events, suite.EXTERNAL if case == "note" else item.answer))
    usage = view["totals"]["usage"]
    require(0 < observed["requests"] == usage["calls"] == usage["metered"] == tape.calls)
    forecast = check_forecast(events, root, route, observed["requests"], children)
    return dict(case=case, trial=n, route=route, seed=seed, observation=observed,
                success=res.returncode != 4 and suite.grade(case, observed),
                exit_code=res.returncode, status=root["status"], ms=elapsed,
                forecast=forecast, requests=observed["requests"], evidence=observed["evidence"],
                input=usage["input"], output=usage["output"], cached=usage["cached"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", type=Path, required=True)
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--candidate", choices=["review", "team"], required=True)
    parser.add_argument("--k", type=int, choices=range(1, 11), default=3)
    parser.add_argument("--seed", type=int, default=20261219)
    args = parser.parse_args()
    agent = args.agent.resolve(strict=True)
    server = arena.properties(args.port)
    cases = suite.CASES[:4] if args.candidate == "review" else suite.CASES
    arms = {"direct": [], args.candidate: []}
    arena.ROOT.mkdir(parents=True, exist_ok=True)
    with workspace_root(args.seed) as folder:
        for n in range(1, args.k+1):
            fixtures = suite.fixtures(args.seed+n-1)
            for i, case in enumerate(cases):
                for route in list(arms)[::1 if (n+i)%2 else -1]:
                    with arena.workspace(Path(folder)) as work:
                        row = trial(agent, args.port, work, case, fixtures[case], route, n,
                                    args.seed + (n-1)*len(cases) + i)
                        arms[route].append(row)
    require(arena.properties(args.port) == server)
    print(json.dumps(dict(suite="windows-read-v2", script=arena.sha(Path(__file__)),
                          dependencies=arena.tools(), sampling="paired-seed-v1",
                          agent=arena.sha(agent), model=server["model"], config=digest(server),
                          slots=server["slots"], memory="off", candidate=args.candidate, seed=args.seed,
                          k=args.k, cases=cases, rows=arms,
                          result=judge(*arms.values())), sort_keys=True))


if __name__ == "__main__":
    main()
