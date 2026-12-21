"""MCP-012. ACP v1 over a real pipe. The model is the only scripted component."""
from contextlib import contextmanager
import json
from pathlib import Path
from threading import Event
import unittest

from arena_mcp import Model
from arena_tape import encode, serve
from project_rpc import BIN, ProjectRpc


class EditorModel(Model):
    def __init__(self):
        super().__init__(script=self.reply, marker="Lime-615")
        self.started, self.release = Event(), Event()
        self.requests = []
        self.allow_cancelled_connection = False

    def reply(self, request):
        self.requests.append(json.dumps(request["messages"], ensure_ascii=False))
        if "wait-for-cancel" in self.requests[-1]:
            self.allow_cancelled_connection = True
            self.started.set()
            self.release.wait(timeout=12)
            return "late message"
        if "attempt-write" in self.requests[-1]:
            if self.calls == 1:
                return dict(name="edit", args=dict(path="read me.md", old="Lime-615", new="changed"))
            return "denied" if "read-only mode" in str(request["messages"][-1]) else "unexpected"
        if self.calls == 1:
            return dict(name="read", args=dict(path="read me.md"))
        if self.calls == 2:
            return "Ответ Lime-615" if self.observed else "no read receipt"
        return f"ok {self.calls}"

    def exchange(self, method, path, body):
        if (method, path) == ("GET", "/props"):
            return encode(dict(default_generation_settings=dict(n_ctx=65536), total_slots=1))
        if (method, path) == ("POST", "/apply-template"):
            return encode(dict(prompt=body.decode()))
        if (method, path) == ("POST", "/tokenize"):
            return encode(dict(tokens=[1, 2, 3]))
        return super().exchange(method, path, body)


class Editor(ProjectRpc):
    def setUp(self):
        super().setUp()
        self.cmd = [BIN, "acp", "--project", self.project]
        self.file.write_bytes(b"Lime-615\n")
        self.model = EditorModel()

    @contextmanager
    def configured(self):
        self.trust()
        with serve(self.model) as url:
            home = Path(self.env["ZA_HOME"])
            (home/"config.toml").write_text(
                '[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
                f'base_url="{url}"\nmax_parallel=1\n', encoding="utf-8")
            with self.server():
                try:
                    self.initialize()
                    yield
                finally:
                    self.model.release.set()

    def send(self, method, params, ident=1):
        msg = dict(jsonrpc="2.0", method=method, params=params)
        if ident is not None:
            msg["id"] = ident
        self.pipe.stdin.write(json.dumps(msg).encode() + b"\n")
        self.pipe.stdin.flush()

    def receive(self, ident=1):
        response = json.loads(self.replies.get(timeout=10))
        self.assertEqual(response["jsonrpc"], "2.0")
        self.assertEqual(response.get("id"), ident)
        return response

    def initialize(self):
        self.send("initialize", dict(protocolVersion=1, clientCapabilities={}))
        info = self.receive()["result"]
        self.assertEqual(info["protocolVersion"], 1)
        self.assertFalse(info["agentCapabilities"].get("loadSession", False))

    def session(self):
        self.send("session/new", dict(cwd=str(self.project), mcpServers=[]))
        return self.receive()["result"]["sessionId"]

    def prompt(self, sid, text, *extra):
        self.send("session/prompt", dict(sessionId=sid, prompt=[dict(type="text", text=text), *extra]), "turn")

    def answer(self, sid):
        params = self.receive(None)
        self.assertEqual(params["method"], "session/update")
        self.assertEqual(params["params"]["sessionId"], sid)
        delta = params["params"]["update"]
        self.assertEqual(delta["sessionUpdate"], "agent_message_chunk")
        self.assertEqual(delta["content"]["type"], "text")
        self.assertEqual(self.receive("turn")["result"]["stopReason"], "end_turn")
        return delta["content"]["text"]

    def test_read_and_history_are_isolated_by_session(self):
        with self.configured():
            one, two = self.session(), self.session()
            self.assertNotEqual(one, two)
            self.prompt(one, "Прочитай файл", dict(type="resource_link", uri=self.file.as_uri(), name="record"))
            self.assertEqual(self.answer(one), "Ответ Lime-615")
            self.assertIn("read me.md", self.model.requests[0])
            self.assertNotIn("Lime-615", self.model.requests[0])
            self.prompt(one, "Ещё раз")
            self.assertEqual(self.answer(one), "ok 3")
            self.assertIn("Lime-615", self.model.requests[2])
            self.prompt(two, "Другой диалог")
            self.assertEqual(self.answer(two), "ok 4")
            self.assertNotIn("Lime-615", self.model.requests[3])
            self.assertEqual(self.file.read_bytes(), b"Lime-615\n")

    def test_cancel_stops_pending_turn_and_allows_next_prompt(self):
        with self.configured():
            sid = self.session()
            self.prompt(sid, "wait-for-cancel")
            self.assertTrue(self.model.started.wait(timeout=8))
            self.send("session/cancel", dict(sessionId="another"), None)
            self.send("session/new", dict(cwd=str(self.project), mcpServers=[]))
            self.assertIn("error", self.receive())
            self.send("session/cancel", dict(sessionId=sid), None)
            self.assertEqual(self.receive("turn")["result"]["stopReason"], "cancelled")
            self.model.release.set()
            self.prompt(sid, "Новый вопрос")
            self.assertEqual(self.answer(sid), "no read receipt")
            self.assertNotIn("wait-for-cancel", self.model.requests[-1])

    def test_editor_cannot_request_write_access(self):
        with self.configured():
            sid = self.session()
            self.prompt(sid, "attempt-write")
            self.assertEqual(self.answer(sid), "denied")
            self.assertEqual(self.file.read_bytes(), b"Lime-615\n")
            self.assertEqual(self.model.calls, 2)

    def test_untrusted_project_foreign_path_and_external_capabilities_denied(self):
        with self.server():
            here = dict(cwd=str(self.project), mcpServers=[])
            self.send("session/new", here)
            self.assertIn("error", self.receive())
            self.initialize()
            self.send("session/new", here)
            self.assertIn("error", self.receive())
        with self.configured():
            for invalid in [dict(cwd=str(self.root)), dict(cwd="."), dict(mcpServers=[dict(command="unknown")])]:
                self.send("session/new", here | invalid)
                self.assertIn("error", self.receive())
            sid = self.session()
            for item in [dict(type="image", data="abc"), dict(type="resource_link", name="x", uri=self.root.as_uri()),
                         dict(type="resource_link", name="x", uri="file://server/path")]:
                self.prompt(sid, "test", item)
                self.assertIn("error", self.receive("turn"))
            self.prompt("other", "test")
            self.assertIn("error", self.receive("turn"))
            self.trust("--revoke")
            self.prompt(sid, "test")
            self.assertIn("error", self.receive("turn"))
            self.trust()
            self.prompt(sid, "test")
            self.assertIn("error", self.receive("turn"))
            self.assertEqual(self.model.calls, 0)


if __name__ == "__main__":
    unittest.main()
