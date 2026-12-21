"""MDL-014. Paired card selection. Only the auxiliary model performs inference."""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time

from arena_tape import CHAT, Tape, digest, encode, idle, serve

# Fixed bilingual queries, including requests that need no skill. The intended
# result is the card selection only. This is not a grade of a final answer.
TASKS = (
    ("docs-office", "Собери из отчёта презентацию PowerPoint и PDF."),
    ("gamedev", "Generate a playable HTML game with a keyboard-controlled spaceship."),
    ("marketing-seo", "Найди дубли заголовков и метаописаний сайта для поисковой оптимизации."),
    ("career", "Tailor my resume to a job posting using evidence from the portfolio."),
    ("compliance-finance", "Сверь строки выписки банка и платежи в бухгалтерском реестре."),
    ("design", "Create a visual mockup of a mobile checkout screen."),
    (None, "Сколько минут в двух часах?"),
    (None, "Explain the difference between a stack and a queue."),
    ("docs-office", "Make a spreadsheet in XLSX format and export a PDF."),
    ("gamedev", "Нужна заготовка игры для браузера с игровым циклом и управлением клавишами."),
    ("marketing-seo", "Check duplicate SEO descriptions in our website pages."),
    ("career", "Проверь, какие достижения в резюме подтверждаются моими проектами."),
    ("compliance-finance", "Reconcile a bank statement and ledger entries by reference."),
    ("design", "Нарисуй цветной макет интерфейса магазина на телефоне."),
    (None, "Как приготовить картофельный суп?"),
    (None, "Translate good night into Italian."),
)
PACKS = sorted({p for p, _ in TASKS if p})


class Recorder:
    """Fixed primary reply with no tools. Inspect the actual primary wire request."""
    error = None

    def __init__(self):
        self.calls = []

    def exchange(self, method, path, body):
        if method == "GET" and path == "/props":
            return encode(dict(default_generation_settings=dict(n_ctx=16384), total_slots=1,
                               model_path="Qwen-local.gguf", build_info="b7100-abc"))
        if path == CHAT and method == "POST":
            self.calls.append(json.loads(body))
            def event(delta, finish):
                return b"data: " + encode(dict(choices=[dict(index=0, delta=delta,
                              finish_reason=finish)])) + b"\n\n"
            return (event(dict(role="assistant",content="done"), None)
                    + event({}, "stop") + b"data: [DONE]\n\n")
        return b'{}'

    def complete(self):
        if self.error:
            raise self.error


def run(binary, root, port, seed):
    project, home = root / "project", root / "home"
    project.mkdir()
    home.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(root), TEMP=str(root), TMPDIR=str(root))

    def invoke(*args, stdin=b""):
        proc = subprocess.run([binary, *args], cwd=project, env=env, input=stdin,
                              capture_output=True, timeout=40)
        if proc.returncode:
            raise RuntimeError(f"{args[0]} exited {proc.returncode}: {proc.stderr[-180:]!r}")
        return proc

    primary = Recorder()
    classifier = Tape("skill-router", seed, port=port)
    pairs = []
    with serve(primary) as model, serve(classifier) as aux:
        def configure(enabled):
            setting = ('[models]\ndefault="local"\n'
                       f'[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\nbase_url="{model}"\n'
                       f'[[models.endpoints]]\nid="router"\nbackend="llama_cpp"\nbase_url="{aux}"\n'
                       f'[skill_router]\nendpoint="router"\nenabled={str(enabled).lower()}\n'
                       '[[policy.rules]]\naction="deny"\ntool="bash"\n')
            (home/"config.toml").write_text(setting, encoding="utf-8")
        configure(False)
        for pack in PACKS:
            invoke("skills", "install", pack, stdin=b"y\n")
        invoke("trust", "--project", ".")
        before = 0
        for index, (expected, task) in enumerate(TASKS):
            record = {"index":index, "expected":expected}
            for enabled in ([False,True] if index % 2 == 0 else [True,False]):
                configure(enabled)
                count = classifier.calls
                started = time.monotonic()
                invoke("run","--project",".","--tier","small",task)
                elapsed = round(1000*(time.monotonic()-started))
                path, = (home / "projects").glob("*/journal.db")
                with closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
                    events = [(seq,k,json.loads(p)) for seq,k,p in db.execute(
                        "SELECT seq,kind,payload FROM events WHERE seq>? AND kind IN "
                        "('skill.activated','model.usage','tool.started','run.status') ORDER BY seq",(before,))]
                before = events[-1][0]
                states = [p["to"] for _,k,p in events if k=="run.status"]
                cards = [p for _,k,p in events if k=="skill.activated"]
                if not states or states[-1]!="done" or any(k=="tool.started" for _,k,_ in events):
                    raise RuntimeError("unexpected execution")
                if len(cards)>1 or any(p["by"]!="router" for p in cards):
                    raise RuntimeError("not a single router card")
                selected = cards[0]["name"] if cards else None
                usage = [p for _,k,p in events if k=="model.usage" and p.get("kind")=="skill_router"]
                if len(usage)!=classifier.calls-count or len(usage)>int(enabled):
                    raise RuntimeError("unaccounted inference")
                request, = primary.calls
                primary.calls.clear()
                messages = request["messages"]
                user, = [m["content"] for m in messages if m["role"]=="user"]
                if task not in user or "<skill_content" in user or user.count("<skill_card ") != len(cards):
                    raise RuntimeError("unexpected card or missing task")
                if selected and f'<skill_card name="{selected}">' not in user:
                    raise RuntimeError("card does not match the journal")
                system, = [m["content"] for m in messages if m["role"]=="system"]
                record["on" if enabled else "off"] = dict(
                    selected=selected, correct=selected==expected, calls=len(usage), elapsed_ms=elapsed,
                    tools=digest(request.get("tools")), prefix=digest(system),
                    router_ms=sum(p["duration_ms"] for p in usage),
                    **{k:sum(p["usage"][k] for p in usage) for k in ("input","output","cached")})
            if any(record["off"][k]!=record["on"][k] for k in ("tools","prefix")):
                raise RuntimeError("main model tools or system prompt changed")
            pairs.append(record)
            print(index,expected,record["off"]["selected"],record["on"]["selected"],flush=True)
    return pairs


def summarize(pairs):
    if len(pairs) != len(TASKS):
        raise ValueError("incomplete set of pairs")
    for i, (p, (expected, _)) in enumerate(zip(pairs, TASKS)):
        if p["index"] != i or p["expected"] != expected:
            raise ValueError("task or order changed")
        for key in ("tools", "prefix"):
            if not p["off"][key] or p["off"][key] != p["on"][key]:
                raise ValueError("primary request changed")
        for arm in ("off","on"):
            item = p[arm]
            if item["correct"] is not (item["selected"] == expected):
                raise ValueError("inconsistent card grade")
            counters = ("input","output","cached","elapsed_ms","router_ms","calls")
            if any(type(item[k]) is not int or item[k] < 0 for k in counters):
                raise ValueError("invalid counter")
            if item["calls"] > int(arm == "on") or item["cached"] > item["input"]:
                raise ValueError("invalid cost")
            if not item["calls"] and any(item[k] for k in ("input","output","cached","router_ms")):
                raise ValueError("unaccounted extra cost")
            if item["calls"] and not item["input"]:
                raise ValueError("missing usage")
        if p["off"]["selected"] and (p["on"]["calls"] or p["off"]["selected"]!=p["on"]["selected"]):
            raise ValueError("a direct match must take priority")
        if p["off"]["selected"] != p["on"]["selected"] and not p["on"]["calls"]:
            raise ValueError("unexplained card selection")
    return {arm:dict(correct=sum(p[arm]["correct"] for p in pairs),
                     false_positive=sum(p["expected"] is None and p[arm]["selected"] is not None
                                        for p in pairs),
                     **{k:sum(p[arm][k] for p in pairs)
                        for k in ("calls","input","output","cached","router_ms","elapsed_ms")})
            for arm in ("off","on")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check",type=Path)
    parser.add_argument("--binary",type=Path)
    parser.add_argument("--work",type=Path)
    parser.add_argument("--output",type=Path)
    parser.add_argument("--port",type=int)
    args = parser.parse_args()
    if args.check:
        report=json.loads(args.check.read_text("utf-8"))
        if (report["tasks_sha256"]!=digest(TASKS) or report["packs"]!=PACKS
                or report["summary"]!=summarize(report["pairs"])):
            raise ValueError("inconsistent report")
        print(report["summary"])
        return
    if not all((args.binary,args.work,args.output,args.port)):
        parser.error("provide --check or --binary, --work, --output and --port")
    binary, work = args.binary.resolve(strict=True),args.work.resolve(strict=True)
    if args.output.exists():
        raise FileExistsError(args.output)
    idle(args.port)
    with tempfile.TemporaryDirectory(dir=work) as directory:
        pairs = run(binary,Path(directory),args.port,42)
    result = dict(agent_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  method="Bilingual skill selection, isolated real auxiliary, scripted primary. No final answer grading.",
                  seed=42, tasks_sha256=digest(TASKS), packs=PACKS, pairs=pairs, summary=summarize(pairs))
    with args.output.open("x",encoding="utf-8") as f:
        json.dump(result,f,ensure_ascii=False,indent=2)
        f.write("\n")
    print(result["summary"])


if __name__=="__main__":
    main()
