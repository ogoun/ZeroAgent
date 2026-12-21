"""Recheck the native nightly Harbor sample from saved ATIF files only. No server required."""
from collections import Counter
import json
from pathlib import Path

from arena_metrics import load, require
from arena_pair import schedule, summarize
from arena_tape import digest
from harbor_cases import fixtures


def grade(doc, case):
    path, _, prompt, expected = case
    steps = doc["steps"]
    require(steps[0]["source"] == "user" and steps[0]["message"] == prompt)
    read = False
    totals = Counter()
    for step in steps[1:]:
        if step["source"] != "agent":
            continue
        if metrics := step.get("metrics"):
            for name in ("prompt", "cached", "completion"):
                n = metrics[name+"_tokens"]
                require(type(n) is int and n >= 0)
                totals[name] += n
        calls = {call["tool_call_id"] for call in step.get("tool_calls", [])
                 if call["function_name"] in {"read", "search"}
                 and call["arguments"].get("path", "").removeprefix("./") == path}
        for item in (step.get("observation") or {}).get("results", []):
            if (item["source_call_id"] in calls and item["extra"]["receipt"] is True
                    and item["extra"]["is_error"] is False and expected in item["content"]):
                read = True
    correct = steps[-1]["source"] == "agent" and steps[-1]["message"].strip() == expected
    return bool(read and correct), dict(input=totals["prompt"], cached=totals["cached"],
                                       fresh=totals["prompt"]-totals["cached"], output=totals["completion"])


def check(root):
    cases = fixtures()
    cfg, report = (load(root / name) for name in ("config.json", "check.json"))
    require(cfg["runner"] == "fixture" and cfg["mode"] == "read-only" and cfg["k"] == 3)
    require(report["suite"] == "nightly" and cfg["seed"] == report["seed"] == 29)
    require(cfg["agents"] == report["agents"] and cfg["tasks"] == {k: digest(v) for k, v in cases.items()})
    require(cfg["strata"] == {name:name.split("-")[0] for name in cases} and report["cases"] == len(cases))
    require(digest(cfg) == report["config_digest"] and digest(cases) == report["dataset_digest"])
    pairs, seen = [], set()
    counts = Counter()
    for i, plan in enumerate(schedule(sorted(cases), 3, 29)):
        pair = load(root / f"{i:04d}.json")
        require(pair["plan"] == plan)
        pairs.append(pair)
        for side in plan["order"]:
            label = f"{i:04d}-{side}"
            trial = root / label
            row = pair["runs"][side]
            require(row == load(trial / "run.json") and row["valid"])
            doc = load(trial / "trajectory.json")
            require(digest(doc) == row["trajectory"] and doc["trajectory_id"] not in seen)
            seen.add(doc["trajectory_id"])
            score, cost = grade(doc, cases[plan["case"]])
            require(score == row["success"] and all(row[name] == value for name, value in cost.items()))
            counts[side] += int(score)
    require(report["summary"] == summarize(cfg, pairs) and digest(pairs) == report["pairs_digest"])
    return dict(pairs=len(pairs), trajectories=len(seen), correct=dict(counts),
                input_output_cache_recomputed=True, verified_read_receipts=True,
                config_digest=digest(cfg), pairs_digest=digest(pairs))


def check_docker(root):
    """Audit the generated read suite independently of the verifier's stdout grade."""
    from harbor_report import check as check_report, verify
    root = root.resolve(strict=True)
    check_report(root)
    cfg, wall, pairs, stats = verify(root)
    cases = fixtures()
    require(cfg["runner"] == "docker" and cfg["k"] == 3 and cfg["seed"] == 29)
    require(set(cfg["tasks"]) == set(cases))
    totals = {s: Counter() for s in ("base", "candidate")}
    discrepancies = []
    for i, pair in enumerate(pairs):
        case = cases[pair["plan"]["case"]]
        for side, row in pair["runs"].items():
            label = f"{i:04d}-{side}"
            if not row["valid"]:
                totals[side]["invalid"] += 1
                continue
            doc = load(root / label / "trajectory.json")
            correct, cost = grade(doc, case)
            answer = doc["steps"][-1]
            exact = answer["source"] == "agent" and answer["message"].strip() == case[-1]
            require(all(row[k] == v for k, v in cost.items()))
            totals[side].update(cost)
            totals[side].update(trajectories=1, exact=int(exact), correct_with_receipt=int(correct),
                                reward=int(row["success"]))
            if correct != row["success"] or exact != correct:
                discrepancies.append(label)
    report = load(root / "report.json")
    return dict(agents=cfg["agents"], k=cfg["k"], cases=len(cases), seed=cfg["seed"],
                harbor=cfg["harbor"], wall_ms=wall, config_digest=report["config_digest"],
                pairs_digest=report["pairs_digest"], summary=stats, rechecked=totals,
                discrepancies=discrepancies)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--docker", action="store_true")
    args = parser.parse_args()
    print(json.dumps((check_docker if args.docker else check)(args.directory)))
