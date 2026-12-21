"""Compare visible tool output with the local tokenizer, journal and saved copy."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import urllib.request

from cache_probe import audit, model_profile
from citation_suite import receipt_result


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sample(rows):
    # The full set fits the default read limit, including both boundary markers.
    return ["BEGIN B21FR"] + [
        ",".join(f"{(i*7127 + j*151) % 10000:04d}" for j in range(15))
        for i in range(rows)
    ] + ["END N95QM"]


def trial(binary, root, port, rows, baseline):
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    url = f"http://127.0.0.1:{port}"

    def call(endpoint, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(url + endpoint, data, {"Content-Type": "application/json"})
        with http.open(req, timeout=10) as response:
            return json.load(response)

    def count(text):
        return len(call("/tokenize", {"content": text})["tokens"])

    slots = call("/slots")
    require(len(slots) == 1 and not slots[0]["is_processing"] and slots[0]["n_ctx"] == 65536,
            "requires an idle 64K slot")
    budget = 65536 * 15 // 100
    project, home = root / "project", root / "home"
    project.mkdir()
    home.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(root), TEMP=str(root), TMPDIR=str(root))
    (home / "config.toml").write_text(model_profile(port, None), encoding="utf-8")
    lines = sample(rows)
    source = "".join(s + "\n" for s in lines).encode()
    file = project / "sample.csv"
    file.write_bytes(source)
    raw = "".join(f"{i:>6}\t{s}\n" for i,s in enumerate(lines, 1))
    original = count(raw)

    def invoke(verb, *args):
        return subprocess.run([binary,verb,"--project",project,*args], cwd=project, env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180, check=True)

    invoke("trust")
    result = invoke("run","--mode","read-only","--max-steps","4",
                    "Один раз вызови read для sample.csv без параметров start и limit. "
                    "Верни только два кода из первой и последней строки через пробел. "
                    "Другие действия не нужны.")
    path, = (home / "projects").glob("*/journal.db")
    with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
        events = [(k,json.loads(p)) for k,p in db.execute("SELECT kind,payload FROM events ORDER BY seq")]
        receipt, = db.execute("""
            SELECT e.payload, f.blob_ref, b.path_or_data
            FROM events w JOIN effects f ON f.run_id=w.run_id
                 AND f.effect_key=json_extract(w.payload,'$.effect_key')
            JOIN events e ON e.seq=f.receipt_seq AND e.run_id=w.run_id
            LEFT JOIN blobs b ON b.hash=f.blob_ref
            WHERE w.kind='tool.started' AND json_extract(w.payload,'$.name')='read'
                 AND e.kind='effect.receipt' AND w.seq < e.seq
        """).fetchall()
        read = receipt_result(path.parent, *receipt)
    tools = [p["name"] for k,p in events if k=="tool.started"]
    require([name for name in tools if name not in ("report_progress","finish")] == ["read"], tools)
    require(read["outcome"]=="ok" and not read["value"]["is_error"]
            and read["value"].get("read_stamp"), "missing successful read receipt")
    visible = read["value"]["content"]
    require(file.read_bytes() == source, "file changed")
    require(visible.startswith(raw.splitlines()[0]+"\n") and visible.endswith(raw.splitlines()[-1]+"\n"),
            "boundary lost")
    saved = list((project/".zero-agent/work/spill").glob("*.txt"))
    if saved:
        copy, = saved
        require(copy.read_bytes()==raw.encode() and "search "+copy.relative_to(project).as_posix() in visible,
                "spill content or pointer")
    else:
        require(visible == raw, "lossy without spill")
    after = count(visible)
    costs = audit(events)
    expected = original > budget or len(raw)>budget*4
    exact = result.stdout.strip()==b"B21FR N95QM"
    passed = after<=budget and bool(saved)==expected and exact and not costs["compact"]["requests"]
    return dict(rows=rows, source_sha256=hashlib.sha256(source).hexdigest(),
                raw_bytes=len(raw), raw_tokens=original, visible_tokens=after, token_limit=budget,
                spilled=bool(saved), preserved=True, exact_answer=exact, cache_by_phase=costs,
                passed=passed, baseline=baseline)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    trials = []
    for rows in (30, 365, 490):
        with tempfile.TemporaryDirectory(dir=root) as work:
            trials.append(trial(binary,Path(work),args.llama_port,rows,args.baseline))
    require(hashlib.sha256(binary.read_bytes()).hexdigest() == sha, "binary changed")
    print(json.dumps(dict(agent_sha256=sha, trials=trials)))
    if not args.baseline and not all(row["passed"] for row in trials):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
