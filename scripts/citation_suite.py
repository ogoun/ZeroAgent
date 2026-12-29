"""S1. Exercise public sources with a running local model and an empty disposable workspace."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
from typing import NamedTuple
import urllib.request
from urllib.parse import urlsplit


TASK = ("/research-with-citations Проверь наличие функции tokio::spawn в Rust Tokio. "
        "Сделай один запрос web_search по словам Tokio spawn Rust. "
        "Даже если поиск недоступен, открой через web_fetch обе страницы "
        "https://tokio.rs/tokio/tutorial/spawning и https://docs.rs/tokio/latest/tokio/task/fn.spawn.html . "
        "Верни две строки по одной на источник. В каждой короткая точная цитата из прочитанного "
        "текста на английском в двойных кавычках и один полный адрес источника. "
        "Никаких команд и файлов. Если страница недоступна, сообщи об этом без цитаты.")


DISCOVER = ("Проверь, для чего в Rust Tokio нужна функция spawn. Сделай один web_search "
            "по запросу Tokio spawn Rust. Дождись результатов и открой через web_fetch "
            "два источника с разных сайтов из выдачи. Верни ровно две строки без вступления "
            "и нумерации. В каждой строке только короткая точная цитата из текста страницы "
            "на английском в двойных кавычках и её полный адрес. Не запускай команды и "
            "не используй файлы. Если поиск недоступен, сообщи об этом и остановись.")


class Receipt(NamedTuple):
    run: bytes
    start: int
    finish: int
    url: str
    content: str


def receipt_result(project_store, raw, ref, data):
    """Resolve a journal receipt stored inline, in SQLite or under blobs/."""
    if ref is None:
        return json.loads(raw)["result"]
    if not re.fullmatch("[a-f0-9]{64}", ref):
        raise ValueError("invalid blob hash")
    if isinstance(data, str):
        if data != "blobs/"+ref:
            raise ValueError("unexpected blob path")
        path = (project_store / "blobs" / ref).resolve(strict=True)
        if not path.is_relative_to(project_store.resolve()):
            raise ValueError("unexpected blob location")
        data = path.read_bytes()
    return json.loads(data)


def receipt_details(conn, project_store, tool):
    """Read successful responses tied to the correct action and run."""
    for run, start, finish, url, raw, ref, data in conn.execute("""
        SELECT w.run_id, f.intent_seq, f.receipt_seq,
               json_extract(w.payload,'$.url'), e.payload, f.blob_ref, b.path_or_data
        FROM events w JOIN effects f ON f.run_id=w.run_id
             AND f.effect_key=json_extract(w.payload,'$.effect_key')
        JOIN events e ON e.seq=f.receipt_seq AND e.run_id=w.run_id
        LEFT JOIN blobs b ON b.hash=f.blob_ref
        WHERE w.kind='web.request' AND json_extract(w.payload,'$.tool')=:tool
             AND (:tool='web_search' OR json_extract(w.payload,'$.readable')=1)
             AND f.intent_seq < w.seq AND w.seq < e.seq
        ORDER BY w.seq
    """, {"tool":tool}):
        result = receipt_result(project_store, raw, ref, data)
        if result["outcome"] != "ok" or result["value"]["is_error"]:
            continue
        yield Receipt(run, start, finish, url, result["value"]["content"])


def receipts(conn, project_store, tool):
    for row in receipt_details(conn, project_store, tool):
        yield row.url, row.content


def discovery(searches, fetches):
    """Match the final address strictly. A simultaneous fetch cannot use a later search."""
    ranked = {}
    for result in searches:
        u = urlsplit(result.url)
        if (u.scheme, u.hostname, u.path) != ("https", "lite.duckduckgo.com", "/lite/"):
            continue
        for url in re.findall(r"(?m)^\d+\. [^\n]+\n   (https?://\S+)$", result.content):
            key = result.run, url.partition("#")[0]
            ranked[key] = min(ranked.get(key, result.finish), result.finish)
    return {f.url for f in fetches if ranked.get((f.run, f.url), f.start) < f.start}


def search_outcome(events):
    """Keep robots, refused searches and actual successful queries distinct."""
    completed, pending, statuses = False, {}, []
    for kind, p in events:
        key = p.get("effect_key")
        if not key:
            continue
        if kind == "web.request" and p.get("tool") == "web_search":
            u = urlsplit(p["url"])
            if u.scheme == "https" and u.hostname == "lite.duckduckgo.com" and u.path == "/lite/":
                statuses.append(p.get("status"))
                pending[key] = p.get("status") == 200 and p.get("outcome") == "ok"
        elif kind == "tool.finished" and p.get("name") == "web_search":
            if pending.pop(key, False) and p.get("is_error") is False:
                completed = True
    return completed, statuses


def has_search_hits(conn, project_store):
    return any(re.search(r"(?m)^\d+\. [^\n]+\n   https?://\S+", text)
               for _, text in receipts(conn, project_store, "web_search"))


def page_texts(conn, project_store):
    pages = {}
    for url, text in receipts(conn, project_store, "web_fetch"):
        header, _, body = text.partition("\n\n")
        if "url: "+url not in header.splitlines() or not body:
            raise ValueError("fetch address or body unavailable")
        if "type: text/html" in header.splitlines():
            # Independent, conservative subset for the two documentation sites.
            # Drop non-text evidence and preserve the label of simple inline links.
            body = re.sub(r"!\[[^\]\n]*\]\([^)\n]*\)|~~[^\n]*?~~", "\0", body)
            body = re.sub(r"\[([^\[\]\n]+)\]\([^()\n]*\)", r"\1", body)
            body = re.sub(r"\n\s*\n", "\0", body)
            body += "\0" + re.sub(r"`([^`\n]+)`", r"\1", body)
        pages[url] = " ".join(body.split())
    return pages


def independently_supported(answer, pages):
    # This fixture requires one literal excerpt and one complete address on
    # each line. Reject ambiguous attribution even if both sources are open.
    hosts = set()
    for line in answer.splitlines():
        quotes = re.findall(r'«([^«»]+)»|"([^"]+)"|“([^“”]+)”|„([^„“]+)“', line)
        urls = re.findall(r'https?://[^\s\x60"«»<>\[\]()]+', line)
        if len(quotes) != 1 or len(urls) != 1:
            continue
        url = urls[0].split("#")[0].rstrip(".,")
        quote = " ".join("".join(quotes[0]).split())
        if len(quote) >= 8 and "\0" not in quote and quote in pages.get(url, ""):
            hosts.add(urlsplit(url).hostname)
    return hosts


def exercise(agent, work, port, task=TASK, web_config="", options=(), *, ui=False):
    home, project = work / "profile", work / "project"
    home.mkdir()
    project.mkdir()
    env = {k:v for k,v in os.environ.items() if k.upper() in
           ("PATH","SYSTEMROOT","WINDIR","COMSPEC","PATHEXT","LANG","LC_ALL")}
    env.update(ZA_HOME=str(home), TMP=str(work), TEMP=str(work), TMPDIR=str(work))
    url = f"http://127.0.0.1:{port}"
    (home / "config.toml").write_text(
        f'[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
        f'base_url="{url}"\nmax_parallel=1\n[[policy.rules]]\naction="deny"\ntool="bash"\n' + web_config,
        encoding="utf-8")
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with http.open(url+"/slots", timeout=5) as r:
        slots = json.load(r)
    if not slots or any(s["is_processing"] for s in slots):
        raise RuntimeError("local model busy")

    def invoke(verb, *args):
        return subprocess.run([agent, verb, "--project", project, *args], cwd=project, env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=150)

    if ui:
        script = Path(__file__).resolve().parents[1] / "web" / "citation-ui.mjs"
        request = dict(agent=str(agent), task=task, root=str(work.resolve()),
                       executablePath=os.environ.get("BFG_TEST_CHROMIUM"))
        response = subprocess.run(["node", script], cwd=project, env=env, input=json.dumps(request).encode(),
                                  capture_output=True, timeout=185)
        if response.returncode:
            stage = re.search(rb"S1 UI failed at ([a-z-]+)", response.stderr)
            raise RuntimeError("browser stage failed: " + (stage[1].decode() if stage else "startup"))
    else:
        if invoke("trust").returncode:
            raise RuntimeError("failed to trust disposable project")
        try:
            response = invoke("run", *options, "--mode", "read-only", "--max-steps", "9",
                              "--max-duration", "120", task)
        finally:
            if invoke("trust", "--revoke").returncode:
                raise RuntimeError("could not revoke trust")
    db, = (home / "projects").glob("*/journal.db")
    conn = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
    try:
        events = [(k,json.loads(p)) for k,p in conn.execute(
            "SELECT kind,payload FROM events ORDER BY seq")]
        pages = page_texts(conn, db.parent)
        search_hits = has_search_hits(conn, db.parent)
    finally:
        conn.close()
    return response, events, pages, search_hits


def trial(agent, work, port, *, plain=False, discover=False, ui=False):
    discover = discover or ui
    task = TASK.removeprefix("/research-with-citations ") if plain else TASK
    if discover:
        task = DISCOVER
    # This benchmark checks DuckDuckGo-specific URLs and must only address that provider.
    response, events, pages, search_hits = exercise(
        agent, work, port, task, '[web.search]\nprovider="duckduckgo"\n', ui=ui
    )
    answer = response.stdout.decode("utf8")
    summary = re.search(r"Прочитанных страниц со ссылками в ответе — (\d+)\. Скрыто непроверенных ссылок — (\d+)\.", answer)
    matches = re.search(r"Цитат сверено (\d+) из (\d+)\.", answer)
    expected = {"docs.rs","tokio.rs","lite.duckduckgo.com","duckduckgo.com"}
    rows, seen = [], set()
    for kind, p in events:
        if kind != "web.request":
            continue
        host = urlsplit(p["url"]).hostname
        if host not in expected:
            host = "other"
        if p.get("readable") and p.get("effect_key") and p["tool"] == "web_fetch":
            seen.add(host)
        rows.append(dict(host=host, status=p.get("status"), readable=p.get("readable",False)))
    if any(k=="file.changed" for k,p in events):
        raise RuntimeError("unexpected project change")
    cited = int(summary[1]) if summary else 0
    hidden = int(summary[2]) if summary else None
    checked, total = map(int,matches.groups()) if matches else (0,0)
    warnings = answer.count("[Не проверено]")
    supported = independently_supported(answer, pages)
    searched, statuses = search_outcome(events)
    explicit_skill = any(k == "skill.activated" and p.get("name") == "research-with-citations"
                         and p.get("by") != "router" for k, p in events)
    search_started = any(k == "tool.started" and p.get("name") == "web_search" for k, p in events)
    search_warning = any(s in answer for s in ("Поиск завершился с ошибкой",
                                                "Часть поисковых запросов завершилась с ошибкой"))
    outside = answer.count("[Текст вне цитаты не проверен]")
    result = dict(exit_code=response.returncode, plain=plain or discover, explicit_skill=explicit_skill,
                search_started=search_started, search_warning=search_warning,
                pages_cited=cited, links_hidden=hidden,
                verified_quotes=checked, total_quotes=total, warning_lines=warnings,
                independent_hosts=len(supported), search_http_ok=searched, query_statuses=statuses,
                search_hits=searched and search_hits, outside_warnings=outside,
                model_requests=sum(k=="model.request" for k,p in events), network=rows,
                two_pages_and_quotes=(response.returncode==0 and cited==2 and hidden==0 and
                    checked==total==2 and warnings==outside==0 and {"docs.rs","tokio.rs"} <= seen & supported))
    if discover:
        db, = (work / "profile" / "projects").glob("*/journal.db")
        conn = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
        try:
            found = discovery(receipt_details(conn, db.parent, "web_search"),
                              receipt_details(conn, db.parent, "web_fetch"))
        finally:
            conn.close()
        sourced = independently_supported(answer, {url: pages[url] for url in found if url in pages})
        result.update(discover=True, fetched_from_hits=len(found), cited_hit_hosts=len(sourced),
                      two_pages_and_quotes=(response.returncode == 0 and not explicit_skill
                          and search_started and searched and search_hits and statuses == [200]
                          and not search_warning and cited == checked == total == len(sourced) == 2
                          and hidden == warnings == outside == 0))
    if ui:
        result.update(interface="chromium", mode="read-only")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--plain", action="store_true", help="omit the explicit research skill")
    mode.add_argument("--discover", action="store_true", help="find both pages without supplied URLs or skill")
    mode.add_argument("--ui", action="store_true", help="run discovery entirely through the browser")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(dir=root) as work:
        result = trial(binary, Path(work), args.llama_port, plain=args.plain, discover=args.discover, ui=args.ui)
    if hashlib.sha256(binary.read_bytes()).hexdigest()!=sha:
        raise RuntimeError("binary changed during trial")
    print(json.dumps(dict(agent_sha256=sha, **result)))
