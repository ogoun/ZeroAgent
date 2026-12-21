"""NFR-06. Consecutive short lookups in a single disposable project on an existing llama.cpp."""
import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import random
import subprocess
import sys
import tempfile
import time

from arena_tape import CHAT, Tape, idle, serve, upstream
from cache_probe import isolated_runner
from table_reply_probe import lookup


def plan(utc=False):
    rng = random.Random(29)
    records = rng.sample(range(2, 750 if utc else 1350), 12)
    return [(record, utc or bool(i % 2), 1000+i) for i, record in enumerate(records)]


def wait_gpu():
    """Conservative admission check for the test machine. Never change GPU or server settings."""
    consecutive = 0
    for _ in range(90):
        output = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=utilization.gpu,power.draw", "--format=csv,noheader,nounits"],
            text=True, timeout=5)
        busy, watts = map(float, output.strip().split(","))
        if busy < 10 and watts < 80:
            consecutive += 1
            if consecutive == 3:
                return
        else:
            consecutive = 0
        time.sleep(2)
    raise RuntimeError("GPU busy, no further runs started")


class ColdStarts(Tape):
    """Disable prefix reuse for just the first chat request of each task."""

    def __init__(self, port):
        super().__init__("cold-starts", 29, port=port)
        self.start = None

    def begin(self):
        if self.start is not None:
            raise RuntimeError("previous task incomplete")
        self.start = self.calls

    def finish(self, row):
        if (self.start is None or self.calls - self.start != row["calls"]
                or not row["calls"] or row["initial"]["cached"] != 0):
            raise RuntimeError("cold first request not verified")
        self.start = None

    def exchange(self, method, path, body):
        if path == "/slots" and method == "GET" and not body:
            # Never keep or forward any slot text.
            slot, = json.loads(upstream(self.port, method, path))
            return json.dumps([{k: slot[k] for k in ("is_processing", "n_ctx")}]).encode()
        if path == CHAT:
            if self.start is None:
                raise RuntimeError("unexpected inference")
            if self.start == self.calls:
                body = json.dumps({**json.loads(body), "cache_prompt": False}).encode()
        return super().exchange(method, path, body)


def summarize(rows, utc=False):
    if ([(r["record"], r["source_kind"], r["data_seed"]) for r in rows] !=
            [(i, "utc" if utc else "log" if log else "csv", seed) for i, log, seed in plan(utc)]):
        raise ValueError("unexpected samples")
    if len({r["source_sha256"] for r in rows}) != len(rows):
        raise ValueError("duplicate input")
    for row in rows:
        phases = row["initial"], row["steady"]
        if (row["journal_exact"] is not True or row["bytes"] < 8192
                or row["initial"]["requests"] != 1
                or any(p["requests"] != p["measured"] or not 0 <= p["cached"] <= p["input"]
                       for p in phases)
                or sum(p["requests"] for p in phases) != row["calls"]
                or any(sum(p[k] for p in phases) != row["totals"][k] for k in ("input", "cached"))):
            raise ValueError("inconsistent usage")
    totals = {k: sum(row["totals"][k] for row in rows) for k in ("input", "cached", "output")}
    first = rows[0]["initial"]["cached"]
    initial = sum(r["initial"]["input"] for r in rows)
    following = totals["input"] - initial
    if not 0 < following < totals["input"]:
        raise ValueError("expected initial and following requests")
    subsequent_hits = sum(r["steady"]["cached"] for r in rows)
    correct = sum(row["passed"] and row["exact_answer"] and row["exact_receipt"] for row in rows)
    return dict(**totals, trials=len(rows), successes=correct, exact_answers=sum(r["exact_answer"] for r in rows),
                calls=sum(row["calls"] for row in rows),
                fresh=totals["input"] - totals["cached"],
                share=totals["cached"] / totals["input"], first_hits=first,
                initial_input=initial, following_share=subsequent_hits / following,
                cold_ceiling=following / totals["input"],
                excluding_first_hits=(totals["cached"] - first) / totals["input"],
                individually_at_target=sum(10*r["totals"]["cached"] >= 9*r["totals"]["input"] for r in rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    parser.add_argument("--wait-gpu", action="store_true", help="wait for a quiet NVIDIA GPU between runs")
    parser.add_argument("--utc", action="store_true", help="use only unfenced logs with UTC timestamps")
    parser.add_argument("--cold-tasks", action="store_true",
                        help="disable cache for the first model call of each task and require zero initial hits")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    rows = []
    with tempfile.TemporaryDirectory(dir=root) as work, ExitStack() as stack:
        port = args.llama_port
        bridge = None
        if args.cold_tasks:
            bridge = ColdStarts(port)
            port = int(stack.enter_context(serve(bridge)).rsplit(":", 1)[1])
        invoke, home = isolated_runner(binary, Path(work), port, 5120, not args.utc,
                                       not args.utc, utc=args.utc)
        for record, log, seed in plan(args.utc):
            if args.wait_gpu:
                wait_gpu()
            idle(args.llama_port)
            if bridge:
                bridge.begin()
            row = lookup(invoke, home, record, log, seed, utc=args.utc)
            if bridge:
                bridge.finish(row)
            rows.append(row)
            print(f"{len(rows)}/12 {row['source_kind']} passed={row['passed']}", file=sys.stderr)
    if hashlib.sha256(binary.read_bytes()).hexdigest() != sha:
        raise RuntimeError("binary changed during trial")
    summary = summarize(rows, args.utc)
    print(json.dumps(dict(agent_sha256=sha, cold_tasks=args.cold_tasks, summary=summary, runs=rows)))
    return 0 if summary["successes"] == len(rows) else 1


if __name__ == "__main__":
    raise SystemExit(main())
