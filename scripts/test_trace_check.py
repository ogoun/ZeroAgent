"""An isolated goal run with variable IDs and no saved conversation."""
from copy import deepcopy
from pathlib import Path
import json
import unittest

from trace_check import check, check_audit, digest, TraceError

GOLDEN = json.loads((Path(__file__).parent / "golden/goal-verify.json").read_text("utf-8"))
SHA = "12af8e3cea1b5331e0a1cf448a2af12a5b84beb2485964d40b8c914dd15c9273"


def trace(edit=None):
    rows = []

    def add(kind, **payload):
        rows.append(dict(kind=kind, seq=len(rows) + 1, run_id="demo", payload=payload))

    add("run.created", model_profile="local", status="queued")
    add("run.status", to="running")
    tools = ["plan_update", "bash", "plan_update", None]
    if edit:
        tools[1:1] = ["read", "edit"]
    for pos, tool in enumerate(tools, 1):
        key = str(pos)
        add("turn.started", goal=True, plan=dict(approved=True, sha256=SHA))
        add("model.request", effect_key="m"+key, prefix="a"*64, frozen="b"*64,
            prompt_version="r1d.3")
        add("model.usage", effect_key="m"+key, usage=dict(input=100, output=10, cached=60))
        if tool is None:
            break
        item = dict(step="Verify", status="in_progress" if pos == 1 else "completed")
        args = dict(cmd="echo VERIFIED") if tool == "bash" else dict(items=[item])
        paths = []
        if tool in {"read", "edit"}:
            args = dict(path=edit["path"])
            paths.append(dict(path="/project/"+edit["path"], inside=True, protected=False,
                              access="read" if tool == "read" else "write"))
            if tool == "edit":
                args.update(old=edit["old"], new=EDIT["audit_texts"][0])
            add("effect.intent", name=tool, key=key, args=deepcopy(args))
        add("tool.started", effect_key=key, call_id=key, name=tool, arguments=args,
            decision=dict(action="allow"), paths=paths)
        if tool == "plan_update":
            add("plan.updated", items=[item], completed=int(pos > 1), effect_key=key)
            add("tool.finished", call_id=key, is_error=False)
        elif tool in {"read", "edit"}:
            value = dict(is_error=False)
            if tool == "edit":
                change = dict(path=paths[0]["path"], blake3=edit["blake3"])
                add("file.changed", call_id=key, **change)
                value["post"] = [dict(kind="file_hash", **change)]
            add("tool.finished", call_id=key, name=tool, effect_key=key, is_error=False)
            add("effect.receipt", key=key, result=dict(outcome="ok", value=value))
        else:
            add("tool.finished", call_id=key, effect_key=key, is_error=False,
                command_ok=True, exit_code=0)
    add("run.status", to="done")
    return rows


AUDIT = json.loads((Path(__file__).parent / "golden/audit-verify.json").read_text("utf-8"))
EDIT = json.loads((Path(__file__).parent / "golden/audit-edits.json").read_text("utf-8"))


def audit_pair(edit=False):
    parent = trace(EDIT["edit"] if edit else None)
    done = parent.pop()
    parent[0]["payload"].update(role="top", root_id="demo", parent_id=None, project_id="p")
    turns = 0
    for event in parent:
        if event["kind"] == "turn.started":
            turns += 1
            plan = event["payload"]["plan"]
            stamp = dict(audit=True, blake3="f"*64, count=1)
            if edit:
                stamp.update(initial_blake3="e"*64, blake3=("e" if turns <= 3 else "f")*64)
                plan.update(sha256=digest(["Fix"]), checked=turns > 4)
            plan["protected"] = stamp
        if edit and event["kind"] in {"plan.updated", "tool.started"}:
            args = event["payload"].get("arguments", event["payload"])
            if "items" in args:
                args["items"][0]["step"] = "Fix"
            if "cmd" in args:
                args["cmd"] = EDIT["command"]
    link = dict(audit=True, blake3="f"*64, child="reader")
    parent.append(dict(kind="review.planned", run_id="demo", payload=link))
    child = []

    def add(kind, **payload):
        child.append(dict(kind=kind, run_id="reader", payload=payload))

    add("run.created", role="worker", root_id="demo", parent_id="demo",
        model_profile="local", project_id="p")
    add("model.request", prefix="b"*64, effect_key="r", prompt_version="r1d.3")
    add("model.usage", effect_key="r", usage=dict(input=50, output=7))
    add("effect.intent", name="finish", key="f",
        args=dict(result="PASS", status="done", evidence=deepcopy(EDIT["audit_texts"]) if edit
                  else ["original"], open_issues=[]))
    add("tool.started", effect_key="f", call_id="c", name="finish")
    add("tool.finished", effect_key="f", call_id="c", name="finish", is_error=False)
    add("effect.receipt", key="f", result=dict(outcome="ok"))
    add("run.status", to="done")
    proof = dict(**link, confirmed=True, intact=True, passed=True, readers=1, requests=1,
                 metered=5, input=450, output=47)
    if edit:
        proof.update(metered=7, input=650, output=67)
    parent.extend([dict(kind="review.measured", run_id="demo", payload=proof), done])
    for seq, row in enumerate(parent[:-2] + child + parent[-2:], 1):
        row["seq"] = seq
    return parent, child


class AuditTraceTest(unittest.TestCase):
    def test_edit_snapshot(self):
        report = check_audit(*audit_pair(True), EDIT)
        self.assertEqual(report["file_blake3"], EDIT["edit"]["blake3"])
        self.assertEqual(report["snapshot"], "f"*64)

    def test_reject_unbound_edit(self):
        for field in ("call_id", "path", "blake3", "receipt", "intent", "read", "early",
                      "late", "initial", "recheck", "unchecked", "duplicate", "missing"):
            with self.subTest(field=field):
                parent, child = audit_pair(True)
                change = next(e for e in parent if e["kind"] == "file.changed")
                plans = [e["payload"]["plan"] for e in parent if e["kind"] == "turn.started"]
                if field in change["payload"]:
                    change["payload"][field] = "d"*64
                elif field == "receipt":
                    receipt = next(e["payload"] for e in parent if e["kind"] == "effect.receipt"
                                   and e["payload"]["key"] == "3")
                    receipt["result"]["value"]["post"][0]["blake3"] = "d"*64
                elif field == "intent":
                    next(e for e in parent if e["kind"] == "effect.intent"
                         and e["payload"]["name"] == "edit")["payload"]["args"]["new"] = "other"
                elif field == "read":
                    next(e for e in parent if e["kind"] == "tool.started"
                         and e["payload"]["name"] == "read")["payload"]["paths"][0]["inside"] = False
                elif field in {"early", "late"}:
                    plans[2 if field == "early" else 3]["protected"]["blake3"] = "d"*64
                elif field == "initial":
                    plans[-1]["protected"]["initial_blake3"] = "d"*64
                elif field in {"recheck", "unchecked"}:
                    plans[3 if field == "recheck" else 4]["checked"] = field == "recheck"
                elif field == "missing":
                    parent.remove(change)
                else:
                    other = next(e for e in parent if e["kind"] == "effect.receipt")
                    other.update(kind="file.changed", payload=deepcopy(change["payload"]))
                with self.assertRaises(TraceError):
                    check_audit(parent, child, EDIT)

    def test_pair(self):
        report = check_audit(*audit_pair(), AUDIT)
        self.assertEqual(report["reader_tokens"], 57)
        self.assertIs(report["audit"], True)

    def test_reject_broken_binding(self):
        for side, kind, key, value in [
                (0, "review.planned", "child", "different"),
                (0, "review.measured", "blake3", "a"*64),
                (0, "review.measured", "input", 449),
                (0, "review.measured", "confirmed", False),
                (1, "run.created", "parent_id", "unrelated"),
                (1, "tool.finished", "effect_key", "different"),
                (1, "effect.receipt", "result", {"outcome": "error"}),
                (1, "model.usage", "effect_key", "unknown")]:
            with self.subTest(kind=kind, key=key):
                pair = audit_pair()
                next(e for e in pair[side] if e["kind"] == kind)["payload"][key] = value
                with self.assertRaises(TraceError):
                    check_audit(*pair, AUDIT)

    def test_reject_unproven_claim(self):
        for key, value in [("status", "partial"), ("result", "UNKNOWN"),
                           ("evidence", ["invented"]), ("evidence", [""]),
                           ("open_issues", ["unsure"])]:
            with self.subTest(key=key):
                parent, child = audit_pair()
                child[3]["payload"]["args"][key] = value
                with self.assertRaises(TraceError):
                    check_audit(parent, child, AUDIT)

    def test_review_must_follow_check(self):
        parent, child = audit_pair()
        for event in child:
            event["seq"] -= len(parent) - 4
        with self.assertRaises(TraceError):
            check_audit(parent, child, AUDIT)


class TraceTest(unittest.TestCase):
    def test_goal(self):
        rows = trace()
        report = check(rows, GOLDEN)
        self.assertEqual(report["cached"], 240)
        self.assertEqual(report["tokens"], 440)
        self.assertEqual(report["status"], "done")
        self.assertNotIn("VERIFIED", json.dumps(report))

    def test_drift(self):
        for kind, field, value in [
            ("model.request", "prefix", "d"*64), ("model.request", "prompt_version", "other"),
            ("model.usage", "usage", {"input": 50000, "output": 1}),
            ("tool.started", "decision", {"action": "deny"}),
            ("tool.finished", "is_error", True), ("turn.started", "plan", {"approved": False}),
            ("plan.updated", "items", [{"step": "Other", "status": "in_progress"}]),
            ("run.created", "model_profile", "other"),
        ]:
            with self.subTest(field=field):
                rows = trace()
                next(r for r in rows if r["kind"] == kind)["payload"][field] = value
                with self.assertRaises(TraceError):
                    check(rows, GOLDEN)

    def test_command_receipt(self):
        for field, value in [("exit_code", 7), ("exit_code", None), ("command_ok", False),
                             ("effect_key", "wrong"), ("call_id", "wrong")]:
            rows = trace()
            next(r["payload"] for r in rows if "exit_code" in r["payload"])[field] = value
            with self.assertRaises(TraceError):
                check(rows, GOLDEN)
        for args in ({"cmd":"echo OTHER"}, {"cmd":"echo VERIFIED","cwd":"child"}):
            rows = trace()
            next(r["payload"] for r in rows if r["payload"].get("name") == "bash")["arguments"] = args
            with self.assertRaises(TraceError):
                check(rows, GOLDEN)

    def test_invalid_export(self):
        rows = trace()
        for bad in ([], rows[:-1], [rows[0]] + rows, rows[:3] + rows[4:],
                    rows + [dict(rows[-1], seq=len(rows)+1)],
                    rows[:-1] + [dict(rows[-1], run_id="other")]):
            with self.assertRaises(TraceError):
                check(bad, GOLDEN)

    def test_reused_request_key(self):
        rows = trace()
        for row in rows:
            if row["payload"].get("effect_key") == "m2":
                row["payload"]["effect_key"] = "m1"
        with self.assertRaises(TraceError):
            check(rows, GOLDEN)

    def test_repeated_calls_and_cycles(self):
        rows = trace()
        start = next(r for r in rows if r["payload"].get("name") == "bash")
        for _ in range(3):
            copy = deepcopy(start)
            copy["seq"] = len(rows)+1
            copy["payload"]["effect_key"] = str(copy["seq"])
            rows.append(copy)
        self.assertEqual(check(rows)["repeat_calls"], 3)
        with self.assertRaises(TraceError):
            check(rows, GOLDEN)
