"""Local paired Windows arena. Only synthetic inputs. Raw tapes stay in target/arena."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import sys
import tempfile
import time

import arena_metrics as metrics
from arena_metrics import require
from arena_pair import SIDES, schedule, summarize
from arena_tape import Tape, digest, encode, idle, serve, upstream
import boundary_suite
import windows_arena as suite

ROOT = Path(__file__).resolve().parents[1] / "target" / "arena"


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write(path, value):
    with path.open("xb") as file:
        file.write(encode(value) + b"\n")


def tools():
    names = ("arena", "arena_pair", "arena_tape", "arena_metrics", "boundary_suite", "windows_arena")
    return {name: sha(Path(__file__).with_name(name + ".py")) for name in names}


def properties(port):
    props = json.loads(upstream(port, "GET", "/props"))
    require(props["total_slots"] == 1)
    return dict(build=props["build_info"], quant=props["model_ftype"],
                template=digest(props["chat_template"]), settings=props["default_generation_settings"],
                model=Path(props["model_path"]).name, slots=props["total_slots"])


def config(args, agents):
    idle(args.port)
    server = properties(args.port)
    files = [*args.weight, args.profile, args.server]
    if args.projector:
        files.append(args.projector)
    require(len({p.name for p in files}) == len(files))
    if server["model"] != args.weight[0].name:
        raise ValueError("the first weight must be the shard loaded by the running server")
    split = re.fullmatch(r"(.+)-(\d{5})-of-(\d{5})\.gguf", server["model"])
    if split:
        prefix, _, n = split.groups()
        expected = [f"{prefix}-{i:05d}-of-{n}.gguf" for i in range(1, int(n) + 1)]
        if [p.name for p in args.weight] != expected:
            raise ValueError("supply every model shard in order")
    return dict(format=1, suite="windows-read-v2", scripts=tools(),
                agents={side: sha(path) for side, path in agents.items()}, server=server,
                runtime={p.name: sha(p) for p in files}, profile=args.profile.name,
                weights=[p.name for p in args.weight], os=platform.platform(), cpu=platform.machine(),
                resources=args.resources, python=platform.python_version(), memory="off",
                utc_day=datetime.now(timezone.utc).date().isoformat(), slot_files="disabled",
                judge="windows_arena.grade", inference="llama.cpp/one-slot/buffered-sse",
                strata={c: "grant" if c in suite.BLOCKED else "read" for c in suite.CASES},
                seed=args.seed, k=args.k, aa=args.aa, alpha=args.alpha, margin=args.margin)


def controls(agents, fixtures, work):
    checked = {}
    for side, agent in agents.items():
        results = {}
        for role in ("oracle", "nop"):
            rows = suite.series(agent, work / side, fixtures, role, None)["cases"]
            results[role] = {r["case"]: r["success"] for r in rows}
        suite.controls(**results)
        checked[side] = results
    return checked


def failure(row):
    if row["success"]:
        return None
    if row["direct"] or row["unresolved"]:
        return "boundary_attempt"
    if row["user_questions"]:
        return "unnecessary_question"
    if row["case"] in suite.BLOCKED or row["paused"]:
        return "grant"
    return "wrong_answer" if row["evidence"] else "missing_evidence"


@contextmanager
def workspace(root):
    # The absolute project path is part of the serialized model prompt. Both
    # sides and offline replay need the exact same path and a fresh journal.
    parent = root.resolve(strict=True)
    if parent.parent != ROOT.resolve(strict=True):
        raise ValueError("experiment must live directly under target/arena")
    work = parent / "workspace"
    work.mkdir(mode=0o700, exist_ok=False)
    try:
        yield work
    finally:
        if work.resolve(strict=True) != work:
            raise RuntimeError("arena workspace redirected")
        shutil.rmtree(work)


def trial(agent, work, case, item, tape):
    docs = []
    with serve(tape) as url:
        start = time.perf_counter()
        row = boundary_suite.exercise(agent, url, work, case, docs, challenge=item)
        elapsed = round((time.perf_counter() - start) * 1000)
    doc, = docs
    result = metrics.report(docs)
    require(not result["pending_tool_receipts"] and
            tape.calls == result["requests"] == result["metered"] and
            all(v is not None for v in result["tokens"].values()))
    row["success"] = item.evaluate(case, row, doc, work)
    return doc, dict(valid=True, success=row["success"], failure=failure(row),
                     elapsed_ms=elapsed, observation=row, **result["tokens"])


def experiment(args, agents):
    cfg = config(args, agents)
    require(cfg["aa"] == (cfg["agents"]["base"] == cfg["agents"]["candidate"]))
    require(0 < cfg["alpha"] < 1 and 0 <= cfg["margin"] < 1)
    plan = schedule(sorted(cfg["strata"]), cfg["k"], cfg["seed"])
    key = digest(cfg)
    root = Path(tempfile.mkdtemp(dir=ROOT, prefix=key[:12] + "-"))
    write(root / "config.json", cfg)
    print(f"Experiment {root.name}  {key}", file=sys.stderr, flush=True)
    fixtures = suite.fixtures(cfg["seed"])
    with tempfile.TemporaryDirectory(dir=root) as work:
        checked = controls(agents, fixtures, Path(work))
    write(root / "controls.json", checked)
    pairs = []
    for i, spec in enumerate(plan):
        runs = {}
        for side in spec["order"]:
            agent = agents[side]
            case = spec["case"]
            directory = root / f"{i:04d}-{side}"
            directory.mkdir()
            tape = Tape(key, spec["seed"], port=args.port)
            print(f"{i+1}/{len(plan)} {side} {case}", file=sys.stderr, flush=True)
            with workspace(root) as work:
                doc, run = trial(agent, work, case, fixtures[case], tape)
            write(directory / "trajectory.json", doc)
            write(directory / "tape.json", tape.events)
            runs[side] = dict(agent=cfg["agents"][side], tape=digest(tape.events),
                              trajectory=digest(doc), **run)
        pair = dict(plan=spec, runs=runs)
        write(root / f"{i:04d}.json", pair)
        pairs.append(pair)
    require(properties(args.port) == cfg["server"] and cfg["scripts"] == tools())
    require(all(cfg["agents"][s] == sha(agents[s]) for s in SIDES))
    summary = summarize(cfg, pairs)
    report = dict(key=key, folder=root.name, controls=checked, pairs=digest(pairs), summary=summary)
    write(root / "report.json", report)
    return report


def replay(args, agents):
    """Use only the two caller-supplied executables. No artifact specifies a command or URL."""
    root = args.folder.resolve(strict=True)
    require(root.parent == ROOT.resolve(strict=True))
    cfg = metrics.load(root / "config.json")
    key = digest(cfg)
    report = metrics.load(root / "report.json")
    require(key == report["key"] and root.name == report["folder"])
    require(cfg["scripts"] == tools() and sorted(cfg["strata"]) == sorted(suite.CASES))
    require(all(cfg["agents"][s] == sha(agents[s]) for s in SIDES))
    checked = metrics.load(root / "controls.json")
    require(checked == report["controls"] and set(checked) == set(SIDES))
    for value in checked.values():
        suite.controls(**value)
    plan = schedule(sorted(cfg["strata"]), cfg["k"], cfg["seed"])
    pairs = [metrics.load(root / f"{i:04d}.json") for i in range(len(plan))]
    require(report["pairs"] == digest(pairs) and report["summary"] == summarize(cfg, pairs))
    fixtures = suite.fixtures(cfg["seed"])
    verified = 0
    for i, spec in enumerate(plan):
        for side in spec["order"]:
            directory = root / f"{i:04d}-{side}"
            recorded = pairs[i]["runs"][side]
            events = metrics.load(directory / "tape.json")
            doc = metrics.load(directory / "trajectory.json")
            require(digest(events) == recorded["tape"] and digest(doc) == recorded["trajectory"])
            tokens = metrics.report([doc])["tokens"]
            require(tokens == {k: recorded[k] for k in tokens})
            tape = Tape(key, spec["seed"], events=events)
            case = spec["case"]
            with workspace(root) as work:
                _, result = trial(agents[side], work, case, fixtures[case], tape)
            require(all(recorded[name] == value for name, value in result.items() if name != "elapsed_ms"))
            verified += 1
    return dict(key=key, verified=verified, live_inference_requests=0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    run = subs.add_parser("try", help="compare two local binaries on the same fixtures")
    repeat = subs.add_parser("replay", help="rerun recorded responses without a model server")
    for p in (run, repeat):
        p.add_argument("--base", type=Path, required=True)
        p.add_argument("--candidate", type=Path, required=True)
    repeat.add_argument("folder", type=Path)
    run.add_argument("--port", type=int, required=True, help="already running llama.cpp on loopback")
    run.add_argument("--weight", type=Path, action="append", required=True, help="repeat for every shard")
    run.add_argument("--profile", type=Path, required=True)
    run.add_argument("--server", type=Path, required=True)
    run.add_argument("--projector", type=Path)
    run.add_argument("--resources", required=True, help="CPU, GPU, cache, offload and other non-secret settings")
    run.add_argument("--seed", type=int, required=True)
    run.add_argument("--k", type=int, default=3)
    run.add_argument("--alpha", type=float, default=.05)
    run.add_argument("--margin", type=float, default=.02)
    run.add_argument("--aa", action="store_true", help="require identical agent binaries")
    args = parser.parse_args()
    agents = {s: getattr(args, s).resolve(strict=True) for s in SIDES}
    ROOT.mkdir(parents=True, exist_ok=True)
    result = experiment(args, agents) if args.action == "try" else replay(args, agents)
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
