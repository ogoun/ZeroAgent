"""Private inference tapes for generated, synthetic arena fixtures only."""
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from threading import Thread

from arena_metrics import unique, require


def encode(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"),
                      allow_nan=False).encode()


def digest(value):
    return hashlib.sha256(encode(value)).hexdigest()


def upstream(port, method, path, body=None):
    """Fixed local upstream. Never copy inbound headers or follow redirects."""
    conn = HTTPConnection("127.0.0.1", port, timeout=110)
    try:
        conn.request(method, path, body, {"Content-Type": "application/json"})
        response = conn.getresponse()
        raw = response.read(32 * 1024**2 + 1)
        if response.status != 200 or len(raw) > 32 * 1024**2:
            raise RuntimeError(f"llama.cpp HTTP {response.status} or excessive response size")
        return raw.decode("utf-8")
    finally:
        conn.close()


def idle(port):
    # Never archive slots: the previous user's input may still be there.
    slots = json.loads(upstream(port, "GET", "/slots"))
    if len(slots) != 1 or slots[0]["is_processing"] is not False:
        raise RuntimeError("expected one idle inference slot")


CHAT = "/v1/chat/completions"
READS = {"/props", "/v1/models", "/health"}
POSTS = {CHAT, "/tokenize", "/apply-template"}


class Tape:
    """A miss terminates replay. There is deliberately no fallback upstream."""

    def __init__(self, key, seed, *, port=None, events=None):
        require((events is None) != (port is None))
        self.key, self.seed, self.port = key, seed, port
        self.events = [] if events is None else events
        self.index = self.calls = 0
        self.error = None

    def exchange(self, method, path, body):
        require((method == "GET" and path in READS and not body) or
                (method == "POST" and path in POSTS and body))
        request = json.loads(body, object_pairs_hook=unique) if body else None
        if path == CHAT:
            require(request["stream"] is True)
            self.calls += 1
        spec = dict(key=self.key, method=method, path=path, seed=self.seed, request=request)
        if self.port is None:
            if self.index >= len(self.events) or digest(self.events[self.index]["spec"]) != digest(spec):
                raise ValueError(f"request mismatch at event {self.index} ({path})")
            value = self.events[self.index]["reply"]
        else:
            if path == CHAT:
                idle(self.port)
                body = json.dumps({**request, "seed": self.seed}, ensure_ascii=False,
                                  allow_nan=False).encode()
            value = upstream(self.port, method, path, body or None)
            self.events.append(dict(spec=spec, reply=value))
        self.index += 1
        return value.encode("utf-8")

    def complete(self):
        if self.error:
            raise self.error
        if self.index != len(self.events) or not self.calls:
            raise ValueError("unconsumed tape or no inference")


@contextmanager
def serve(tape):
    class Handler(BaseHTTPRequestHandler):
        timeout = 5

        def log_message(self, *args):
            pass

        def do_GET(self):
            try:
                require(self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}")
                require(not any(h in self.headers for h in
                                ("Authorization", "Transfer-Encoding", "Cookie", "Origin")))
                n = int(self.headers.get("Content-Length", "0"))
                require(0 <= n <= 8 * 1024**2)
                body = self.rfile.read(n)
                # Private trials start with a clean client profile. Never load a KV
                # snapshot from the shared server, or write one to its filesystem.
                if self.command == "POST" and self.path in (
                        "/slots/0?action=restore", "/slots/0?action=save"):
                    self.send_error(404)
                    return
                reply = tape.exchange(self.command, self.path, body)
            except Exception as error:
                tape.error = error
                self.send_error(400)
                return
            try:
                self.send_response(200)
                mime = "text/event-stream" if self.path == CHAT else "application/json"
                self.send_header("Content-Type", mime)
                self.send_header("Content-Length", str(len(reply)))
                self.end_headers()
                self.wfile.write(reply)
            except ConnectionError:
                if self.path != CHAT or not getattr(tape, "allow_cancelled_connection", False):
                    raise
                tape.allow_cancelled_connection = False

        do_POST = do_GET

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, kwargs=dict(poll_interval=.025))
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            thread.join()
            tape.complete()
