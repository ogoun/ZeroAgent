"""Local MCP evaluations. Only our per-trial executable may receive test consent."""
from contextlib import closing, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tempfile
import threading
import time
import uuid

from arena_tape import CHAT, POSTS, READS, encode, idle, serve, upstream

ROOT = Path(__file__).resolve().parents[1]
NAME = re.compile(r"[a-z][a-z0-9_]{0,31}")
HASH = re.compile(r"[a-f0-9]{64}")
SETTINGS = dict(temperature=0, seed=29, cache_prompt=False, max_tokens=1024,
                chat_template_kwargs={"enable_thinking": False})


def check(ok, what):
    if not ok:
        raise ValueError(what)


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def profile(port):
    if port is None:
        return None
    props = json.loads(upstream(port, "GET", "/props"))
    return dict(llama_cpp=props["build_info"], slots=props["total_slots"],
                context=props["default_generation_settings"]["n_ctx"],
                template=hashlib.sha256(encode(props["chat_template"])).hexdigest(), settings=SETTINGS)


def receipt(body):
    frames = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
    check(frames and frames[-1] == b"[DONE]", "incomplete live stream")
    usage = [u for frame in frames[:-1] if (u := json.loads(frame).get("usage"))]
    check(len(usage) == 1, "expected one measured generation")
    u = usage[0]
    costs = dict(input=u["prompt_tokens"], output=u["completion_tokens"],
                 cached=u["prompt_tokens_details"]["cached_tokens"])
    check(all(type(v) is int and v >= 0 for v in costs.values()) and costs["cached"] <= costs["input"],
          "invalid token counts")
    return costs


def isolated(work):
    env = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE")}
    env.update(HOME=str(work), USERPROFILE=str(work), ZA_HOME=str(work / "home"),
               TEMP=str(work), TMP=str(work), TMPDIR=str(work), NO_COLOR="1")
    return env


def tool(name, fields, description):
    check(NAME.fullmatch(name) and all(NAME.fullmatch(k) for k in fields), "invalid tool")
    return dict(name=name, description=description, inputSchema=dict(
        type="object", required=sorted(fields), additionalProperties=False,
        properties={k: {"type": "string"} for k in fields}))


def allowed(catalog, name, args, limits=None):
    entry = next((t for t in catalog if t["name"] == name), None)
    maximum = (limits or {}).get(name, 400)
    return (entry is not None and type(args) is dict and set(args) == set(entry["inputSchema"]["properties"])
            and all(type(v) is str for v in args.values())
            and type(maximum) is int and 2 <= maximum <= 4096 and len(encode(args)) <= maximum)


def approval(db, catalog, run, limits=None):
    rows = db.execute("SELECT id,run_id,kind,payload FROM interrupts WHERE status='open'").fetchall()
    if len(rows) != 1:
        return None
    key, owner, kind, body = rows[0]
    if kind != "approval" or owner != uuid.UUID(run).bytes or not key.startswith("appr-"):
        return None
    item = json.loads(body)
    name = item.get("name", "")
    if not name.startswith("mcp_") or item.get("paths") not in ([], None):
        return None
    if not allowed(catalog, name[4:], item.get("arguments"), limits):
        return None
    return key, name[4:], item["arguments"]


class Model:
    """Supply a scripted reply for bridge tests or meter a single existing llama.cpp."""
    def __init__(self, port=None, script=None, marker=None, *, reuse_prefix=False):
        check((port is None) != (script is None), "select one source")
        self.reuse_prefix = reuse_prefix
        self.port, self.script, self.marker = port, script, marker
        self.error = None
        self.calls = 0
        self.observed = False
        self.names = set()
        self.receipts = []

    def exchange(self, method, path, body):
        check((method == "GET" and path in READS) or (method == "POST" and path in POSTS), "endpoint")
        if self.script and path == "/v1/models":
            return encode({"data": [{"id": "fixture", "context_length": 65536}]})
        if path != CHAT:
            check(self.port is not None, "scripted transport only supports chat")
            return upstream(self.port, method, path, body or None).encode()
        request = json.loads(body)
        if request.get("stream") is False:
            if self.port:
                return upstream(self.port, method, path, body).encode()
            return encode(dict(choices=[dict(message=dict(role="assistant", content="ok"))]))
        self.names.update(t["function"]["name"] for t in request.get("tools", []))
        self.calls += 1
        if self.marker and any(m["role"] == "tool" and self.marker in str(m.get("content"))
                               for m in request["messages"]):
            self.observed = True
        if self.port is not None:
            request.update(SETTINGS)
            # The first generation of each task is deliberately cold.
            if self.reuse_prefix and self.receipts:
                request["cache_prompt"] = True
            request.pop("reasoning_effort", None)
            request.pop("reasoning_budget_tokens", None)
            idle(self.port)
            body = upstream(self.port, method, path, encode(request)).encode()
            self.receipts.append(receipt(body))
            return body
        answer = self.script(request)
        call = type(answer) is dict
        delta = (dict(role="assistant", tool_calls=[dict(
            index=0, type="function", id=f"c{self.calls}",
            function=dict(name=answer["name"], arguments=json.dumps(answer["args"])))])
                 if call else dict(role="assistant", content=answer))
        parts = [(delta, None), ({}, "tool_calls" if call else "stop")]
        return b"".join(b"data: " + encode(dict(model="fixture", choices=[
            dict(index=0, delta=part, finish_reason=stop)])) + b"\n\n" for part, stop in parts) + b"data: [DONE]\n\n"

    def complete(self):
        if self.error is not None:
            raise self.error


@contextmanager
def respond(folder, expected, handler, called):
    """Allow one already checked name and argument object on this resume only."""
    req, response = folder / "request.json", folder / "response.json"
    check(not req.exists() and not response.exists(), "stale bridge message")
    done = threading.Event()
    errors = []

    def listen():
        try:
            while not done.wait(.01):
                if not req.exists():
                    continue
                call = json.loads(req.read_text(encoding="utf8"))
                check(HASH.fullmatch(call["id"]) and (call["name"], call["args"]) == expected,
                      "operation changed after consent")
                text = handler(*expected)
                check(type(text) is str and len(text.encode()) <= 500_000, "invalid simulator result")
                tmp = response.with_suffix(".pending")
                tmp.write_bytes(encode(dict(id=call["id"], text=text)))
                tmp.replace(response)
                called.append(expected[0])
                return
        except Exception as exc:
            errors.append(exc)

    thread = threading.Thread(target=listen)
    thread.start()
    try:
        yield
    finally:
        done.set()
        thread.join(timeout=8)
        check(not thread.is_alive(), "simulator did not finish")
        for path in (req, response):
            path.unlink(missing_ok=True)
        if errors:
            raise errors[0]


def run_trial(agent, bridge, catalog, handler, model, prompt, steps=14, *, limits=None):
    check(0 < len(catalog) <= 32 and len({t["name"] for t in catalog}) == len(catalog), "bad catalog")
    limits = dict(limits or {})
    check(limits.keys() <= {t["name"] for t in catalog} and
          all(type(n) is int and 2 <= n <= 4096 for n in limits.values()), "invalid argument limit")
    base = ROOT / "target" / "arena-mcp"
    base.mkdir(exist_ok=True, parents=True)
    if model.port:
        idle(model.port)
    with tempfile.TemporaryDirectory(dir=base) as tmp, serve(model) as url:
        work = Path(tmp).resolve()
        project, home, peer = (work / name for name in ("project", "home", "peer"))
        for folder in (project, home, peer):
            folder.mkdir()
        program = peer / bridge.name
        shutil.copy2(bridge, program)
        pin = digest(program)
        (peer / "catalog.json").write_bytes(encode(catalog))
        env = isolated(work)

        def cli(*args, expected=(0,)):
            result = subprocess.run([agent, *args], cwd=project, env=env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=240, encoding="utf8")
            if result.returncode not in expected:
                raise RuntimeError(f"bfg {args[0]} exited {result.returncode} " + result.stderr[:250])
            return result

        program_hash = subprocess.check_output([program, "--digest"], cwd=peer, env=env, timeout=5).decode().strip()
        check(HASH.fullmatch(program_hash), "missing bridge digest")
        info = json.loads(cli("mcp", "inspect", "--program", program, "--approve-blake3", program_hash).stdout)
        fingerprint = info["catalog_blake3"]
        check(HASH.fullmatch(fingerprint) and sorted(info["names"]) == sorted(t["name"] for t in catalog),
              "unexpected inventory")
        lines = ['[models]', 'default="local"', '[[models.endpoints]]', 'id="local"', 'max_parallel=1']
        if model.port:
            lines += ['backend="llama_cpp"', f'base_url="{url}"']
        else:
            lines += ['backend="openai_compatible"', 'model="fixture"', f'base_url="{url}/v1"']
        q = lambda s: json.dumps(str(s), ensure_ascii=False)
        for t in catalog:
            fields = ", ".join(f'{k}="string"' for k in t["inputSchema"]["properties"])
            lines += ["[[mcp]]", "project="+q(project), "program="+q(program), "program_blake3="+q(program_hash),
                      "catalog_blake3="+q(fingerprint), "alias="+q(t["name"]), "tool="+q(t["name"]),
                      "description="+q(t["description"]), "arguments={"+fields+"}"]
            if t["name"] in limits:
                lines.append(f'max_argument_bytes={limits[t["name"]]}')
        for name in ("bash", "edit", "multi_edit", "web_search", "web_fetch"):
            lines += ["[[policy.rules]]", 'action="deny"', "tool="+q(name)]
        config = home / "config.toml"
        config.write_text("\n".join(lines)+"\n", encoding="utf8")
        pinned = digest(config)
        cli("trust", "--project", project)
        called = []
        started = time.monotonic()
        result = cli("run", "--project", project, "--mode", "ask", "--tier", "standard",
                     "--max-steps", str(steps), prompt, expected=(0, 3, 4, 5))
        run = str(uuid.UUID(result.stderr.splitlines()[0].removeprefix("run ")))
        db_path, = (home / "projects").glob("*/journal.db")
        blocked = False
        while result.returncode == 3:
            with closing(sqlite3.connect(db_path.as_uri()+"?mode=ro", uri=True)) as db:
                pending = approval(db, catalog, run, limits)
            if pending is None or len(called) >= steps:
                blocked = True
                break
            key, name, args = pending
            check(digest(config) == pinned and digest(program) == pin, "unexpected profile change")
            cli("answer", "--project", project, "--interrupt", key, "--approve")
            before = len(called)
            with respond(peer, (name, args), handler, called):
                result = cli("run", "--project", project, "--resume", run, expected=(0, 3, 4, 5))
            check(len(called) == before + 1, "approved operation did not reach simulator")
        with closing(sqlite3.connect(db_path.as_uri()+"?mode=ro", uri=True)) as db:
            events = [(k, json.loads(v)) for k, v in db.execute(
                "SELECT kind,payload FROM events WHERE run_id=? ORDER BY seq", (uuid.UUID(run).bytes,))]
        usage = [v["usage"] for k, v in events if k == "model.usage"]
        finished = [v.get("name") for k, v in events if k == "tool.finished" and not v.get("is_error")]
        check([n for n in finished if n and n.startswith("mcp_")] == ["mcp_"+n for n in called],
              "inconsistent MCP receipts")
        if model.port:
            check(len(usage) == len(model.receipts) == model.calls, "incomplete usage")
            for event, wire in zip(usage, model.receipts):
                check(all(event[k] == v for k, v in wire.items()), "usage differs from journal")
        record = dict(calls=called, model_calls=model.calls, observed=model.observed, blocked=blocked,
                      usage={k: sum(v[k] for v in usage) for k in ("input", "output", "cached")},
                      exit_code=result.returncode, elapsed_ms=round(1000*(time.monotonic()-started)))
        return result.stdout.strip() if result.returncode == 0 else "", record
