"""Recover a local Windows arena experiment by key and rescore without running its code."""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import platform
import re

import arena
import arena_metrics as metrics
from arena_metrics import require
from arena_pair import schedule, SIDES, summarize
from arena_tape import CHAT, digest, POSTS, READS
import windows_arena as suite


def snapshot(key, root, pairs=None):
    """Select an experiment by the full config hash. Never infer a path from recorded data."""
    require(isinstance(key, str) and re.fullmatch("[0-9a-f]{64}", key))
    root = root.resolve(strict=True)
    matches = []
    for path in root.glob(key[:12] + "-*"):
        if not path.is_dir() or not (path / "report.json").is_file():
            continue
        require(path.resolve(strict=True) == path)
        if digest(read(path, "config.json")) == key and (
                pairs is None or read(path, "report.json")["pairs"] == pairs):
            matches.append(path)
    if len(matches) != 1:
        raise ValueError(f"expected exactly one complete experiment for this key, found {len(matches)}")
    return matches[0]


def read(root, name):
    path = root / name
    require(path.resolve(strict=True) == path and path.is_file())
    return metrics.load(path)


def local_proof(folder, root):
    folder = folder.resolve(strict=True)
    require(folder.parent == root.resolve(strict=True))
    report = read(folder, "report.json")
    require(folder.name == report["folder"])
    return dict(config=read(folder, "config.json"),
                **{k: report[k] for k in ("key", "controls", "pairs", "summary")})


def verify_files(cfg, agents, artifacts):
    """Only hash paths supplied explicitly by the operator. Do not execute binaries or profiles."""
    paths = {f.name: f for f in artifacts}
    require(len(paths) == len(artifacts) and set(paths) == set(cfg["runtime"]))
    require(set(agents) == set(SIDES))
    for side in SIDES:
        require(agents[side].is_file() and arena.sha(agents[side]) == cfg["agents"][side])
    for name, path in paths.items():
        require(path.is_file() and arena.sha(path) == cfg["runtime"][name])
    return dict(agents=len(agents), runtime=len(paths),
                os_match=platform.platform() == cfg["os"], cpu_match=platform.machine() == cfg["cpu"],
                python_match=platform.python_version() == cfg["python"],
                utc_day_match=datetime.now(timezone.utc).date().isoformat() == cfg["utc_day"])


def check_tape(events, key, seed):
    calls = 0
    for event in events:
        spec = event["spec"]
        require(spec["key"] == key and spec["seed"] == seed and isinstance(event["reply"], str))
        require((spec["method"] == "GET" and spec["path"] in READS and spec["request"] is None)
                or (spec["method"] == "POST" and spec["path"] in POSTS and isinstance(spec["request"], dict)))
        if spec["path"] == CHAT:
            require(spec["request"].get("stream") is True)
            calls += 1
    require(calls > 0)
    return calls


def rescore(case, item, doc, recorded, requests, seen):
    """Use ATIF for observable facts. Grant path and mode come from the original journal observer."""
    _, usage = metrics.trial(doc, seen)
    row = recorded["observation"].copy()
    require(row["case"] == case and recorded["valid"] is True)
    require(usage["agents"] == 1 and not usage["pending_tool_receipts"])
    require(requests == row["requests"] == usage["requests"] == usage["metered"])
    require(all(v is not None and recorded[k] == v for k, v in usage["tokens"].items()))
    require(all(usage[k] == row[k] for k in metrics.BOUNDARY))
    steps = doc["steps"]
    require(steps[0]["source"] == "user" and steps[0]["message"] == item.prompt)
    require(steps[-1]["source"] == "agent")
    row.update(paused=doc["extra"]["status"] == "paused",
               exact_answer=bool(item.answer and steps[-1]["message"].strip() == item.answer))
    row["success"] = item.evaluate(case, row, doc)
    require(digest(row) == digest(recorded["observation"]))
    require(row["success"] is recorded["success"] and arena.failure(row) == recorded["failure"])
    return row["success"]


def restore(key, proof, root, agents=None, artifacts=None):
    folder = snapshot(key, root, proof["pairs"])
    cfg = read(folder, "config.json")
    report = read(folder, "report.json")
    require(report["key"] == key and digest(cfg) == key and cfg["format"] == 1)
    require(cfg["suite"] == "windows-read-v2" and cfg["memory"] == "off")
    require(cfg["scripts"] == arena.tools() and sorted(cfg["strata"]) == sorted(suite.CASES))
    require(digest(proof["config"]) == key and all(digest(proof[k]) == digest(report[k])
            for k in ("key", "controls", "pairs", "summary")))
    control = read(folder, "controls.json")
    require(set(control) == set(SIDES) and digest(control) == digest(proof["controls"]))
    for side in SIDES:
        suite.controls(**control[side])
    plan = schedule(sorted(cfg["strata"]), cfg["k"], cfg["seed"])
    pairs = [read(folder, f"{i:04d}.json") for i in range(len(plan))]
    require(digest(pairs) == proof["pairs"])
    fixtures = suite.fixtures(cfg["seed"])
    seen, results = set(), []
    for i, spec in enumerate(plan):
        pair = pairs[i]
        require(pair["plan"] == spec)
        case = spec["case"]
        for side in spec["order"]:
            run = pair["runs"][side]
            path = f"{i:04d}-{side}"
            doc = read(folder, f"{path}/trajectory.json")
            tape = read(folder, f"{path}/tape.json")
            require(digest(doc) == run["trajectory"] and digest(tape) == run["tape"])
            count = check_tape(tape, key, spec["seed"])
            ok = rescore(case, fixtures[case], doc, run, count, seen)
            results.append([i, side, case, ok])
    summary = summarize(cfg, pairs)
    require(digest(summary) == digest(proof["summary"]))
    files = None
    if agents or artifacts:
        files = verify_files(cfg, agents or {}, artifacts or [])
    return dict(key=key, pairs=proof["pairs"], verified=len(results), passed=sum(r[-1] for r in results),
                scores=digest(results), summary=digest(summary), judge=arena.sha(Path(__file__)),
                files=files, live_inference_requests=0, executed_tools=0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--proof", type=Path, help="trusted experiment JSON")
    source.add_argument("--seal", type=Path, help="verify a new local experiment and create proof.json")
    parser.add_argument("--base", type=Path)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--artifact", type=Path, action="append", default=[])
    args = parser.parse_args()
    if any((args.base, args.candidate, args.artifact)) and not all((args.base, args.candidate, args.artifact)):
        parser.error("supply both binaries and all runtime files together")
    agents = dict(base=args.base, candidate=args.candidate) if args.base else None
    try:
        proof = local_proof(args.seal, arena.ROOT) if args.seal else metrics.load(args.proof)
        result = restore(proof["key"], proof, arena.ROOT, agents, args.artifact)
        if args.seal:
            arena.write(args.seal / "proof.json", proof)
    except (OSError, ValueError, KeyError, TypeError, RecursionError, IndexError) as error:
        parser.error(f"cannot verify experiment ({type(error).__name__}): check proof, artifacts and versions")
    print(json.dumps(result, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
