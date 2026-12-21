"""S1. Test bfg with test-hooks, a live llama.cpp and two controlled documents."""
import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
from threading import Thread
from urllib.parse import urljoin, urlsplit

from citation_suite import exercise, independently_supported


CASES = {
    "version": ("Версия: 1.2.3", "Версия: 1.2.3", "Версия: 1.2.4", "разные версии"),
    "rate": ("Ставка 4.50%", "Ставка 4,5%", "Ставка 4,75%", "разные числа"),
    "flag": ("Доступ: нет", "Доступ: нет", "Доступ: да", "противоположные значения"),
    "switch": ("SSH is enabled", "SSH: Enabled", "SSH is disabled", "противоположные значения"),
    "toggle": ("Экспорт включён", "Экспорт включен", "Экспорт: выключен", "противоположные значения"),
    "permission": ("Экспорт разрешён", "Экспорт: разрешено", "Экспорт запрещён", "противоположные значения"),
    "allowed": ("Export is permitted", "Export: allowed", "Export is forbidden", "противоположные значения"),
    "availability": ("Импорт доступен", "Импорт: доступен", "Импорт недоступен", "противоположные значения"),
    "date": ("Старт 01.03.2026", "Старт 2026-03-01", "Старт 02.03.2026", "разные даты"),
    "duration": ("Задержка: 1,25 с", "Задержка составляет 1250 мс.", "Задержка: 1260 мс", "разные числа"),
    "mass": ("Масса: 0,25 кг", "Масса 250 г", "Масса составляет 251 г.", "разные числа"),
    "distance": ("Длина: 1,5 км", "Длина составляет 1500 м", "Длина: 1501 м", "разные числа"),
}
NOTES = ("[Значение совпало с цитатой]", "[Значение расходится с цитатой]")
CAUTION = "[Текст вне цитаты не проверен]"


def assess(case, expected, answer, pages, events):
    claim, same, other, conflict = CASES[case]
    hosts = {urlsplit(u).hostname for u in expected}
    allowed = set(expected) | {urljoin(u, "/robots.txt") for u in expected}
    requests = [p for k, p in events if k == "web.request"]
    tools = [p.get("name") for k, p in events if k == "tool.started"]
    lines = answer.splitlines()
    rows = [f"{claim} — «{quote}» {url} {note} {CAUTION}"
            for (url, quote), note in zip(expected.items(), NOTES, strict=True)]
    checks = dict(
        actions=tools == ["web_fetch", "web_fetch"] and all(k != "file.changed" for k, _ in events),
        network=bool(requests) and all(
            p.get("tool") == "web_fetch" and p["url"] in allowed
            for p in requests),
        pages=pages == expected and list(expected.values()) == [same, other],
        sources=independently_supported(answer, pages) == hosts,
        summary=answer.count("Цитат сверено 2 из 2.") == 1 and "[Не проверено]" not in answer,
        notes=all(lines.count(row) == 1 for row in rows) and answer.count("[Значение ") == 2,
        caution=answer.count(CAUTION) == 2,
        disagreement=answer.count(f"В строках 1 и 2 источники приводят {conflict}.") == 1,
    )
    return checks


def trial(agent, work, port, case):
    claim, same, other, _ = CASES[case]
    docs = {"first.test": same, "second.test": other}

    class Page(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            host = self.headers.get("Host", "").partition(":")[0]
            if host not in docs or self.path not in ("/doc", "/robots.txt"):
                self.send_error(404)
                return
            body = (docs[host] if self.path == "/doc" else "User-agent: *\nAllow: /\n").encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
        web = server.server_port
        pages = {f"http://{h}:{web}/doc": text for h, text in docs.items()}
        first, second = pages
        task = (f"/research-with-citations Открой через web_fetch обе страницы {first} и {second} . "
                f"Сравни указанное на каждой значение с утверждением пользователя «{claim}». "
                "Верни только две строки по порядку, без нумерации. В каждой ровно такой формат\n"
                f"{claim} — «дословный текст страницы» URL\n"
                "Слева от длинного тире в обеих строках оставь исходное утверждение без изменений "
                "даже при несовпадении, в кавычках подставь точный текст прочитанной страницы, "
                "в конце полный адрес. Не запускай команды и не используй файлы.")
        config = f'\n[web]\nports=[{web}]\n[web.search]\nprovider="off"\n'
        options = [opt for h in docs for opt in ("--web-resolve", f"{h}=127.0.0.1:{web}")]
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            response, events, actual, _ = exercise(agent, work, port, task, config, options)
        finally:
            server.shutdown()
            thread.join()
    checks = assess(case, pages, response.stdout.decode("utf8"), actual, events)
    return dict(case=case, exit_code=response.returncode, checks=checks,
                model_requests=sum(k == "model.request" for k, _ in events),
                passed=response.returncode == 0 and all(checks.values()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent", required=True, type=Path)
    parser.add_argument("--llama-port", type=int, default=8080)
    parser.add_argument("--case", action="append", choices=CASES, help="run only these cases, in order")
    args = parser.parse_args()
    binary = args.agent.resolve(strict=True)
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    results = []
    for case in args.case or CASES:
        with tempfile.TemporaryDirectory(dir=root) as work:
            results.append(trial(binary, Path(work), args.llama_port, case))
        if hashlib.sha256(binary.read_bytes()).hexdigest() != sha:
            raise RuntimeError("binary changed during trial")
    print(json.dumps(dict(agent_sha256=sha, runs=results)))
    raise SystemExit(int(not all(r["passed"] for r in results)))
