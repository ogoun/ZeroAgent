"""Offline checks for a single 'bfg journal export' stream. Never execute recorded input."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import sys


class TraceError(ValueError):
    """Report only the failed invariant and its event number."""


def require(condition, label):
    if not condition:
        raise TraceError(label)


def digest(value):
    encoded = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return sha256(encoded.encode("utf-8")).hexdigest()


def count(value):
    require(type(value) is int and value >= 0, "invalid token count")
    return value


class GoalCheck:
    """The small reference run has two plan revisions around one approved check."""

    def __init__(self, spec):
        self.spec = spec
        self.tools = ["plan_update", "bash", "plan_update"]
        if "edit" in spec:
            self.tools[1:1] = ["read", "edit"]
        self.sha = digest(spec["steps"])
        self.original = None
        self.requests = set()
        self.seen = set()
        self.pending = None
        self.phase = 0
        self.plan_saved = False
        self.turns = 0

    def event(self, kind, p):
        if kind == "run.created":
            require(p["model_profile"] == self.spec["profile"], "profile changed")
        elif kind == "run.status" and p["to"] == "done":
            require(self.phase == len(self.tools) and not self.requests and self.turns > self.phase,
                    "premature completion")
        elif kind == "turn.started":
            require(p.get("goal") is True and p["plan"]["approved"] is True
                    and p["plan"]["sha256"] == self.sha, "approved plan changed")
            self.turns += 1
        elif kind == "model.request":
            require(p["prompt_version"] == self.spec["prompt_version"], "prompt version changed")
            hashes = (p["prefix"], p["frozen"])
            require(all(re.fullmatch("[a-f0-9]{64}", s) for s in hashes), "invalid prefix")
            if self.original is None:
                self.original = hashes
            require(hashes == self.original, "prefix changed during the reference run")
            require(p["effect_key"] not in self.seen and not self.requests
                    and len(self.seen) < self.turns, "duplicate request")
            self.seen.add(p["effect_key"])
            self.requests.add(p["effect_key"])
        elif kind == "model.usage":
            require(p["effect_key"] in self.requests, "usage without request")
            require("input" in p["usage"] and "output" in p["usage"],
                    "incomplete usage")
            self.requests.remove(p["effect_key"])
        elif kind == "tool.started":
            names = self.tools
            require(not self.requests and self.turns == self.phase + 1
                    and self.turns == len(self.seen), "tool outside its turn")
            require(self.pending is None and self.phase < len(names)
                    and p["name"] == names[self.phase], "unexpected tool")
            require(p["decision"]["action"] == "allow", "unexpected policy decision")
            args = p["arguments"]
            if p["name"] == "bash":
                require(args["cmd"] == self.spec["command"] and args.get("cwd", ".") == ".",
                        "command or directory changed")
            elif p["name"] == "plan_update":
                self.match_items(args["items"])
            self.pending = p
        elif kind == "plan.updated":
            require(self.pending is not None and self.pending["name"] == "plan_update" and not self.plan_saved
                    and p["effect_key"] == self.pending["effect_key"], "unexpected plan revision")
            self.match_items(p["items"])
            require(p["completed"] == (len(p["items"]) if self.phase else 0),
                    "wrong completion count")
            self.plan_saved = True
        elif kind == "tool.finished":
            require(self.pending is not None and p["call_id"] == self.pending["call_id"]
                    and p["is_error"] is False, "failed tool or missing call")
            if self.pending["name"] == "bash":
                require(p["effect_key"] == self.pending["effect_key"]
                        and p["command_ok"] is True and type(p["exit_code"]) is int
                        and p["exit_code"] == 0, "missing proof of a successful check")
            elif self.pending["name"] == "plan_update":
                require(self.plan_saved, "missing durable plan")
            self.phase += 1
            self.plan_saved = False
            self.pending = None
        elif kind == "file.changed":
            require(self.pending is not None and self.pending["name"] == "edit"
                    and p["call_id"] == self.pending["call_id"], "unexpected file change")

    def match_items(self, items):
        require([i["step"] for i in items] == self.spec["steps"], "plan drift")
        expected = ["completed"] * len(items) if self.phase else (
            ["in_progress"] + ["pending"] * (len(items)-1))
        require([i["status"] for i in items] == expected, "wrong plan state")

    def finish(self, report):
        require(self.phase == len(self.tools) and not self.requests and report["status"] == "done",
                "incomplete reference run")
        require(self.phase < self.turns == report["requests"] <= self.spec["max_requests"],
                "missing turn or request limit exceeded")
        require(0 < report["tokens"] <= self.spec["max_tokens"], "invalid token budget")


def check(events, golden=None):
    ref = GoalCheck(golden) if golden else None
    run = None
    seq = 0
    calls = set()
    prefixes = set()
    report = dict(events=0, requests=0, input=0, output=0, cached=0, tools=0,
                  repeat_calls=0, denied=0, tool_errors=0, status=None)
    for row in events:
        try:
            require(type(row["seq"]) is int and row["seq"] > seq, "invalid sequence")
            seq = row["seq"]
            kind, p = row["kind"], row["payload"]
            require(isinstance(p, dict), "invalid payload")
            if ref:
                require(report["status"] != "done", "activity after completion")
            if run is None:
                run = row["run_id"]
                require(run and kind == "run.created", "missing run header")
            else:
                require(row["run_id"] == run and kind != "run.created", "mixed runs")
            report["events"] += 1
            if kind == "run.status":
                report["status"] = p["to"]
            elif kind == "model.request":
                report["requests"] += 1
                prefixes.add(p["prefix"])
            elif kind == "model.usage":
                usage = p.get("usage") or {}
                for key in ("input", "output", "cached"):
                    report[key] += count(usage.get(key, 0))
            elif kind == "tool.started":
                report["tools"] += 1
                internal = p["name"] == "finish"
                signature = digest([p["name"], None if internal else p["arguments"]])
                report["repeat_calls"] += int(signature in calls)
                calls.add(signature)
                if not internal:
                    report["denied"] += int(p["decision"]["action"] == "deny")
            elif kind == "tool.finished":
                report["tool_errors"] += int(p["is_error"] or p.get("command_ok") is False)
            if ref:
                ref.event(kind, p)
        except (KeyError, TypeError, AttributeError) as error:
            raise TraceError(f"invalid event structure at event {seq}") from error
    require(run is not None and report["status"] in
            {"done", "partial", "blocked", "failed", "cancelled", "paused", "running", "queued",
             "pausing", "cancelling", "blocked_on_budget"}, "empty export or unknown run status")
    report.update(prefixes=len(prefixes), tokens=report["input"] + report["output"])
    if ref:
        ref.finish(report)
    return report


def one(events, kind, **where):
    hits = [e for e in events if e["kind"] == kind and
            all(e["payload"].get(k) == v for k, v in where.items())]
    require(len(hits) == 1, f"expected one {kind}")
    return hits[0]


def check_edit(parent, spec, plans):
    """One read, one exact substitution, then one test on that snapshot."""
    ref = spec["edit"]
    require(len(plans) == 6 and len(spec["audit_texts"]) == 1, "wrong edit scenario")
    before, after = (plans[i]["protected"]["blake3"] for i in (0, 3))
    require(before != after and re.fullmatch("[a-f0-9]{64}", before), "missing initial snapshot")
    for i, plan in enumerate(plans):
        require(plan["protected"] == dict(initial_blake3=before, count=1, audit=True,
                                          blake3=before if i < 3 else after)
                and plan["checked"] is (i >= 4), "unexpected snapshot or check state")
    change = one(parent, "file.changed")
    path = change["payload"]["path"]
    require(path.replace("\\", "/").split("/")[-1] == ref["path"]
            and change["payload"]["blake3"] == ref["blake3"], "wrong edited file")
    turns = [e["seq"] for e in parent if e["kind"] == "turn.started"]
    for index, tool in enumerate(("read", "edit"), 1):
        started = one(parent, "tool.started", name=tool)
        call = started["payload"]
        key = call["effect_key"]
        intent = one(parent, "effect.intent", key=key)
        ended = one(parent, "tool.finished", effect_key=key)
        receipt = one(parent, "effect.receipt", key=key)
        args = dict(path=ref["path"])
        if tool == "edit":
            args.update(old=ref["old"], new=spec["audit_texts"][0])
        access = "read" if tool == "read" else "write"
        require(call["arguments"] == intent["payload"]["args"] == args
                and intent["payload"]["name"] == ended["payload"]["name"] == tool
                and call["paths"] == [dict(access=access, inside=True, protected=False, path=path)]
                and call["call_id"] == ended["payload"]["call_id"], "unbound file operation")
        require(turns[index] < intent["seq"] < started["seq"] < ended["seq"]
                < receipt["seq"] < turns[index+1], "late or missing file receipt")
        result = receipt["payload"]["result"]
        require(result["outcome"] == "ok" and result["value"]["is_error"] is False,
                "failed file operation")
        if tool == "edit":
            expected = dict(kind="file_hash", path=path, blake3=ref["blake3"])
            require(result["value"]["post"] == [expected] and started["seq"] < change["seq"]
                    < ended["seq"], "edit receipt does not match the recorded change")


def check_audit(parent, child, spec):
    """Verify one short reference pair without opening any paths found in the journal."""
    report = check(parent, spec)
    worker = check(child)

    root, reader = parent[0]["run_id"], child[0]["run_id"]
    a, b = parent[0]["payload"], child[0]["payload"]
    require(root != reader and a["role"] == "top" and a["parent_id"] is None
            and b["role"] == "worker" and b["parent_id"] == root
            and a["root_id"] == b["root_id"] == root
            and a["project_id"] == b["project_id"]
            and a["model_profile"] == b["model_profile"], "wrong reader or project")
    require(worker["status"] == "done" and worker["requests"] == 1
            and worker["tools"] == 1 and worker["tool_errors"] == 0,
            "unexpected reader activity")
    planned, measured = one(parent, "review.planned"), one(parent, "review.measured")
    plans = [e["payload"]["plan"] for e in parent if e["kind"] == "turn.started"]
    files = spec["audit_texts"]
    require(isinstance(files, list) and 1 <= len(files) <= 32
            and all(isinstance(s, str) and s.strip() for s in files), "invalid reference files")
    stamp = plans[-1]["protected"]
    if "edit" in spec:
        check_edit(parent, spec, plans)
        report["file_blake3"] = spec["edit"]["blake3"]
    else:
        require("initial_blake3" not in stamp and all(p["protected"] == stamp for p in plans),
                "snapshot changed")
    require(stamp["audit"] is True
            and count(stamp["count"]) == len(files)
            and re.fullmatch("[a-f0-9]{64}", stamp["blake3"]), "snapshot changed")
    for event in (planned, measured):
        p = event["payload"]
        require(p["child"] == reader and p["audit"] is True and p["blake3"] == stamp["blake3"],
                "review binding changed")
    proof = measured["payload"]
    require(all(proof[k] is True for k in ("intact", "confirmed", "passed")),
            "missing positive verdict")
    require(count(proof["readers"]) == count(proof["requests"]) == 1
            and count(proof["metered"]) == report["requests"] + worker["requests"]
            and all(count(proof[k]) == report[k] + worker[k] for k in ("input", "output"))
            and report["tokens"] + worker["tokens"] <= spec["max_tokens"], "review usage mismatch")
    intent = one(child, "effect.intent", name="finish")
    started, ended = one(child, "tool.started"), one(child, "tool.finished")
    key = intent["payload"]["key"]
    receipt = one(child, "effect.receipt", key=key)
    require(started["payload"]["name"] == ended["payload"]["name"] == "finish"
            and started["payload"]["call_id"] == ended["payload"]["call_id"]
            and started["payload"]["effect_key"] == ended["payload"]["effect_key"] == key
            and ended["payload"]["is_error"] is False
            and receipt["payload"]["result"]["outcome"] == "ok", "missing finish receipt")
    args = intent["payload"]["args"]
    quotes = args["evidence"]
    require(args["status"] == "done" and args["result"] == "PASS" and args.get("open_issues", []) == []
            and isinstance(quotes, list) and len(quotes) == len(files)
            and all(isinstance(q, str) and q.strip() and q in text for q, text in zip(quotes, files)),
            "invalid reader evidence")
    request, usage = one(child, "model.request"), one(child, "model.usage")
    require(request["payload"]["effect_key"] == usage["payload"]["effect_key"]
            and request["payload"]["prompt_version"] == spec["prompt_version"]
            and worker["tokens"] > 0, "unmatched reader request")
    require(parent[-3] is planned and parent[-2] is measured
            and one(parent, "run.status", to="done") is parent[-1]
            and one(child, "run.status", to="done") is child[-1], "review outside final step")
    order = [planned, child[0], request, usage, intent, started, ended, receipt, child[-1], measured]
    require(all(x["seq"] < y["seq"] for x, y in zip(order, order[1:])), "review order changed")
    report.update(audit=True, reader_tokens=worker["tokens"], snapshot=stamp["blake3"])
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", nargs="?", type=Path, help="UTF-8 JSONL, default stdin")
    parser.add_argument("--golden", type=Path, help="reference scenario JSON")
    parser.add_argument("--audit-child", type=Path, help="reader JSONL for an audit reference")
    args = parser.parse_args()
    try:
        spec = json.loads(args.golden.read_text("utf-8")) if args.golden else None
        if args.golden:
            require(isinstance(spec, dict) and spec, "invalid reference")
        with args.export.open("rb") if args.export else sys.stdin.buffer as stream:
            rows = (json.loads(line) for line in stream if line.strip())
            if args.audit_child:
                require(spec and "audit_texts" in spec, "missing audit reference")
                with args.audit_child.open("rb") as child:
                    report = check_audit(list(rows), [json.loads(s) for s in child if s.strip()], spec)
            else:
                require(not spec or "audit_texts" not in spec, "missing reader export")
                report = check(rows, spec)
    except TraceError as error:
        sys.exit(f"Trace rejected. {error}")
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError):
        sys.exit("Cannot read trace or reference. Check the paths, schema and UTF-8 encoding.")
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
