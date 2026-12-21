"""Local-only DocuSeal contract, no real keys or e-mail."""
import importlib.util
import http.server
import io
import json
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "examples/skills/docuseal/scripts/docuseal.py"
spec = importlib.util.spec_from_file_location("seal", SCRIPT)
seal = importlib.util.module_from_spec(spec)
spec.loader.exec_module(seal)


class Signature(unittest.TestCase):
    def setUp(self):
        self.rows = [{"role": "First Party", "email": "left@example.invalid"},
                     {"role": "Свидетель", "email": "right@example.invalid"}]
        self.data = {"template_id": 41, "submitters": self.rows}
        self.calls = []
        self.previews = []
        self.template = {"id": 41, "name": "Проект 1",
                         "submitters": [{"name": r["role"]} for r in self.rows]}

    def request(self, method, path, body=None):
        self.calls.append((method, path, body))
        if method == "GET":
            return self.template
        return [{**r, "submission_id": 7, "embed_src": "private link"} for r in self.rows]

    def run_action(self, action, answer="y"):
        def ask(text):
            self.previews.append(text)
            return answer
        return seal.perform(action, "service.invalid", self.data, self.request, ask)

    def test_preview_offline_and_read_only(self):
        preview = self.run_action("preview")
        self.assertEqual(preview, {"template_id": 41, "recipients": 2})
        self.assertFalse(self.calls)
        self.assertNotIn("email", str(self.run_action("inspect")))
        self.assertEqual(self.calls, [("GET", "/templates/41", None)])

    def test_one_confirmed_request_and_no_links(self):
        result = self.run_action("send_documents")
        self.assertEqual(result, {"submission_id": 7, "recipients": 2})
        self.assertEqual(len(self.calls), 2)
        self.assertEqual(self.calls[-1], ("POST", "/submissions", {
            **self.data, "send_email": True, "send_sms": False, "order": "preserved"}))
        self.assertEqual(len(self.previews), 1)
        for word in ("service.invalid", "Проект 1", "41", "Свидетель", "left@example.invalid",
                     "right@example.invalid", "[y/N]"):
            self.assertIn(word, self.previews[0])

    def test_cancel_is_read_only(self):
        for answer in ("", "n", "yes", "д", "y\nn"):
            self.assertEqual(self.run_action("send_documents", answer), {"cancelled": True})
        self.assertTrue(all(call[0] == "GET" for call in self.calls))

    def test_bad_drafts_and_foreign_template(self):
        for row in ({"email": "other@example.invalid\nBcc: extra"}, {"completed": True},
                    {"email": self.rows[1]["email"]}, {"role": "Signer\u202e"}, {"send_sms": True}):
            old = self.rows[0]
            self.rows[0] = {**old, **row}
            with self.assertRaises(ValueError):
                self.run_action("send_documents")
            self.rows[0] = old
        with self.assertRaises(ValueError):
            self.run_action("send")
        self.assertEqual(self.calls, [])
        for change in ({"id": 42}, {"submitters": []}, {"name": "spoof\n[y/N]"},
                       {"submitters": [{"name": "First Party", "email": "fixed@example.invalid"},
                                       {"name": "Свидетель"}]}):
            old = self.template
            self.template = {**old, **change}
            with self.assertRaises(ValueError):
                self.run_action("send_documents")
            self.template = old
        self.assertFalse(self.previews)
        self.assertTrue(all(call[0] == "GET" for call in self.calls))

    def test_no_retry_after_unknown_response(self):
        def incomplete(method, path, body=None):
            data = self.request(method, path, body)
            return data[:1] if method == "POST" else data
        with self.assertRaises(ValueError):
            seal.perform("send_documents", "service.invalid", self.data, incomplete, lambda _: "y")
        self.assertEqual([x[0] for x in self.calls], ["GET", "POST"])

    def test_refuse_noninteractive_and_duplicate_keys(self):
        tmp = ROOT / ".tmp"
        tmp.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=tmp) as path, patch.object(seal, "getpass") as read_key:
            draft = Path(path) / "draft.json"
            draft.write_text(json.dumps(self.data), encoding="utf-8")
            with patch.object(seal.sys.stdin, "isatty", return_value=False), patch.object(seal.sys, "stderr", io.StringIO()):
                self.assertEqual(seal.main([str(draft), "--action", "send_documents"]), 2)
            read_key.assert_not_called()
            draft.write_text('{"template_id":1,' + json.dumps(self.data)[1:], encoding="utf-8")
            with self.assertRaises(ValueError):
                seal.read_draft(draft)

    def test_redirect_is_never_followed(self):
        with patch.object(seal.http.client, "HTTPSConnection") as factory:
            connection = factory.return_value
            connection.getresponse.return_value.status = 307
            with self.assertRaises(ValueError):
                seal.remote("service.invalid", "test" + "-key")("GET", "/templates/41")
            factory.assert_called_once()
            connection.request.assert_called_once()
            connection.close.assert_called_once()

    def test_wire_local_service_only(self):
        receive = self.request
        key = "test" + "-only"
        headers = []

        class Fixture(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                headers.append(self.headers.get("X-Auth-Token"))
                n = int(self.headers.get("Content-Length", 0))
                body = json.loads(self.rfile.read(n)) if n else None
                raw = json.dumps(receive(self.command, self.path, body)).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            do_POST = do_GET

        with http.server.HTTPServer(("127.0.0.1", 0), Fixture) as server:
            worker = threading.Thread(target=server.serve_forever, args=(0.02,))
            worker.start()
            try:
                def local(host, timeout):
                    self.assertEqual(host, "service.invalid")
                    return seal.http.client.HTTPConnection(*server.server_address, timeout=timeout)

                with patch.object(seal.http.client, "HTTPSConnection", local):
                    request = seal.remote("service.invalid", key)
                    result = seal.perform("send_documents", "service.invalid", self.data, request, lambda _: "y")
            finally:
                server.shutdown()
                worker.join()
        self.assertEqual(result["submission_id"], 7)
        self.assertEqual(headers, [key, key])
        self.assertEqual([x[:2] for x in self.calls], [("GET", "/templates/41"), ("POST", "/submissions")])
        self.assertEqual(self.calls[1][2]["submitters"], self.rows)


if __name__ == "__main__":
    unittest.main()
