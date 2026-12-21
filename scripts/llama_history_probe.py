"""Replay a cut tool call through bfg. Only llama.cpp template rendering is live."""
import argparse
from contextlib import closing
import sqlite3
from http.client import HTTPConnection
import json
from pathlib import Path
import subprocess
import tempfile

from arena_mcp import ROOT, check, digest, isolated
from arena_tape import CHAT, POSTS, READS, encode, serve, upstream


class Fixture:
    def __init__(self, port):
        self.port = port
        self.error = self.status = None
        self.count = 0

    def complete(self):
        if self.error:
            raise self.error
        check(self.count == 2 and self.status, "missing continuation")

    def exchange(self, method, path, body):
        check((method == "GET" and path in READS) or (method == "POST" and path in POSTS), "endpoint")
        if path != CHAT:
            return upstream(self.port, method, path, body or None).encode()
        self.count += 1
        data = json.loads(body)
        check(self.count <= 2 and data.get("stream"), "unexpected inference")
        if self.count == 1:
            check(any(t["function"]["name"] == "read" for t in data["tools"]), "missing read tool")
            part = dict(role="assistant", tool_calls=[dict(id="cut", index=0, type="function",
                        function=dict(name="read", arguments='{"path":"unfinished'))])
            finish = "length"
        else:
            calls = [c for m in data["messages"] for c in m.get("tool_calls", [])]
            results = [m for m in data["messages"] if m.get("role") == "tool"]
            check(len(calls) == len(results) == 1 and calls[0]["id"] == results[0]["tool_call_id"] == "cut",
                  "lost pairing")
            check(results[0].get("content"), "missing rejection")
            args = calls[0]["function"]["arguments"]
            check(args in ('{"path":"unfinished', '{}'), "unexpected projected arguments")
            self.placeholder = args == '{}'
            conn = HTTPConnection("127.0.0.1", self.port, timeout=15)
            try:
                conn.request("POST", "/apply-template", body, {"Content-Type": "application/json"})
                response = conn.getresponse()
                rendered = json.loads(response.read(4 << 20))
                self.status = response.status
                if self.status == 200:
                    check(bool(rendered["prompt"]), "empty prompt")
                else:
                    check(self.status == 500 and "Failed to parse tool call arguments" in
                          rendered["error"]["message"], "unrelated render error")
            finally:
                conn.close()
            # Always finish the scripted client so that its journal can be checked.
            part, finish = dict(role="assistant", content="ok"), "stop"
        return b"".join(b"data: " + encode(dict(model="fixture", choices=[
            dict(index=0, delta=delta, finish_reason=reason)])) + b"\n\n"
            for delta, reason in [(part, None), ({}, finish)]) + b"data: [DONE]\n\n"


def probe(agent, port):
    fixture = Fixture(port)
    base = ROOT / "target"
    base.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base) as tmp, serve(fixture) as url:
        folder = Path(tmp).resolve()
        home, project = folder/"home", folder/"project"
        home.mkdir()
        project.mkdir()
        (home/"config.toml").write_text('[models]\ndefault="local"\n[[models.endpoints]]\n'
             f'id="local"\nbackend="llama_cpp"\nbase_url="{url}"\nmax_parallel=1\n', encoding="utf8")
        env = isolated(folder)
        for args in (["trust", "--project", project], ["run", "--project", project, "--mode", "read-only",
                     "--tier", "standard", "--max-steps", "3", "Read the trial file."]):
            result = subprocess.run([agent, *args], env=env, cwd=project, capture_output=True,
                                    stdin=subprocess.DEVNULL, timeout=45)
            check(result.returncode == 0, f"fixture failed at {args[0]} with {result.returncode}")
        path, = (home/"projects").glob("*/journal.db")
        with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
            executions, = db.execute("SELECT COUNT(*) FROM events WHERE kind='tool.started'").fetchone()
            check(executions == 0, "truncated call must not execute")
    return dict(binary=digest(agent), render_status=fixture.status, paired=True, started=executions,
                projected=fixture.placeholder)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--port", required=True, type=int)
    args = parser.parse_args()
    version = json.loads(upstream(args.port, "GET", "/props"))["build_info"]
    before, after = [probe(f.resolve(strict=True), args.port) for f in (args.base, args.candidate)]
    print(json.dumps(dict(server=version, mode="scripted stream, live /apply-template",
                          before=before, after=after)))
    check(after["render_status"] == 200 and after["projected"], "regression")
