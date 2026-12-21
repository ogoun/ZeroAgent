"""NFR-06. Verify bfg stats against a disposable dialogue on an idle llama.cpp slot."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import urllib.request
import uuid


TASK = ('This is a finite context and cache test. Expect short acknowledgements and large numbered CSV batches. '
        'They are intentional. Do not analyze them. A stop message will arrive after the test. '
        'Call the ask_user tool with the question "next?" and wait for the answer. '
        'After each answer call ask_user again with the same question. When the answer is '
        'exactly "stop", reply with the single word "done" and call no tools.')


def prefix_diff(previous, current):
    """Compare recorded hashes only. Invalid or absent metadata gives no comparison."""
    for item in (previous, current):
        if not item or not isinstance(item.get("messages"), list):
            return None
        if not all(isinstance(s, str) and re.fullmatch("[0-9a-f]{64}", s)
                   for s in [item.get("prefix"), *item["messages"]]):
            return None
    before, after = previous["messages"], current["messages"]
    shared = 0
    for a, b in zip(before, after):
        if a != b:
            break
        shared += 1
    return dict(prefix_changed=previous["prefix"] != current["prefix"],
                previous_messages=len(before), current_messages=len(after), shared=shared)


def single_slot_ceiling(calls):
    """Conditional upper bound, granting complete hits at every fresh start."""
    total = possible = comparisons = 0
    available = None
    for call in calls:
        if call.get("kind") == "compact":
            available = None
            continue
        n, hits, output = call["input"], call["cached"], call.get("output")
        if type(output) is not int or output < 0 or n + output >= 2**64:
            return None
        total += n
        if available is None or call.get("initial"):
            possible += n
        else:
            if hits > available:
                return None
            possible += min(n, available)
            comparisons += 1
        available = n + output
    return possible / total if comparisons and total else None


def audit(events):
    """Independent check for a sequential run. Reject incomplete or ambiguous data."""
    phases = {key: dict(requests=0, measured=0, input=0, cached=0, share=None)
              for key in ("initial", "steady", "compact")}
    last = pending = None
    prior = peak = None
    calls = []
    for kind, body in events:
        if kind in ("context.compacted", "context.pruned"):
            last = None
        if kind not in ("model.request", "model.usage"):
            continue
        identity = (body["endpoint"], body["turn"], body["effect_key"], body.get("kind"))
        if kind == "model.request":
            if pending is not None:
                raise ValueError("unmetered request")
            pending = identity
            request = body
            if identity[-1] == "compact":
                phase = "compact"
            else:
                phase = "steady" if identity[0] == last else "initial"
                last = identity[0]
            phases[phase]["requests"] += 1
            continue
        if pending != identity:
            raise ValueError("usage does not match request")
        pending = None
        n, hits = body["usage"]["input"], body["usage"]["cached"]
        if not n or not 0 <= hits <= n:
            raise ValueError("invalid input accounting")
        phases[phase]["input"] += n
        phases[phase]["cached"] += hits
        phases[phase]["measured"] += 1
        calls.append(dict(kind=phase, initial=phase == "initial", input=n,
                          cached=hits, output=body["usage"].get("output")))
        if phase != "compact":
            if n - hits > (peak["fresh"] if peak else 0):
                peak = dict(turn=identity[1], initial=phase == "initial", input=n, fresh=n-hits,
                            diff=prefix_diff(prior, request))
            prior = request
    if pending is not None:
        raise ValueError("missing final usage")
    for group in phases.values():
        if group["input"]:
            group["share"] = group["cached"] / group["input"]
    return dict(**phases, unmatched_usage=0, peak_fresh=peak,
                single_slot_ceiling=single_slot_ceiling(calls))


def non_compact_share(phases):
    a, b = phases["initial"], phases["steady"]
    total = a["input"] + b["input"]
    return (a["cached"] + b["cached"]) / total if total else None


def batch(k):
    body = [f"batch {k:02}\nrow,site,reading\n"]
    size = len(body[0])
    for i in range(30000):
        row = f"{i},{(k * 103 + i * 13) % 449},{(i * 17 + k * 5) % 10000}\n"
        if size + len(row) + 32 > 30000:
            break
        size += len(row)
        body.append(row)
    return "".join(body) + f"end batch {k:02}, continue\n"


def csv_summary(value, selection=""):
    """Keep the original framing and prepare the data via the browser implementation."""
    header, *rows, footer = value.splitlines(keepends=True)
    web = Path(__file__).resolve().parents[1]/"web"
    if selection and not re.fullmatch(r"(?:[1-9]\d{0,5}(?:-[1-9]\d{0,5})?|=\d{1,6})", selection, re.ASCII):
        raise ValueError("invalid row selection")
    code = ("import {table} from './csv.js';import {readFileSync} from 'node:fs';"
            "process.stdout.write(table(readFileSync(0,'utf8')).select(process.argv[1]).text);")
    text = subprocess.run(["node", "--input-type=module", "-e", code, "--", selection], cwd=web,
                          input="".join(rows).encode(), stdout=subprocess.PIPE,
                          check=True, timeout=15).stdout.decode()
    return header + text + ("" if text.endswith("\n") else "\n") + footer


def log_batch():
    rows = [f"job-{(line * 13) % 991:03}: worker {line % 7} completed step {line:04} after {(line * 331) % 10333:05} ms"
            for line in range(1, 551)]
    return "batch 07\n```log\n" + "\n".join(rows) + "\n```\nend batch 07, continue\n"


def fixed_answers(summary=False, selection="", log=False):
    for k in range(1, 11):
        if k == 7:
            if log:
                yield log_batch()
            else:
                yield csv_summary(batch(k), selection) if summary or selection else batch(k)
        else:
            yield f"answer {k:02}: ok"
    yield "stop"


def model_profile(port, budget, table=False, text=False, *, utc=False):
    if budget is not None and (type(budget) is not int or not 1 <= budget <= 16384):
        raise ValueError("budget outside 64K profile")
    setting = "" if budget is None else f"reasoning={{budget={budget}}}\n"
    return ('[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
            f'base_url="http://127.0.0.1:{port}"\nmax_parallel=1\n{setting}'
            '[[policy.rules]]\naction="deny"\ntool="bash"\n'
            + ('[context]\n' if table or text or utc else '')
            + ('table_replies=true\n' if table else '')
            + ('text_replies=true\n' if text else '')
            + ('log_replies=true\n' if utc else ''))


def isolated_runner(binary, root, port, budget, table, text=False, *, utc=False):
    url = f"http://127.0.0.1:{port}"
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with http.open(url+"/slots", timeout=5) as response:
        slots = json.load(response)
    if len(slots) != 1 or slots[0]["is_processing"] or slots[0]["n_ctx"] != 65536:
        raise RuntimeError("requires one idle 64K slot")
    project, home = root / "project", root / "home"
    project.mkdir()
    home.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(root), TEMP=str(root), TMPDIR=str(root))
    (home / "config.toml").write_text(model_profile(port, budget, table, text, utc=utc), encoding="utf-8")

    def invoke(verb, *args, expected=0):
        proc = subprocess.run([binary,verb,"--project",project,*args], cwd=project, env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
        if proc.returncode != expected:
            raise RuntimeError(f"{verb} exited {proc.returncode}, expected {expected}")
        return proc

    return invoke, home


def trial(binary, root, port, baseline, short_only=False, fixed_csv=False, budget=None, summary=False,
          selection="", table=False, log=False, preview_log=False):
    invoke, home = isolated_runner(binary, root, port, budget, table, preview_log)
    task = TASK.replace("CSV batches", "log batches") if log else TASK
    result = invoke("run","--mode","read-only",task,expected=3)
    run = uuid.UUID(result.stderr.decode().splitlines()[0].removeprefix("run "))
    path, = (home / "projects").glob("*/journal.db")

    def events():
        with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
            return [(k,json.loads(p)) for k,p in db.execute(
                "SELECT kind,payload FROM events WHERE run_id=? AND kind IN "
                "('model.request','model.usage','context.compacted','context.pruned','tool.started') ORDER BY seq",
                (run.bytes,))]

    def answer(value):
        nonlocal result
        match = re.search(r"--interrupt (\S+)", result.stderr.decode())
        if not match:
            raise ValueError("no question")
        invoke("answer","--interrupt",match[1],"--text",value)
        result = invoke("run","--resume",str(run),expected=0 if value=="stop" else 3)

    script = list(fixed_answers(summary, selection, log)) if fixed_csv else []
    short_count = 14 if short_only else 6
    replies = script[:-1] if fixed_csv else (f"answer {k:02}: ok" for k in range(1, short_count + 1))
    for value in replies:
        answer(value)
    batches = 1 if fixed_csv else 0
    if not fixed_csv and not short_only:
        for k in range(7,16):
            answer(batch(k))
            batches += 1
            if any(kind=="context.compacted" for kind,_ in events()):
                break
        else:
            raise ValueError("no compaction")
        for j in range(k+1,k+4):
            answer(f"answer {j:02}: ok")
    answer(script[-1] if fixed_csv else "stop")
    rows = events()
    if any(p["name"] not in ("ask_user","report_progress") for kind,p in rows if kind=="tool.started"):
        raise ValueError("unexpected tool")
    calculated = audit(rows)
    stats = json.loads(invoke("stats","--run",str(run),"--json").stdout)
    for field in ("input","cached"):
        if stats[field] != sum(calculated[key][field] for key in ("initial","steady","compact")):
            raise ValueError("stats total mismatch")
    if short_only and stats["compactions"]:
        raise ValueError("unexpected compaction")
    ratio = non_compact_share(calculated)
    if "non_compact_share" in stats.get("cache_by_phase",{}) or not baseline:
        calculated["non_compact_share"] = ratio
    if baseline and "peak_fresh" not in stats.get("cache_by_phase", {}):
        calculated.pop("peak_fresh")
    if baseline and "single_slot_ceiling" not in stats.get("cache_by_phase", {}):
        calculated.pop("single_slot_ceiling")
    checked = stats.get("cache_by_phase") == calculated
    if not checked and (not baseline or "cache_by_phase" in stats):
        raise ValueError("cache breakdown mismatch")
    if "peak_fresh" in calculated:
        rendered = invoke("stats", "--run", str(run)).stdout.decode()
        peak = calculated["peak_fresh"]
        if peak and f'на ходу {peak["turn"]} ' not in rendered:
            raise ValueError("missing peak in text report")
        count = calculated["initial"]["requests"] + calculated["steady"]["requests"]
        if ("Доля кэша ниже 90 %" in rendered) != (count > 1 and ratio < .9):
            raise ValueError("cache warning differs from stats")
        ceiling = calculated.get("single_slot_ceiling")
        if ceiling is not None and ratio < .9 and f"верхняя оценка доли кэша — {ceiling*100:.1f} %" not in rendered:
            raise ValueError("missing single-slot estimate")
    pricing = stats.get("pricing")
    if not baseline or pricing is not None:
        count = sum(calculated[key]["requests"] for key in ("initial","steady","compact"))
        want = dict(requests=count, calls=count, unpriced=count, total_usd=None, known_usd=None)
        if pricing != want:
            raise ValueError("local model has no declared price")
        cost = json.loads(invoke("cost","--run",str(run),"--json").stdout)["totals"]
        if any(cost[key] != want[key] for key in ("requests","unpriced","known_usd")):
            raise ValueError("price differs from cost")
    trace = [dict(turn=p["turn"], kind=p.get("kind"), **{k:p["usage"][k] for k in ("input","output","cached")})
             for kind,p in rows if kind=="model.usage"]
    return dict(window=65536, stats_checked=checked, batches=batches, compacted=stats["compactions"],
                budget=budget, done=result.stdout.decode().strip()=="done", calls=trace,
                transcript_sha256=hashlib.sha256(json.dumps([task,*script]).encode()).hexdigest() if fixed_csv else None,
                pricing=pricing, non_compact_share=ratio, non_compact_at_least_90_percent=ratio >= .9,
                total={key:stats[key] for key in ("turns","input","cached","output","cache_share")},
                cache_by_phase=calculated,
                steady_at_least_90_percent=(calculated["steady"]["share"] or 0) >= .9)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--short-only", action="store_true", help="14 short answers and stop, no compaction")
    mode.add_argument("--fixed-csv", action="store_true", help="exactly one batch even if no compaction occurs")
    mode.add_argument("--fixed-log", action="store_true", help="one complete fenced log, sent verbatim")
    mode.add_argument("--preview-log", action="store_true", help="same complete log, text_replies enabled")
    mode.add_argument("--table-csv", action="store_true", help="exactly one complete batch, with numeric table previews and read_table enabled")
    mode.add_argument("--summary-csv", action="store_true", help="same source, send browser summary instead of rows")
    mode.add_argument("--rows-csv", default="", metavar="N[-M]|=VALUE",
                      help="send only selected records and header, by row numbers or exact numeric cell")
    parser.add_argument("--budget", type=int, help="override reasoning budget on the local endpoint")
    parser.add_argument("--baseline", action="store_true", help="allow versions without cache_by_phase")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(dir=root) as work:
        log = args.fixed_log or args.preview_log
        fixed = args.fixed_csv or args.summary_csv or bool(args.rows_csv) or args.table_csv or log
        result = trial(binary, Path(work), args.llama_port, args.baseline, args.short_only, fixed,
                       args.budget, args.summary_csv, args.rows_csv, args.table_csv, log, args.preview_log)
        if log:
            result.update(log_mode="preview" if args.preview_log else "verbatim",
                          source_sha256=hashlib.sha256(log_batch().encode()).hexdigest(),
                          sent_bytes=len(log_batch().encode()))
        elif fixed:
            result.update(csv_mode="summary" if args.summary_csv else "rows" if args.rows_csv else "verbatim",
                          source_sha256=hashlib.sha256(batch(7).encode()).hexdigest(),
                          sent_bytes=len(list(fixed_answers(args.summary_csv, args.rows_csv))[6].encode()))
            if args.rows_csv:
                result["rows"] = args.rows_csv
            if args.table_csv:
                result["csv_mode"] = "read_table"
    if hashlib.sha256(binary.read_bytes()).hexdigest() != sha:
        raise RuntimeError("binary changed during trial")
    print(json.dumps(dict(agent_sha256=sha, **result)))


if __name__ == "__main__":
    main()
