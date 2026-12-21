"""Continue one interrupted MCPMark series without replacing finished attempts."""
import argparse
import hashlib
import json
from pathlib import Path

from arena_mcp import Model, check, digest, profile
from arena_mcpmark import metadata, run_case, score
from mcpmark_fs import CATALOG, LOCK, RANGE, prepare


def validate(saved, expected, tasks):
    rows = saved.get("rows", [])
    check({k: v for k, v in saved.items() if k != "rows"} == expected,
          "series environment or inputs changed")
    check(0 < len(rows) < len(tasks) and [r["task"] for r in rows] == tasks[:len(rows)],
          "need a nonempty strict prefix of the series")
    names = {t["name"] for t in CATALOG}
    if expected.get("read_text_range") is True:
        names.add(RANGE["name"])
    for r in rows:
        check(r["before"] in ("missing_directory", "fail") and r["after"] in ("missing_directory", "pass", "fail")
              and set(r["calls"]) <= names and r["model_calls"] > 0
              and r["exit_code"] in (0, 3, 4, 5)
              and 0 <= r["usage"]["cached"] <= r["usage"]["input"] and r["usage"]["output"] >= 0,
              "bad checkpoint row")
    return rows


class Meter(Model):
    """Report only sizes and error categories, never arguments or reply text."""
    def exchange(self, method, path, body):
        try:
            return super().exchange(method, path, body)
        except RuntimeError:
            broken = 0
            for message in json.loads(body or b"{}").get("messages", []):
                for call in message.get("tool_calls") or []:
                    value = call["function"]["arguments"]
                    if isinstance(value, str):
                        try:
                            json.loads(value)
                        except ValueError:
                            broken += 1
            print("transport failure", self.calls, "bytes", len(body),
                  "previous usage", self.receipts[-1:] or None, "malformed calls", broken, flush=True)
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("agent", "bridge", "node", "partial", "out"):
        parser.add_argument("--"+name, type=Path, required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--read-text-range", action="store_true")
    parser.add_argument("--search-summary", action="store_true")
    parser.add_argument("--reuse-prefix", action="store_true")
    parser.add_argument("--write-argument-bytes", type=int, default=400)
    parser.add_argument("--keep-going", action="store_true", help="keep transport errors as missing results")
    parser.add_argument("--sha256", required=True, help="digest saved when the interruption occurred")
    args = parser.parse_args()
    check(not args.out.exists(), "choose a new report")
    agent, bridge, node = [f.resolve(strict=True) for f in (args.agent, args.bridge, args.node)]
    blob = args.partial.read_bytes()
    check(hashlib.sha256(blob).hexdigest() == args.sha256, "checkpoint digest mismatch")
    saved = json.loads(blob)
    prepare()
    expected = metadata(agent, bridge, node, args.port, args.write_argument_bytes,
                        ranges=args.read_text_range, reuse_prefix=args.reuse_prefix,
                        search_summary=args.search_summary)
    tasks = list(LOCK["tasks"])
    rows = validate(saved, expected, tasks)
    first = len(rows)
    failures = []
    for name in tasks[first:]:
        print("starting", name, flush=True)
        meter = Meter(port=args.port, reuse_prefix=args.reuse_prefix)
        try:
            row = run_case(agent, bridge, node, meter, name, args.write_argument_bytes,
                           ranges=args.read_text_range, search_summary=args.search_summary)
        except RuntimeError as error:
            if not args.keep_going or error is not meter.error or not str(error).startswith("llama.cpp HTTP "):
                raise
            failures.append(dict(task=name, error=str(error), requests=meter.calls,
                                 measured=len(meter.receipts)))
            print("incomplete", name, flush=True)
            continue
        rows.append(row)
        print(name, row["exit_code"], row["after"], len(row["calls"]), flush=True)
        if not failures:
            with args.out.with_suffix(f".{len(rows)}.partial").open("x", encoding="utf8") as f:
                json.dump(saved, f)
    check(expected["profile"] == profile(args.port), "engine profile changed")
    saved["resume"] = dict(sha256=args.sha256, preserved=first, restarted=tasks[first],
                           runner=digest(Path(__file__)))
    if failures:
        saved["incomplete"] = failures
    else:
        saved["totals"] = score(rows)
    with args.out.open("x", encoding="utf8") as f:
        json.dump(saved, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(json.dumps(saved.get("totals", failures)))
    if failures:
        raise SystemExit(2)


if __name__ == "__main__":
    main()
