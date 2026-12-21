"""Check the Harbor A/B path on native bfg, synthetic tasks and a running localhost llama.cpp."""
import asyncio
from datetime import datetime, UTC
import hashlib
import json
import os
from pathlib import Path
import tempfile

from harbor.agents.factory import AgentFactory
from harbor.models.trial.result import TrialResult

from arena import properties
from arena_harbor import AgentContext, compare, digest, options, require, write
from arena_pair import schedule
from arena_tape import idle, serve, Tape
from harbor_check import Local

ROOT = Path(__file__).resolve().parents[1] / "target"
CASES = {
    "simple": ("record.txt", "value = 76148\n", "Read record.txt and reply with just the number.", "76148"),
    "field": ("count.json", '{"previous":47014,"current":82317}',
              "Read count.json. Return only the value of current.", "82317"),
    "last": ("log.txt", "09:00 ready 77185\n10:13 done 94716\n",
             "Read log.txt. Return only the number after done.", "94716"),
}


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def verified(value, answer, trajectory):
    return value.strip() == answer and any(
        answer in item.get("content", "")
        for step in trajectory["steps"] if step["source"] == "agent"
        for item in (step.get("observation") or {}).get("results", []))


async def check(base, candidate, port, out, suite="pilot"):
    require(suite in {"nightly", "pilot"})
    cases = CASES
    if suite == "nightly":
        from harbor_cases import fixtures
        cases = fixtures()
    k = 3 if suite == "nightly" else 1
    plan = schedule(sorted(cases), k, 29)
    strata = {name: name.split("-")[0] if k == 3 else "pilot" for name in cases}
    idle(port)
    profile = properties(port)
    seen = []

    def identify(task):
        return task.name, digest(cases[task.name])

    async def exercise(spec):
        name = spec.task.path.name
        path, text, prompt, answer = cases[name]
        dest = spec.trials_dir / spec.trial_name
        logs = dest / "agent"
        logs.mkdir(parents=True)
        env = Local(dest, Path(spec.agent.kwargs["binary"]))
        (env.project / path).write_bytes(text.encode())
        item = plan[int(spec.trial_name.split("-")[0])]
        require(item["case"] == name)
        tape = Tape(digest(cases[name]), seed=item["seed"], port=port)
        with serve(tape) as address:
            agent = AgentFactory.create_agent_from_import_path(
                spec.agent.import_path, logs_dir=logs, endpoint=address, skip_install=True,
                binary_sha256=spec.agent.kwargs["binary_sha256"], mode="read-only")
            await agent.setup(env)
            ctx = AgentContext()
            start = datetime.now(UTC)
            await agent.run(prompt, env, ctx)
            stop = datetime.now(UTC)
        value = (env.installed / Path(agent.home).name / "answer").read_text(encoding="utf-8")
        attr = ctx.metadata["zeroagent"]
        require(attr["requests"] == tape.calls)
        trajectory = json.loads((logs / "trajectory.json").read_text(encoding="utf-8"))
        require(digest(trajectory) == ctx.metadata["zeroagent_atif"])
        ok = (tape.calls >= 2 and attr["boundary"]["outside"] == 0
              and verified(value, answer, trajectory))
        seen.append(dict(trial=spec.trial_name, calls=tape.calls, passed=ok))
        return TrialResult(trial_name=spec.trial_name, task_name=name,
                           trial_uri=dest.as_uri(), task_id=spec.task.get_task_id(),
                           task_checksum=identify(spec.task.path)[1], config=spec,
                           agent_info=dict(name="zeroagent", version="native"),
                           agent_execution=dict(started_at=start, finished_at=stop),
                           agent_result=ctx, verifier_result=dict(rewards={"reward": int(ok)}))

    ROOT.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT) as temp:
        argv = ["try", "--base", base, "--candidate", candidate, "--out", out,
                "--k", str(k), "--endpoint", "http://127.0.0.1:" + str(port)]
        for name in cases:
            path = Path(temp) / name
            path.mkdir()
            argv.extend(["--task", str(path)])
        args = options(argv)
        report = await compare(args, exercise, sha, identify, strata=strata)
        require(properties(port) == profile)
        report.update(attempts=seen, model=profile["model"], seed=29, k=k, suite=suite,
                      cases=len(cases), dataset_digest=digest(cases), groups=sorted(set(strata.values())),
                      method="Harbor SDK, native CLI, fixed fixture verifier, no Docker",
                      agents={"base": sha(args.base), "candidate": sha(args.candidate)})
        write(args.out / "check.json", report)
        print(json.dumps(report, ensure_ascii=False))
        return not report["summary"]["invalid_pairs"]


if __name__ == "__main__":
    env = os.environ
    raise SystemExit(0 if asyncio.run(check(env["BFG_HARBOR_BASE"], env["BFG_HARBOR_CANDIDATE"],
                                           int(env["BFG_HARBOR_PORT"]), env["BFG_HARBOR_OUT"],
                                           env.get("BFG_HARBOR_SUITE", "pilot"))) else 1)
