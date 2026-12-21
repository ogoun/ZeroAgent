"""Opt-in live handover on a synthetic file. Uses existing bfg profiles, never reads credentials."""

import argparse
import hashlib
import json
import secrets
import subprocess
import tempfile
import uuid
from pathlib import Path


def require(test, reason):
    if not test:
        raise RuntimeError(reason)


def audit(doc, rid, first, last=None):
    require(doc["session_id"] == doc["trajectory_id"] == rid and
            not doc.get("subagent_trajectories") and doc["extra"]["pending_tool_receipts"] == 0,
            "unexpected ATIF scope or unfinished tools")
    steps = [s for s in doc["steps"] if s["source"] == "agent"]
    endpoints = [s["extra"]["endpoint"] for s in steps]
    require(endpoints == ([first, last] if last else [first]), "unexpected model route")
    tools = [t for s in steps for t in s.get("tool_calls", [])]
    require(len(tools) == 1 and tools[0]["function_name"] == "read"
            and tools[0]["arguments"]["path"] == "bay.txt", "expected exactly one read of bay.txt")
    return [dict(endpoint=endpoint, **{k:s.get("metrics", {}).get(k) for k in
            ("prompt_tokens", "cached_tokens", "completion_tokens")}) for endpoint, s in zip(endpoints, steps)]


def audit_files(doc, rid, first, last=None):
    require(doc["session_id"] == doc["trajectory_id"] == rid and
            not doc.get("subagent_trajectories") and doc["extra"]["pending_tool_receipts"] == 0,
            "unexpected ATIF scope or unfinished tools")
    steps = [s for s in doc["steps"] if s["source"] == "agent"]
    models = [s["extra"]["endpoint"] for s in steps]
    require(models[:2] == [first, first] and
            (len(models) >= 4 and all(x == last for x in models[2:]) if last else len(models) == 2),
            "unexpected handover boundary")
    def calls(part):
        return [(t["function_name"], t["arguments"].get("path")) for s in part
                for t in s.get("tool_calls", [])]
    require(calls(steps[:2]) == [("read", "first.py"), ("edit", "first.py")], "first file sequence")
    if last:
        rest = calls(steps[2:])
        require(rest[:2] == [("read", "second.py"), ("edit", "second.py")] and
                all(t == ("read", "second.py") for t in rest[2:]), "second file sequence")
    metrics = [dict(endpoint=model, **{k:s.get("metrics", {}).get(k) for k in
               ("prompt_tokens", "cached_tokens", "completion_tokens")}) for model, s in zip(models, steps)]
    for row in metrics:
        require(all(type(row[k]) is int and row[k] >= 0 for k in row if k != "endpoint")
                and row["prompt_tokens"] >= row["cached_tokens"], "invalid ATIF usage")
    return metrics


def check_files(project, files, expected):
    scratch = project / ".zero-agent"
    work = scratch / "work"
    ignore = work / ".gitignore"
    allowed = {*files, scratch, work, ignore, work / "edits"}
    require(set(project.rglob("*")) == allowed and all(not p.is_symlink() for p in allowed)
            and (work / "edits").is_dir() and ignore.read_bytes() == b"*\n", "unexpected project tree")
    require([p.read_bytes() for p in files] == expected, "wrong file contents")


def two_files(agent, project, first, last, invoke, export):
    marker = "F-" + secrets.token_hex(5).upper()
    files = [project / name for name in ("first.py", "second.py")]
    original = [f'ORCHID = "{marker}"\nVALUE = "EMPTY"\n'.encode(), b'VALUE = "EMPTY"\n']
    expected = [data.replace(b"EMPTY", marker.encode()) for data in original]
    for path, data in zip(files, original):
        path.write_bytes(data)
    task = ("Вызови read для first.py. В первой строке найди код, начинающийся с F-. "
            "Через edit замени в first.py EMPTY на этот код целиком. "
            "Только после этой правки прочитай через read файл second.py и через edit замени в нём "
            "EMPTY на то же значение. Вызывай по одному инструменту за ход. Сохрани остальные байты. "
            "Не выполняй команды. Верни только этот код без кавычек и оформления.")
    start = invoke("run", "--project", project, "--mode", "accept-edits", "--model", first,
                   "--max-steps", "2", "--max-duration", "100", task, expected=4)
    rid = str(uuid.UUID(start.stderr.splitlines()[0].decode().removeprefix("run ")))
    before = audit_files(export(rid), rid, first)
    check_files(project, files, [expected[0], original[1]])
    finish = invoke("run", "--project", project, "--resume", rid, "--model", last,
                    "--max-steps", "7", "--max-duration", "100")
    check_files(project, files, expected)
    metrics = audit_files(export(rid), rid, first, last)
    require(before == metrics[:2], "first two calls changed in export")
    require(marker.encode() in finish.stdout, "answer missing marker")
    return dict(bfg_sha256=hashlib.sha256(agent.read_bytes()).hexdigest(),
                mode="accept-edits", memory=False, models=[first,last], checkpoint_checked=True,
                exact_files=2, exact_reply=finish.stdout.strip() == marker.encode(), calls=metrics)


def scenario(agent, project, first, last, edit=False):
    marker = "A-" + secrets.token_hex(5).upper()
    fixture = project / "bay.txt"
    original = ("orchid=" + marker + "\n").encode()
    if not edit:
        fixture.write_bytes(original)

    def invoke(*args, expected=0):
        proc = subprocess.run([agent, *args], cwd=project, input=b"", capture_output=True, timeout=125)
        require(proc.returncode == expected, f"{args[0]} returned {proc.returncode}, expected {expected}")
        return proc

    def export(rid):
        return json.loads(invoke("journal", "export", "--project", project,
                                 "--run", rid, "--format", "atif").stdout)

    invoke("trust", "--project", project)
    try:
        if edit:
            return two_files(agent, project, first, last, invoke, export)
        start = invoke("run", "--project", project, "--mode", "read-only", "--model", first,
                       "--max-steps", "1", "--max-duration", "90",
                       "Один раз вызови read для bay.txt. Верни только значение поля orchid "
                       "без оформления. Другие инструменты не используй.", expected=4)
        rid = str(uuid.UUID(start.stderr.splitlines()[0].decode().removeprefix("run ")))
        before = export(rid)
        audit(before, rid, first)
        require(marker in json.dumps(before["steps"][-1]["observation"]), "marker absent in read")
        finish = invoke("run", "--project", project, "--resume", rid, "--model", last,
                        "--max-steps", "2", "--max-duration", "90")
        metrics = audit(export(rid), rid, first, last)
        require(finish.stdout.strip() == marker.encode(), "unexpected reply")
        require(fixture.read_bytes() == original, "file changed")
        return dict(bfg_sha256=hashlib.sha256(agent.read_bytes()).hexdigest(),
                    mode="read-only", memory=False, read_count=1, exact_reply=True,
                    unchanged_file=True, calls=metrics)
    finally:
        invoke("trust", "--project", project, "--revoke")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", type=lambda p:Path(p).resolve(strict=True), required=True)
    parser.add_argument("--from-model", choices=["local","astra"], required=True)
    parser.add_argument("--two-files", action="store_true", help="switch after editing the first file")
    args = parser.parse_args()
    base = Path(__file__).resolve().parents[1] / "target"
    base.mkdir(exist_ok=True)
    last = "astra" if args.from_model == "local" else "local"
    with tempfile.TemporaryDirectory(dir=base, prefix="model-handover-") as root:
        print(json.dumps(scenario(args.agent, Path(root), args.from_model, last, args.two_files)))


if __name__ == "__main__":
    main()
