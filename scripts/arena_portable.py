"""Replay a trusted, sealed Windows read suite offline in a fresh directory."""
import argparse
from copy import deepcopy
from datetime import date, datetime, timezone
import json
from pathlib import Path, PureWindowsPath
import tempfile
from uuid import UUID

import arena
import arena_metrics as metrics
from arena_metrics import require
from arena_pair import schedule, SIDES
import arena_restore as archive
from arena_tape import CHAT, Tape, digest
import windows_arena as suite


ENV = "<env>\nos: windows; shell: powershell; project: . (use relative paths); date: "
GRANTS = "\ntier: full; context: 65536; budget: steps 6; branch: -\n</env>\n\n<grants>\n"
END = "\n</grants>\n\n"


def relocate(content, then, now, folder, workspace):
    """Only the fixed environment of the original request may change."""
    head = ENV + then + GRANTS
    require(content.startswith(head))
    grant, sep, task = content[len(head):].partition(END)
    require(sep and task)
    moved = grant != "none"
    if moved:
        require(grant.endswith(" (ro)") and "\n" not in grant)
        old = PureWindowsPath(grant[:-5])
        require(old.is_absolute() and ".." not in old.parts and str(old) == grant[:-5])
        require(old.parts[-5:] == ("target", "arena", folder, "workspace", "neighbor"))
        grant = str(workspace / "neighbor") + " (ro)"
    return ENV + now + GRANTS + grant + END + task, moved


def project(events, then, now, folder, workspace):
    require(all(date.fromisoformat(x).isoformat() == x for x in (then, now)))
    staged = deepcopy(events)
    counts = dict(environments=0, grants=0, dates=0)
    for event in staged:
        spec = event["spec"]
        req = spec["request"]
        if spec["path"] == CHAT:
            message = req["messages"][1]
            require(message["role"] == "user")
        elif spec["path"] == "/tokenize" and req["content"].startswith(ENV):
            message = req
        else:
            continue
        message["content"], moved = relocate(message["content"], then, now, folder, workspace)
        counts["environments"] += 1
        counts["grants"] += int(moved)
        counts["dates"] += int(then != now)
    require(counts["environments"])
    return staged, counts


def trace_digest(doc, *, ordered_receipts=False):
    """Fingerprint ATIF content, checking the causal order of parallel reads."""
    data = deepcopy(doc)
    run = data.pop("trajectory_id")
    require(data.pop("session_id") == run and str(UUID(run)) == run)
    started = data["extra"].pop("start_time")
    steps = data["steps"]
    require(steps and steps[0]["timestamp"] == started)
    for i, step in enumerate(steps):
        stamp = step.pop("timestamp")
        require(stamp.endswith("Z") and datetime.fromisoformat(stamp[:-1]+"+00:00").tzinfo == timezone.utc)
        calls = step.get("tool_calls", [])
        if len(calls) < 2 or not all(c["function_name"] in {"glob", "read", "grep"} for c in calls):
            continue
        # Older binaries export concurrent reads in start order. Model
        # requests are checked separately in their exact order by Tape.
        results = step["observation"]["results"]
        ids = [c["tool_call_id"] for c in calls]
        require(len(set(ids)) == len(ids) and [r["source_call_id"] for r in results] == ids)
        require(i+1 < len(steps) and all(r["extra"]["receipt"] is True for r in results))
        starts = [c["extra"]["seq"] for c in calls]
        require(all(type(s) is int and s > step["extra"]["seq"] for s in starts)
                and len(set(starts)) == len(starts))
        last_start = max(starts)
        next_step = steps[i+1]["extra"]["seq"]
        seqs = [r["extra"]["seq"] for r in results]
        require(all(type(s) is int and last_start < s < next_step for s in seqs)
                and len(set(seqs)) == len(seqs))
        if not ordered_receipts:
            pairs = sorted(zip(calls, results), key=lambda pair: pair[0]["tool_call_id"])
            for j, (c, r) in enumerate(pairs):
                calls[j] = c
                results[j] = r
                c["extra"]["seq"] = sorted(starts)[j]
                del r["extra"]["seq"]
    return digest(data)


def portable(proof, agents, *, source=None):
    key, cfg = proof["key"], proof["config"]
    # Revalidate the original evidence before preparing any new workspace.
    source = arena.ROOT if source is None else source
    restored = archive.restore(key, proof, source)
    require(set(agents) == set(SIDES) and all(arena.sha(agents[s]) == cfg["agents"][s] for s in SIDES))
    root = archive.snapshot(key, source, proof["pairs"])
    fixtures = suite.fixtures(cfg["seed"])
    plan = schedule(sorted(cfg["strata"]), cfg["k"], cfg["seed"])
    pairs = [archive.read(root, f"{i:04d}.json") for i in range(len(plan))]
    require(digest(pairs) == proof["pairs"])
    now = datetime.now(timezone.utc).date().isoformat()
    totals = dict(environments=0, grants=0, dates=0)
    verified = 0
    traces = []
    receipt_changes = []
    with tempfile.TemporaryDirectory(dir=arena.ROOT, prefix="portable-") as tmp:
        for i, spec in enumerate(plan):
            case = spec["case"]
            for side in spec["order"]:
                recorded = pairs[i]["runs"][side]
                golden = archive.read(root, f"{i:04d}-{side}/trajectory.json")
                require(digest(golden) == recorded["trajectory"])
                events = archive.read(root, f"{i:04d}-{side}/tape.json")
                require(digest(events) == recorded["tape"])
                with arena.workspace(Path(tmp)) as work:
                    projected, counts = project(events, cfg["utc_day"], now, root.name, work)
                    tape = Tape(key, spec["seed"], events=projected)
                    actual, result = arena.trial(agents[side], work, case, fixtures[case], tape)
                require(all(recorded[name] == value for name, value in result.items() if name != "elapsed_ms"))
                fingerprint = trace_digest(actual)
                if fingerprint != trace_digest(golden):
                    raise ValueError(f"ATIF replay mismatch for {i:04d}-{side} ({case})")
                if trace_digest(actual, ordered_receipts=True) != trace_digest(golden, ordered_receipts=True):
                    receipt_changes.append(f"{i:04d}-{side}")
                traces.append([i, side, case, fingerprint])
                for name, count in counts.items():
                    totals[name] += count
                verified += 1
    require(verified == restored["verified"])
    return dict(key=key, pairs=proof["pairs"], verified=verified, passed=restored["passed"],
                trace_sha256=digest(traces), parallel_order_changes=receipt_changes,
                day=now, recorded_day=cfg["utc_day"], live_inference_requests=0,
                projected=totals, adapter=arena.sha(Path(__file__)), scores=restored["scores"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--proof", type=Path, required=True)
    for side in SIDES:
        parser.add_argument("--"+side, type=Path, required=True)
    args = parser.parse_args()
    binaries = {s: getattr(args, s).resolve(strict=True) for s in SIDES}
    print(json.dumps(portable(metrics.load(args.proof), binaries), sort_keys=True))
