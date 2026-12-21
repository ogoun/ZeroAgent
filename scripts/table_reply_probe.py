"""Verify live ask_user -> read_table -> exact interior value using a temporary project."""
import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import random
import re
import sqlite3
import tempfile
import uuid

from cache_probe import audit, isolated_runner


def sample(record, seed=29):
    rng = random.Random(seed)
    rows = [f"{i},{rng.randrange(1000, 10000)},{rng.randrange(100000, 1000000)}"
            for i in range(1, 1351)]
    return "number,site,reading\n" + "\n".join(rows), rows[record - 1]


def log_sample(record, seed=29):
    rng = random.Random(seed)
    rows = [f"ok unit {rng.randrange(1000, 10000)} {rng.randrange(100000, 1000000)}"
            for _ in range(1350)]
    rows[record - 1] = "notice PINE " + rows[record - 1].split()[-1]
    return "Trace\n```log\n" + "\n".join(rows) + "\n```\nEnd trace.", rows[record - 1]


def utc_sample(record, seed):
    rng = random.Random(seed)
    rows = [f"2026-03-04T12:{i//60:02}:{i%60:02}Z INFO "
            f"{'PINE' if i+1 == record else 'unit'} {rng.randrange(100000, 1000000)}"
            for i in range(750)]
    return "Trace\n" + "\n".join(rows) + "\nEnd trace.", rows[record - 1]


def verify(events, record, row, answer, log=False):
    starts = [p for k, p in events if k == "tool.started"]
    tools = [p["name"] for p in starts]
    keys = [p["effect_key"] for p in starts if p["name"] == "read_table"]
    receipts = [p["result"] for k, p in events if k == "effect.receipt" and p["key"] in keys]
    exact_row = (len(keys) == len(receipts) == 1 and receipts[0]["outcome"] == "ok"
                 and receipts[0]["value"]["is_error"] is False
                 and receipts[0]["value"]["content"].splitlines() == [f"{record}\t{row}"])
    exact_answer = answer.strip() == row.split(" " if log else ",")[-1]
    expected_tools = [t for t in tools if t != "report_progress"] in (
        ["ask_user", "read_table"], ["ask_user", "read_table", "finish"])
    return dict(tools=tools, exact_receipt=exact_row, exact_answer=exact_answer,
                passed=expected_tools and exact_row and exact_answer)


def trial(binary, root, port, record, log=False):
    invoke, home = isolated_runner(binary, root, port, 5120, not log, log)
    return lookup(invoke, home, record, log)


def lookup(invoke, home, record, log, seed=29, *, utc=False):
    if log:
        source, row = (utc_sample if utc else log_sample)(record, seed)
        task = ("Use ask_user to ask me for the log. Then use read_table with contains set "
                "to PINE to find the matching line in the log. Return only the six-digit "
                "number at the end of that line, no formatting. Do not guess or use other tools.")
    else:
        source, row = sample(record, seed)
        task = ("Use ask_user to ask me for the numeric CSV. Once I provide it, "
                f"use read_table with start={record} and limit=1 to fetch data record {record}, "
                "numbering records from 1 without the header. Return only the value of its last "
                "column (reading), no formatting. Do not guess or use any other tools.")
    started = invoke("run", "--mode", "read-only", task, expected=3).stderr.decode()
    run = uuid.UUID(started.splitlines()[0].removeprefix("run "))
    question = re.search(r"--interrupt (\S+)", started)
    if not question:
        raise ValueError("no question")
    invoke("answer", "--interrupt", question[1], "--text", source)
    result = invoke("run", "--resume", str(run))
    path, = (home / "projects").glob("*/journal.db")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        events = [(k, json.loads(p)) for k, p in db.execute(
            "SELECT kind,payload FROM events WHERE run_id=? AND kind IN "
            "('tool.started','effect.receipt','model.request','model.usage','context.compacted','context.pruned') "
            "ORDER BY seq", (run.bytes,))]
        saved, = db.execute("SELECT response FROM interrupts WHERE kind='input' AND run_id=?",
                            (run.bytes,)).fetchall()
        if json.loads(saved[0])["answer"] != source:
            raise ValueError("incomplete user answer")
    usage = [p["usage"] for k, p in events if k == "model.usage"]
    measured = audit(events)
    if not usage or measured["compact"]["requests"] or any(k == "context.compacted" for k, _ in events):
        raise ValueError("expected metered short run without compaction")
    return dict(record=record, records=750 if utc else 1350,
                source_sha256=hashlib.sha256(source.encode()).hexdigest(),
                bytes=len(source.encode()), journal_exact=True, calls=len(usage),
                data_seed=seed, initial=measured["initial"], steady=measured["steady"],
                totals={key:sum(u[key] for u in usage) for key in ("input", "cached", "output")},
                source_kind="utc" if utc else "log" if log else "csv",
                **verify(events, record, row, result.stdout.decode(), log))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    parser.add_argument("--record", default=842, type=int)
    parser.add_argument("--log", action="store_true", help="find a phrase at a position unknown to the model")
    args = parser.parse_args()
    if not 2 <= args.record < 1350:
        parser.error("record must be in the interior, 2..1349")
    binary = args.agent.resolve(strict=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as work:
        result = trial(binary, Path(work), args.llama_port, args.record, args.log)
    if hashlib.sha256(binary.read_bytes()).hexdigest() != sha:
        raise RuntimeError("binary changed during trial")
    print(json.dumps(dict(agent_sha256=sha, **result)))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
