"""ComfyUI adapter on an isolated loopback fixture, no real GPU or checkpoint."""
import http.server
import importlib.util
import json
from pathlib import Path
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "examples/skills/comfy/scripts/comfy.py"
spec = importlib.util.spec_from_file_location("comfy", SCRIPT)
comfy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(comfy)
JOB = "12345678-9abc-4def-8901-23456789abcd"


class Comfy(unittest.TestCase):
    def setUp(self):
        self.spec = dict(prompt="green hills", checkpoint="v1-5.safetensors", seed=29)

    def test_preview_offline_and_bounded(self):
        with patch.object(comfy.http.client, "HTTPConnection") as connection:
            result = comfy.preview(self.spec)
            connection.assert_not_called()
        self.assertEqual((result["seed"], result["width"], result["height"]), (29, 512, 512))
        self.assertNotIn("green hills", str(result))
        for bad in (dict(url="elsewhere"), dict(nodes={}), dict(batch_size=999), dict(seed=True),
                    dict(prompt="a\nfake approval"), dict(prompt="x"*2000), dict(checkpoint="a.pt"),
                    dict(checkpoint="../bad.safetensors"), dict(width=4096), dict(height=290), dict(steps=99)):
            with self.subTest(bad=list(bad)), self.assertRaises(ValueError):
                comfy.preview({**self.spec, **bad})

    def test_decline_before_network(self):
        for value in ("n", "", "yes"):
            with patch.object(comfy.http.client, "HTTPConnection") as connection:
                messages = []
                result = comfy.render(self.spec, lambda text: messages.append(text) or value)
                self.assertEqual(result, {"cancelled": True})
                self.assertIn("green hills", messages[0])
                self.assertIn("[y/N]", messages[0])
                connection.assert_not_called()

    def test_bad_reply_does_not_retry(self):
        with patch.object(comfy, "request", return_value={"prompt_id": "../bad"}) as request:
            with self.assertRaises(ValueError):
                comfy.render(self.spec, lambda _: "y")
            request.assert_called_once()
        with patch.object(comfy, "request") as request:
            with self.assertRaises(ValueError):
                comfy.status("../bad")
            request.assert_not_called()

    def test_history_does_not_forward_paths_or_prose(self):
        with patch.object(comfy, "request", return_value={}):
            self.assertEqual(comfy.status(JOB)["status"], "unknown")
        job = {"status": {"completed": True, "status_str": "success"},
               "outputs": {"7": {"images": [{"filename": "../bad.png", "subfolder": "", "type": "output"}]}}}
        with patch.object(comfy, "request", return_value={JOB: job}):
            with self.assertRaises(ValueError):
                comfy.status(JOB)
            job["status"]["status_str"] = "error"
            job["status"]["messages"] = ["private"]
            self.assertEqual(comfy.status(JOB), {"status": "error"})

    def test_real_http_only_to_fixture(self):
        calls = []

        class Service(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                size = int(self.headers.get("Content-Length", 0))
                calls.append((self.command, self.path, json.loads(self.rfile.read(size)) if size else None))
                image = {"filename": "ZeroAgent_00001_.png", "subfolder": "", "type": "output"}
                history = {JOB: {"status": {"completed": True, "status_str": "success"},
                                 "outputs": {"7": {"images": [image]}}}}
                data = {"prompt_id": JOB, "node_errors": {}} if self.command == "POST" else history
                raw = json.dumps(data).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            do_POST = do_GET

        with http.server.HTTPServer(("127.0.0.1", 0), Service) as server:
            worker = threading.Thread(target=server.serve_forever, args=(0.02,))
            worker.start()
            try:
                with patch.object(comfy, "PORT", server.server_port):
                    self.assertEqual(comfy.render(self.spec, lambda _: "y"), {"prompt_id": JOB})
                    self.assertEqual(comfy.status(JOB), {"status": "success", "filename": "ZeroAgent_00001_.png"})
            finally:
                server.shutdown()
                worker.join()
        self.assertEqual([x[:2] for x in calls], [("POST", "/prompt"), ("GET", "/history/" + JOB)])
        graph = calls[0][2]["prompt"]
        self.assertEqual(len(graph), 7)
        self.assertEqual(graph["2"]["inputs"]["text"], self.spec["prompt"])
        self.assertEqual(graph["4"]["inputs"]["batch_size"], 1)
        self.assertEqual(graph["5"]["inputs"]["seed"], 29)
        self.assertEqual(graph["7"]["class_type"], "SaveImage")


if __name__ == "__main__":
    unittest.main()
