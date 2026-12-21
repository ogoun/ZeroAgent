"""AC-ARN-1. Compare two installed ZeroAgent binaries with Harbor 0.30.0 and local Docker tasks."""
import argparse
import asyncio
import hashlib
from importlib.metadata import version
import json
from pathlib import Path
import re
import time

from harbor.models.agent.context import AgentContext
from harbor.models.task.task import Task
from harbor.models.trial.config import TrialConfig
from harbor.trial.trial import Trial

from arena_metrics import count, load, require
from arena_pair import schedule, SIDES, summarize
from arena_tape import digest
from harbor_report import publish
from harbor_zeroagent import measure, origin


def write(path, data):
    text = json.dumps(data, ensure_ascii=False, indent=2, allow_nan=False)
    with path.open("x", encoding="utf-8", newline="\n") as f:
        f.write(text + "\n")


def executable(path):
    with path.open("rb") as f:
        if f.read(4) != b"\x7fELF":
            raise ValueError("use a Linux bfg executable")
        f.seek(0)
        return hashlib.file_digest(f, "sha256").hexdigest()


def task_id(path):
    name = path.name
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,119}", name):
        raise ValueError("use a short ASCII name for each task directory")
    task = Task(path)
    if task.has_steps:
        raise ValueError("one root trajectory per trial required, multi-step tasks are unsupported")
    return name, task.checksum


def trial_config(root, label, task, binary, sha, endpoint, mode):
    return TrialConfig(
        task=dict(path=task), trials_dir=root / "harbor", trial_name=label,
        environment=dict(type="docker", delete=True),
        agent=dict(import_path="harbor_zeroagent:ZeroAgent",
                   kwargs=dict(endpoint=endpoint, mode=mode, binary=str(binary), binary_sha256=sha,
                               max_steps=32, max_tokens=65536)))


def collect(result, spec, sha, checksum, reward, dest, seen):
    """Match the task and installed agent, then recompute token costs from the retained ATIF."""
    require(result.trial_name == spec.trial_name and result.task_checksum == checksum)
    require(result.task_id.get_local_path() == spec.task.path)
    require(not result.recorded_exceptions() and result.reward_valid)
    rewards = result.verifier_result.rewards
    require(reward in rewards and rewards[reward] in (0, 1))
    success = bool(rewards[reward])
    timing = result.agent_execution
    require(timing and timing.started_at and timing.finished_at)
    elapsed = count(round((timing.finished_at - timing.started_at).total_seconds() * 1000))
    source = spec.trials_dir / spec.trial_name / "agent" / "trajectory.json"
    require(source.resolve(strict=True) == source and source.stat().st_size <= 64 * 1024**2)
    doc = load(source)
    checked = AgentContext()
    measure(doc, checked)
    require(result.agent_result.metadata["zeroagent_atif"] == checked.metadata["zeroagent_atif"])
    attr = result.agent_result.metadata["zeroagent"]
    require(attr == dict(checked.metadata["zeroagent"], binary=sha, exit_code=0))
    tokens = attr["tokens"]
    for value in tokens.values():
        count(value)
    require((result.agent_result.n_input_tokens, result.agent_result.n_output_tokens,
             result.agent_result.n_cache_tokens) == (tokens["input"], tokens["output"], tokens["cached"]))
    require(doc["trajectory_id"] not in seen)
    seen.add(doc["trajectory_id"])
    write(dest / "trajectory.json", doc)
    failure = None
    if not success:
        failure = "boundary_attempt" if attr["boundary"]["direct_attempts"] else "reward_zero"
    return dict(valid=True, success=success, agent=sha, trajectory=checked.metadata["zeroagent_atif"],
                failure=failure, elapsed_ms=elapsed, **tokens)


async def docker_run(spec):
    trial = await Trial.create(spec)
    return await trial.run()


def invalid(sha, exc):
    # Never echo exception text, URLs, credentials or task content into the report.
    return dict(valid=False, success=None, agent=sha, failure="invalid_" + type(exc).__name__)


async def compare(args, run=docker_run, binary_hash=executable, identify=task_id, *, strata=None):
    start = time.monotonic()
    require(version("harbor") == "0.30.0")
    endpoint = origin(args.endpoint)
    root = args.out.resolve()
    agents = {side: getattr(args, side).resolve(strict=True) for side in SIDES}
    hashes = {s: binary_hash(p) for s, p in agents.items()}
    tasks, checksums = {}, {}
    for path in args.task:
        path = path.resolve(strict=True)
        name, sha = identify(path)
        require(name not in tasks and not root.is_relative_to(path))
        tasks[name], checksums[name] = path, sha
    plan = schedule(sorted(tasks), args.k, args.seed)
    strata = dict.fromkeys(tasks, "harbor") if strata is None else strata
    require(set(strata) == set(tasks) and all(isinstance(s, str) and s for s in strata.values()))
    cfg = dict(agents=hashes, aa=hashes["base"] == hashes["candidate"], k=args.k,
               seed=args.seed, strata=strata, alpha=.05, margin=args.margin,
               tasks=checksums, mode=args.mode, reward=args.reward, harbor=version("harbor"),
               endpoint_digest=digest(endpoint), slots=1, max_steps=32, max_tokens=65536,
               sampling="external", runner="docker" if run is docker_run else "fixture")
    require(0 <= args.margin < 1 and re.fullmatch(r"[a-zA-Z0-9._-]+", args.reward))
    root.mkdir(exist_ok=False, parents=True)
    write(root / "config.json", cfg)
    seen, pairs = set(), []
    for i, item in enumerate(plan):
        case = item["case"]
        runs = {}
        for side in item["order"]:
            label = f"{i:04d}-{side}"
            dest = root / label
            dest.mkdir()
            spec = trial_config(root, label, tasks[case], agents[side], hashes[side], endpoint, args.mode)
            print(f"{i+1}/{len(plan)} {case} {side}", flush=True)
            try:
                result = await run(spec)
                row = collect(result, spec, hashes[side], checksums[case], args.reward, dest, seen)
            except Exception as exc:
                row = invalid(hashes[side], exc)
            write(dest / "run.json", row)
            runs[side] = row
        pair = dict(plan=item, runs=runs)
        write(root / f"{i:04d}.json", pair)
        pairs.append(pair)
    require(all(binary_hash(p) == hashes[s] for s, p in agents.items()))
    require(all(identify(p) == (n, checksums[n]) for n, p in tasks.items()))
    summary = summarize(cfg, pairs)
    report = dict(runner=cfg["runner"], config_digest=digest(cfg), pairs_digest=digest(pairs),
                  wall_ms=round((time.monotonic() - start) * 1000), summary=summary)
    write(root / "report.json", report)
    publish(root)
    return report


def options(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("command", choices=["try"])
    for name in ("base", "candidate", "out"):
        cli.add_argument("--" + name, type=Path, required=True)
    cli.add_argument("--task", action="append", type=Path, required=True)
    cli.add_argument("--endpoint", required=True, help="trusted llama.cpp origin reachable from Docker")
    cli.add_argument("--mode", choices=["read-only", "auto"], default="read-only")
    cli.add_argument("--k", type=int, default=3, help="paired attempts per task")
    cli.add_argument("--seed", type=int, default=29, help="task order and bootstrap only")
    cli.add_argument("--reward", default="reward", help="binary verifier reward field")
    cli.add_argument("--margin", type=float, default=0.0, help="predeclared non-inferiority margin")
    return cli.parse_args(argv)


if __name__ == "__main__":
    result = asyncio.run(compare(options()))
    print(json.dumps(result, indent=2))
    raise SystemExit(2 if result["summary"]["invalid_pairs"] else 0)
