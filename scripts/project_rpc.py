"""Bounded subprocess I/O and an isolated project for stdio adapter tests."""
from contextlib import contextmanager
import os
from pathlib import Path
from queue import Queue
import subprocess
import tempfile
from threading import Thread
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = os.environ.get("BFG_TEST_BIN")


@unittest.skipUnless(BIN, "set BFG_TEST_BIN to the tested bfg executable")
class ProjectRpc(unittest.TestCase):
    def setUp(self):
        base = ROOT / ".tmp"
        base.mkdir(exist_ok=True)
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=base)))
        self.project = self.root / "project"
        self.project.mkdir()
        self.file = self.project / "read me.md"
        self.file.write_bytes("План\nСледующий шаг\n".encode())
        (self.project / "pyproject.toml").write_text("[tool.pytest.ini_options]\n", encoding="utf-8")
        (self.project / "private.txt").write_text("do not disclose", encoding="utf-8")
        self.env = dict(os.environ, ZA_HOME=str(self.root / "agent"))
        for key in ["ZA_MEMORY_TOKEN", "ZAM_TOKEN", "LLAMA_URL"]:
            self.env.pop(key, None)

    def trust(self, *args):
        subprocess.run([BIN, "trust", "--project", self.project, *args], input=b"y\n",
                       cwd=self.root, env=self.env, check=True, capture_output=True, timeout=15)

    @contextmanager
    def server(self, *args):
        with subprocess.Popen(self.cmd + list(args), cwd=self.root, env=self.env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            self.pipe = process
            self.replies = Queue()
            def receive():
                for line in process.stdout:
                    self.replies.put(line)
            reader = Thread(target=receive, daemon=True)
            reader.start()
            try:
                yield
            finally:
                try:
                    process.stdin.close()
                    process.wait(timeout=10)
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=10)
                    reader.join(timeout=10)
                if process.returncode != 0:
                    self.fail("unexpected exit from the project server")
                self.assertFalse(reader.is_alive())
                self.assertTrue(self.replies.empty())
                self.assertNotIn(b"do not disclose", process.stderr.read())
