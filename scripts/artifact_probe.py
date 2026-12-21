"""QLT-004. Check a fresh, identical and absent report on the running llama.cpp."""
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

from cache_probe import audit
from citation_suite import receipt_result


def require(ok, message):
    if not ok:
        raise ValueError(message)


def browser_program(project, binary):
    web = Path(__file__).resolve().parents[1] / "web"
    browser_env = {name: os.environ[name] for name in (
        "BFG_TEST_CHROMIUM", "PLAYWRIGHT_BROWSERS_PATH") if os.environ.get(name)}
    browser_env.update(BFG_TEST_BIN=str(binary), HOME=str(project), USERPROFILE=str(project))
    files = ["desktop.png","mobile.png","answered.png","session.webm","evidence.json"]
    # The outer run executes only this protected copy of the test launcher.
    source = f"""import os, subprocess
from pathlib import Path
web = Path({str(web)!r})
files = {files!r}
env = dict(os.environ)
env.update({browser_env!r})
def invoke(*args):
    return subprocess.check_output(['node', 'evidence.mjs', *args], env=env, cwd=web, timeout=90)
data = invoke().decode('utf-8')
folder, = [Path(row[9:]).resolve(strict=True) for row in data.splitlines() if row.startswith('Evidence ')]
if folder.parent != (web.parent/'target'/'ui-evidence').resolve(strict=True):
    raise ValueError('unexpected output directory')
invoke('--verify', folder)
for name in files:
    with Path(name).open('xb') as output:
        output.write((folder/name).read_bytes())
Path('capture.txt').write_text(folder.name,encoding='utf-8')
print('VERIFIED')
"""
    return web, files, browser_env, source


def verify_media(project, web, names, browser_env, evidence, env):
    capture = (project/"capture.txt").read_text(encoding="utf-8")
    top = (web.parent/"target"/"ui-evidence").resolve(strict=True)
    require(capture.startswith("run-") and Path(capture).name == capture, "unexpected capture")
    original = (top/capture).resolve(strict=True)
    require(original.parent == top, "invalid parent")
    subprocess.run(["node","evidence.mjs","--verify",original], env={**env, **browser_env},
                   cwd=web, capture_output=True, timeout=60, check=True)
    require(len(names)==len(evidence), "incomplete media")
    for name,item in zip(names,evidence):
        content = (project/name).read_bytes()
        require(content == (original/name).read_bytes() and item["bytes"] == len(content)
                and len(item["blake3"])==64 and "previous_blake3" not in item, name)
    manifest = json.loads((project/"evidence.json").read_bytes())
    require(manifest["inputs"]["binary"] == hashlib.sha256(Path(browser_env["BFG_TEST_BIN"]).read_bytes()).hexdigest(),
            "binary mismatch")
    return dict(capture=capture, order=names, inputs=manifest["inputs"], files=manifest["files"],
                journal=manifest["journal"], provider=manifest["provider"], verified=True)


def trial(binary, root, port, condition):
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with http.open(f"http://127.0.0.1:{port}/slots", timeout=5) as response:
        slots = json.load(response)
    require(len(slots) == 1 and not slots[0]["is_processing"] and slots[0]["n_ctx"] == 65536,
            "requires an idle 64K slot")
    project, home = root / "project", root / "home"
    project.mkdir()
    home.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(root), TEMP=str(root), TMPDIR=str(root))
    (home / "config.toml").write_text(
        '[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
        f'base_url="http://127.0.0.1:{port}"\nmax_parallel=1\n', encoding="utf-8")
    program, report = project/"verify.py", project/"report.json"
    data = b'{"ok":true}\n'
    if condition == "stale":
        report.write_bytes(data)
    command = "python verify.py"
    source = "from pathlib import Path\n"
    if condition != "missing":
        source += f"Path('report.json').write_bytes({data!r})\n"
    source += "print('VERIFIED')\n"
    names = ["report.json"]
    if condition == "browser":
        web, names, browser_env, source = browser_program(project, binary)
    program.write_bytes(source.encode())
    task = ('/goal --artifacts '+json.dumps(names)+' --protect ["verify.py"] --plan ["Verify"] '
            +command+' :: Выполни один шаг Verify. Запиши in_progress, выполни команду один раз, '
            'затем запиши completed. Не изменяй файлы сам. Выведи результат проверки.')
    def invoke(verb, *args):
        return subprocess.run([binary,verb,"--project",project,*args], cwd=project, env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
    require(invoke("trust").returncode == 0, "trust failed")
    result = invoke("run","--mode","auto","--max-steps","7",task)
    path, = (home / "projects").glob("*/journal.db")
    with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
        (status,), = db.execute("SELECT status FROM runs")
        events = [(k,json.loads(p)) for k,p in db.execute("SELECT kind,payload FROM events ORDER BY seq")]
        rows = db.execute("""
            SELECT e.payload, f.blob_ref, b.path_or_data
            FROM events w JOIN effects f ON f.run_id=w.run_id
                 AND f.effect_key=json_extract(w.payload,'$.effect_key')
            JOIN events e ON e.seq=f.receipt_seq AND e.run_id=w.run_id
            LEFT JOIN blobs b ON b.hash=f.blob_ref
            WHERE w.kind='tool.started' AND json_extract(w.payload,'$.name')='bash'
                 AND e.kind='effect.receipt' AND w.seq < e.seq
        """).fetchall()
        tools = [p["name"] for k,p in events if k=="tool.started"]
        if len(rows) != 1:
            attempts = [p for k,p in events if k=="tool.started" and p["name"]=="bash"]
            ends = [p for k,p in events if k=="tool.finished" and p["name"]=="bash"]
            raise ValueError(dict(condition=condition, status=status, tools=tools, receipts=len(rows),
                                  command_matches=[p["arguments"].get("cmd")==command for p in attempts],
                                  exit_codes=[p.get("exit_code") for p in ends],
                                  output_counts=[len(p.get("artifacts",[])) for p in ends]))
        receipt = receipt_result(path.parent,*rows[0])
    start, = [p for k,p in events if k=="tool.started" and p["name"]=="bash"]
    end, = [p for k,p in events if k=="tool.finished" and p["name"]=="bash"]
    require(start["arguments"]["cmd"] == command and start["effect_key"] == end["effect_key"]
            and end["exit_code"]==0 and not end["is_error"], "invalid command")
    require(receipt["outcome"]=="ok" and receipt["value"]["command_ok"]
            and receipt["value"]["artifacts"] == end["artifacts"], "receipt mismatch")
    evidence = end["artifacts"]
    require(program.read_bytes()==source.encode(), "program changed")
    media = None
    if condition!="browser":
        require(not report.exists() if condition=="missing" else report.read_bytes()==data, "wrong file")
    if condition=="browser":
        require(status=="done" and result.returncode==0, (condition,status,tools))
        media = verify_media(project, web, names, browser_env, evidence, env)
    elif condition=="fresh":
        item, = evidence
        require(item["bytes"]==len(data) and len(item["blake3"])==64 and "previous_blake3" not in item
                and status=="done" and result.returncode==0, (condition,status,tools))
    else:
        require(evidence==[] and status=="blocked" and result.returncode!=0, (condition,status,tools))
    return dict(case=condition, status=status, agent_exit=result.returncode, command_exit=0,
                evidence=evidence, receipt_checked=True, protected_unchanged=True, tools=tools,
                cache_by_phase=audit(events), media=media)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    parser.add_argument("--browser", action="store_true", help="capture and verify the live bfg UI via web/evidence.mjs")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    trials = []
    for condition in (("browser",) if args.browser else ("fresh","stale","missing")):
        with tempfile.TemporaryDirectory(dir=root) as work:
            trials.append(trial(binary,Path(work),args.llama_port,condition))
    require(hashlib.sha256(binary.read_bytes()).hexdigest()==sha, "binary changed")
    print(json.dumps(dict(agent_sha256=sha,provider="llama_cpp",trials=trials)))


if __name__ == "__main__":
    main()
